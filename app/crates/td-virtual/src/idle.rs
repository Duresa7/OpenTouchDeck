//! Adapts the shared idle rules to the link and publishes the renderer's overlay.

#[cfg(test)]
mod tests;

use std::{io::Cursor, sync::Arc, time::Instant};

use image::{DynamicImage, ImageDecoder, codecs::jpeg::JpegDecoder};
use parking_lot::MutexGuard;
use serde::Deserialize;
use serde_json::{Value, json};
use td_core::{
    AppSettings, Orientation,
    app_dirs::Dirs,
    deck_idle::{
        ClockEpoch, ClockTime, DeckIdle, DeckIdleSettings, DeckState, IdleFace, TouchOutcome,
        clock::ClockSettings,
    },
    live::ScreenSize,
    settings::{IDLE_TIMEOUT_MAX_S, IDLE_TIMEOUT_MIN_S, VirtualDeviceSettings},
};
use td_link::{
    asset::asset_id,
    photo::{CLOCK_OFFSET_MIN, CLOCK_UNIX_S_MAX, IdleSettings},
};

use crate::{
    State,
    protocol::{Reply, refuse},
};

/// The overlay drawn above the current Page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overlay {
    pub idle: IdleView,
    /// Opacity in percent, capped at 90 so zero brightness is distinct from sleep.
    pub dim_percent: u8,
    /// How the screensaver clock is drawn: face, font, colour, 12/24-hour, date and seconds.
    pub clock: ClockSettings,
}

/// The screen content above the Tiles, before dimming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdleView {
    Active,
    Clock(Option<ClockTime>),
    Photo(Arc<Photo>),
    Asleep,
}

/// A picture decoded on the link writer and ready for the renderer.
#[derive(Debug, PartialEq, Eq)]
pub struct Photo {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

pub(crate) struct Idle {
    deck: DeckIdle,
    now: Box<dyn Fn() -> u64 + Send + Sync>,
    dirs: Option<Dirs>,
    online: bool,
    photo: Option<Arc<Photo>>,
    last_photo_ms: Option<u64>,
    entry: u64,
    clock: ClockSettings,
}

impl Default for Idle {
    fn default() -> Self {
        Self::new(DeckIdleSettings::default(), None)
    }
}

impl Idle {
    fn new(settings: DeckIdleSettings, dirs: Option<Dirs>) -> Self {
        let start = Instant::now();
        Self {
            deck: DeckIdle::new(settings, 0),
            now: Box::new(move || start.elapsed().as_millis() as u64),
            dirs,
            online: false,
            photo: None,
            last_photo_ms: None,
            entry: 0,
            clock: ClockSettings::default(),
        }
    }

    pub(crate) fn configured(settings: &VirtualDeviceSettings, dirs: Dirs) -> Self {
        Self {
            clock: settings.clock,
            ..Self::new(settings.idle, Some(dirs))
        }
    }

    pub(crate) fn clock_settings(&self) -> ClockSettings {
        self.clock
    }

    /// The clock face's time. Seconds stay at zero while the face hides them, so the overlay
    /// changes once a minute.
    fn clock_time(&self) -> Option<ClockTime> {
        let mut time = self.deck.clock_time(self.now())?;
        if !self.clock.show_seconds {
            time.second = 0;
        }
        Some(time)
    }

    fn now(&self) -> u64 {
        (self.now)()
    }

    fn in_idle(&self) -> bool {
        matches!(self.deck.state(), DeckState::Idle(_))
    }

    pub(crate) fn photo_entry(&self) -> Option<u64> {
        (self.in_idle() && self.deck.settings().photo_frame_enabled).then_some(self.entry)
    }

    pub(crate) fn retry_ms(&self) -> u64 {
        let interval_ms = u64::from(self.deck.settings().photo_interval_s) * 1_000;
        self.last_photo_ms.map_or(0, |at| {
            interval_ms.saturating_sub(self.now().saturating_sub(at))
        })
    }

    pub(crate) fn view(&self) -> Overlay {
        let idle = match self.deck.state() {
            DeckState::Active => IdleView::Active,
            DeckState::Idle(IdleFace::Clock) => IdleView::Clock(self.clock_time()),
            DeckState::Idle(IdleFace::Photo) => match &self.photo {
                Some(photo) => IdleView::Photo(photo.clone()),
                // Never panic the link thread: without pixels, show the clock face.
                None => IdleView::Clock(self.clock_time()),
            },
            DeckState::Asleep => IdleView::Asleep,
        };
        Overlay {
            idle,
            dim_percent: (100 - self.deck.settings().brightness.min(100)).min(90),
            clock: self.clock,
        }
    }

