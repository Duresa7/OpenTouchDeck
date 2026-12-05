//! Native Brandfetch settings. Construct without I/O, then `load` off the UI thread.
//! Each operation runs on a blocking worker and owns the shared gate through publication.
//! Cancelling its caller does not abandon persistence or leave a busy view behind.
use super::{ApiKey, Brandfetch, BrandfetchError, RefreshReport, refresh::RefreshState};
use crate::{api::CommonError, companion::Handle};
use parking_lot::Mutex;
use std::sync::{Arc, atomic::Ordering};
use td_core::{app_dirs::Dirs, settings::AppSettings};
use tokio::sync::watch;

/// Safe, typed reasons for the page. No transport, keychain or server text reaches a view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    NoKey,
    KeyChanged,
    KeyRefused,
    Quota,
    Unavailable,
    NoKeychain,
    Storage,
    InvalidInput,
    Worker,
}
impl From<&BrandfetchError> for Problem {
    fn from(error: &BrandfetchError) -> Self {
        match error {
            BrandfetchError::NoKey => Self::NoKey,
            BrandfetchError::KeyChanged => Self::KeyChanged,
            BrandfetchError::KeyRefused => Self::KeyRefused,
            BrandfetchError::Quota => Self::Quota,
            BrandfetchError::NoKeychain => Self::NoKeychain,
            BrandfetchError::Store(_) => Self::Storage,
            BrandfetchError::Common(CommonError::Internal) => Self::Worker,
            BrandfetchError::Common(_) => Self::InvalidInput,
            _ => Self::Unavailable,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyTestResult {
    #[default]
    NotTested,
    Testing,
    Passed,
    Failed(Problem),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Load,
    SaveClientId,
    SaveKey,
    ForgetClientId,
    ForgetKey,
    TestKey,
    RefreshLogos,
    SetEnabled,
}

/// How one finished operation went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub operation: Operation,
    /// Why the operation's own work failed. `None` means it was done: the value was stored or
    /// forgotten, the switch written, or the key test passed.
    pub problem: Option<Problem>,
    /// Reading the settings back afterwards failed, so the view may be out of date even when
    /// the work itself was done.
    pub refresh: Option<Problem>,
}

/// The latest outcomes for each notice since the window last read them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Outcomes {
    /// The most recent operation, which also reports the latest settings read.
    pub latest: Option<Outcome>,
    pub switch: Option<Outcome>,
    pub client_id: Option<Outcome>,
    pub key: Option<Outcome>,
    /// The latest manual logo refresh since the window read its outcomes.
    pub logos: Option<Outcome>,
}

impl Outcomes {
    fn record(&mut self, outcome: Outcome) {
        self.latest = Some(outcome);
        match outcome.operation {
            Operation::SetEnabled => self.switch = Some(outcome),
            Operation::SaveClientId | Operation::ForgetClientId => self.client_id = Some(outcome),
            Operation::SaveKey | Operation::ForgetKey => self.key = Some(outcome),
            Operation::RefreshLogos => self.logos = Some(outcome),
            Operation::Load | Operation::TestKey => {}
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrandfetchView {
    pub loaded: bool,
    pub enabled: bool,
    /// Public search client ID. Never the API key.
    pub client_id: Option<String>,
    pub key_set: bool,
    pub test_result: KeyTestResult,
    pub logos: u32,
    /// Result of the last manual logo refresh in this window, including partial counts before an
    /// error.
    pub refresh_report: Option<RefreshReport>,
    pub busy: Option<Operation>,
    /// The last operation's work or refresh problem, combined, as its result reports it.
    pub problem: Option<Problem>,
}
struct Inner {
    handle: Handle,
    dirs: Dirs,
    view: watch::Sender<BrandfetchView>,
    outcomes: Mutex<Outcomes>,
    /// The key revision the current test result belongs to.
    tested: Mutex<Option<u64>>,
}
/// Clears the in-flight refresh flag when a refresh ends, fails, or is dropped before starting.
struct RefreshGuard(Brandfetch);
impl Drop for RefreshGuard {
    fn drop(&mut self) {
        self.0.0.refreshing.store(false, Ordering::Release);
    }
}

enum WorkOutcome {
    Done {
        result: Result<(), BrandfetchError>,
        refresh_report: Option<RefreshReport>,
    },
    Stopped {
        refresh_report: Option<RefreshReport>,
    },
}

/// One window's Brandfetch settings. Clones share the watch view. Call `load` when opening
/// the page or refreshing counts after Asset changes; it rereads saved state from other windows.
#[derive(Clone)]
pub struct BrandfetchSession {
    inner: Arc<Inner>,
}
impl BrandfetchSession {
    /// `dirs` is the same preference location used by the native host's Settings page.
    /// This constructor performs no disk, keychain or network I/O.
    pub fn new(handle: Handle, dirs: Dirs) -> Self {
        Self {
            inner: Arc::new(Inner {
                handle,
                dirs,
                view: watch::channel(BrandfetchView::default()).0,
                outcomes: Mutex::default(),
                tested: Mutex::new(None),
            }),
        }
    }
    pub fn view(&self) -> BrandfetchView {
        self.inner.view.borrow().clone()
    }
    pub fn subscribe(&self) -> watch::Receiver<BrandfetchView> {
        self.inner.view.subscribe()
    }
    /// Reads the view and acknowledges the outcomes for this window in one snapshot.
    /// Session clones share the same outcomes.
    pub fn view_and_take_outcomes(&self) -> (BrandfetchView, Outcomes) {
        let mut outcomes = self.inner.outcomes.lock();
        (self.view(), std::mem::take(&mut *outcomes))
    }
    pub async fn load(&self) -> Result<(), BrandfetchError> {
        self.run(Operation::Load, |_| Ok(())).await
    }
    pub async fn save_client_id(&self, id: String) -> Result<(), BrandfetchError> {
        self.run(Operation::SaveClientId, move |inner| {
            inner.handle.brandfetch().save_client_id(id)
        })
        .await
    }
    pub async fn save_key(&self, key: ApiKey) -> Result<(), BrandfetchError> {
        self.run(Operation::SaveKey, move |inner| {
            inner.handle.brandfetch().save_key(key)
        })
        .await
    }
    pub async fn forget_client_id(&self) -> Result<(), BrandfetchError> {
        self.run(Operation::ForgetClientId, |inner| {
            inner.handle.brandfetch().forget_client_id()
        })
        .await
    }
    pub async fn forget_key(&self) -> Result<(), BrandfetchError> {
        self.run(Operation::ForgetKey, |inner| {
            inner.handle.brandfetch().forget_key()
        })
        .await
    }
    /// One Brand API request with a 20-second HTTP timeout, on a blocking worker.
    /// Saving never tests the key. Cancellation lets this bounded request finish and publish.
    pub async fn test_key(&self) -> Result<(), BrandfetchError> {
        self.run(Operation::TestKey, |inner| {
            inner.handle.brandfetch().test_key_before_request(|| {
                #[cfg(any(test, feature = "test-hooks"))]
                let _ = inner
                    .handle
                    .checkpoints
                    .pass(crate::checkpoints::Checkpoint::BeforeBrandfetchKeyRequest);
            })
        })
        .await
    }
    /// Fetches picked logos in use with the saved key and publishes replacements for Layout drafts.
    /// Returns without starting a second run if a refresh is already in progress.
    pub async fn refresh_logos(&self) -> Result<(), BrandfetchError> {
        let brandfetch = self.inner.handle.brandfetch();
        if brandfetch
            .0
            .refreshing
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Ok(());
        }
        let guard = RefreshGuard(brandfetch.clone());
        self.run_with_report(Operation::RefreshLogos, Some(guard), |inner| {
            let handle = &inner.handle;
            let http = handle.brandfetch().0.net.read().http.clone();
            let mut shutdown = tokio::task::JoinSet::new();
            let stopping = handle.clone();
            // The blocking worker owns the shutdown listener even if the caller leaves.
            shutdown.spawn(async move {
                stopping.stopping().await;
                http.shutdown();
            });
            let mut report = RefreshReport::default();
            let result = handle.brandfetch().refresh(
                &handle.assets,
                &handle.editor_root.join("assets"),
                || handle.shutdown_requested(),
                &mut report,
            );
            if report.changed > 0 {
                handle
                    .events
                    .publish(&crate::events::Change::AssetsReplaced);
            }
            match result {
                Ok(RefreshState::Completed) => WorkOutcome::Done {
                    result: Ok(()),
                    refresh_report: Some(report),
                },
                Ok(RefreshState::Stopped) => WorkOutcome::Stopped {
                    refresh_report: (report.refreshed > 0).then_some(report),
                },
                Err(error) => WorkOutcome::Done {
                    result: Err(error),
                    refresh_report: (report.refreshed > 0).then_some(report),
                },
            }
        })
        .await
    }
    /// Sets whether the icon picker offers Brandfetch logos.
    pub async fn set_enabled(&self, on: bool) -> Result<(), BrandfetchError> {
        self.run(Operation::SetEnabled, move |inner| {
            AppSettings::set_brandfetch_enabled(&inner.dirs, on)
                .map(|_| ())
                .map_err(|_| BrandfetchError::Store("Couldn't write app preferences.".into()))
        })
        .await
    }
    async fn run(
        &self,
        operation: Operation,
        work: impl FnOnce(&Inner) -> Result<(), BrandfetchError> + Send + 'static,
    ) -> Result<(), BrandfetchError> {
        self.run_with_report(operation, None, move |inner| WorkOutcome::Done {
            result: work(inner),
            refresh_report: None,
        })
        .await
    }
    async fn run_with_report(
        &self,
        operation: Operation,
        guard: Option<RefreshGuard>,
        work: impl FnOnce(&Inner) -> WorkOutcome + Send + 'static,
    ) -> Result<(), BrandfetchError> {
        let gate = self
            .inner
            .handle
            .brandfetch()
            .0
            .operations
            .clone()
            .lock_owned()
            .await;
        let inner = self.inner.clone();
        // The guard moves into the worker. Even when this future is dropped, completion and
        // publication stay serialized with the next operation from any window.
        tokio::task::spawn_blocking(move || {
            let _gate = gate;
            let _guard = guard;
            #[cfg(any(test, feature = "test-hooks"))]
            let _ = inner
                .handle
                .checkpoints
                .pass(crate::checkpoints::Checkpoint::BrandfetchOperation);
            let brandfetch = inner.handle.brandfetch();
            let revision = *brandfetch.0.key_revision.read();
            inner.view.send_modify(|view| {
                view.busy = Some(operation);
                view.problem = None;
                if operation == Operation::TestKey {
                    view.test_result = KeyTestResult::Testing;
                }
                if operation == Operation::RefreshLogos {
                    view.refresh_report = None;
                }
            });
            let (result, refresh_report) = match work(&inner) {
                WorkOutcome::Done {
                    result,
                    refresh_report,
                } => (result, refresh_report),
                WorkOutcome::Stopped { refresh_report } => {
                    inner.view.send_modify(|view| {
                        if operation == Operation::RefreshLogos {
                            view.refresh_report = refresh_report;
                        }
                        view.busy = None;
                    });
                    return Ok(());
                }
            };
            #[cfg(any(test, feature = "test-hooks"))]
            if result.is_ok() && matches!(operation, Operation::SaveKey | Operation::ForgetKey) {
                let _ = inner
                    .handle
                    .checkpoints
                    .pass(crate::checkpoints::Checkpoint::AfterBrandfetchKeyWrite);
            }
            // Endpoint key writes take the write lock. Keep this revision current through
            // readback and publication, without holding a lock during the network request.
            let current_revision = brandfetch.0.key_revision.read();
            let stale_test = operation == Operation::TestKey && revision != *current_revision;
            let result = if stale_test {
                Err(BrandfetchError::KeyChanged)
            } else {
                result
            };
            if operation == Operation::TestKey && !stale_test {
                *inner.tested.lock() = Some(revision);
            }
            let status = brandfetch.status();
            // Prefer the current key state even if app preferences cannot be read.
            let key_set = status.as_ref().ok().map(|status| status.key_set);
            let snapshot = status.and_then(|status| {
                AppSettings::load(&inner.dirs)
                    .map(|settings| (status, settings))
                    .map_err(|_| BrandfetchError::Store("Couldn't read app preferences.".into()))
            });
            let work_problem = result.as_ref().err().map(Problem::from);
            let refresh = snapshot.as_ref().err().map(|_| Problem::Storage);
            let done = result.is_ok();
            // Callers keep one result for the work and the refresh together.
            let result =
                result.and(snapshot.as_ref().map(|_| ()).map_err(|_| {
                    BrandfetchError::Store("Couldn't read Brandfetch settings.".into())
                }));
            let tested = *inner.tested.lock();
            let mut outcomes = inner.outcomes.lock();
            outcomes.record(Outcome {
                operation,
                problem: work_problem,
                refresh,
            });
            inner.view.send_modify(|view| {
                if let Ok((status, settings)) = snapshot {
                    view.loaded = true;
                    view.enabled = settings.brandfetch_enabled;
                    view.client_id = status.client_id;
                    view.logos = status.logos;
                }
                if operation == Operation::RefreshLogos {
                    view.refresh_report = refresh_report;
                }
                view.key_set = key_set.unwrap_or(match operation {
                    Operation::SaveKey if done => true,
                    Operation::ForgetKey if done => false,
                    _ => view.key_set,
                });
                view.busy = None;
                view.problem = result.as_ref().err().map(Problem::from);
                if stale_test {
                    view.test_result = KeyTestResult::NotTested;
                } else if operation == Operation::TestKey {
                    view.test_result = match work_problem {
                        None => KeyTestResult::Passed,
                        Some(problem) => KeyTestResult::Failed(problem),
                    };
                } else if tested != Some(*current_revision) {
                    // The key changed since the test, here or in another window.
                    view.test_result = KeyTestResult::NotTested;
                }
            });
            result
        })
        .await
        .map_err(|_| BrandfetchError::Common(CommonError::Internal))?
    }
}
