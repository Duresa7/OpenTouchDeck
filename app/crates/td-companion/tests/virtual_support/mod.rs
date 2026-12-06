use std::time::Duration;

use td_companion::devices::{VirtualDevices, VirtualDisplayState, VirtualMonitor};
use td_host::{
    monitors::{Monitor, MonitorId, MonitorSnapshot, Orientation as Rotation, RectPx},
    testing::FakeMonitorSource,
};

const WAIT: Duration = Duration::from_secs(5);

pub fn primary(w: u32, h: u32) -> FakeMonitorSource {
    FakeMonitorSource::new(MonitorSnapshot(vec![monitor("fixture-primary", 1, w, h)]))
}

pub fn monitor(id: &str, number: u32, w: u32, h: u32) -> Monitor {
    let bounds = RectPx {
        x: -1920,
        y: 0,
        w,
        h,
    };
    Monitor {
        id: MonitorId::new(id),
        friendly_name: format!("Display {number}"),
        gdi_name: format!(r"\\.\DISPLAY{number}"),
        bounds_px: bounds,
        work_px: bounds,
        scale: 1.0,
        orientation: Rotation::Deg0,
        primary: number == 1,
    }
}

pub async fn wait_display(
    devices: &VirtualDevices,
    matches: impl FnMut(&VirtualDisplayState) -> bool,
) -> VirtualDisplayState {
    let mut displays = devices.observe_display();
    tokio::time::timeout(WAIT, displays.wait_for(matches))
        .await
        .unwrap()
        .unwrap()
        .clone()
}

pub async fn target(devices: &VirtualDevices) -> VirtualMonitor {
    match wait_display(devices, |state| {
        matches!(state, VirtualDisplayState::OnMonitor(_))
    })
    .await
    {
        VirtualDisplayState::OnMonitor(target) => target,
        _ => unreachable!(),
    }
}

#[allow(dead_code)]
pub async fn floating_target(devices: &VirtualDevices) -> VirtualMonitor {
    match wait_display(devices, |state| {
        matches!(state, VirtualDisplayState::Floating(_))
    })
    .await
    {
        VirtualDisplayState::Floating(target) => target,
        _ => unreachable!(),
    }
}
