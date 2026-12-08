use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::{Value, json};
use td_core::{
    Event, InputPhase, Layout,
    layout::{Page, StreamType, Tile, TileRender},
    live::{LiveValue, PixelRect, ScreenSize, VALUE_MAX, bar_layout, now_playing_layout_for},
};
use td_link::live::{BUILTIN, LiveSet, TTL_MAX_MS, TTL_MIN_MS, layout_ref};

// firmware/components/td_ui_core/include/ui_live.h
pub(super) const HZ: u32 = 2;
pub(super) const TOTAL_HZ: u32 = 16;
pub(super) const SERIES: u32 = 32;
pub(super) const TEXT_BYTES: u32 = 128;
pub(super) const TILE_STREAMS: u32 = 4;
pub(super) const IMAGES: u32 = 4;
const SLOTS: usize = 64;
// firmware/components/td_ui_core/ui_bar.c
const BAR_SETTLE_TIME: Duration = Duration::from_millis(1_500);
const BAR_CONFIRM_TOLERANCE: f64 = 0.01 + 1e-9;

#[derive(Debug, Clone, PartialEq)]
pub struct LiveStreamView {
    pub id: String,
    pub value: LiveValue,
    pub stale: bool,
    // The Firmware keeps a rolling series even when the stream receives individual numbers.
    number_history: VecDeque<Option<f64>>,
    // The view pairs a pressed control with the live stream that enables it.
    control: Option<ControlLook>,
    settled_level: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum ControlLook {
    Part(ControlPart),
    /// A drag: `"value"` on a bar, `"volume"` or `"seek"` on a Now playing Tile, and its level.
    Bar(&'static str, f64),
}

impl ControlLook {
    fn stream(self) -> &'static str {
        match self {
            Self::Bar("value", _) | Self::Part(ControlPart::Mute) => "value",
            Self::Bar(..) | Self::Part(ControlPart::NowPlaying(_)) => "state",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum ControlPart {
    Mute,
    NowPlaying(&'static str),
}

impl ControlPart {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Mute => "mute",
            Self::NowPlaying(part) => part,
        }
    }
}

impl super::TileView {
    /// The Asset reference a Now playing Tile's `cover` stream points at, if any. The Router
    /// sends a cover only after the Asset is on the Device, so the window can load it.
    pub fn cover(&self) -> Option<&str> {
        if self.render != Some(TileRender::NowPlaying) {
            return None;
        }
        self.live.iter().find_map(|stream| match &stream.value {
            LiveValue::Image(Some(reference)) if stream.id == "cover" => Some(reference.as_str()),
            _ => None,
        })
    }

    /// The live control held by the pointer, if any.
    pub fn pressed_part(&self) -> Option<&'static str> {
        self.live.iter().find_map(|stream| match stream.control? {
            ControlLook::Part(part) => Some(part.name()),
            ControlLook::Bar(name, _) => Some(name),
        })
    }

    /// The bar level during a drag or while waiting for the live value to confirm it.
    pub fn drag_level(&self) -> Option<f64> {
        self.live.iter().find_map(|stream| match stream.control {
            Some(ControlLook::Bar(_, value)) => Some(value),
            _ => stream.settled_level,
        })
    }
}

pub(super) enum Hit {
    Part(ControlPart),
    Bar(BarDrag),
}

pub(super) struct BarDrag {
    pub tile: usize,
    pub finger: Option<f64>,
    /// `"value"` on a bar; `"volume"` or `"seek"` on a Now playing Tile.
    pub name: &'static str,
    /// The input stream, and what the whole track is worth on it: 1 on a bar, 100 for volume
    /// and the track's duration in ms for a seek.
    pub stream: &'static str,
    scale: f64,
    /// The live stream that must stay fresh while the finger is down.
    pub live: &'static str,
    origin: (i32, i32),
    left: f64,
    width: f64,
}

impl BarDrag {
    /// A bar sends its level as the finger moves. A Now playing slider sends one value on
    /// release, and a tap on it counts.
    pub(super) fn is_bar(&self) -> bool {
        self.name == "value"
    }

    fn fraction(&self, x: i32) -> f64 {
        ((f64::from(x) - self.left) / self.width).clamp(0.0, 1.0)
    }

    pub(super) fn move_to(&mut self, x: i32, y: i32, slop: u32) -> Option<f64> {
        if self.finger.is_none() && x.abs_diff(self.origin.0).max(y.abs_diff(self.origin.1)) <= slop
        {
            return None;
        }
        let value = self.fraction(x);
        self.finger = Some(value);
        Some(value)
    }

    /// The input value when the finger lifts: a bar's level after a drag, or a Now playing
    /// slider's volume (0 to 100) or seek (ms) where the finger was, also after a tap.
    pub(super) fn release(&self) -> Option<f64> {
        if self.is_bar() {
            return self.finger;
        }
        let fraction = self.finger.unwrap_or_else(|| self.fraction(self.origin.0));
        Some((fraction * self.scale).round())
    }
}

// The Firmware's single pending input. Moves replace one another at 20 Hz, and an end
// replaces a pending move, blocks further puts and bypasses the interval (td_link_core/td_input.c).
#[derive(Default)]
pub(super) struct InputMailbox {
    pending: Option<Event>,
    last_sent: Option<Instant>,
    seq: u32,
}

impl InputMailbox {
    fn put(
        &mut self,
        page: String,
        tile: String,
        stream: &str,
        phase: InputPhase,
        value: f64,
        t: u64,
    ) {
        if matches!(
            &self.pending,
            Some(Event::Input {
                phase: InputPhase::End,
                ..
            })
        ) {
            return;
        }
        self.seq = self.seq.wrapping_add(1);
        self.pending = Some(Event::Input {
            page,
            tile,
            stream: stream.into(),
            phase,
            value: (value * 10_000.0).round() / 10_000.0,
            seq: self.seq,
            t,
        });
    }

    fn take(&mut self, now: Instant) -> Option<Event> {
        let end = matches!(
            self.pending.as_ref()?,
            Event::Input {
                phase: InputPhase::End,
                ..
            }
        );
        if !end
            && self
                .last_sent
                .is_some_and(|last| now.duration_since(last) < Duration::from_millis(50))
        {
            return None;
        }
        self.last_sent = Some(now);
        self.pending.take()
    }

    fn cancel(&mut self) {
        self.pending = None;
        self.last_sent = None;
    }
}

impl LiveStreamView {
    pub fn samples(&self) -> impl Iterator<Item = f64> + '_ {
        let series = match &self.value {
            LiveValue::Series(values) => values.as_slice(),
            _ => &[],
        };
        self.number_history
            .iter()
            .map(|sample| sample.unwrap_or(f64::NAN))
            .chain(series.iter().copied())
    }
}

#[derive(Default)]
struct Rate {
    window: u64,
    count: u32,
}

impl Rate {
    fn count(&self, window: u64) -> u32 {
        if self.window == window { self.count } else { 0 }
    }

