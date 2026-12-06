//! Idle behavior for a Virtual Device. The caller supplies monotonic milliseconds
//! from one time base and drives `tick` to advance the display timers.
//! Layout loads and Page changes do not count as touch activity.
//!
//! Virtual Device behavior from #438. With the photo frame off, the display shows
//! the clock at the timeout the Firmware uses to turn off its backlight.

use crate::settings::{IDLE_TIMEOUT_MAX_S, IDLE_TIMEOUT_MIN_S, Settings};
use serde::{Deserialize, Serialize};

pub mod clock;

const WAKE_GUARD_MS: u64 = 250;

/// What the Virtual Device displays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeckState {
    /// The current Page accepts Tile input.
    Active,
    /// The idle screen shows its current face.
    Idle(IdleFace),
    /// The display is black and waits for a wake contact.
    Asleep,
}

/// The content shown on the idle screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleFace {
    Photo,
    Clock,
}

/// Whether the caller should deliver this contact to Tile input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchOutcome {
    Pass,
    /// Consume the whole wake contact or a contact that begins during the wake guard.
    Swallowed,
}

/// Values from Device settings and `v2.idle.set`, plus Virtual Device sleep.
/// Orientation belongs to the renderer. Validate wire settings at the protocol boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeckIdleSettings {
    /// Time to the clock when the photo frame is off. An out-of-range value
    /// uses the Device settings default, including zero.
    pub idle_timeout_s: u32,
    pub photo_frame_enabled: bool,
    /// Time to the idle face when the photo frame is on. Values outside 10 to
    /// 86400 seconds use the default.
    pub photo_timeout_s: u32,
    /// A photo expires after two of these intervals without a replacement.
    /// Values outside 5 to 3600 seconds use the default.
    pub photo_interval_s: u32,
    /// Brightness as a percentage from 0 to 100.
    pub brightness: u8,
    /// Virtual Device addition. Black out the display this many seconds after
    /// the idle face first appears. Zero keeps the idle face visible indefinitely.
    pub sleep_after_s: u32,
}

impl Default for DeckIdleSettings {
    fn default() -> Self {
        Self {
            idle_timeout_s: Settings::default().idle_timeout_s,
            photo_frame_enabled: false,
            photo_timeout_s: 60,
            photo_interval_s: 15,
            brightness: 100,
            sleep_after_s: 0,
        }
    }
}

impl DeckIdleSettings {
    fn with_valid_timeouts(mut self) -> Self {
        let defaults = Self::default();
        if !(IDLE_TIMEOUT_MIN_S..=IDLE_TIMEOUT_MAX_S).contains(&self.idle_timeout_s) {
            self.idle_timeout_s = defaults.idle_timeout_s;
        }
        if !(10..=86_400).contains(&self.photo_timeout_s) {
            self.photo_timeout_s = defaults.photo_timeout_s;
        }
        if !(5..=3_600).contains(&self.photo_interval_s) {
            self.photo_interval_s = defaults.photo_interval_s;
        }
        self
    }
}

/// Wall-clock sample from `v2.clock.set` at a caller-supplied monotonic instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockEpoch {
    pub unix_s: u64,
    /// Minutes east of UTC, as in `v2.clock.set`.
    pub offset_min: i32,
}

/// Local wall-clock time and date for the idle clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ClockTime {
    /// 0 to 23.
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    /// 0 is Sunday.
    pub weekday: u8,
    /// Day of the month from 1.
    pub day: u8,
    /// Month from 1 (January) to 12.
    pub month: u8,
    pub year: i32,
}

/// Tracks the display state. The caller owns photo pixels and Tile input.
#[derive(Debug)]
pub struct DeckIdle {
    settings: DeckIdleSettings,
    state: DeckState,
    last_activity_ms: u64,
    idle_started_ms: u64,
    contact: Option<TouchOutcome>,
    wake_released_ms: Option<u64>,
    photo_ms: Option<u64>,
    photos_online: bool,
    clock: Option<(ClockEpoch, u64)>,
}

impl DeckIdle {
    /// Start active at the caller's current monotonic time.
    pub fn new(settings: DeckIdleSettings, now_ms: u64) -> Self {
        Self {
            settings: settings.with_valid_timeouts(),
            state: DeckState::Active,
            last_activity_ms: now_ms,
            idle_started_ms: now_ms,
            contact: None,
            wake_released_ms: None,
            photo_ms: None,
            photos_online: false,
            clock: None,
        }
    }

    /// Return the display state reached by the last input or timer update.
    pub fn state(&self) -> DeckState {
        self.state
    }

    /// Return the effective idle settings after applying defaults.
    pub fn settings(&self) -> DeckIdleSettings {
        self.settings
    }

    /// Begin a contact. Apply its outcome to the whole contact through release.
    pub fn touch_down(&mut self, now_ms: u64) -> TouchOutcome {
        if let Some(outcome) = self.contact {
            return outcome;
        }
        let within_wake_guard = self
            .wake_released_ms
            .is_some_and(|released_ms| now_ms.saturating_sub(released_ms) < WAKE_GUARD_MS);
        let outcome = if self.state != DeckState::Active || within_wake_guard {
            self.state = DeckState::Active;
            self.photo_ms = None;
            TouchOutcome::Swallowed
        } else {
            TouchOutcome::Pass
        };
        self.contact = Some(outcome);
        outcome
    }

