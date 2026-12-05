//! Monitor selection and display lifecycle for the configured Virtual Device.

use super::{Configured, VirtualDeviceError, VirtualDevices};
use crate::devices::DeviceId;
use std::{sync::Arc, time::Duration};
use td_core::{AppSettings, settings::VirtualDisplay};
use td_host::monitors::{
    Monitor, MonitorError, MonitorSnapshot, MonitorSource, RectPx, WatchGuard, changes, find,
};
use tokio::sync::{Notify, watch};

/// The window placement and the identity of its pending or active link session.
#[derive(Debug, Clone, PartialEq)]
pub struct VirtualMonitor {
    pub device_id: DeviceId,
    bounds_px: RectPx,
    pub scale: f64,
    generation: u64,
}

impl VirtualMonitor {
    pub fn bounds_px(&self) -> RectPx {
        self.bounds_px
    }

    /// Sets the simulated window size while keeping the selected monitor session.
    #[cfg(feature = "test-hooks")]
    pub fn with_mock_size(mut self, w: u32, h: u32) -> Self {
        self.bounds_px.w = w;
        self.bounds_px.h = h;
        self
    }

    pub fn same_session(&self, other: &Self) -> bool {
        self.device_id == other.device_id && self.generation == other.generation
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum VirtualDisplayUnavailable {
    #[error("Its monitor isn't connected.")]
    MonitorDisconnected,
    #[error("The Companion couldn't read the monitors.")]
    DiscoveryFailed,
}

#[derive(Debug, Clone, PartialEq)]
pub enum VirtualDisplayState {
    Inactive,
    Unavailable(VirtualDisplayUnavailable),
    OnMonitor(VirtualMonitor),
}

pub(super) struct Displays {
    source: Arc<dyn MonitorSource>,
    refresh: Arc<Notify>,
    state: watch::Sender<VirtualDisplayState>,
}

impl Displays {
    pub(super) fn new(source: Arc<dyn MonitorSource>) -> Self {
        Self {
            source,
            refresh: Arc::default(),
            state: watch::channel(VirtualDisplayState::Inactive).0,
        }
    }

    pub(super) fn refresh(&self) {
        self.refresh.notify_one();
    }

    pub(super) fn publish(&self, state: VirtualDisplayState) {
        self.state.send_if_modified(|current| {
            if *current == state {
                return false;
            }
            *current = state;
            true
        });
    }

    /// Publishes a placement and wakes observers even when it hasn't changed.
    fn repin(&self, state: VirtualDisplayState) {
        self.state.send_replace(state);
    }

    pub(super) fn accepts(&self, target: &VirtualMonitor) -> bool {
        matches!(&*self.state.borrow(), VirtualDisplayState::OnMonitor(current) if current.same_session(target))
    }

    pub(super) fn select(&self, display: &VirtualDisplay) -> Result<Monitor, VirtualDeviceError> {
        selected(&self.source.snapshot()?, display)
            .cloned()
            .ok_or(VirtualDeviceError::MonitorUnavailable)
    }
}

/// The first and longest waits before retrying a failed monitor watch registration.
const WATCH_RETRY: (Duration, Duration) = (Duration::from_millis(250), Duration::from_secs(30));

#[derive(Default)]
pub(super) struct DisplayWatch {
    registration: Option<WatchGuard>,
    previous: MonitorSnapshot,
    generation: u64,
    /// Consecutive failed registrations. Drives the retry backoff.
    watch_failures: u32,
    /// A legacy "primary" choice that couldn't be saved stays primary for this session.
    migration_failed: bool,
}

impl DisplayWatch {
    /// The wait before the next registration attempt, or `None` when the watch is registered.
    fn retry(&self) -> Option<Duration> {
        (self.registration.is_none() && self.watch_failures > 0).then(|| {
            let (first, longest) = WATCH_RETRY;
            first
                .saturating_mul(1 << (self.watch_failures - 1).min(16))
                .min(longest)
        })
    }
}

impl VirtualDevices {
    /// Lists active monitors for the Add flow and Device page. Run off the UI thread.
    pub fn list_monitors(&self) -> Result<MonitorSnapshot, MonitorError> {
        self.displays.source.snapshot()
    }

    pub fn observe_display(&self) -> watch::Receiver<VirtualDisplayState> {
        self.displays.state.subscribe()
    }

    pub fn notify_display_change(&self) {
        self.displays.source.notify_display_change();
    }

    pub(crate) async fn watch_displays(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        let mut retry = None;
        loop {
            let retry_watch = async {
                match retry {
                    Some(wait) => tokio::time::sleep(wait).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                _ = shutdown.wait_for(|stop| *stop) => break,
                _ = self.displays.refresh.notified() => {}
                _ = retry_watch => {}
            }
            let service = self.clone();
            retry = tokio::task::spawn_blocking(move || service.update_display())
                .await
                .ok()
                .flatten();
        }
        let _ = tokio::task::spawn_blocking(move || self.stop_display()).await;
    }

    /// Refreshes the placement and returns when to retry a failed watch registration.
    fn update_display(&self) -> Option<Duration> {
        let mut configured = self.configured.lock();
        let device = configured.as_mut()?;
        if let Err(error) = self.refresh_monitor(device) {
            // A failed enumeration isn't a disappearance. Keep a working window and link.
            if !matches!(
                &*self.displays.state.borrow(),
                VirtualDisplayState::OnMonitor(_)
            ) {
                self.displays.publish(VirtualDisplayState::Unavailable(
                    VirtualDisplayUnavailable::DiscoveryFailed,
                ));
            }
            if !matches!(
                error,
                VirtualDeviceError::Monitor(MonitorError::NotSupported)
            ) {
                eprintln!("Companion: couldn't refresh the Virtual Device monitor: {error}");
            }
        }
        device.display_watch.retry()
    }

    fn refresh_monitor(&self, device: &mut Configured) -> Result<(), VirtualDeviceError> {
        let watch = &mut device.display_watch;
        if watch.registration.is_none() {
            let refresh = self.displays.refresh.clone();
            match self.displays.source.watch(Box::new(move || {
                refresh.notify_one();
            })) {
                Ok(registration) => {
                    watch.registration = Some(registration);
                    watch.watch_failures = 0;
                }
                // Without a watch there's nothing to retry, and the snapshot reports why.
                Err(MonitorError::NotSupported) => {}
                Err(error) => {
                    // Place the deck from a snapshot anyway, and retry the watch with a backoff.
                    watch.watch_failures = watch.watch_failures.saturating_add(1);
                    eprintln!("Companion: couldn't watch for monitor changes: {error}");
                }
            }
        }
        // Register first so a change during enumeration queues another snapshot.
        let snapshot = self.list_monitors()?;
        if device.settings.display == VirtualDisplay::Primary
            && !watch.migration_failed
            && let Some(monitor) = selected(&snapshot, &VirtualDisplay::Primary)
        {
            match AppSettings::migrate_virtual_display(
                &self.dirs,
                &device.settings.id,
                &monitor.id,
                &monitor.friendly_name,
            ) {
                Ok(_) => {
                    device.settings.display = VirtualDisplay::Monitor(monitor.id.clone());
                    device.settings.monitor_name = Some(monitor.friendly_name.clone());
                }
                Err(error) => {
                    // Keep following the primary monitor. Try again on the next launch.
                    watch.migration_failed = true;
                    eprintln!(
                        "Companion: couldn't save the Virtual Device's primary monitor: {error}"
                    );
                }
            }
        }

        let previous = std::mem::replace(&mut watch.previous, snapshot);
        let Some(monitor) = selected(&watch.previous, &device.settings.display) else {
            self.unlink(device);
            self.displays.publish(VirtualDisplayState::Unavailable(
                VirtualDisplayUnavailable::MonitorDisconnected,
            ));
            return Ok(());
        };
        let diff = changes(&previous, &watch.previous);
        let bounds_px = monitor.bounds_px;
        let new_session = diff.added.contains(&monitor)
            || find(&previous, &monitor.id).is_some_and(|old| {
                old.bounds_px.w != bounds_px.w
                    || old.bounds_px.h != bounds_px.h
                    || old.orientation != monitor.orientation
            });
        if new_session {
            watch.generation += 1;
        }
        let target = VirtualMonitor {
            device_id: device.id.clone(),
            bounds_px,
            scale: monitor.scale,
            generation: watch.generation,
        };
        if new_session {
            self.unlink(device);
        }
        // Windows may have moved the deck while its monitor was briefly gone, even when the
        // settled snapshot matches the last one. Signal every settled placement so the host
        // re-pins the same session to its monitor.
        self.displays.repin(VirtualDisplayState::OnMonitor(target));
        Ok(())
    }

    fn stop_display(&self) {
        if let Some(device) = self.configured.lock().as_mut() {
            device.display_watch.registration.take();
            self.unlink(device);
        }
        self.displays.publish(VirtualDisplayState::Inactive);
    }
}

fn selected<'a>(snapshot: &'a MonitorSnapshot, display: &VirtualDisplay) -> Option<&'a Monitor> {
    match display {
        VirtualDisplay::Primary => snapshot.0.iter().find(|monitor| monitor.primary),
        VirtualDisplay::Monitor(id) => find(snapshot, id),
    }
}