    fn record(&mut self, window: u64) {
        self.count = self.count(window) + 1;
        self.window = window;
    }
}

struct Update {
    view: LiveStreamView,
    expires: Instant,
    next_gap: Option<Instant>,
    n: u32,
    digest: u32,
    bar_settle: Option<BarSettle>,
}

impl Update {
    fn sample_gaps(&mut self, now: Instant) -> bool {
        let Some(next) = self.next_gap.filter(|&next| next <= now) else {
            return false;
        };
        let ticks = 1 + now.duration_since(next).as_secs();
        self.next_gap = Some(next + Duration::from_secs(ticks));
        let history = &mut self.view.number_history;
        // Only the last 32 slots matter, even if the app skipped several redraws.
        let missing = ticks.min(u64::from(SERIES)) as usize;
        let discard = (history.len() + missing).saturating_sub(SERIES as usize);
        history.drain(..discard);
        history.resize(history.len() + missing, None);
        true
    }
}

struct BarSettle {
    level: f64,
    until: Instant,
}

impl BarSettle {
    fn confirmed_by(&self, value: &LiveValue) -> bool {
        matches!(value, LiveValue::Number(level) if (level - self.level).abs() <= BAR_CONFIRM_TOLERANCE)
    }
}

struct Slot {
    page: usize,
    tile: usize,
    id: String,
    update: Option<Update>,
    rate: Rate,
}

pub(super) struct Live {
    clock: Box<dyn Fn() -> Instant + Send + Sync>,
    session: Instant,
    layout: String,
    slots: Vec<Slot>,
    rate: Rate,
}

impl Live {
    pub fn new(clock: impl Fn() -> Instant + Send + Sync + 'static) -> Self {
        Self {
            session: clock(),
            clock: Box::new(clock),
            layout: String::new(),
            slots: Vec::new(),
            rate: Rate::default(),
        }
    }