    /// End the open contact and start the inactivity timer from its release.
    pub fn touch_up(&mut self, now_ms: u64) {
        if let Some(outcome) = self.contact.take() {
            self.last_activity_ms = now_ms;
            if outcome == TouchOutcome::Swallowed {
                self.wake_released_ms = Some(now_ms);
            }
        }
    }

    /// Advance the idle, photo expiry and sleep timers.
    pub fn tick(&mut self, now_ms: u64) {
        if self.contact.is_some() {
            return;
        }
        match self.state {
            DeckState::Active => {
                let timeout_s = if self.settings.photo_frame_enabled {
                    self.settings.photo_timeout_s
                } else {
                    self.settings.idle_timeout_s
                };
                if now_ms.saturating_sub(self.last_activity_ms) >= u64::from(timeout_s) * 1_000 {
                    self.idle_started_ms = now_ms;
                    self.state = DeckState::Idle(IdleFace::Clock);
                }
            }
            DeckState::Idle(_) => {
                let sleep_after_ms = u64::from(self.settings.sleep_after_s) * 1_000;
                if sleep_after_ms > 0
                    && now_ms.saturating_sub(self.idle_started_ms) >= sleep_after_ms
                {
                    self.state = DeckState::Asleep;
                    self.photo_ms = None;
                } else {
                    self.refresh_face(now_ms);
                }
            }
            DeckState::Asleep => {}
        }
    }

    /// Call when a photo has decoded successfully for the current idle session.
    pub fn photo_arrived(&mut self, now_ms: u64) {
        if self.settings.photo_frame_enabled && matches!(self.state, DeckState::Idle(_)) {
            self.photo_ms = Some(now_ms);
            self.photos_online = true;
            self.state = DeckState::Idle(IdleFace::Photo);
        }
    }

    /// Show the clock while the stream is stopped. The caller retains the last
    /// photo's pixels for this idle session so a fresh photo can reappear on resume.
    pub fn photos_stopped(&mut self) {
        if matches!(self.state, DeckState::Idle(_)) {
            self.photos_online = false;
            self.state = DeckState::Idle(IdleFace::Clock);
        }
    }

    /// Resume the stream during idle and show the last photo if it is still fresh.
    pub fn photos_resumed(&mut self, now_ms: u64) {
        if matches!(self.state, DeckState::Idle(_)) {
            self.photos_online = true;
            self.refresh_face(now_ms);
        }
    }

    /// A change to the effective idle or photo settings restarts the inactivity timer.
    /// Turning off photo mode exits its idle face. A sleeping display waits for touch.
    pub fn set_settings(&mut self, settings: DeckIdleSettings, now_ms: u64) {
        let old = self.settings;
        let settings = settings.with_valid_timeouts();
        self.settings = settings;
        if old.idle_timeout_s != settings.idle_timeout_s
            || old.photo_frame_enabled != settings.photo_frame_enabled
            || old.photo_timeout_s != settings.photo_timeout_s
            || old.photo_interval_s != settings.photo_interval_s
        {
            self.last_activity_ms = now_ms;
        }
        if matches!(self.state, DeckState::Idle(_)) {
            if old.photo_frame_enabled && !settings.photo_frame_enabled {
                self.state = DeckState::Active;
                self.photo_ms = None;
            } else {
                self.refresh_face(now_ms);
            }
        }
    }

    /// Anchor the supplied wall-clock sample to the current monotonic time.
    pub fn set_clock(&mut self, epoch: ClockEpoch, now_ms: u64) {
        self.clock = Some((epoch, now_ms));
    }

    /// Local time and date. Render `--:--` until the clock is set.
    pub fn clock_time(&self, now_ms: u64) -> Option<ClockTime> {
        let (epoch, at_ms) = self.clock?;
        let elapsed_s = now_ms.saturating_sub(at_ms) / 1_000;
        let unix_s = i64::try_from(epoch.unix_s.saturating_add(elapsed_s)).unwrap_or(i64::MAX);
        let local_s = unix_s.saturating_add(i64::from(epoch.offset_min) * 60);
        Some(clock::local_time(local_s))
    }

    /// Opacity of the brightness overlay from 0.0 to 1.0. Render `Asleep` as black.
    pub fn dim_alpha(&self) -> f32 {
        f32::from(100 - self.settings.brightness.min(100)) / 100.0
    }

    fn refresh_face(&mut self, now_ms: u64) {
        let photo_lifetime_ms = u64::from(self.settings.photo_interval_s) * 2_000;
        let face = if self.photos_online
            && self
                .photo_ms
                .is_some_and(|at_ms| now_ms.saturating_sub(at_ms) < photo_lifetime_ms)
        {
            IdleFace::Photo
        } else {
            IdleFace::Clock
        };
        self.state = DeckState::Idle(face);
    }
}