    fn transition(&mut self, was_idle: bool) {
        match (was_idle, self.in_idle()) {
            (false, true) => self.entry = self.entry.wrapping_add(1),
            (true, false) => {
                self.photo = None;
                self.last_photo_ms = None;
            }
            _ => {}
        }
    }

    fn tick(&mut self, online: bool) {
        let now = self.now();
        let was_idle = self.in_idle();
        if self.online != online {
            self.online = online;
            if online {
                self.deck.photos_resumed(now);
            } else {
                self.deck.photos_stopped();
            }
        }
        self.deck.tick(now);
        self.transition(was_idle);
    }

    fn photo_fields(&self) -> Value {
        let settings = self.deck.settings();
        json!({
            "enabled": settings.photo_frame_enabled,
            "timeout_s": settings.photo_timeout_s,
            "interval_s": settings.photo_interval_s,
            "fallback": "clock",
        })
    }

    fn settings_fields(&self, display_orientation: Orientation) -> Value {
        let settings = self.deck.settings();
        json!({
            "idle_timeout_s": settings.idle_timeout_s,
            "orientation": display_orientation,
            "brightness": settings.brightness.min(100),
        })
    }
}

fn only(request: &Value, keys: &[&str]) -> bool {
    request.as_object().is_some_and(|fields| {
        fields
            .keys()
            .all(|key| key == "m" || keys.contains(&key.as_str()))
    })
}

impl State {
    pub(crate) fn sync_idle(&mut self) {
        self.idle
            .tick(self.output.is_some() && self.protocol.online());
        self.cancel_photo_if_needed();
        self.publish_overlay();
    }

    fn publish_overlay(&self) {
        let overlay = self.idle.view();
        self.view.send_if_modified(|current| {
            if current.overlay == overlay {
                return false;
            }
            Arc::make_mut(current).overlay = overlay;
            true
        });
    }

    pub(crate) fn begin_touch(&mut self) -> bool {
        self.sync_idle();
        let was_idle = self.idle.in_idle();
        let pass = self.idle.deck.touch_down(self.idle.now()) == TouchOutcome::Pass;
        self.idle.transition(was_idle);
        if !pass {
            self.target = None;
            self.cancel_photo_if_needed();
            self.publish_overlay();
        }
        pass
    }

    pub(crate) fn end_touch(&mut self) {
        self.idle.deck.touch_up(self.idle.now());
    }

    fn apply_idle_settings(
        deck: &mut MutexGuard<'_, Self>,
        mut settings: DeckIdleSettings,
    ) -> Result<(), Value> {
        if let Some(dirs) = deck.idle.dirs.clone() {
            let id = deck.id.clone();
            let saved = MutexGuard::unlocked(deck, || {
                AppSettings::set_virtual_device_idle(&dirs, &id, settings)
            });
            if saved.is_err() {
                return Err(json!({"reason":"storage","error":"Settings not saved"}));
            }
        }
        // The Companion may have changed this field while the link write released the lock.
        settings.sleep_after_s = deck.idle.deck.settings().sleep_after_s;
        deck.update_idle_settings(settings);
        Ok(())
    }

    /// Applies the Companion's saved clock face and tells view subscribers to redraw it.
    pub(crate) fn set_clock_settings(&mut self, clock: ClockSettings) {
        if self.idle.clock == clock {
            return;
        }
        self.idle.clock = clock;
        self.publish_overlay();
        // The face isn't part of the View, so wake subscribers even when the View is equal.
        self.view.send_modify(|_| {});
    }

    pub(crate) fn set_sleep_after(&mut self, seconds: u32) {
        let mut settings = self.idle.deck.settings();
        settings.sleep_after_s = seconds;
        self.update_idle_settings(settings);
    }

    fn update_idle_settings(&mut self, settings: DeckIdleSettings) {
        let was_idle = self.idle.in_idle();
        let now = self.idle.now();
        self.idle.deck.set_settings(settings, now);
        self.idle.transition(was_idle);
        self.sync_idle();
    }