    pub fn bind(&mut self, layout: &Layout, bytes: Option<&[u8]>) {
        self.layout = bytes.map_or_else(|| BUILTIN.into(), layout_ref);
        self.slots.clear();
        let mut images = 0;
        for (page, entry) in layout.pages.iter().enumerate() {
            let Page::Grid { tiles, .. } = entry else {
                continue;
            };
            for (tile, entry) in tiles.iter().enumerate() {
                for (id, kind) in entry.streams.iter().flatten() {
                    if self.slots.len() == SLOTS {
                        return;
                    }
                    if *kind == StreamType::Image {
                        if images == IMAGES {
                            continue;
                        }
                        images += 1;
                    }
                    self.slots.push(Slot {
                        page,
                        tile,
                        id: id.clone(),
                        update: None,
                        rate: Rate::default(),
                    });
                }
            }
        }
    }

    pub fn select(&mut self) {
        self.session = (self.clock)();
        self.rate = Rate::default();
        for slot in &mut self.slots {
            slot.update = None;
            slot.rate = Rate::default();
        }
    }

    pub fn views(
        &self,
        page: usize,
        tile: usize,
        control: Option<ControlLook>,
    ) -> Vec<LiveStreamView> {
        self.slots
            .iter()
            .filter(|slot| slot.page == page && slot.tile == tile)
            .filter_map(|slot| {
                let update = slot.update.as_ref()?;
                let mut view = update.view.clone();
                view.settled_level = update.bar_settle.as_ref().map(|settle| settle.level);
                view.control = control.filter(|control| slot.id == control.stream());
                Some(view)
            })
            .collect()
    }

    fn fresh(&self, page: usize, tile: usize, id: &str) -> Option<&LiveValue> {
        let update = self
            .slots
            .iter()
            .find(|slot| slot.page == page && slot.tile == tile && slot.id == id)?
            .update
            .as_ref()?;
        (!update.view.stale).then_some(&update.view.value)
    }

    pub(super) fn bar_is_fresh(&self, page: usize, tile: usize) -> bool {
        self.fresh(page, tile, "value").is_some()
    }

    pub(super) fn stream_is_fresh(&self, page: usize, tile: usize, id: &str) -> bool {
        self.fresh(page, tile, id).is_some()
    }

    fn bar_update_mut(&mut self, page: usize, tile: usize) -> Option<&mut Update> {
        self.slots
            .iter_mut()
            .find(|slot| slot.page == page && slot.tile == tile && slot.id == "value")?
            .update
            .as_mut()
    }

    pub(super) fn settle_bar(&mut self, page: usize, tile: usize, level: f64) {
        let until = (self.clock)() + BAR_SETTLE_TIME;
        if let Some(update) = self.bar_update_mut(page, tile) {
            let settle = BarSettle { level, until };
            update.bar_settle = (!settle.confirmed_by(&update.view.value)).then_some(settle);
        }
    }

    fn cancel_bar_settle(&mut self, page: usize, tile: usize) {
        if let Some(update) = self.bar_update_mut(page, tile) {
            update.bar_settle = None;
        }
    }

