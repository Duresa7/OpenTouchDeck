//! Typed Bluetooth keyboard operations shared by the session and the web adapter.
use super::{Carrier, DeviceError, DeviceId, Operations, Reach};
use crate::api::CommonError;
use serde::{Deserialize, Serialize};
use td_link::ble::{self, BleError, BleState};
use ts_rs::TS;

/// Whether the Device's Bluetooth controller and host run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum BluetoothStack {
    Off,
    /// Coming up. Read again in a moment.
    Starting,
    On,
    /// It did not start. The setting stays on.
    Failed,
}
/// What the Device advertises.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum BluetoothAdvertising {
    Off,
    /// The pairing window is open.
    Pairing,
    /// For bonded hosts, every 20-30 ms.
    Fast,
    /// For bonded hosts, every 1-2.5 s.
    Slow,
}
/// A computer or phone the Device keeps bonded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct BluetoothBond {
    /// The host's identity address, `aa:bb:cc:dd:ee:ff` in lower case.
    pub address: String,
    /// A random static identity address rather than a public one.
    pub random: bool,
    /// Connected, encrypted with authenticated keys, and bonded.
    pub connected: bool,
}
/// The Device's Bluetooth keyboard. Never the pairing passkey, which stays on the Device's screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DeviceBluetooth {
    /// The stored setting. Off on a fresh Device.
    pub enabled: bool,
    pub state: BluetoothStack,
    /// Whether the pairing window is open.
    pub pairing: bool,
    /// Milliseconds left in the pairing window, 0 when it is closed.
    pub pairing_ms: u32,
    /// Whether the Device shows a six-digit passkey for a host to type.
    pub passkey: bool,
    pub advertising: BluetoothAdvertising,
    /// The computers and phones the Device keeps. Accepted in any state: the Firmware lists none while `off`, and
    /// still lists them while `starting` after a host reset.
    pub bonds: Vec<BluetoothBond>,
    /// The most bonds the Device keeps.
    pub bonds_max: u32,
    /// The battery level the Device reports to hosts, 0 to 100.
    pub battery: u8,
}
impl From<BleState> for DeviceBluetooth {
    fn from(state: BleState) -> Self {
        Self {
            enabled: state.enabled,
            state: match state.state {
                ble::BleStack::Off => BluetoothStack::Off,
                ble::BleStack::Starting => BluetoothStack::Starting,
                ble::BleStack::On => BluetoothStack::On,
                ble::BleStack::Failed => BluetoothStack::Failed,
            },
            pairing: state.pairing,
            pairing_ms: state.pairing_ms,
            passkey: state.passkey,
            advertising: match state.advertising {
                ble::BleAdvertising::Off => BluetoothAdvertising::Off,
                ble::BleAdvertising::Pairing => BluetoothAdvertising::Pairing,
                ble::BleAdvertising::Fast => BluetoothAdvertising::Fast,
                ble::BleAdvertising::Slow => BluetoothAdvertising::Slow,
            },
            bonds: state
                .bonds
                .into_iter()
                .map(|bond| BluetoothBond {
                    address: bond.address,
                    random: bond.random,
                    connected: bond.connected,
                })
                .collect(),
            bonds_max: state.bonds_max,
            battery: state.battery,
        }
    }
}
/// What forgetting answers: how many bonds the Device deleted, and the keyboard after.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct BluetoothForgotten {
    pub forgotten: u32,
    pub bluetooth: DeviceBluetooth,
}
#[derive(Debug, thiserror::Error)]
pub enum BluetoothError {
    #[error("Bluetooth is off on the Device. Turn it on first.")]
    Off { state: Box<DeviceBluetooth> },
    #[error("Bluetooth is still starting on the Device. Try again in a moment.")]
    Starting { state: Box<DeviceBluetooth> },
    #[error("The Device keeps as many computers and phones as it can. Forget one first.")]
    Full { state: Box<DeviceBluetooth> },
    #[error("Bluetooth didn't start on the Device. The setting stays on.")]
    Radio { state: Option<Box<DeviceBluetooth>> },
    #[error("The Device couldn't save the change.")]
    Storage { state: Option<Box<DeviceBluetooth>> },
    #[error(transparent)]
    Device(#[from] DeviceError),
}
impl BluetoothError {
    pub(crate) fn state(&self) -> Option<&DeviceBluetooth> {
        match self {
            Self::Off { state } | Self::Starting { state } | Self::Full { state } => Some(state),
            Self::Radio { state } | Self::Storage { state } => state.as_deref(),
            Self::Device(_) => None,
        }
    }
}
impl From<CommonError> for BluetoothError {
    fn from(error: CommonError) -> Self {
        Self::Device(error.into())
    }
}
impl From<Reach> for BluetoothError {
    fn from(reach: Reach) -> Self {
        Self::Device(reach.into())
    }
}
impl From<BleError> for BluetoothError {
    fn from(error: BleError) -> Self {
        match error {
            BleError::Link(error) => DeviceError::from(error).into(),
            BleError::Invalid(reason) => CommonError::invalid("path", reason).into(),
            BleError::Refused {
                reason,
                error,
                state,
            } => {
                let state = state.map(|state| Box::new(DeviceBluetooth::from(*state)));
                match (reason.as_str(), state) {
                    ("off", Some(state)) => Self::Off { state },
                    ("starting", Some(state)) => Self::Starting { state },
                    ("full", Some(state)) => Self::Full { state },
                    ("radio", state) => Self::Radio { state },
                    ("storage", state) => Self::Storage { state },
                    ("usb-only", _) => DeviceError::UsbOnly.into(),
                    // A Device without `ble.*` answers the unknown-message error, with no reason.
                    ("unsupported" | "", _) => {
                        DeviceError::NeedsFirmware { field: "bluetooth" }.into()
                    }
                    _ => DeviceError::Link {
                        reason: format!("the Device refused: {error} ({reason})"),
                    }
                    .into(),
                }
            }
        }
    }
}

impl Operations {
    /// Runs one request on the Device actor, with the same capability and Carrier checks for every caller.
    async fn on_keyboard<T: Send + 'static>(
        &self,
        id: &DeviceId,
        work: impl FnOnce(&td_link::Session) -> Result<T, BleError> + Send + 'static,
    ) -> Result<T, BluetoothError> {
        let summary = self.devices.get(id).ok_or(DeviceError::NotFound)?;
        if summary
            .capabilities
            .as_ref()
            .and_then(|c| c.ble_hid)
            .is_none()
        {
            return Err(DeviceError::NeedsFirmware { field: "bluetooth" }.into());
        }
        if summary.carrier == Some(Carrier::Wifi) {
            return Err(DeviceError::UsbOnly.into());
        }
        Ok(self.devices.call(id, work).await??)
    }

