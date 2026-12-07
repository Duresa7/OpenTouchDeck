//! The Companion's configured Virtual Device and its display-owned link.
#[path = "virtual_display.rs"]
mod display;
#[path = "virtual_shortcut.rs"]
mod shortcut;
use display::{DisplayWatch, Displays};
pub use display::{VirtualDisplayState, VirtualDisplayUnavailable, VirtualMonitor};
#[cfg(windows)]
pub(crate) use shortcut::ShortcutRequest;
pub use shortcut::ShortcutStatus;
use shortcut::Shortcuts;

use super::{
    Carrier, ControlLayout, DeviceAdded, DeviceId, DeviceManager, DeviceRemoved, DeviceSummary,
    Entry, KeyMirrorState, LinkState, SetupState, scan::Found,
};
use parking_lot::Mutex;
use std::{
    fmt::Write,
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use td_core::{
    AppSettings, Layout, Orientation,
    app_dirs::Dirs,
    live::ScreenSize,
    settings::{ClockSettings, VirtualDeviceSettings, VirtualDisplay},
};
use td_host::integrations::spotify::source::upgrade_now_playing;
use td_host::monitors::{MonitorError, MonitorSource, report_screen};
use td_link::{LinkError, Session, SessionConfig};
use td_virtual::Deck;
use tokio::sync::watch;

const HELLO: Duration = Duration::from_secs(2);

pub(crate) fn orientation(device: &DeviceSummary) -> Option<td_core::Orientation> {
    let [width, height] = device.capabilities.as_ref()?.screen;
    (device.carrier == Some(Carrier::Virtual)).then(|| td_virtual::orientation(width, height))
}

#[derive(Debug, thiserror::Error)]
pub enum VirtualDeviceError {
    #[error("A Virtual Device is already configured.")]
    AlreadyConfigured,
    #[error("The Virtual Device is no longer configured.")]
    NotConfigured,
    #[error("The Virtual Device name is invalid.")]
    InvalidName,
    #[error("The Virtual Device id is invalid or already in use.")]
    InvalidId,
    #[error("The reported display is empty.")]
    InvalidDisplay,
    #[error("The selected monitor isn't connected.")]
    MonitorUnavailable,
    /// The Virtual Device has yet to leave a monitor for a floating window.
    #[error("The Virtual Device has no remembered monitor.")]
    NoRememberedMonitor,
    #[error("The Virtual Device's display changed before the window was ready.")]
    DisplayChanged,
    #[error(transparent)]
    Monitor(#[from] MonitorError),
    #[error("The Companion is shutting down.")]
    Stopping,
    #[error("The operating system couldn't generate a Virtual Device id.")]
    Random,
    /// The Virtual Device was removed, but its Layout files or editor draft couldn't be deleted.
    #[error("The Virtual Device was removed, but its Layout cleanup failed: {0}")]
    LayoutCleanup(#[source] io::Error),
    #[error(transparent)]
    Storage(#[from] io::Error),
    #[error(transparent)]
    Link(#[from] LinkError),
}

/// The typed window-host interface. Add, remove and display reports do blocking work.
pub struct VirtualDevices {
    devices: DeviceManager,
    dirs: Dirs,
    data: PathBuf,
    clock: crate::clock::Clock,
    configured: Mutex<Option<Configured>>,
    displays: Displays,
    visibility: Visibility,
    has_hidden_this_run: AtomicBool,
    shortcuts: Shortcuts,
    #[cfg(any(test, feature = "test-hooks"))]
    link_checkpoint: Mutex<Option<LinkCheckpoint>>,
    #[cfg(any(test, feature = "test-hooks"))]
    carrier_fixture: Mutex<Option<CarrierFixture>>,
}

#[cfg(any(test, feature = "test-hooks"))]
type CarrierFixture =
    Box<dyn FnOnce(Box<dyn td_link::Carrier>) -> Box<dyn td_link::Carrier> + Send>;

/// Holds the next link-up after its handshake and before it registers the session.
#[cfg(any(test, feature = "test-hooks"))]
struct LinkCheckpoint {
    reached: std::sync::mpsc::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
}

struct Configured {
    settings: VirtualDeviceSettings,
    id: DeviceId,
    deck: Option<Deck>,
    resume_page: Option<String>,
    display_watch: DisplayWatch,
}

struct Visibility {
    state: Mutex<VisibilityState>,
    hidden: watch::Sender<bool>,
}

#[derive(Default)]
struct VisibilityState {
    device: Option<DeviceId>,
    saved: bool,
    /// The main window sits on the deck's monitor right now.
    covered: bool,
    /// Open app put the main window on the deck's monitor, and nothing has shown the deck or
    /// moved it since, so restoring or moving the main window re-checks the cover.
    cover_owned: bool,
}

impl VisibilityState {
    fn uncover(&mut self) {
        self.covered = false;
        self.cover_owned = false;
    }
}

impl Visibility {
    fn update(&self, update: impl FnOnce(&mut VisibilityState)) {
        let mut state = self.state.lock();
        update(&mut state);
        let hidden = state.saved || state.covered;
        self.hidden
            .send_if_modified(|current| std::mem::replace(current, hidden) != hidden);
    }

    fn configure(&self, device: Option<DeviceId>, saved: bool) {
        self.update(|state| {
            *state = VisibilityState {
                device,
                saved,
                ..VisibilityState::default()
            };
        });
    }
}

impl VirtualDevices {
    pub(crate) fn new(
        devices: DeviceManager,
        data: &Path,
        mock: bool,
        clock: crate::clock::Clock,
        monitors: Arc<dyn MonitorSource>,
    ) -> Self {
        Self {
            devices,
            dirs: if mock {
                Dirs {
                    config: data.join("config"),
                }
            } else {
                Dirs::current()
            },
            data: data.to_owned(),
            clock,
            configured: Mutex::new(None),
            displays: Displays::new(monitors),
            visibility: Visibility {
                state: Mutex::default(),
                hidden: watch::channel(false).0,
            },
            has_hidden_this_run: AtomicBool::new(false),
            shortcuts: Shortcuts::default(),
            #[cfg(any(test, feature = "test-hooks"))]
            link_checkpoint: Mutex::default(),
            #[cfg(any(test, feature = "test-hooks"))]
            carrier_fixture: Mutex::default(),
        }
    }

    pub(crate) fn restore(&self) -> Result<(), VirtualDeviceError> {
        if let Some(settings) = AppSettings::load(&self.dirs)?.virtual_device {
            let mut configured = self.configured.lock();
            let (hidden, shortcut) = (settings.hidden, settings.shortcut);
            let device = self.register(settings, false)?;
            self.visibility.configure(Some(device.id.clone()), hidden);
            *configured = Some(device);
            self.shortcuts.configure(Some(shortcut));
            self.displays.refresh();
        }
        Ok(())
    }

    pub fn get(&self) -> Option<VirtualDeviceSettings> {
        self.configured
            .lock()
            .as_ref()
            .map(|state| state.settings.clone())
    }

    /// Watches whether the configured Virtual Device is hidden, including temporary cover.
    pub fn observe_hidden(&self) -> watch::Receiver<bool> {
        self.visibility.hidden.subscribe()
    }

    /// Saves visibility without changing the display session. Run off the UI thread.
    pub fn set_hidden(&self, hidden: bool) -> Result<(), VirtualDeviceError> {
        self.change_hidden(None, |_| hidden)
    }

    /// Saves visibility only if the request still names the current Device. Run off the UI thread.
    ///
    /// # Errors
    /// Returns `NotConfigured` for a stale Device ID, or the settings write error.
    pub fn set_hidden_for(&self, id: &str, hidden: bool) -> Result<(), VirtualDeviceError> {
        self.change_hidden(Some(id), |_| hidden)
    }

    /// Toggles and saves visibility. Run off the UI thread.
    pub fn toggle_hidden(&self) -> Result<(), VirtualDeviceError> {
        self.change_hidden(None, |hidden| !hidden)
    }

    fn change_hidden(
        &self,
        id: Option<&str>,
        next: impl FnOnce(bool) -> bool,
    ) -> Result<(), VirtualDeviceError> {
        let mut configured = self.configured.lock();
        let device = configured
            .as_mut()
            .filter(|device| id.is_none_or(|id| device.id.as_str() == id))
            .ok_or(VirtualDeviceError::NotConfigured)?;
        let hidden = next(*self.visibility.hidden.borrow());
        if hidden != device.settings.hidden {
            device.settings =
                AppSettings::set_virtual_device_hidden(&self.dirs, device.id.as_str(), hidden)?;
            if hidden {
                self.has_hidden_this_run.store(true, Ordering::Release);
            }
        }
        self.visibility.update(|state| {
            state.saved = hidden;
            state.uncover();
        });
        Ok(())
    }

    /// Hides the current deck while the main window covers its monitor. Does no disk I/O.
    pub fn cover_by_main_window(&self, id: &DeviceId) {
        self.visibility.update(|state| {
            if state.device.as_ref() == Some(id) {
                state.covered = true;
                state.cover_owned = true;
            }
        });
    }

    /// Lifts the cover while the main window hides or minimizes; restoring it can cover the deck
    /// again through `recheck_main_window_cover`. Does no disk I/O.
    pub fn clear_main_window_cover(&self) {
        self.visibility.update(|state| state.covered = false);
    }

    /// Re-applies Open app's cover after the main window is restored or moved: covered while
    /// it `overlaps` the deck's monitor, and ended for good once it moves off. Does nothing if
    /// Open app didn't cover this deck or the deck was shown or moved since. Does no disk I/O.
    pub fn recheck_main_window_cover(&self, id: &DeviceId, overlaps: bool) {
        self.visibility.update(|state| {
            if state.cover_owned && state.device.as_ref() == Some(id) {
                if overlaps {
                    state.covered = true;
                } else {
                    state.uncover();
                }
            }
        });
    }

    /// Latches the first Hide even if the Device is shown again before the tray can read it.
    #[cfg(windows)]
    pub(crate) fn has_hidden_this_run(&self) -> bool {
        self.has_hidden_this_run.load(Ordering::Acquire)
    }

    /// Saves when the idle screen goes dark and applies it to the current window, if any.
    /// Run off the UI thread.
    pub fn set_sleep_after(&self, id: &str, seconds: u32) -> Result<(), VirtualDeviceError> {
        let mut configured = self.configured.lock();
        let state = matching(&mut configured, id)?;
        AppSettings::set_virtual_device_sleep_after(&self.dirs, id, seconds)?;
        state.settings.idle.sleep_after_s = seconds;
        if let Some(deck) = &state.deck {
            deck.set_sleep_after(seconds);
        }
        Ok(())
    }

    /// Saves the screensaver clock and applies it to the current window, if any.
    /// Run off the UI thread.
    pub fn set_clock(&self, id: &str, clock: ClockSettings) -> Result<(), VirtualDeviceError> {
        let mut configured = self.configured.lock();
        let state = matching(&mut configured, id)?;
        state.settings = AppSettings::set_virtual_device_clock(&self.dirs, id, clock)?;
        if let Some(deck) = &state.deck {
            deck.set_clock_settings(clock);
        }
        Ok(())
    }

    /// Shows `clock` on the current window without saving it, as a colour drag does. The saved
    /// clock comes back with the next [`Self::set_clock`] or window.
    pub fn preview_clock(&self, id: &str, clock: ClockSettings) -> Result<(), VirtualDeviceError> {
        let mut configured = self.configured.lock();
        let state = matching(&mut configured, id)?;
        if let Some(deck) = &state.deck {
            deck.set_clock_settings(clock);
        }
        Ok(())
    }

    /// Renames the Virtual Device. The name lives in its settings on this PC, so it needs no
    /// link. The open deck, the window title and every Device list take it at once.
    pub fn set_name(&self, id: &str, name: &str) -> Result<(), VirtualDeviceError> {
        if super::name::name_problem(name).is_some() {
            return Err(VirtualDeviceError::InvalidName);
        }
        let mut configured = self.configured.lock();
        let state = matching(&mut configured, id)?;
        state.settings = AppSettings::set_virtual_device_name(&self.dirs, id, name)?;
        if let Some(deck) = &state.deck {
            deck.set_name(name);
        }
        let inner = &self.devices.inner;
        let mut reg = inner.reg.lock();
        inner.update(&mut reg, &state.id, |device| {
            device.name = Some(name.into())
        });
        Ok(())
    }

    /// Configures the Virtual Device on `display`.
    ///
    /// Run it off the UI thread. It enumerates the monitors while holding the configuration
    /// lock, so a slow enumeration also blocks the monitor watcher and window reports.
    pub fn add(
        &self,
        name: &str,
        display: VirtualDisplay,
    ) -> Result<VirtualDeviceSettings, VirtualDeviceError> {
        let mut configured = self.configured.lock();
        if configured.is_some() {
            return Err(VirtualDeviceError::AlreadyConfigured);
        }
        if self.devices.inner.stop.load(Ordering::Acquire) {
            return Err(VirtualDeviceError::Stopping);
        }
        let (display, monitor_name) = self.displays.select(display)?;
        let mut bytes = [0; 6];
        getrandom::fill(&mut bytes).map_err(|_| VirtualDeviceError::Random)?;
        bytes[0] = (bytes[0] & !0b11) | 0b10;
        let mut id = String::with_capacity(12);
        for byte in bytes {
            write!(id, "{byte:02x}").expect("writing to a String");
        }
        let settings = VirtualDeviceSettings {
            id,
            name: name.into(),
            display,
            monitor_name,
            last_monitor: None,
            hidden: false,
            shortcut: Default::default(),
            floating_bounds: Default::default(),
            last_floating_setup: None,
            idle: Default::default(),
            clock: Default::default(),
        };
        let device = self.register(settings.clone(), true)?;
        self.visibility.configure(Some(device.id.clone()), false);
        *configured = Some(device);
        self.shortcuts.configure(Some(settings.shortcut));
        self.displays.refresh();
        Ok(settings)
    }

    /// Saves a new display choice and starts a new window session for the same Device.
    /// Run off the UI thread.
    pub fn set_display(
        &self,
        id: &str,
        display: VirtualDisplay,
    ) -> Result<VirtualDeviceSettings, VirtualDeviceError> {
        let mut configured = self.configured.lock();
        let state = matching(&mut configured, id)?;
        self.set_display_for(state, display)
    }

    /// Moves the Virtual Device to a floating window. Run off the UI thread.
    pub fn float(&self, id: &str) -> Result<VirtualDeviceSettings, VirtualDeviceError> {
        self.set_display(id, VirtualDisplay::Floating)
    }

    /// Returns a floating Virtual Device to its remembered monitor if it is still connected.
    /// Run off the UI thread.
    pub fn full_screen(&self, id: &str) -> Result<VirtualDeviceSettings, VirtualDeviceError> {
        let mut configured = self.configured.lock();
        let state = matching(&mut configured, id)?;
        if state.settings.display != VirtualDisplay::Floating {
            return Ok(state.settings.clone());
        }
        let monitor = state
            .settings
            .last_monitor
            .clone()
            .ok_or(VirtualDeviceError::NoRememberedMonitor)?;
        self.set_display_for(state, VirtualDisplay::Monitor(monitor))
    }

    fn set_display_for(
        &self,
        state: &mut Configured,
        display: VirtualDisplay,
    ) -> Result<VirtualDeviceSettings, VirtualDeviceError> {
        if self.devices.inner.stop.load(Ordering::Acquire) {
            return Err(VirtualDeviceError::Stopping);
        }
        if state.settings.display == display {
            return Ok(state.settings.clone());
        }
        let (display, monitor_name) = self.displays.select(display)?;
        if state.settings.display != display {
            let last_monitor = if display == VirtualDisplay::Floating {
                match &state.settings.display {
                    VirtualDisplay::Monitor(id) => Some(id.clone()),
                    VirtualDisplay::Primary => self.displays.legacy_primary(&state.display_watch),
                    VirtualDisplay::Floating => None,
                }
            } else {
                None
            };
            state.settings = AppSettings::set_virtual_display(
                &self.dirs,
                state.id.as_str(),
                &display,
                monitor_name.as_deref(),
                last_monitor.as_ref(),
            )?;
            self.unlink(state);
            state.display_watch.change_target();
            // A deck that Open app covered shows on its new display; a saved Hide stays.
            self.visibility.update(VisibilityState::uncover);
            self.displays.publish(VirtualDisplayState::Inactive);
            self.displays.refresh();
        }
        Ok(state.settings.clone())
    }

    /// Removes the Virtual Device. `LayoutCleanup` means deleting its Layout files or draft failed.
    pub fn remove(&self, id: &str) -> Result<(), VirtualDeviceError> {
        let mut configured = self.configured.lock();
        let state = matching(&mut configured, id)?;
        AppSettings::set_virtual_device(&self.dirs, Some(id), None)?;
        if let Some(deck) = state.deck.take() {
            deck.disconnect();
        }
        let inner = &self.devices.inner;
        let entry = {
            let mut reg = inner.reg.lock();
            let entry = reg.devices.remove(&state.id);
            inner.events.publish(&DeviceRemoved {
                id: state.id.clone(),
            });
            entry
        };
        drop(entry);
        *configured = None;
        self.displays.publish(VirtualDisplayState::Inactive);
        self.visibility.configure(None, false);
        self.shortcuts.configure(None);
        let layouts = td_virtual::remove_saved_layouts(&self.data.join("virtual-device").join(id));
        let draft = match std::fs::remove_file(crate::editor::draft_path(&self.data, id)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other.map_err(|error| {
                io::Error::new(error.kind(), format!("editor draft for {id}: {error}"))
            }),
        };
        layouts
            .and(draft)
            .map_err(VirtualDeviceError::LayoutCleanup)
    }

    /// Links the Device once the window is ready for the current monitor session.
    pub fn display_ready(&self, target: &VirtualMonitor) -> Result<Deck, VirtualDeviceError> {
        let bounds = target.bounds_px();
        self.link_display(target, bounds.w, bounds.h, false)
    }

    /// Links the floating window at its measured physical client size.
    pub fn floating_ready(
        &self,
        target: &VirtualMonitor,
        width: u32,
        height: u32,
    ) -> Result<Deck, VirtualDeviceError> {
        self.link_display(target, width, height, true)
    }

    fn link_display(
        &self,
        target: &VirtualMonitor,
        width: u32,
        height: u32,
        floating: bool,
    ) -> Result<Deck, VirtualDeviceError> {
        let id = target.device_id.as_str();
        let mut configured = self.configured.lock();
        let state = matching(&mut configured, id)?;
        let inner = &self.devices.inner;
        if inner.stop.load(Ordering::Acquire) {
            return Err(VirtualDeviceError::Stopping);
        }
        if target.floating_monitors().is_some() != floating || !self.displays.accepts(target) {
            return Err(VirtualDeviceError::DisplayChanged);
        }
        if let Some(deck) = &state.deck {
            return Ok(deck.clone());
        }
        if width == 0 || height == 0 {
            return Err(VirtualDeviceError::InvalidDisplay);
        }
        let (w, h) = report_screen(width, height);
        let screen = ScreenSize {
            w: w as u16,
            h: h as u16,
        };
        let saved = match AppSettings::load(&self.dirs) {
            Ok(settings) => settings
                .virtual_device
                .filter(|settings| settings.id == id)
                .ok_or(VirtualDeviceError::NotConfigured)?,
            Err(error) => {
                eprintln!(
                    "Companion: couldn't read the Virtual Device's settings, so it opens with the ones in memory: {error}"
                );
                state.settings.clone()
            }
        };
        let clock = self.clock.clone();
        let initial_page = if floating {
            state.resume_page.as_deref()
        } else {
            None
        };
        let storage = self.data.join("virtual-device").join(id);
        if let Err(error) = upgrade_spotify_tiles(&storage) {
            eprintln!("Companion: couldn't update the Virtual Device's Spotify Tiles: {error}");
        }
        let (deck, carrier) = Deck::open_configured(
            &saved,
            self.dirs.clone(),
            screen,
            storage,
            initial_page,
            move || clock.now(),
        )?;
        #[cfg(any(test, feature = "test-hooks"))]
        let carrier = match self.carrier_fixture.lock().take() {
            Some(fixture) => fixture(carrier),
            None => carrier,
        };
        let (session, incoming) = Session::over(
            carrier,
            SessionConfig {
                close_on_drop: true,
                ..SessionConfig::default()
            },
        )?;
        let hello = session.hello(HELLO)?;
        let identity = session.identity(HELLO)?;
        if identity.protocol != 2 || identity.id.as_deref() != Some(id) {
            return Err(VirtualDeviceError::InvalidId);
        }
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(checkpoint) = self.link_checkpoint.lock().take() {
            let _ = checkpoint.reached.send(());
            let _ = checkpoint.release.recv();
        }
        let mut reg = inner.reg.lock();
        if inner.stop.load(Ordering::Acquire) {
            return Err(VirtualDeviceError::Stopping);
        }
        let old = inner.link_up(
            &mut reg,
            &state.id,
            "Virtual Device".into(),
            Carrier::Virtual,
            true,
            Found {
                session,
                incoming,
                identity,
                hello,
            },
        );
        state.deck = Some(deck.clone());
        state.resume_page = None;
        drop(reg);
        drop(old);
        if floating {
            self.note_floating_ready(state, (width, height));
        }
        Ok(deck)
    }

    /// Wraps the next display link before the protocol handshake.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn wrap_next_carrier(
        &self,
        fixture: impl FnOnce(Box<dyn td_link::Carrier>) -> Box<dyn td_link::Carrier> + Send + 'static,
    ) {
        *self.carrier_fixture.lock() = Some(Box::new(fixture));
    }

    /// Pauses the next [`display_ready`](Self::display_ready) after its handshake. The first
    /// receiver reports the pause; sending on the returned sender lets the link-up finish.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn hold_next_link_up(
        &self,
    ) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (reached, paused) = std::sync::mpsc::channel();
        let (resume, release) = std::sync::mpsc::channel();
        *self.link_checkpoint.lock() = Some(LinkCheckpoint { reached, release });
        (paused, resume)
    }

    /// The host lost its window. Leave the Device registered and end this session.
    pub fn display_lost(&self, target: &VirtualMonitor) -> Result<(), VirtualDeviceError> {
        let mut configured = self.configured.lock();
        let state = matching(&mut configured, target.device_id.as_str())?;
        if !self.displays.accepts(target) {
            return Err(VirtualDeviceError::DisplayChanged);
        }
        self.unlink(state);
        Ok(())
    }

    fn register(
        &self,
        settings: VirtualDeviceSettings,
        save: bool,
    ) -> Result<Configured, VirtualDeviceError> {
        if !td_link::identity::valid_name(&settings.name) {
            return Err(VirtualDeviceError::InvalidName);
        }
        let id = DeviceId::parse(&settings.id)
            .filter(|id| {
                id.as_str() == settings.id
                    && settings.id.len() == 12
                    && settings.id.bytes().all(|b| b.is_ascii_hexdigit())
                    && matches!(settings.id.as_bytes()[1], b'2' | b'6' | b'a' | b'e')
            })
            .ok_or(VirtualDeviceError::InvalidId)?;
        if save {
            match AppSettings::set_virtual_device(&self.dirs, None, Some(&settings)) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    return Err(VirtualDeviceError::AlreadyConfigured);
                }
                result => {
                    result?;
                }
            }
        }
        let inner = &self.devices.inner;
        let mut reg = inner.reg.lock();
        if reg.devices.contains_key(&id) || reg.boards.contains_key(&id) {
            drop(reg);
            if save {
                // A scan may have claimed this id while settings were being saved.
                if let Err(error) =
                    AppSettings::set_virtual_device(&self.dirs, Some(&settings.id), None)
                {
                    eprintln!("Companion: couldn't roll back the Virtual Device settings: {error}");
                }
            }
            return Err(VirtualDeviceError::InvalidId);
        }
        let summary = DeviceSummary {
            id: id.clone(),
            rev: 1,
            name: Some(settings.name.clone()),
            setup: SetupState::Ready,
            link: LinkState::Disconnected,
            carrier: Some(Carrier::Virtual),
            firmware: None,
            diagnostics: None,
            capabilities: None,
            orientation: None,
            layout: None,
            control_layout: ControlLayout::default(),
            key_mirror: KeyMirrorState {
                enabled: false,
                reason: None,
            },
            stable_id: true,
        };
        reg.devices.insert(
            id.clone(),
            Entry {
                summary: summary.clone(),
                actor: None,
                auto: false,
                quick_drops: 0,
                shown: None,
                reported_page: None,
            },
        );
        inner.events.publish(&DeviceAdded(summary));
        Ok(Configured {
            settings,
            id,
            deck: None,
            resume_page: None,
            display_watch: DisplayWatch::default(),
        })
    }

    fn unlink(&self, state: &mut Configured) {
        state.resume_page = None;
        let inner = &self.devices.inner;
        let actor = {
            let mut reg = inner.reg.lock();
            let actor = reg
                .devices
                .get_mut(&state.id)
                .and_then(|entry| entry.actor.take());
            inner.update(&mut reg, &state.id, |device| {
                device.link = LinkState::Disconnected;
                device.key_mirror = KeyMirrorState {
                    enabled: false,
                    reason: None,
                };
            });
            actor
        };
        if let Some(deck) = state.deck.take() {
            deck.disconnect();
        }
        drop(actor);
    }
}

