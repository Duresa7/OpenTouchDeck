//! Idle behavior for a Virtual Device. The caller supplies monotonic milliseconds
//! from one time base and drives `tick` to advance the display timers.
//! Layout loads and Page changes do not count as touch activity. With the photo
//! frame off, the Virtual Device shows the clock at the Firmware's backlight timeout.

use crate::settings::{IDLE_TIMEOUT_MAX_S, IDLE_TIMEOUT_MIN_S, Settings};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeckState {
    Active,
    Idle(IdleFace),
    Asleep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleFace {
    Photo,
    Clock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchOutcome {
    Pass,
    SwallowedToWake,
}

/// Values from Device settings and `v2.idle.set`, plus Virtual Device sleep.
/// Orientation belongs to the renderer. Validate wire settings at the protocol boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeckIdleSettings {
    /// Time to the clock when the photo frame is off. An out-of-range value
    /// uses the Device settings default, including zero.
    pub idle_timeout_s: u32,
    pub photo_frame_enabled: bool,
    /// Time to the idle face when the photo frame is on.
    pub photo_timeout_s: u32,
    /// A photo expires after two of these intervals without a replacement.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockEpoch {
    pub unix_s: u64,
    /// Minutes east of UTC, as in `v2.clock.set`.
    pub offset_min: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockTime {
    pub hour: u8,
    pub minute: u8,
}

/// Tracks the display state. The caller owns photo pixels and Tile input.
pub struct DeckIdle {
    settings: DeckIdleSettings,
    state: DeckState,
    last_activity_ms: u64,
    idle_started_ms: u64,
    photo_ms: Option<u64>,
    clock: Option<(ClockEpoch, u64)>,
}

impl DeckIdle {
    pub fn new(settings: DeckIdleSettings, now_ms: u64) -> Self {
        Self {
            settings,
            state: DeckState::Active,
            last_activity_ms: now_ms,
            idle_started_ms: now_ms,
            photo_ms: None,
            clock: None,
        }
    }

    pub fn state(&self) -> DeckState {
        self.state
    }

    /// Call once per contact. If it wakes the display, consume the whole contact
    /// through release, as `power.c`'s `step` does.
    pub fn touch(&mut self, now_ms: u64) -> TouchOutcome {
        self.last_activity_ms = now_ms;
        if self.state == DeckState::Active {
            return TouchOutcome::Pass;
        }
        self.state = DeckState::Active;
        self.photo_ms = None;
        TouchOutcome::SwallowedToWake
    }

    pub fn tick(&mut self, now_ms: u64) {
        match self.state {
            DeckState::Active => {
                let timeout_s = if self.settings.photo_frame_enabled {
                    self.settings.photo_timeout_s
                } else if (IDLE_TIMEOUT_MIN_S..=IDLE_TIMEOUT_MAX_S)
                    .contains(&self.settings.idle_timeout_s)
                {
                    self.settings.idle_timeout_s
                } else {
                    Settings::default().idle_timeout_s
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
            self.state = DeckState::Idle(IdleFace::Photo);
        }
    }

    /// Fall back to the clock immediately when the photo stream stops.
    pub fn photos_stopped(&mut self) {
        self.photo_ms = None;
        if matches!(self.state, DeckState::Idle(_)) {
            self.state = DeckState::Idle(IdleFace::Clock);
        }
    }

    /// A change to idle or photo-frame settings restarts the inactivity timer.
    /// Turning off photo mode exits its idle face. A sleeping display waits for touch.
    pub fn set_settings(&mut self, settings: DeckIdleSettings, now_ms: u64) {
        let old = self.settings;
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

    pub fn set_clock(&mut self, epoch: ClockEpoch, now_ms: u64) {
        self.clock = Some((epoch, now_ms));
    }

    /// Local time in 24-hour form. Render `--:--` until the clock is set.
    pub fn clock_time(&self, now_ms: u64) -> Option<ClockTime> {
        let (epoch, at_ms) = self.clock?;
        let elapsed_s = now_ms.saturating_sub(at_ms) / 1_000;
        let unix_min = (epoch.unix_s.saturating_add(elapsed_s) / 60) as i64;
        let minute_of_day = (unix_min + i64::from(epoch.offset_min)).rem_euclid(24 * 60);
        Some(ClockTime {
            hour: (minute_of_day / 60) as u8,
            minute: (minute_of_day % 60) as u8,
        })
    }

    /// Opacity of the brightness overlay from 0.0 to 1.0. Render `Asleep` as black.
    pub fn dim_alpha(&self) -> f32 {
        f32::from(100 - self.settings.brightness.min(100)) / 100.0
    }

    fn refresh_face(&mut self, now_ms: u64) {
        let photo_lifetime_ms = u64::from(self.settings.photo_interval_s) * 2_000;
        let face = if self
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