    fn hit(
        &self,
        location: (usize, usize),
        tile: &Tile,
        rect: PixelRect,
        screen: ScreenSize,
        point: (i32, i32),
    ) -> Option<Hit> {
        let (page, index) = location;
        let unit = f64::from(screen.w.min(screen.h)) / 600.0;
        let (w, h) = (f64::from(rect.w) / unit, f64::from(rect.h) / unit);
        let x = ((f64::from(point.0) - f64::from(rect.x)) / unit).floor() as i32;
        let y = ((f64::from(point.1) - f64::from(rect.y)) / unit).floor() as i32;
        match tile.render {
            Some(TileRender::Bar) => {
                let has_mute = tile
                    .streams
                    .as_ref()
                    .is_some_and(|streams| streams.contains_key("muted"));
                let layout = bar_layout(w as u16, h as u16, has_mute);
                match layout.zone_at(x, y, self.bar_is_fresh(page, index), tile.input)? {
                    "value" => {
                        let pad = f64::from(layout.track.x) * unit;
                        Some(Hit::Bar(BarDrag {
                            tile: index,
                            finger: None,
                            name: "value",
                            stream: "value",
                            scale: 1.0,
                            live: "value",
                            origin: point,
                            left: f64::from(rect.x) + pad,
                            width: f64::from(rect.w) - 2.0 * pad,
                        }))
                    }
                    "mute" => Some(Hit::Part(ControlPart::Mute)),
                    _ => None,
                }
            }
            Some(TileRender::NowPlaying) => {
                let state = match self.fresh(page, index, "state")? {
                    LiveValue::Number(value) => *value,
                    LiveValue::Series(values) => *values.last()?,
                    _ => return None,
                };
                let state = match state {
                    1.0 => 1,
                    2.0 => 2,
                    _ => return None,
                };
                // The same geometry the window draws, so a tap lands on the part under it.
                let layout = now_playing_layout_for(
                    w as u16,
                    h as u16,
                    super::tiles::style(tile),
                    super::tiles::now_playing_variant(tile).unwrap_or_default(),
                );
                // The Spotify sliders: volume 0 to 100, or a seek in ms across the track's
                // duration. Each draws, and takes a finger, only with its live value.
                if let Some((name, track)) = layout.slider_at(x, y, state) {
                    let (stream, live, scale) = if name == "volume" {
                        self.fresh(page, index, "volume")?;
                        ("volume", "volume", 100.0)
                    } else {
                        let duration = match self.fresh(page, index, "duration")? {
                            LiveValue::Number(ms) if *ms > 0.0 => *ms,
                            _ => return None,
                        };
                        ("progress", "duration", duration)
                    };
                    return Some(Hit::Bar(BarDrag {
                        tile: index,
                        finger: None,
                        name,
                        stream,
                        scale,
                        live,
                        origin: point,
                        left: f64::from(rect.x) + f64::from(track.x) * unit,
                        width: f64::from(track.w) * unit,
                    }));
                }
                let part = layout.part_at(x, y, state)?;
                // Volume steps and Like show, and answer, only with their live value.
                let needs = match part {
                    "volume_down" | "volume_up" => Some("volume"),
                    "like" => Some("liked"),
                    _ => None,
                };
                if let Some(id) = needs {
                    self.fresh(page, index, id)?;
                }
                Some(Hit::Part(ControlPart::NowPlaying(part)))
            }
            _ => None,
        }
    }

    pub fn expire(&mut self, online: bool) -> bool {
        let now = (self.clock)();
        let mut changed = false;
        for update in self
            .slots
            .iter_mut()
            .filter_map(|slot| slot.update.as_mut())
        {
            if !update.view.stale && (!online || now >= update.expires) {
                update.next_gap = update.next_gap.map(|next| next.min(now));
                update.view.stale = true;
                changed = true;
            }
            if update.view.stale {
                changed |= update.sample_gaps(now);
            }
            if update
                .bar_settle
                .as_ref()
                .is_some_and(|settle| update.view.stale || now >= settle.until)
            {
                update.bar_settle = None;
                changed = true;
            }
        }
        changed
    }

