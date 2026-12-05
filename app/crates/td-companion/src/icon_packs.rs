//! Typed Icon pack operations shared by native sessions and the legacy API.
use crate::companion::Handle;
use std::sync::Arc;
pub use td_host::packs::{PackAuthor, PackError, PackInfo, PackLicense, PackOrigin, PackStage};
use tokio::sync::watch;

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
}
pub type Result<T> = std::result::Result<T, Arc<Error>>;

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
        self.run_as(view, None, work).await
    }

    /// As `run`, for an operation that Retry repeats when it fails.
    async fn run_as<T: Send + 'static>(
        &self,
        view: Option<watch::Sender<IconPacksView>>,
        again: Option<Retry>,
        work: impl FnOnce(&Self) -> std::result::Result<T, Error> + Send + 'static,
    ) -> Result<T> {
        let service = self.clone();
        let gate = service.0.icon_packs_gate.clone().lock_owned().await;
        tokio::task::spawn_blocking(move || {
            // Keep persistence and publication together, even if the caller drops its future.
            let _gate = gate;
            if let Some(view) = &view {
                view.send_modify(|v| {
                    v.busy = true;
                    v.error = None;
                    v.stage = None;
                    v.retry = None;
                    v.installing = match &again {
                        Some(Retry::Install(prefix)) => Some(prefix.clone()),
                        _ => None,
                    };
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
                    v.error = result.as_ref().err().cloned();
                    v.retry = if result.is_err() { again } else { None };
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

    pub async fn import(&self, bytes: Vec<u8>) -> Result<PackInfo> {
        self.run(None, move |s| Ok(s.0.packs.import(&bytes)?)).await
    }
    pub async fn remove(&self, prefix: &str) -> Result<()> {
        let prefix = prefix.to_owned();
        self.run(None, move |s| Ok(s.0.packs.remove(&prefix)?))
            .await
    }

    pub async fn install(&self, prefix: &str) -> Result<PackInfo> {
        let prefix = prefix.to_owned();
        self.run(None, move |s| {
            Ok(s.install_blocking(&prefix, &|_| {}, &|| false)?)
        })
        .await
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
        self.0.packs.install(prefix, stage, &|| {
            self.0.shutdown_requested() || cancelled()
        })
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
}
impl IconPacksSession {
    pub fn new(service: Service) -> Self {
        Self {
            service,
            view: watch::channel(IconPacksView::default()).0,
        }
    }
    pub fn view(&self) -> IconPacksView {
        self.view.borrow().clone()
    }
    pub fn subscribe(&self) -> watch::Receiver<IconPacksView> {
        self.view.subscribe()
    }
    pub async fn load(&self) -> Result<()> {
        let view = self.view.clone();
        self.service
            .run_as(Some(view.clone()), Some(Retry::Load), move |s| {
                let enabled = s.read_enabled()?;
                view.send_modify(|v| v.enabled = Some(enabled));
                Ok(())
            })
            .await
    }
    pub async fn remove(&self, prefix: &str) -> Result<()> {
        let prefix = prefix.to_owned();
        self.service
            .run_as(
                Some(self.view.clone()),
                Some(Retry::Remove(prefix.clone())),
                move |s| Ok(s.0.packs.remove(&prefix)?),
            )
            .await
    }
    /// Asks for a file with `pick` on a worker, then imports it. `Ok(None)` when the person
    /// cancels. Other operations aren't held while the dialog is open.
    pub async fn import_file(&self, pick: Picker) -> Result<Option<PackInfo>> {
        self.view.send_modify(|v| v.picking = true);
        let picked = match tokio::task::spawn_blocking(move || pick()).await {
            Ok(Ok(picked)) => Ok(picked),
            Ok(Err(text)) => Err(Arc::new(Error::File(text))),
            Err(_) => Err(Arc::new(Error::Worker)),
        };
        self.view.send_modify(|v| {
            v.picking = false;
            if let Err(error) = &picked {
                v.error = Some(error.clone());
                v.retry = None;
            }
        });
        match picked? {
            Some(bytes) => self.import(bytes).await.map(Some),
            None => Ok(None),
        }
    }
    /// Repeats the operation in the view's `retry`. None when there is nothing to repeat.
    pub async fn retry(&self) -> Option<Result<()>> {
        let again = self.view.borrow().retry.clone()?;
        Some(match again {
            Retry::Load => self.load().await,
            Retry::Install(prefix) => self.install(&prefix).await.map(|_| ()),
            Retry::Remove(prefix) => self.remove(&prefix).await,
        })
    }
    pub async fn import(&self, bytes: Vec<u8>) -> Result<PackInfo> {
        self.service
            .run(Some(self.view.clone()), move |s| {
                Ok(s.0.packs.import(&bytes)?)
            })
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
        let prefix = prefix.to_owned();
        let view = self.view.clone();
        self.service
            .run_as(
                Some(view.clone()),
                Some(Retry::Install(prefix.clone())),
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
