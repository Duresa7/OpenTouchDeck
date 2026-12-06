//! Monitor selection and display lifecycle for the configured Virtual Device.

use super::{Configured, VirtualDeviceError, VirtualDevices};
use crate::devices::DeviceId;
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use td_core::{
    AppSettings,
    settings::{FloatingBounds, VirtualDeviceSettings, VirtualDisplay},
};
use td_host::monitors::{
    Monitor, MonitorError, MonitorId, MonitorSnapshot, MonitorSource, RectPx, WatchGuard, changes,
    find,
};
use tokio::sync::{Notify, watch};
use tokio::time::Instant;

/// The window placement and the identity of its pending or active link session.
#[derive(Debug, Clone, PartialEq)]
pub struct VirtualMonitor {
    pub device_id: DeviceId,
    bounds_px: RectPx,
    pub scale: f64,
    generation: u64,
    floating: Option<Arc<FloatingPlacement>>,
}

#[derive(Debug, PartialEq)]
struct FloatingPlacement {
    window_generation: u64,
    monitors: MonitorSnapshot,
    can_full_screen: bool,
    setup: String,
    saved: Option<FloatingBounds>,
    last: Option<FloatingBounds>,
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

    pub fn floating_monitors(&self) -> Option<&MonitorSnapshot> {
        self.floating.as_ref().map(|placement| &placement.monitors)
    }

    /// Whether this floating window's remembered monitor was in the latest monitor snapshot.
    pub fn can_full_screen(&self) -> bool {
        self.floating
            .as_ref()
            .is_some_and(|placement| placement.can_full_screen)
    }

    pub fn saved_floating_bounds(&self, use_last_setup: bool) -> Option<FloatingBounds> {
        let placement = self.floating.as_ref()?;
        placement
            .saved
            .or(placement.last.filter(|_| use_last_setup))
    }

    pub fn same_floating_setup(&self, other: &Self) -> bool {
        self.floating
            .as_ref()
            .zip(other.floating.as_ref())
            .is_some_and(|(a, b)| a.setup == b.setup)
    }

    pub fn same_floating_window(&self, other: &Self) -> bool {
        self.device_id == other.device_id
            && self
                .floating
                .as_ref()
                .zip(other.floating.as_ref())
                .is_some_and(|(a, b)| a.window_generation == b.window_generation)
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
    Floating(VirtualMonitor),
}

impl VirtualDisplayState {
    pub fn target(&self) -> Option<&VirtualMonitor> {
        match self {
            Self::OnMonitor(target) | Self::Floating(target) => Some(target),
            Self::Inactive | Self::Unavailable(_) => None,
        }
    }
}

#[derive(Clone)]
struct FloatingResize {
    target: VirtualMonitor,
    size: (u32, u32),
    deadline: Instant,
}

const FLOATING_RESIZE_QUIET: Duration = Duration::from_millis(300);

pub(super) struct Displays {
    source: Arc<dyn MonitorSource>,
    refresh: Arc<Notify>,
    state: watch::Sender<VirtualDisplayState>,
    monitors: watch::Sender<u64>,
    resize: watch::Sender<Option<FloatingResize>>,
}

impl Displays {
    pub(super) fn new(source: Arc<dyn MonitorSource>) -> Self {
        Self {
            source,
            refresh: Arc::default(),
            state: watch::channel(VirtualDisplayState::Inactive).0,
            monitors: watch::channel(0).0,
            resize: watch::channel(None).0,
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
        self.state
            .borrow()
            .target()
            .is_some_and(|current| current.same_session(target))
    }

    pub(super) fn select(
        &self,
        display: VirtualDisplay,
    ) -> Result<(VirtualDisplay, Option<String>), VirtualDeviceError> {
        let snapshot = self.source.snapshot();
        if display == VirtualDisplay::Floating {
            if let Err(MonitorError::NotSupported) = snapshot {
                return Err(MonitorError::NotSupported.into());
            }
            // Windows can place a floating window even if monitor discovery failed.
            return Ok((display, None));
        }
        let snapshot = snapshot?;
        let monitor =
            selected(&snapshot, &display).ok_or(VirtualDeviceError::MonitorUnavailable)?;
        Ok((
            VirtualDisplay::Monitor(monitor.id.clone()),
            Some(monitor.friendly_name.clone()),
        ))
    }

    pub(super) fn legacy_primary(&self, watch: &DisplayWatch) -> Option<MonitorId> {
        let snapshot = self.source.snapshot().ok();
        snapshot
            .as_ref()
            .and_then(|snapshot| selected(snapshot, &VirtualDisplay::Primary))
            .or_else(|| selected(&watch.previous, &VirtualDisplay::Primary))
            .map(|monitor| monitor.id.clone())
    }
}

/// The first and longest waits before retrying a failed monitor watch registration.
const WATCH_RETRY: (Duration, Duration) = (Duration::from_millis(250), Duration::from_secs(30));

#[derive(Default)]
pub(super) struct DisplayWatch {
    registration: Option<WatchGuard>,
    previous: MonitorSnapshot,
    generation: u64,
    window_generation: u64,
    floating_size: Option<(u32, u32)>,
    /// Consecutive failed registrations. Drives the retry backoff.
    watch_failures: u32,
    /// A legacy "primary" choice that couldn't be saved stays primary for this session.
    migration_failed: bool,
}

impl DisplayWatch {
    pub(super) fn change_target(&mut self) {
        self.generation += 1;
        self.window_generation = self.generation;
        self.floating_size = None;
        self.migration_failed = false;
    }