    fn accept(
        &mut self,
        set: &Wire<'_>,
        page: usize,
        tile: usize,
        value: LiveValue,
        render: Option<TileRender>,
    ) -> Result<bool, Refusal> {
        let slot = self
            .slots
            .iter_mut()
            .find(|slot| slot.page == page && slot.tile == tile && slot.id == set.stream)
            .ok_or(Refusal::Rule("memory"))?;
        let digest = digest(set.ttl_ms, &value);
        if let Some(last) = &slot.update {
            if set.n < last.n || (set.n == last.n && digest != last.digest) {
                return Err(Refusal::Rule("sequence"));
            }
            if set.n == last.n {
                return Ok(false);
            }
        }
        let now = (self.clock)();
        let elapsed = now.duration_since(self.session).as_millis() as u64;
        let window = elapsed / 1000;
        if slot.rate.count(window) >= HZ || self.rate.count(window) >= TOTAL_HZ {
            return Err(Refusal::Rate(1000 - elapsed % 1000));
        }
        slot.rate.record(window);
        self.rate.record(window);
        let (mut number_history, bar_settle) = slot.update.take().map_or_else(
            || (VecDeque::new(), None),
            |mut last| {
                last.sample_gaps(now);
                let settle = last
                    .bar_settle
                    .filter(|settle| !settle.confirmed_by(&value));
                (last.view.number_history, settle)
            },
        );
        let expires = now + Duration::from_millis(set.ttl_ms.into());
        let mut next_gap = None;
        if let LiveValue::Number(number) = value {
            if number_history.len() == SERIES as usize {
                number_history.pop_front();
            }
            number_history.push_back(Some(number));
            if render == Some(TileRender::Graph) {
                next_gap = Some(expires);
            }
        }
        slot.update = Some(Update {
            view: LiveStreamView {
                id: slot.id.clone(),
                value,
                stale: false,
                number_history,
                control: None,
                settled_level: None,
            },
            expires,
            next_gap,
            n: set.n,
            digest,
            bar_settle,
        });
        Ok(true)
    }
}

// ui_live.c hashes the typed value and TTL, so an identical retry succeeds without renewing it.
fn digest(ttl_ms: u32, value: &LiveValue) -> u32 {
    fn hash(seed: u32, bytes: &[u8]) -> u32 {
        bytes.iter().fold(seed, |current, byte| {
            (current ^ u32::from(*byte)).wrapping_mul(16_777_619)
        })
    }

    let (tag, count): (u8, u32) = match value {
        LiveValue::Number(_) => (0, 1),
        LiveValue::Series(samples) => (1, samples.len() as u32),
        LiveValue::Text(_) => (2, 0),
        LiveValue::Image(_) => (3, 0),
    };
    let seed = hash(
        hash(hash(2_166_136_261, &ttl_ms.to_le_bytes()), &[tag]),
        &count.to_le_bytes(),
    );
    match value {
        LiveValue::Number(n) => hash(seed, &n.to_le_bytes()),
        LiveValue::Series(samples) => samples
            .iter()
            .fold(seed, |current, n| hash(current, &n.to_le_bytes())),
        LiveValue::Text(text) => hash(seed, text.as_bytes()),
        LiveValue::Image(image) => image.as_ref().map_or_else(
            || hash(seed, &[0]),
            |id| hash(hash(seed, &[1]), id.as_bytes()),
        ),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire<'a> {
    #[serde(rename = "m")]
    _message: String,
    #[serde(borrow)]
    layout: std::borrow::Cow<'a, str>,
    #[serde(borrow)]
    page: std::borrow::Cow<'a, str>,
    #[serde(borrow)]
    tile: std::borrow::Cow<'a, str>,
    #[serde(borrow)]
    stream: std::borrow::Cow<'a, str>,
    n: u32,
    ttl_ms: u32,
    #[serde(rename = "type")]
    kind: StreamType,
    value: Value,
}

impl Wire<'_> {
    fn value(&self) -> Option<LiveValue> {
        Some(match self.kind {
            StreamType::Number => LiveValue::Number(self.value.as_f64()?),
            StreamType::Series => LiveValue::Series(
                self.value
                    .as_array()?
                    .iter()
                    .map(Value::as_f64)
                    .collect::<Option<_>>()?,
            ),
            StreamType::Text => LiveValue::Text(self.value.as_str()?.into()),
            StreamType::Image if self.value.is_null() => LiveValue::Image(None),
            StreamType::Image => LiveValue::Image(Some(self.value.as_str()?.into())),
        })
    }
}

enum Refusal {
    Fields,
    WireValue,
    Rule(&'static str),
    Rate(u64),
}

impl Refusal {
    fn reply(self) -> Value {
        match self {
            Self::Fields => json!({"ok":false,"reason":"args","error":"Invalid request fields"}),
            Self::WireValue => json!({"ok":false,"reason":"args","error":"Invalid live value"}),
            Self::Rule(reason) => json!({"ok":false,"reason":reason,"error":"Request refused"}),
            Self::Rate(retry_ms) => {
                json!({"ok":false,"reason":"rate","error":"Request refused","retry_ms":retry_ms})
            }
        }
    }
}

fn controls(text: &str) -> bool {
    text.bytes().any(|byte| byte < 32 || byte == 127)
}

fn check_fields(request: &Value) -> Result<(), Refusal> {
    for (key, value) in request.as_object().expect("a message has fields") {
        if controls(key)
            || value.as_str().is_some_and(controls)
            || (key != "value" && value.is_f64())
        {
            return Err(Refusal::Fields);
        }
    }
    Ok(())
}

fn check_value(value: &LiveValue, render: Option<TileRender>, stream: &str) -> Result<(), Refusal> {
    let in_range = |number: &f64| number.abs() <= VALUE_MAX;
    let reason = match value {
        LiveValue::Number(number)
            if !in_range(number)
                || (render == Some(TileRender::Bar)
                    && stream == "value"
                    && !(0.0..=1.0).contains(number)) =>
        {
            "args"
        }
        LiveValue::Series(samples) if samples.len() > SERIES as usize => "size",
        LiveValue::Series(samples) if samples.is_empty() || !samples.iter().all(in_range) => "args",
        LiveValue::Text(text) if text.len() > TEXT_BYTES as usize => "size",
        // #435 will also check and pin this Asset. Keep the reference for the cover renderer.
        LiveValue::Image(Some(reference))
            if !reference.strip_prefix("sha256:").is_some_and(|id| {
                id.len() == 64
                    && id
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            }) =>
        {
            "args"
        }
        _ => return Ok(()),
    };
    Err(Refusal::Rule(reason))
}

impl super::State {
    pub(super) fn live_hit(&self, index: usize, point: (i32, i32)) -> Option<Hit> {
        if !self.online() || !self.protocol.v2_selected() {
            return None;
        }
        let tile = self.page().1.get(index)?;
        let rect = self.view.borrow().tiles.get(index)?.rect;
        self.live
            .hit((self.pager.index(), index), tile, rect, self.screen, point)
    }