    pub async fn bluetooth_get(&self, id: &DeviceId) -> Result<DeviceBluetooth, BluetoothError> {
        Ok(self.on_keyboard(id, ble::ble_state).await?.into())
    }

    pub async fn bluetooth_set(
        &self,
        id: &DeviceId,
        enabled: bool,
    ) -> Result<DeviceBluetooth, BluetoothError> {
        Ok(self
            .on_keyboard(id, move |session| ble::ble_set(session, enabled))
            .await?
            .into())
    }

    pub async fn bluetooth_pairing_open(
        &self,
        id: &DeviceId,
    ) -> Result<DeviceBluetooth, BluetoothError> {
        Ok(self
            .on_keyboard(id, |session| ble::ble_pair(session, true))
            .await?
            .into())
    }

    pub async fn bluetooth_pairing_close(
        &self,
        id: &DeviceId,
    ) -> Result<DeviceBluetooth, BluetoothError> {
        Ok(self
            .on_keyboard(id, |session| ble::ble_pair(session, false))
            .await?
            .into())
    }

    pub async fn bluetooth_forget(
        &self,
        id: &DeviceId,
        address: &str,
    ) -> Result<BluetoothForgotten, BluetoothError> {
        let address = address.to_ascii_lowercase();
        if !ble::valid_address(&address) {
            return Err(CommonError::invalid(
                "path",
                "address is six hex bytes, aa:bb:cc:dd:ee:ff",
            )
            .into());
        }
        self.forget_keyboard_hosts(id, Some(address)).await
    }

    pub async fn bluetooth_forget_all(
        &self,
        id: &DeviceId,
    ) -> Result<BluetoothForgotten, BluetoothError> {
        self.forget_keyboard_hosts(id, None).await
    }

    async fn forget_keyboard_hosts(
        &self,
        id: &DeviceId,
        address: Option<String>,
    ) -> Result<BluetoothForgotten, BluetoothError> {
        let result = self
            .on_keyboard(id, move |session| {
                ble::ble_forget(session, address.as_deref())
            })
            .await?;
        Ok(BluetoothForgotten {
            forgotten: result.forgotten,
            bluetooth: result.state.into(),
        })
    }
}
