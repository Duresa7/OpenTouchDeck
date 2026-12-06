//! Typed Icon pack operations shared by native sessions and the legacy API.
use crate::companion::Handle;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
pub use td_host::packs::{PackAuthor, PackError, PackInfo, PackLicense, PackOrigin, PackStage};
use tokio::sync::{OwnedMutexGuard, watch};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Pack(#[from] PackError),
    #[error("Icon pack worker stopped")]
    Worker,
    #[error("App preferences could not be read or saved")]
    Settings(#[source] std::io::Error),
    /// The file dialog didn't open, or the chosen file couldn't be read.
    #[error("{0}")]
    File(String),
    /// A file dialog for this session is already open; this call opened none.
    #[error("A file dialog is already open.")]
    DialogOpen,
}

/// How an operation treats the view's error line.
enum Kind {
    /// Reads the list and the preference again. It replaces only a failed refresh, never a
    /// change's failure or the Retry that goes with it.
    Refresh,
    /// Changes something. It clears the last failure; if it fails, Retry repeats `again`.
    Change(Option<Retry>),
}
pub type Result<T> = std::result::Result<T, Arc<Error>>;

/// A sample icon's side in pixels: sharp at twice the page's 28 px sample.
const SAMPLE_PX: u32 = 96;

/// Obtained from Handle::icon_packs(). All disk and network work runs on a worker.
#[derive(Clone)]
pub struct Service(pub(crate) Handle);

impl Service {
    fn settings_dirs(&self) -> td_core::app_dirs::Dirs {
        if self.0.mock {
            td_core::app_dirs::Dirs {
                config: self.0.editor_root.join("config"),
            }
        } else {
            td_core::app_dirs::Dirs::current()
        }
    }
    pub async fn enabled(&self) -> Result<bool> {
        self.run(None, |s| s.read_enabled()).await
    }
    fn read_enabled(&self) -> std::result::Result<bool, Error> {
        td_core::settings::AppSettings::load(&self.settings_dirs())
            .map(|settings| settings.icon_packs_enabled)
            .map_err(Error::Settings)
    }
    pub async fn set_enabled(&self, on: bool) -> Result<()> {
        self.run(None, move |s| s.save_enabled(on)).await
    }
    fn save_enabled(&self, on: bool) -> std::result::Result<(), Error> {
        td_core::settings::AppSettings::set_icon_packs_enabled(&self.settings_dirs(), on)
            .map(|_| ())
            .map_err(Error::Settings)
    }

    pub(crate) fn start_install_job(
        &self,
        prefix: String,
    ) -> std::result::Result<crate::jobs::Job, crate::features::icon_packs::IconPackError> {
        use crate::{
            features::icon_packs::{IconPackError, InstallJob, InstallProgress},
            jobs::{JobScope, Stop},
        };
        if !self.0.packs.is_curated(&prefix) {
            return Err(PackError::NotFound.into());
        }
        let service = self.clone();
        Ok(self
            .0
            .jobs
            .start::<InstallJob>(JobScope::Companion, true, move |job| {
                let _gate = service.0.icon_packs_gate.blocking_lock();
                let result = service.install_blocking(
                    &prefix,
                    &|stage| job.progress(&InstallProgress { stage }),
                    &|| job.check().is_err(),
                );
                job.check()?;
                result.map_err(|error| Stop::from(IconPackError::from(error)))
            })?)
    }

    async fn run<T: Send + 'static>(
        &self,
        view: Option<watch::Sender<IconPacksView>>,
        work: impl FnOnce(&Self) -> std::result::Result<T, Error> + Send + 'static,
    ) -> Result<T> {
        self.run_as(None, view, Kind::Change(None), work).await
    }

    /// The gate every operation holds while it works and publishes.
    async fn lock(&self) -> OwnedMutexGuard<()> {
        self.0.icon_packs_gate.clone().lock_owned().await
    }

    /// As `run`, under `gate` when the caller already holds it.
    async fn run_as<T: Send + 'static>(
        &self,
        gate: Option<OwnedMutexGuard<()>>,
        view: Option<watch::Sender<IconPacksView>>,
        kind: Kind,
        work: impl FnOnce(&Self) -> std::result::Result<T, Error> + Send + 'static,
    ) -> Result<T> {
        let service = self.clone();
        let gate = match gate {
            Some(gate) => gate,
            None => self.lock().await,
        };
        tokio::task::spawn_blocking(move || {
            // Keep persistence and publication together, even if the caller drops its future.
            let _gate = gate;
            if let Some(view) = &view {
                view.send_modify(|v| {
                    v.busy = true;
                    match &kind {
                        Kind::Refresh => {
                            if v.retry == Some(Retry::Load) {
                                v.error = None;
                                v.retry = None;
                            }
                        }
                        Kind::Change(again) => {
                            v.error = None;
                            v.stage = None;
                            v.retry = None;
                            v.installing = match again {
                                Some(Retry::Install(prefix)) => Some(prefix.clone()),
                                _ => None,
                            };
                        }
                    }
                });
            }
            let result = work(&service).map_err(Arc::new);
            if let Some(view) = &view {
                let packs = service.0.packs.list();
                view.send_modify(|v| {
                    v.packs = packs;
                    v.busy = false;
                    v.loaded = true;
                    v.installing = None;
                    if let Err(error) = &result {
                        let again = match &kind {
                            // A change's failure still stands: keep it and its Retry.
                            Kind::Refresh if v.error.is_some() => return,
                            Kind::Refresh => Some(Retry::Load),
                            Kind::Change(again) => again.clone(),
                        };
                        v.fail(error.clone(), again);
                    }
                });
            }
            result
        })
        .await
        .map_err(|_| Arc::new(Error::Worker))?
    }

    pub async fn list(&self) -> Result<Vec<PackInfo>> {
        self.run(None, |s| Ok(s.0.packs.list())).await
    }

    /// The first `limit` of an installed pack's sample icons, drawn square, for its row and its
    /// page. Empty for a pack that isn't installed; a sample the pack doesn't hold is skipped.
    /// It only reads, so it waits for no other operation.
    pub async fn samples(&self, prefix: &str, limit: usize) -> Vec<crate::icon_picker::Thumb> {
        let packs = self.0.packs.clone();
        let prefix = prefix.to_owned();
        tokio::task::spawn_blocking(move || {
            let Some(pack) = packs
                .list()
                .into_iter()
                .find(|p| p.prefix == prefix && p.installed)
            else {
                return Vec::new();
            };
            let options = td_host::catalog::Options {
                width: SAMPLE_PX,
                height: SAMPLE_PX,
                ..Default::default()
            };
            pack.samples
                .iter()
                .filter_map(|name| packs.render(&prefix, name, options).ok())
                .take(limit)
                .map(crate::icon_picker::Thumb::from)
                .collect()
        })
        .await
        .unwrap_or_default()
    }

    pub async fn import(&self, bytes: Vec<u8>) -> Result<PackInfo> {
        self.run(None, move |s| s.import_blocking(&bytes)).await
    }
    pub async fn remove(&self, prefix: &str) -> Result<()> {
        let prefix = prefix.to_owned();
        self.run(None, move |s| s.remove_blocking(&prefix)).await
    }

    pub async fn install(&self, prefix: &str) -> Result<PackInfo> {
        let prefix = prefix.to_owned();
        self.run(None, move |s| {
            Ok(s.install_blocking(&prefix, &|_| {}, &|| false)?)
        })
        .await
    }

    // Each pack's revision is read and updated under the operation gate.
    fn revision(&self, prefix: &str) -> u64 {
        self.0
            .icon_packs_revisions
            .lock()
            .get(prefix)
            .copied()
            .unwrap_or_default()
    }

    fn pack_changed(&self, prefix: &str) {
        let mut revisions = self.0.icon_packs_revisions.lock();
        *revisions.entry(prefix.into()).or_default() += 1;
    }

    fn import_blocking(&self, bytes: &[u8]) -> std::result::Result<PackInfo, Error> {
        let pack = self.0.packs.import(bytes)?;
        self.pack_changed(&pack.prefix);
        Ok(pack)
    }

    fn remove_blocking(&self, prefix: &str) -> std::result::Result<(), Error> {
        self.0.packs.remove(prefix)?;
        self.pack_changed(prefix);
        Ok(())
    }

    /// Shared with the legacy Job, which already runs on a blocking worker.
    pub(crate) fn install_blocking(
        &self,
        prefix: &str,
        stage: &dyn Fn(PackStage),
        cancelled: &dyn Fn() -> bool,
    ) -> std::result::Result<PackInfo, PackError> {
        if self.0.shutdown_requested() || cancelled() {
            return Err(PackError::Cancelled);
        }
        self.0.packs.install(
            prefix,
            &|step| {
                if step == PackStage::Done {
                    self.pack_changed(prefix);
                }
                stage(step);
            },
            &|| self.0.shutdown_requested() || cancelled(),
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct IconPacksView {
    pub packs: Vec<PackInfo>,
    /// None until preferences have been loaded successfully.
    pub enabled: Option<bool>,
    pub loaded: bool,
    pub busy: bool,
    pub stage: Option<PackStage>,
    pub error: Option<Arc<Error>>,
    /// The prefix of the pack being installed, while it installs.
    pub installing: Option<String>,
    /// The file dialog for an import is open.
    pub picking: bool,
    /// What [`IconPacksSession::retry`] repeats: the operation behind `error`, when it can be
    /// repeated as it was. None after a success, and after a failed import or switch.
    pub retry: Option<Retry>,
}

impl IconPacksView {
    fn fail(&mut self, error: Arc<Error>, again: Option<Retry>) {
        self.error = Some(error);
        self.retry = again;
    }
}

/// An operation that failed and can run again unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Retry {
    Load,
    Install(String),
    Remove(String),
}

/// Asks the person for an Iconify JSON file and returns its bytes, or None when they cancel.
/// Blocking: it runs on a worker.
pub type Picker = Arc<dyn Fn() -> std::result::Result<Option<Vec<u8>>, String> + Send + Sync>;

/// Asks for an Iconify JSON file with the system's file dialog and reads it, a little past the
/// largest pack the Companion takes so an oversized file is reported as one. Blocking.
pub fn pick_file() -> std::result::Result<Option<Vec<u8>>, String> {
    use std::io::Read;
    let Some(path) = crate::features::firmware::dialogs::pick_file(
        "Choose an Icon pack",
        "Iconify JSON",
        "json",
    )?
    else {
        return Ok(None);
    };
    let file = std::fs::File::open(path).map_err(|_| "The file couldn't be read.".to_string())?;
    let mut bytes = Vec::new();
    file.take(td_host::packs::MAX_DOWNLOAD + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "The file couldn't be read.".to_string())?;
    Ok(Some(bytes))
}

/// One page or picker. Call load on opening; subscribe before starting operations.
/// Awaited results identify success independently of the last displayed error.
/// Dropping an operation future does not cancel its worker or its final publication.
#[derive(Clone)]
pub struct IconPacksSession {
    service: Service,
    view: watch::Sender<IconPacksView>,
    // The revision of the pack a failed remove targeted. Accessed under the operation gate.
    remove_retry_revision: Arc<AtomicU64>,
}
impl IconPacksSession {
    pub fn new(service: Service) -> Self {
        Self {
            service,
            view: watch::channel(IconPacksView::default()).0,
            remove_retry_revision: Arc::default(),
        }
    }
    pub fn view(&self) -> IconPacksView {
        self.view.borrow().clone()
    }
    pub fn subscribe(&self) -> watch::Receiver<IconPacksView> {
        self.view.subscribe()
    }
    pub async fn load(&self) -> Result<()> {
        self.load_under(None).await
    }
    async fn load_under(&self, gate: Option<OwnedMutexGuard<()>>) -> Result<()> {
        let view = self.view.clone();
        self.service
            .run_as(gate, Some(view.clone()), Kind::Refresh, move |s| {
                let enabled = s.read_enabled()?;
                view.send_modify(|v| v.enabled = Some(enabled));
                Ok(())
            })
            .await
    }
    pub async fn remove(&self, prefix: &str) -> Result<()> {
        self.remove_under(None, prefix).await
    }
    async fn remove_under(&self, gate: Option<OwnedMutexGuard<()>>, prefix: &str) -> Result<()> {
        let prefix = prefix.to_owned();
        let revision = self.remove_retry_revision.clone();
        self.service
            .run_as(
                gate,
                Some(self.view.clone()),
                Kind::Change(Some(Retry::Remove(prefix.clone()))),
                move |s| {
                    revision.store(s.revision(&prefix), Ordering::Relaxed);
                    s.remove_blocking(&prefix)
                },
            )
            .await
    }
    /// Asks for a file with `pick`, then imports it. `Ok(None)` when the person cancels.
    /// One dialog at a time: while one is open, this returns [`Error::DialogOpen`]. A task the
    /// session owns runs the dialog and the import, so dropping this future cancels neither and
    /// the view still learns how they ended. Other operations aren't held while it is open.
    pub async fn import_file(&self, pick: Picker) -> Result<Option<PackInfo>> {
        let admitted = self
            .view
            .send_if_modified(|v| !std::mem::replace(&mut v.picking, true));
        if !admitted {
            return Err(Arc::new(Error::DialogOpen));
        }
        let session = self.clone();
        tokio::spawn(async move {
            let picked = match tokio::task::spawn_blocking(move || pick()).await {
                Ok(Ok(picked)) => Ok(picked),
                Ok(Err(text)) => Err(Arc::new(Error::File(text))),
                Err(_) => Err(Arc::new(Error::Worker)),
            };
            session.view.send_modify(|v| v.picking = false);
            match picked {
                Ok(Some(bytes)) => session.import(bytes).await.map(Some),
                Ok(None) => Ok(None),
                Err(error) => {
                    let _gate = session.service.lock().await;
                    session.view.send_modify(|v| v.fail(error.clone(), None));
                    Err(error)
                }
            }
        })
        .await
        .map_err(|_| Arc::new(Error::Worker))?
    }
    /// Repeats the operation in the view's `retry`. None when there is nothing to repeat, or
    /// when the failure has been replaced or the target pack has changed since a failed remove.
    pub async fn retry(&self) -> Option<Result<()>> {
        let (action, seen_error) = {
            let view = self.view.borrow();
            (view.retry.clone()?, view.error.clone()?)
        };
        let gate = self.service.lock().await;
        {
            // Operations publish under the gate, so the view is settled now.
            let view = self.view.borrow();
            if !view
                .error
                .as_ref()
                .is_some_and(|error| Arc::ptr_eq(error, &seen_error))
            {
                return None;
            }
        }
        if let Retry::Remove(prefix) = &action
            && self.remove_retry_revision.load(Ordering::Relaxed) != self.service.revision(prefix)
        {
            self.view.send_modify(|v| {
                v.error = None;
                v.retry = None;
            });
            let _ = self.load_under(Some(gate)).await;
            return None;
        }
        Some(match action {
            Retry::Load => self.load_under(Some(gate)).await,
            Retry::Install(prefix) => self.install_under(Some(gate), &prefix).await.map(|_| ()),
            Retry::Remove(prefix) => self.remove_under(Some(gate), &prefix).await,
        })
    }
    pub async fn import(&self, bytes: Vec<u8>) -> Result<PackInfo> {
        self.service
            .run(Some(self.view.clone()), move |s| s.import_blocking(&bytes))
            .await
    }
    pub async fn set_enabled(&self, on: bool) -> Result<()> {
        let view = self.view.clone();
        self.service
            .run(Some(view.clone()), move |s| {
                s.save_enabled(on)?;
                view.send_modify(|v| v.enabled = Some(on));
                Ok(())
            })
            .await
    }
    /// Retry a failed install by calling install again with the same prefix.
    pub async fn install(&self, prefix: &str) -> Result<PackInfo> {
        self.install_under(None, prefix).await
    }
    async fn install_under(
        &self,
        gate: Option<OwnedMutexGuard<()>>,
        prefix: &str,
    ) -> Result<PackInfo> {
        let prefix = prefix.to_owned();
        let view = self.view.clone();
        self.service
            .run_as(
                gate,
                Some(view.clone()),
                Kind::Change(Some(Retry::Install(prefix.clone()))),
                move |s| {
                    Ok(s.install_blocking(
                        &prefix,
                        &|stage| view.send_modify(|v| v.stage = Some(stage)),
                        &|| false,
                    )?)
                },
            )
            .await
    }
}
