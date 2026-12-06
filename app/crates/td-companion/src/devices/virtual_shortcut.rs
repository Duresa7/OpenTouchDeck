use super::{VirtualDeviceError, VirtualDevices};
use td_core::{AppSettings, settings::Shortcut};
use tokio::sync::watch;

/// The tray's current global shortcut registration.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutStatus {
    /// Windows registered the shortcut.
    Registered,
    /// Windows could not register the shortcut.
    InUse,
    /// The tray currently has no shortcut, including while recording one.
    #[default]
    Suspended,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ShortcutRequest {
    shortcut: Option<Shortcut>,
    suspended: bool,
    revision: u64,
}

impl ShortcutRequest {
    #[cfg(windows)]
    pub(crate) fn requested(self) -> Option<Shortcut> {
        self.shortcut.filter(|_| !self.suspended)
    }
}

pub(super) struct Shortcuts {
    request: watch::Sender<ShortcutRequest>,
    status: watch::Sender<ShortcutStatus>,
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self {
            request: watch::channel(ShortcutRequest::default()).0,
            status: watch::channel(ShortcutStatus::default()).0,
        }
    }
}

impl Shortcuts {
    pub(super) fn configure(&self, shortcut: Option<Shortcut>) {
        self.request.send_modify(|request| {
            request.shortcut = shortcut;
            request.suspended = false;
            request.revision = request.revision.wrapping_add(1);
        });
    }

    fn set_suspended(&self, suspended: bool) {
        self.request.send_if_modified(|request| {
            if request.shortcut.is_none() || request.suspended == suspended {
                return false;
            }
            request.suspended = suspended;
            request.revision = request.revision.wrapping_add(1);
            true
        });
    }
}

impl VirtualDevices {
    /// The configured shortcut, or the default before a Virtual Device is added.
    pub fn shortcut(&self) -> Shortcut {
        self.shortcuts.request.borrow().shortcut.unwrap_or_default()
    }

    /// Saves the shortcut and tells the tray to register it, ending recording if active.
    /// Run off the UI thread. The registration result arrives on the status watch.
    pub fn set_shortcut(&self, shortcut: Shortcut) -> Result<(), VirtualDeviceError> {
        let mut configured = self.configured.lock();
        let device = configured
            .as_mut()
            .ok_or(VirtualDeviceError::NotConfigured)?;
        if device.settings.shortcut != shortcut {
            device.settings =
                AppSettings::set_virtual_device_shortcut(&self.dirs, device.id.as_str(), shortcut)?;
        }
        self.shortcuts.configure(Some(shortcut));
        Ok(())
    }

    /// Restores the default shortcut and tells the tray to register it. Run off the UI thread.
    pub fn reset_shortcut(&self) -> Result<(), VirtualDeviceError> {
        self.set_shortcut(Shortcut::default())
    }

    /// Asks the tray to unregister the shortcut for recording.
    /// The status watch reports `Suspended` once the tray has unregistered it.
    pub fn suspend_shortcut(&self) {
        self.shortcuts.set_suspended(true);
    }

    /// Asks the tray to register the saved shortcut again after recording is cancelled.
    pub fn resume_shortcut(&self) {
        self.shortcuts.set_suspended(false);
    }

    /// Watches the result of registration, including when the tray has unregistered for recording.
    pub fn observe_shortcut_status(&self) -> watch::Receiver<ShortcutStatus> {
        self.shortcuts.status.subscribe()
    }

    #[cfg(windows)]
    pub(crate) fn observe_shortcut_request(&self) -> watch::Receiver<ShortcutRequest> {
        self.shortcuts.request.subscribe()
    }

    #[cfg(windows)]
    pub(crate) fn finish_shortcut_request(&self, request: ShortcutRequest, status: ShortcutStatus) {
        let current = self.shortcuts.request.borrow();
        if *current == request {
            self.shortcuts.status.send_replace(status);
        }
    }
}