    pub(super) fn set_floating_size(&mut self, size: (u32, u32)) {
        self.floating_size = Some(size);
    }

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

    /// Signals monitor changes even when the Virtual Device's placement stays the same.
    pub fn observe_monitors(&self) -> watch::Receiver<u64> {
        self.displays.monitors.subscribe()
    }

    pub fn notify_display_change(&self) {
        self.displays.source.notify_display_change();
    }

    pub(super) fn note_floating_ready(&self, device: &mut Configured, size: (u32, u32)) {
        device.display_watch.set_floating_size(size);
        self.displays.state.send_if_modified(|state| {
            let VirtualDisplayState::Floating(target) = state else {
                return false;
            };
            if (target.bounds_px.w, target.bounds_px.h) == size {
                return false;
            }
            (target.bounds_px.w, target.bounds_px.h) = size;
            true
        });
    }

    /// Queues the latest client size. Pass None when the user starts a move or resize.
    pub fn report_floating_size(&self, target: &VirtualMonitor, size: Option<(u32, u32)>) {
        if self
            .displays
            .state
            .borrow()
            .target()
            .is_some_and(|current| current.same_floating_window(target))
        {
            self.displays
                .resize
                .send_replace(size.map(|size| FloatingResize {
                    target: target.clone(),
                    size,
                    deadline: Instant::now() + FLOATING_RESIZE_QUIET,
                }));
        }
    }

    /// Saves a completed move or resize for the window's monitor setup. Run off the UI thread.
    pub fn save_floating_bounds(
        &self,
        target: &VirtualMonitor,
        bounds: FloatingBounds,
    ) -> Result<(), VirtualDeviceError> {
        let placement = target
            .floating
            .as_ref()
            .ok_or(VirtualDeviceError::DisplayChanged)?;
        let mut configured = self.configured.lock();
        let device = super::matching(&mut configured, target.device_id.as_str())?;
        let settings = &device.settings;
        if settings.floating_bounds.get(&placement.setup) != Some(&bounds)
            || settings.last_floating_setup.as_ref() != Some(&placement.setup)
        {
            device.settings = AppSettings::save_floating_bounds(
                &self.dirs,
                &settings.id,
                &placement.setup,
                bounds,
            )?;
        }
        Ok(())
    }

    pub(crate) async fn watch_displays(self: Arc<Self>, shutdown: watch::Receiver<bool>) {
        tokio::join!(
            self.watch_placements(shutdown.clone()),
            self.watch_floating_sizes(shutdown),
        );
        let _ = tokio::task::spawn_blocking(move || self.stop_display()).await;
    }

    async fn watch_placements(self: &Arc<Self>, mut shutdown: watch::Receiver<bool>) {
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
                _ = async { let _ = shutdown.wait_for(|stop| *stop).await; } => break,
                _ = self.displays.refresh.notified() => {}
                _ = retry_watch => {}
            }
            let service = self.clone();
            retry = tokio::task::spawn_blocking(move || service.update_display())
                .await
                .ok()
                .flatten();
        }
    }

    async fn watch_floating_sizes(self: &Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        let mut sizes = self.displays.resize.subscribe();
        let mut pending = sizes.borrow_and_update().clone();
        loop {
            let settle = async {
                match &pending {
                    Some(resize) => tokio::time::sleep_until(resize.deadline).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                _ = async { let _ = shutdown.wait_for(|stop| *stop).await; } => break,
                changed = sizes.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    pending = sizes.borrow_and_update().clone();
                }
                _ = settle => {
                    if let Some(resize) = pending.take() {
                        let service = self.clone();
                        let _ = tokio::task::spawn_blocking(move || service.finish_resize(resize)).await;
                    }
                }
            }
        }
    }

