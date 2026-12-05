//! The web adapter for the radio build's Bluetooth keyboard. Every route works only over USB.
use crate::{
    api::{ApiError, Ctx, Endpoint, Feature, NoQuery, Registration, Req},
    devices::DeviceId,
    features::devices::DevicePath,
};
use axum::http::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub use crate::devices::{
    BluetoothAdvertising, BluetoothBond, BluetoothError, BluetoothForgotten, BluetoothStack,
    DeviceBluetooth,
};

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
pub struct BluetoothSetBody {
    pub enabled: bool,
}
#[derive(Serialize, Deserialize, TS)]
pub struct BondPath {
    pub device: DeviceId,
    // Six hex bytes separated by colons, in either case. Not a doc comment: the route check counts the colons in the
    // generated path type.
    pub address: String,
}

impl ApiError for BluetoothError {
    const CODES: &'static [&'static str] = &[
        "bluetooth.off",
        "bluetooth.starting",
        "bluetooth.full",
        "bluetooth.radio",
        "bluetooth.storage",
        "device.not_found",
        "device.not_connected",
        "device.timeout",
        "device.link",
        "device.unknown_outcome",
        "device.needs_firmware",
        "device.usb_only",
    ];
    fn status(&self) -> StatusCode {
        match self {
            Self::Off { .. } | Self::Starting { .. } | Self::Full { .. } => StatusCode::CONFLICT,
            Self::Radio { .. } | Self::Storage { .. } => StatusCode::BAD_GATEWAY,
            Self::Device(e) => e.status(),
        }
    }
    fn code(&self) -> &'static str {
        match self {
            Self::Off { .. } => "bluetooth.off",
            Self::Starting { .. } => "bluetooth.starting",
            Self::Full { .. } => "bluetooth.full",
            Self::Radio { .. } => "bluetooth.radio",
            Self::Storage { .. } => "bluetooth.storage",
            Self::Device(e) => e.code(),
        }
    }
    fn details(&self) -> Option<serde_json::Value> {
        match self {
            Self::Device(error) => error.details(),
            _ => self
                .state()
                .map(|state| serde_json::json!({ "bluetooth": state })),
        }
    }
}

pub struct BluetoothGet;
impl Endpoint for BluetoothGet {
    const NAME: &'static str = "devices.bluetooth_get";
    const METHOD: Method = Method::GET;
    const PATH: &'static str = "/devices/{device}/bluetooth";
    type Path = DevicePath;
    type Query = NoQuery;
    type Body = ();
    type Ok = DeviceBluetooth;
    type Error = BluetoothError;
    async fn handle(ctx: Ctx, req: Req<Self>) -> Result<Self::Ok, Self::Error> {
        ctx.device_operations()
            .bluetooth_get(&req.path.device)
            .await
    }
}
pub struct BluetoothSet;
impl Endpoint for BluetoothSet {
    const NAME: &'static str = "devices.bluetooth_set";
    const METHOD: Method = Method::PUT;
    const PATH: &'static str = "/devices/{device}/bluetooth";
    type Path = DevicePath;
    type Query = NoQuery;
    type Body = BluetoothSetBody;
    type Ok = DeviceBluetooth;
    type Error = BluetoothError;
    async fn handle(ctx: Ctx, req: Req<Self>) -> Result<Self::Ok, Self::Error> {
        ctx.device_operations()
            .bluetooth_set(&req.path.device, req.body.enabled)
            .await
    }
}
pub struct BluetoothPairingOpen;
impl Endpoint for BluetoothPairingOpen {
    const NAME: &'static str = "devices.bluetooth_pairing_open";
    const METHOD: Method = Method::POST;
    const PATH: &'static str = "/devices/{device}/bluetooth/pairing";
    type Path = DevicePath;
    type Query = NoQuery;
    type Body = ();
    type Ok = DeviceBluetooth;
    type Error = BluetoothError;
    async fn handle(ctx: Ctx, req: Req<Self>) -> Result<Self::Ok, Self::Error> {
        ctx.device_operations()
            .bluetooth_pairing_open(&req.path.device)
            .await
    }
}
pub struct BluetoothPairingClose;
impl Endpoint for BluetoothPairingClose {
    const NAME: &'static str = "devices.bluetooth_pairing_close";
    const METHOD: Method = Method::DELETE;
    const PATH: &'static str = "/devices/{device}/bluetooth/pairing";
    type Path = DevicePath;
    type Query = NoQuery;
    type Body = ();
    type Ok = DeviceBluetooth;
    type Error = BluetoothError;
    async fn handle(ctx: Ctx, req: Req<Self>) -> Result<Self::Ok, Self::Error> {
        ctx.device_operations()
            .bluetooth_pairing_close(&req.path.device)
            .await
    }
}
pub struct BluetoothForget;
impl Endpoint for BluetoothForget {
    const NAME: &'static str = "devices.bluetooth_forget";
    const METHOD: Method = Method::DELETE;
    const PATH: &'static str = "/devices/{device}/bluetooth/bonds/{address}";
    type Path = BondPath;
    type Query = NoQuery;
    type Body = ();
    type Ok = BluetoothForgotten;
    type Error = BluetoothError;
    async fn handle(ctx: Ctx, req: Req<Self>) -> Result<Self::Ok, Self::Error> {
        ctx.device_operations()
            .bluetooth_forget(&req.path.device, &req.path.address)
            .await
    }
}
pub struct BluetoothForgetAll;
impl Endpoint for BluetoothForgetAll {
    const NAME: &'static str = "devices.bluetooth_forget_all";
    const METHOD: Method = Method::DELETE;
    const PATH: &'static str = "/devices/{device}/bluetooth/bonds";
    type Path = DevicePath;
    type Query = NoQuery;
    type Body = ();
    type Ok = BluetoothForgotten;
    type Error = BluetoothError;
    async fn handle(ctx: Ctx, req: Req<Self>) -> Result<Self::Ok, Self::Error> {
        ctx.device_operations()
            .bluetooth_forget_all(&req.path.device)
            .await
    }
}
/// Registered under `devices`, so the routes and the generated client sit with the Device's other settings.
fn bluetooth() -> Feature {
    Feature::new("devices")
        .endpoint::<BluetoothGet>()
        .endpoint::<BluetoothSet>()
        .endpoint::<BluetoothPairingOpen>()
        .endpoint::<BluetoothPairingClose>()
        .endpoint::<BluetoothForget>()
        .endpoint::<BluetoothForgetAll>()
}
inventory::submit! { Registration(bluetooth) }
