//! The Companion's configured Virtual Device and its display-owned link.
use super::{
    Carrier, ControlLayout, DeviceAdded, DeviceId, DeviceManager, DeviceRemoved, DeviceSummary,
    Entry, KeyMirrorState, LinkState, SetupState, scan::Found,
};
use parking_lot::Mutex;
use std::{
    fmt::Write,
    io,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
    time::Duration,
};
use td_core::{
    AppSettings,
    app_dirs::Dirs,
    settings::{VirtualDeviceSettings, VirtualDisplay},
};
use td_link::{LinkError, Session, SessionConfig};
use td_virtual::Deck;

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
    #[error("The Companion is shutting down.")]
    Stopping,
    #[error("The operating system couldn't generate a Virtual Device id.")]
    Random,
    #[error("The Virtual Device was removed, but its saved Layouts could not be deleted: {0}")]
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
    storage: PathBuf,
    clock: crate::clock::Clock,
    configured: Mutex<Option<Configured>>,
}

struct Configured {
    settings: VirtualDeviceSettings,
    id: DeviceId,
    deck: Option<Deck>,
}

impl VirtualDevices {
    pub(crate) fn new(
        devices: DeviceManager,
        data: &Path,
        mock: bool,
        clock: crate::clock::Clock,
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
            storage: data.join("virtual-device"),
            clock,
            configured: Mutex::new(None),
        }
    }

    pub(crate) fn restore(&self) -> Result<(), VirtualDeviceError> {
        if let Some(settings) = AppSettings::load(&self.dirs)?.virtual_device {
            let mut configured = self.configured.lock();
            *configured = Some(self.register(settings, false)?);
        }
        Ok(())
    }

    pub fn get(&self) -> Option<VirtualDeviceSettings> {
        self.configured
            .lock()
            .as_ref()
            .map(|state| state.settings.clone())
    }

    pub fn add(
        &self,
        name: &str,
        display: VirtualDisplay,
    ) -> Result<VirtualDeviceSettings, VirtualDeviceError> {
        let mut configured = self.configured.lock();
        if configured.is_some() {
            return Err(VirtualDeviceError::AlreadyConfigured);
        }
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
            idle: Default::default(),
        };
        *configured = Some(self.register(settings.clone(), true)?);
        Ok(settings)
    }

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
        td_virtual::remove_saved_layouts(&self.storage.join(id))
            .map_err(VirtualDeviceError::LayoutCleanup)
    }

    /// Links the deck at the display's measured size, fitted to the protocol limits.
    pub fn display_ready(
        &self,
        id: &str,
        width: u32,
        height: u32,
    ) -> Result<Deck, VirtualDeviceError> {
        let screen =
            td_virtual::screen_size(width, height).ok_or(VirtualDeviceError::InvalidDisplay)?;
        let mut configured = self.configured.lock();
        let state = matching(&mut configured, id)?;
        self.unlink(state);
        let saved = AppSettings::load(&self.dirs)?
            .virtual_device
            .filter(|settings| settings.id == id)
            .ok_or(VirtualDeviceError::NotConfigured)?;
        let clock = self.clock.clone();
        let (deck, carrier) = Deck::open_configured(
            &saved,
            self.dirs.clone(),
            screen,
            self.storage.join(id),
            move || clock.now(),
        )?;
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
        let inner = &self.devices.inner;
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
        drop(reg);
        drop(old);
        Ok(deck)
    }

    /// Leaves the Device registered and ends its session.
    pub fn display_lost(&self, id: &str) -> Result<(), VirtualDeviceError> {
        let mut configured = self.configured.lock();
        self.unlink(matching(&mut configured, id)?);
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
                AppSettings::set_virtual_device(&self.dirs, Some(&settings.id), None)?;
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
        })
    }

    fn unlink(&self, state: &mut Configured) {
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

fn matching<'a>(
    configured: &'a mut Option<Configured>,
    id: &str,
) -> Result<&'a mut Configured, VirtualDeviceError> {
    configured
        .as_mut()
        .filter(|state| state.id.as_str() == id)
        .ok_or(VirtualDeviceError::NotConfigured)
}