/// Spotify Now playing Tiles saved before the preset gained its numbers declare only four
/// streams, and the Virtual Device refuses values for any other. Brings its saved Layouts up to
/// the preset before it opens them, so those Tiles get shuffle, volume and the rest. Only the
/// Virtual Device's own files change: a physical Device never gets these streams.
fn upgrade_spotify_tiles(storage: &Path) -> io::Result<()> {
    for orientation in [Orientation::Landscape, Orientation::Portrait] {
        let path = storage.join(format!("{}.json", crate::store::name(orientation)));
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        // A Layout the Virtual Device can't read stays as it is, for it to report.
        let Ok(mut layout) = Layout::parse(&bytes) else {
            continue;
        };
        if !upgrade_now_playing(&mut layout) {
            continue;
        }
        let upgraded = layout.to_canonical_json();
        if Layout::parse(&upgraded).is_ok() {
            td_core::app_dirs::write_atomic(&path, &upgraded)?;
        }
    }
    Ok(())
}

fn matching<'a>(
    configured: &'a mut Option<Configured>,
    id: &str,
) -> Result<&'a mut Configured, VirtualDeviceError> {
    configured
        .as_mut()
        .filter(|state| state.id.as_str() == id)
        .ok_or(VirtualDeviceError::NotConfigured)
}