    pub(super) fn control_look(&self) -> Option<(usize, ControlLook)> {
        if let Some(bar) = &self.bar {
            return bar
                .finger
                .map(|level| (bar.tile, ControlLook::Bar(bar.name, level)));
        }
        let target = self.target?;
        match self.live_hit(target, self.pager.origin())? {
            Hit::Part(part) => Some((target, ControlLook::Part(part))),
            Hit::Bar(_) => None,
        }
    }

    pub(super) fn cancel_live_input(&mut self) {
        if let Some(bar) = self.bar.take() {
            self.live.cancel_bar_settle(self.pager.index(), bar.tile);
            self.pager.release();
        }
        self.input.cancel();
    }

    pub(super) fn queue_input(
        &mut self,
        index: usize,
        stream: &str,
        phase: InputPhase,
        value: f64,
    ) {
        let (page, tiles) = self.page();
        let Some(tile) = tiles.get(index) else {
            return;
        };
        let (page, tile) = (page.to_owned(), tile.id.clone());
        let t = self.uptime();
        self.input.put(page, tile, stream, phase, value, t);
        self.flush_input();
    }

    pub(super) fn flush_input(&mut self) {
        if self.online()
            && self.protocol.v2_selected()
            && let Some(event) = self.input.take((self.clock)())
        {
            self.emit(event);
        }
    }

    pub fn set_live(&mut self, bytes: &[u8], request: &Value) -> Value {
        let mut reply = self
            .apply_live(bytes, request)
            .unwrap_or_else(Refusal::reply);
        reply["m"] = json!(LiveSet::NAME);
        reply
    }

    fn apply_live(&mut self, bytes: &[u8], request: &Value) -> Result<Value, Refusal> {
        check_fields(request)?;
        let set: Wire<'_> = serde_json::from_slice(bytes).map_err(|_| Refusal::WireValue)?;
        let value = set.value().ok_or(Refusal::WireValue)?;
        if set.n == 0 || !(TTL_MIN_MS..=TTL_MAX_MS).contains(&set.ttl_ms) {
            return Err(Refusal::Rule("args"));
        }
        if set.layout != self.live.layout {
            return Err(Refusal::Rule("layout"));
        }
        let (page, entry) = self
            .layout()
            .pages
            .iter()
            .enumerate()
            .find(|(_, page)| page.id() == set.page)
            .ok_or(Refusal::Rule("page"))?;
        let Page::Grid { tiles, .. } = entry else {
            return Err(Refusal::Rule("tile"));
        };
        let (tile, entry) = tiles
            .iter()
            .enumerate()
            .find(|(_, tile)| tile.id == set.tile)
            .ok_or(Refusal::Rule("tile"))?;
        let kind = entry
            .streams
            .as_ref()
            .and_then(|streams| streams.get(set.stream.as_ref()))
            .ok_or(Refusal::Rule("stream"))?;
        if *kind != set.kind {
            return Err(Refusal::Rule("type"));
        }
        check_value(&value, entry.render, &set.stream)?;
        if self.live.accept(&set, page, tile, value, entry.render)? {
            self.publish_view();
        }
        Ok(json!({"ok":true,"n":set.n}))
    }
}

pub(super) const MESSAGE: &str = LiveSet::NAME;