    pub(crate) fn settings_request(
        deck: &mut MutexGuard<'_, Self>,
        message: &str,
        request: &Value,
    ) -> Reply {
        match message {
            "settings.get" => Ok(deck.idle.settings_fields(deck.orientation)),
            "settings.put" => {
                #[derive(Deserialize)]
                struct Patch {
                    #[serde(default, deserialize_with = "present")]
                    idle_timeout_s: Option<u32>,
                    #[serde(default, deserialize_with = "present")]
                    orientation: Option<Value>,
                    #[serde(default, deserialize_with = "present")]
                    brightness: Option<u8>,
                }
                let Ok(patch) = Patch::deserialize(request) else {
                    return refuse("args", "Invalid settings");
                };
                // The display sets a Virtual Device's orientation, so only that one applies.
                if patch.orientation.is_some_and(|orientation| {
                    Orientation::deserialize(orientation).ok() != Some(deck.orientation)
                }) {
                    return refuse("", "orientation must be landscape or portrait");
                }
                let mut settings = deck.idle.deck.settings();
                if let Some(seconds) = patch.idle_timeout_s {
                    if !(IDLE_TIMEOUT_MIN_S..=IDLE_TIMEOUT_MAX_S).contains(&seconds) {
                        return refuse(
                            "args",
                            "idle_timeout_s must be a whole number from 1 to 86400",
                        );
                    }
                    settings.idle_timeout_s = seconds;
                }
                if let Some(brightness) = patch.brightness {
                    if brightness > 100 {
                        return refuse("args", "Brightness is a percentage from 0 to 100");
                    }
                    settings.brightness = brightness;
                }
                Self::apply_idle_settings(deck, settings)?;
                let mut fields = deck.idle.settings_fields(deck.orientation);
                fields["reboot_required"] = json!(false);
                Ok(fields)
            }
            "v2.idle.get" if only(request, &[]) => Ok(deck.idle.photo_fields()),
            "v2.idle.set" => {
                let Ok(photo) = IdleSettings::deserialize(request) else {
                    return refuse("args", "Invalid idle settings");
                };
                if !only(request, &["enabled", "timeout_s", "interval_s", "fallback"])
                    || request["fallback"] != "clock"
                    || !photo.valid()
                {
                    return refuse("args", "Invalid idle settings");
                }
                let mut settings = deck.idle.deck.settings();
                settings.photo_frame_enabled = photo.enabled;
                settings.photo_timeout_s = photo.timeout_s;
                settings.photo_interval_s = photo.interval_s;
                Self::apply_idle_settings(deck, settings)?;
                Ok(deck.idle.photo_fields())
            }
            "v2.clock.set" => {
                let Some(unix_s) = request["unix_s"]
                    .as_u64()
                    .filter(|n| *n <= CLOCK_UNIX_S_MAX)
                else {
                    return refuse("args", "Invalid clock time");
                };
                let Some(offset_min) = request["offset_min"]
                    .as_i64()
                    .and_then(|n| i32::try_from(n).ok())
                    .filter(|n| CLOCK_OFFSET_MIN.contains(n))
                else {
                    return refuse("args", "Invalid clock offset");
                };
                if !only(request, &["unix_s", "offset_min"]) {
                    return refuse("args", "Invalid clock fields");
                }
                let now = deck.idle.now();
                deck.idle
                    .deck
                    .set_clock(ClockEpoch { unix_s, offset_min }, now);
                deck.publish_overlay();
                Ok(json!({"unix_s": unix_s, "offset_min": offset_min}))
            }
            _ => refuse("args", "Invalid idle settings request"),
        }
    }

    pub(crate) fn finish_photo(
        deck: &mut MutexGuard<'_, Self>,
        data: Vec<u8>,
        sha256: String,
        entry: u64,
    ) -> Reply {
        let screen = deck.screen;
        // The link writer owns this transaction. Release the screen lock while decoding.
        let decoded = MutexGuard::unlocked(deck, || decode(&data, &sha256, screen));
        deck.sync_idle();
        if deck.idle.photo_entry() != Some(entry) {
            return refuse("idle", "The Device woke up");
        }
        let photo = match decoded {
            Ok(photo) => photo,
            Err((reason, error)) => return refuse(reason, error),
        };
        let now = deck.idle.now();
        deck.idle.deck.photo_arrived(now);
        deck.idle.photo = Some(Arc::new(photo));
        deck.idle.last_photo_ms = Some(now);
        deck.publish_overlay();
        Ok(json!({"shown":true}))
    }
}

fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

fn decode(
    data: &[u8],
    sha256: &str,
    screen: ScreenSize,
) -> Result<Photo, (&'static str, &'static str)> {
    if asset_id(data) != sha256 {
        return Err(("hash", "SHA-256 differs"));
    }
    let format = |_| ("format", "Not a baseline JPEG");
    let decoder = JpegDecoder::new(Cursor::new(data)).map_err(format)?;
    let (width, height) = decoder.dimensions();
    if width > u32::from(screen.w) || height > u32::from(screen.h) {
        return Err(("size", "The picture is larger than the screen"));
    }
    let rgb = DynamicImage::from_decoder(decoder)
        .map_err(format)?
        .into_rgb8()
        .into_raw();
    Ok(Photo { width, height, rgb })
}