    fn finish_resize(&self, resize: FloatingResize) {
        let mut configured = self.configured.lock();
        let Some(device) = configured.as_mut() else {
            return;
        };
        let current = self.displays.state.borrow().clone();
        let VirtualDisplayState::Floating(mut target) = current else {
            return;
        };
        if !target.same_floating_window(&resize.target)
            || !self
                .displays
                .resize
                .borrow()
                .as_ref()
                .is_some_and(|latest| {
                    target.same_floating_window(&latest.target)
                        && latest.deadline == resize.deadline
                        && latest.size == resize.size
                })
            || device.display_watch.floating_size == Some(resize.size)
            || resize.size.0 == 0
            || resize.size.1 == 0
        {
            return;
        }
        device.display_watch.generation += 1;
        device.display_watch.set_floating_size(resize.size);
        target.generation = device.display_watch.generation;
        (target.bounds_px.w, target.bounds_px.h) = resize.size;
        let resume_page = device
            .deck
            .as_ref()
            .map(td_virtual::Deck::page_id)
            .or_else(|| device.resume_page.take());
        self.unlink(device);
        device.resume_page = resume_page;
        self.displays.publish(VirtualDisplayState::Floating(target));
    }

    /// Refreshes the placement and returns when to retry a failed watch registration.
    fn update_display(&self) -> Option<Duration> {
        let mut configured = self.configured.lock();
        let device = configured.as_mut()?;
        if let Err(error) = self.refresh_monitor(device) {
            // A failed enumeration isn't a disappearance. Keep a working window and link.
            if self.displays.state.borrow().target().is_none() {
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
        let snapshot = match self.list_monitors() {
            Ok(snapshot) => snapshot,
            Err(error @ MonitorError::NotSupported) => return Err(error.into()),
            Err(_) if device.settings.display == VirtualDisplay::Floating => watch.previous.clone(),
            Err(error) => return Err(error.into()),
        };
        let previous = std::mem::replace(&mut watch.previous, snapshot);
        let diff = changes(&previous, &watch.previous);
        if !diff.added.is_empty() || !diff.removed.is_empty() || !diff.changed.is_empty() {
            self.displays
                .monitors
                .send_modify(|generation| *generation = generation.wrapping_add(1));
        }
        if device.settings.display == VirtualDisplay::Floating {
            let target = floating_target(&device.id, &device.settings, watch);
            self.displays.publish(VirtualDisplayState::Floating(target));
            return Ok(());
        }
        if device.settings.display == VirtualDisplay::Primary
            && !watch.migration_failed
            && let Some(monitor) = selected(&watch.previous, &VirtualDisplay::Primary)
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

        let Some(monitor) = selected(&watch.previous, &device.settings.display) else {
            self.unlink(device);
            self.displays.publish(VirtualDisplayState::Unavailable(
                VirtualDisplayUnavailable::MonitorDisconnected,
            ));
            return Ok(());
        };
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
            floating: None,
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
        VirtualDisplay::Floating => None,
    }
}

fn floating_target(
    id: &DeviceId,
    settings: &VirtualDeviceSettings,
    watch: &DisplayWatch,
) -> VirtualMonitor {
    let mut ids: Vec<_> = watch
        .previous
        .0
        .iter()
        .map(|monitor| monitor.id.as_str())
        .collect();
    ids.sort_unstable();
    // Encode the array before hashing so IDs with punctuation cannot make ambiguous keys.
    // The settings key doesn't expose the monitors' device paths.
    let encoded = serde_json::to_vec(&ids).expect("monitor IDs are strings");
    let setup = format!("{:x}", Sha256::digest(encoded));
    let saved = settings.floating_bounds.get(&setup).copied();
    let last = settings
        .last_floating_setup
        .as_ref()
        .and_then(|key| settings.floating_bounds.get(key))
        .copied();
    let (w, h) = watch.floating_size.unwrap_or_default();
    let can_full_screen = settings
        .last_monitor
        .as_ref()
        .is_some_and(|id| find(&watch.previous, id).is_some());
    VirtualMonitor {
        device_id: id.clone(),
        bounds_px: RectPx { x: 0, y: 0, w, h },
        scale: 1.0,
        generation: watch.generation,
        floating: Some(Arc::new(FloatingPlacement {
            window_generation: watch.window_generation,
            monitors: watch.previous.clone(),
            can_full_screen,
            setup,
            saved,
            last,
        })),
    }
}
