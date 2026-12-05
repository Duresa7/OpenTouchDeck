use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::{Value, json};
use td_core::{
    Layout,
    layout::{Page, StreamType, TileRender},
    live::{LiveValue, VALUE_MAX},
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

#[derive(Debug, Clone, PartialEq)]
pub struct LiveStreamView {
    pub id: String,
    pub value: LiveValue,
    pub stale: bool,
    // The Firmware keeps a rolling series even when the stream receives individual numbers.
    number_history: VecDeque<f64>,
}

impl LiveStreamView {
    pub fn samples(&self) -> impl Iterator<Item = f64> + '_ {
        let series = match &self.value {
            LiveValue::Series(values) => values.as_slice(),
            _ => &[],
        };
        self.number_history.iter().chain(series).copied()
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
    arrived: Instant,
    ttl_ms: u32,
    n: u32,
    digest: u32,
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

    pub fn views(&self, page: usize, tile: usize) -> Vec<LiveStreamView> {
        self.slots
            .iter()
            .filter(|slot| slot.page == page && slot.tile == tile)
            .filter_map(|slot| slot.update.as_ref().map(|update| update.view.clone()))
            .collect()
    }

    pub fn expire(&mut self, online: bool) -> bool {
        let now = (self.clock)();
        let mut changed = false;
        for update in self
            .slots
            .iter_mut()
            .filter_map(|slot| slot.update.as_mut())
        {
            if !update.view.stale
                && (!online
                    || now.duration_since(update.arrived)
                        >= Duration::from_millis(update.ttl_ms.into()))
            {
                update.view.stale = true;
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
        let mut number_history = slot
            .update
            .take()
            .map_or_else(VecDeque::new, |last| last.view.number_history);
        if let LiveValue::Number(number) = value {
            if number_history.len() == SERIES as usize {
                number_history.pop_front();
            }
            number_history.push_back(number);
        }
        slot.update = Some(Update {
            view: LiveStreamView {
                id: slot.id.clone(),
                value,
                stale: false,
                number_history,
            },
            arrived: now,
            ttl_ms: set.ttl_ms,
            n: set.n,
            digest,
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
        if self.live.accept(&set, page, tile, value)? {
            self.publish_view();
        }
        Ok(json!({"ok":true,"n":set.n}))
    }
}

pub(super) const MESSAGE: &str = LiveSet::NAME;