#[cfg(test)]
mod tests {
    use super::*;
    use td_core::layout::{Page, StreamType, Tile};
    use td_host::integrations::spotify::source::fake::old_now_playing_layout;

    fn tile(layout: &Layout, id: &str) -> Tile {
        let Page::Grid { tiles, .. } = &layout.pages[0] else {
            panic!("a grid page");
        };
        tiles.iter().find(|tile| tile.id == id).unwrap().clone()
    }

    #[test]
    fn saved_spotify_tiles_gain_the_preset_numbers_before_the_virtual_device_opens() {
        let storage = tempfile::tempdir().unwrap();
        let old = old_now_playing_layout();
        let path = storage.path().join("landscape.json");
        std::fs::write(&path, old.to_canonical_json()).unwrap();
        upgrade_spotify_tiles(storage.path()).unwrap();
        let saved = Layout::parse(&std::fs::read(&path).unwrap()).unwrap();
        let streams = tile(&saved, "np").streams.unwrap();
        for stream in [
            "shuffle", "repeat", "volume", "progress", "duration", "liked",
        ] {
            assert_eq!(streams.get(stream), Some(&StreamType::Number), "{stream}");
        }
        assert_eq!(tile(&saved, "media"), tile(&old, "media"));
        // Again, the file stays byte for byte, and a missing slot is no error.
        let bytes = std::fs::read(&path).unwrap();
        upgrade_spotify_tiles(storage.path()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert!(!storage.path().join("portrait.json").exists());
    }

    #[test]
    fn a_layout_without_spotify_tiles_is_never_rewritten() {
        let storage = tempfile::tempdir().unwrap();
        let path = storage.path().join("landscape.json");
        let bytes = br#"not a layout"#;
        std::fs::write(&path, bytes).unwrap();
        upgrade_spotify_tiles(storage.path()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let mut media = old_now_playing_layout();
        let Page::Grid { tiles, .. } = &mut media.pages[0] else {
            panic!("a grid page");
        };
        tiles.retain(|tile| tile.id == "media");
        let bytes = media.to_canonical_json();
        std::fs::write(&path, &bytes).unwrap();
        upgrade_spotify_tiles(storage.path()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
}
