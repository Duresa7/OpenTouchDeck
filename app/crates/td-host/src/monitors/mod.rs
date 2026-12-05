//! Monitor discovery and change notifications for the Virtual Device.
//!
//! On Windows, monitor IDs come from the display target's device path. A monitor can retain its ID
//! when reconnected to the same graphics port. Moving it to another port or dock can change its ID.

use std::{
    fmt, io,
    time::{Duration, Instant},
};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::PlatformMonitorSource;

/// The platform's persistent monitor identifier. Store it verbatim.
#[derive(Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct MonitorId(String);

impl MonitorId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for MonitorId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Windows device paths can contain hardware identifiers.
        f.write_str("MonitorId(..)")
    }
}

/// A rectangle in physical pixels in the desktop coordinate space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RectPx {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// Rotation relative to the monitor's native orientation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    Deg0,
    Deg90,
    Deg180,
    Deg270,
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    pub id: MonitorId,
    pub friendly_name: String,
    pub gdi_name: String,
    pub bounds_px: RectPx,
    pub work_px: RectPx,
    /// Effective DPI divided by 96.
    pub scale: f64,
    pub orientation: Orientation,
    pub primary: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MonitorSnapshot(pub Vec<Monitor>);

#[derive(Debug)]
pub enum MonitorError {
    NotSupported,
    Platform { operation: &'static str, code: i64 },
    StartWatcher(io::Error),
}

impl fmt::Display for MonitorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSupported => {
                f.write_str("Monitor discovery is not supported on this platform")
            }
            Self::Platform { operation, code } => write!(f, "{operation} failed with code {code}"),
            Self::StartWatcher(error) => write!(f, "Could not start the monitor watcher: {error}"),
        }
    }
}

impl std::error::Error for MonitorError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::StartWatcher(error) => Some(error),
            _ => None,
        }
    }
}

pub trait MonitorSource: Send + Sync {
    /// Read the active desktop monitors. This can block on platform I/O.
    fn snapshot(&self) -> Result<MonitorSnapshot, MonitorError>;

    /// Signal that the caller should take a fresh snapshot. Keep the callback short.
    /// The Windows source calls it on a worker thread after the notifications settle.
    fn watch(&self, on_change: Box<dyn Fn() + Send + Sync>) -> Result<WatchGuard, MonitorError>;
}

/// Owns a watch registration. Dropping it cancels the watch.
#[must_use = "dropping the guard cancels the monitor watch"]
pub struct WatchGuard(Option<Box<dyn FnOnce() + Send>>);

impl WatchGuard {
    pub fn new(cancel: impl FnOnce() + Send + 'static) -> Self {
        Self(Some(Box::new(cancel)))
    }
}

impl Drop for WatchGuard {
    fn drop(&mut self) {
        if let Some(cancel) = self.0.take() {
            cancel();
        }
    }
}

#[cfg(not(windows))]
#[derive(Clone, Default)]
pub struct PlatformMonitorSource;

#[cfg(not(windows))]
impl PlatformMonitorSource {
    /// Entry point for window hosts to forward a display change.
    pub fn notify_display_change(&self) {}
}

#[cfg(not(windows))]
impl MonitorSource for PlatformMonitorSource {
    fn snapshot(&self) -> Result<MonitorSnapshot, MonitorError> {
        Err(MonitorError::NotSupported)
    }

    fn watch(&self, _: Box<dyn Fn() + Send + Sync>) -> Result<WatchGuard, MonitorError> {
        Err(MonitorError::NotSupported)
    }
}

pub fn find<'a>(snapshot: &'a MonitorSnapshot, id: &MonitorId) -> Option<&'a Monitor> {
    snapshot.0.iter().find(|monitor| &monitor.id == id)
}

#[derive(Debug, Default, PartialEq)]
pub struct MonitorChanges<'a> {
    pub added: Vec<&'a Monitor>,
    pub removed: Vec<&'a Monitor>,
    /// Current values for monitors whose bounds, scale or rotation changed.
    pub changed: Vec<&'a Monitor>,
}

/// Report arrivals, departures, and changes to bounds, scale, or orientation.
/// Changes to `work_px`, `primary`, and `friendly_name` are deliberately ignored
/// because the Virtual Device re-announces only when its screen geometry changes.
pub fn changes<'a>(old: &'a MonitorSnapshot, new: &'a MonitorSnapshot) -> MonitorChanges<'a> {
    let mut diff = MonitorChanges::default();
    for monitor in &new.0 {
        match find(old, &monitor.id) {
            None => diff.added.push(monitor),
            Some(previous)
                if monitor.bounds_px != previous.bounds_px
                    || monitor.scale != previous.scale
                    || monitor.orientation != previous.orientation =>
            {
                diff.changed.push(monitor);
            }
            Some(_) => {}
        }
    }
    diff.removed = old
        .0
        .iter()
        .filter(|m| find(new, &m.id).is_none())
        .collect();
    diff
}

/// Fit within td-link's 1..=4096 pixels per side. Round to the nearest whole pixel.
pub fn report_screen(w: u32, h: u32) -> (u32, u32) {
    const LIMIT: u64 = 4096;
    let longest = u64::from(w.max(h)).max(LIMIT);
    let fit = |side| ((u64::from(side) * LIMIT + longest / 2) / longest).max(1) as u32;
    (fit(w), fit(h))
}

/// A trailing-edge timer with a maximum wait. Callers supply monotonic time.
#[derive(Debug, Default)]
pub struct Debouncer {
    burst: Option<(Instant, Instant)>,
}

impl Debouncer {
    pub const QUIET_PERIOD: Duration = Duration::from_millis(250);
    const MAX_WAIT: Duration = Duration::from_secs(2);

    pub fn notify(&mut self, now: Instant) {
        let (_, last) = self.burst.get_or_insert((now, now));
        *last = now;
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.burst
            .map(|(first, last)| (first + Self::MAX_WAIT).min(last + Self::QUIET_PERIOD))
    }

    /// Consume one ready burst. Further calls stay false until the next notification.
    pub fn take_ready(&mut self, now: Instant) -> bool {
        if self.deadline().is_some_and(|deadline| now >= deadline) {
            self.burst = None;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests;
