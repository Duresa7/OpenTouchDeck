mod photo;

use std::{
    io::{self, ErrorKind},
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

use parking_lot::MutexGuard;
use serde::Deserialize;
use serde_json::{Value, json};
use td_core::{
    Body, Event, Frame, Item, Orientation, Role,
    frame::CHUNK_DATA_MAX,
    layout::{Action, Page, UPLOAD_MAX},
};
use td_link::{
    AssetReason, Capabilities, FrameReader, FrameWriter, Outbound, READ_TICK, Received, SendWindow,
    photo::PHOTO_BYTES_MAX,
    xfer::{ICON_BYTES, LayoutState, crc32},
};

use crate::{
    Deck, State as DeckState, Stored, WidgetValue, assets, live, parse_slot, slot, slot_name,
};

// firmware/components/td_ui_core/include/ui_widget_state.h
const WIDGET_VALUE_BYTES: usize = 24;
const WIDGET_CAPTION_BYTES: usize = 16;

fn widget_text(input: &str, bytes: usize) -> String {
    let input = input.split('\0').next().unwrap_or_default();
    let mut end = input.len().min(bytes);
    while !input.is_char_boundary(end) {
        end -= 1;
    }
    input[..end].into()
}

const LINK_TIMEOUT: Duration = Duration::from_secs(5);
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) struct Link {
    pub deck: Deck,
    pub input: Receiver<Frame>,
}

impl td_link::Carrier for Link {
    fn split(self: Box<Self>) -> io::Result<(Box<dyn FrameReader>, Box<dyn FrameWriter>)> {
        let reader = Reader {
            input: self.input,
            connection: std::sync::Arc::downgrade(&self.deck.0),
        };
        Ok((Box::new(reader), Box::new(Writer(self.deck))))
    }
}

struct Reader {
    input: Receiver<Frame>,
    connection: std::sync::Weak<crate::Connection>,
}

impl FrameReader for Reader {
    fn recv(&mut self) -> io::Result<Received> {
        let received = self.input.recv_timeout(READ_TICK);
        // The link already has a periodic read deadline, even when nothing is sent.
        if let Some(connection) = self.connection.upgrade()
            && let Some(mut deck) = connection.state.try_lock()
        {
            deck.sync_idle();
            deck.expire_live();
            deck.flush_input();
        }
        match received {
            Ok(frame) => Ok(Received::Items(vec![Item::Frame(frame)])),
            Err(RecvTimeoutError::Timeout) => Ok(Received::Items(Vec::new())),
            Err(RecvTimeoutError::Disconnected) => Ok(Received::Ended),
        }
    }
}

struct Writer(Deck);

impl Drop for Writer {
    fn drop(&mut self) {
        self.0.disconnect();
    }
}

impl FrameWriter for Writer {
    fn send(&mut self, out: Outbound<'_>, window: &SendWindow<'_>) -> io::Result<()> {
        let Outbound::Frame(frame) = out else {
            return Err(io::Error::new(
                ErrorKind::Unsupported,
                "this carrier has no console",
            ));
        };
        if !window.is_open() {
            return Err(ErrorKind::BrokenPipe.into());
        }
        let connection = &self.0.0;
        let _sending = connection
            .sending
            .try_lock_until(window.deadline())
            .ok_or(ErrorKind::TimedOut)?;
        let mut deck = connection
            .state
            .try_lock_until(window.deadline())
            .ok_or(ErrorKind::TimedOut)?;
        if !window.is_open() || deck.output.is_none() {
            return Err(ErrorKind::BrokenPipe.into());
        }
        let now = Instant::now();
        if now >= window.deadline() {
            return Err(ErrorKind::TimedOut.into());
        }
        DeckState::receive(&mut deck, frame, now);
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct State {
    last_rx: Option<Instant>,
    proto: u32,
    last_xfer: u8,
    transfer: Option<Transfer>,
    photo_end: Option<(u8, Reply)>,
}

impl State {
    pub fn online(&self) -> bool {
        self.proto != 0 && self.last_rx.is_some_and(|rx| rx.elapsed() < LINK_TIMEOUT)
    }

    pub fn reports_pages(&self) -> bool {
        self.v2_selected()
    }

    pub(super) fn v2_selected(&self) -> bool {
        self.proto == 2
    }

    fn next_xfer(&mut self) -> u8 {
        self.last_xfer = self.peek_xfer();
        self.last_xfer
    }

    fn peek_xfer(&self) -> u8 {
        self.last_xfer % u8::MAX + 1
    }

    pub(super) fn available_xfer(&self) -> Option<u8> {
        self.transfer.is_none().then(|| self.peek_xfer())
    }

    pub(super) fn finish_asset(&mut self, id: u8) -> bool {
        if matches!(self.transfer, Some(Transfer::Put(Put { id: open, target: PutTarget::Asset, .. })) if open == id)
        {
            self.transfer = None;
            true
        } else {
            false
        }
    }
}

enum Transfer {
    Put(Put),
    Get(Get),
}

impl Transfer {
    fn expires(&self) -> Instant {
        match self {
            Transfer::Put(put) => put.progress + TRANSFER_TIMEOUT,
            Transfer::Get(get) => get.progress + TRANSFER_TIMEOUT,
        }
    }
}

struct Put {
    id: u8,
    target: PutTarget,
    bytes: usize,
    data: Vec<u8>,
    next: u16,
    progress: Instant,
}

pub(super) enum PutTarget {
    Layout {
        orientation: Orientation,
        crc32: u32,
    },
    Photo {
        sha256: String,
        entry: u64,
    },
    Icon {
        id: String,
        crc32: u32,
    },
    Asset,
}

struct Get {
    id: u8,
    orientation: Orientation,
    next: u16,
    progress: Instant,
}

#[derive(Deserialize)]
struct PutArgs {
    orientation: Orientation,
    bytes: usize,
    crc32: u32,
}

pub(crate) type Reply = Result<Value, Value>;

pub(crate) fn refuse(reason: &str, message: impl Into<String>) -> Reply {
    let mut fields = json!({"error":message.into()});
    if !reason.is_empty() {
        fields["reason"] = json!(reason);
    }
    Err(fields)
}

fn hex4(bytes: &[u8]) -> Option<u16> {
    bytes.iter().try_fold(0u16, |value, byte| {
        (*byte as char)
            .to_digit(16)
            .map(|digit| value * 16 + digit as u16)
    })
}

fn recovered_message(bytes: &[u8]) -> Option<String> {
    let mut recovered = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let unit = if bytes[at] == b'\\' && bytes.get(at + 1) == Some(&b'u') {
            bytes.get(at + 2..at + 6).and_then(hex4)
        } else {
            None
        };
        if matches!(unit, Some(0xd800..=0xdfff)) {
            recovered.extend_from_slice(b"\\ufffd");
            at += 6;
        } else {
            recovered.push(bytes[at]);
            at += 1;
        }
    }
    let request: Value = serde_json::from_slice(&recovered).ok()?;
    request.get("m")?.as_str().map(str::to_owned)
}

impl DeckState {
    fn receive(deck: &mut MutexGuard<'_, Self>, frame: &Frame, now: Instant) {
        deck.sync_idle();
        if !deck.protocol.online() {
            deck.protocol.proto = 0;
            deck.reset_transfer();
            deck.target = None;
            deck.cancel_live_input();
        }
        if deck
            .protocol
            .transfer
            .as_ref()
            .is_some_and(|transfer| transfer.expires() <= now)
        {
            deck.reset_transfer();
        }
        deck.protocol.last_rx = Some(now);
        match (frame.role, &frame.body) {
            (Role::Request(seq), Body::Message(bytes)) => {
                let request = match serde_json::from_slice::<Value>(bytes) {
                    Ok(request) => request,
                    Err(_) => {
                        let Some(message) = recovered_message(bytes) else {
                            return;
                        };
                        if !(message.starts_with("v2.")
                            || message.starts_with("wifi.")
                            || message == "hello")
                        {
                            return;
                        }
                        let echo: String = message.chars().take(64).collect();
                        let fields = json!({
                            "m":echo,
                            "ok":false,
                            "reason":"args",
                            "error":"Invalid request fields",
                        });
                        deck.send(Frame::message(
                            Role::Response(seq),
                            serde_json::to_vec(&fields).expect("replies serialize"),
                        ));
                        return;
                    }
                };
                let Some(message) = request["m"].as_str() else {
                    return;
                };
                if message == live::MESSAGE && deck.protocol.proto == 2 {
                    deck.expire_live();
                    let fields = deck.set_live(bytes, &request);
                    deck.send(Frame::message(
                        Role::Response(seq),
                        serde_json::to_vec(&fields).expect("replies serialize"),
                    ));
                    return;
                }
                let mut report_page = false;
                let reply = match message {
                    "xfer.end" => Self::end(deck, &request, &mut report_page),
                    "settings.get" | "settings.put" => {
                        Self::settings_request(deck, message, &request)
                    }
                    "v2.idle.get" | "v2.idle.set" | "v2.clock.set" if deck.protocol.proto == 2 => {
                        Self::settings_request(deck, message, &request)
                    }
                    "v2.photo.put" if deck.protocol.proto == 2 => deck.begin_photo(&request),
                    "v2.photo.end" if deck.protocol.proto == 2 => Self::end_photo(deck, &request),
                    _ if message.starts_with("v2.asset.") && deck.protocol.proto == 2 => {
                        Self::asset_request(deck, message, &request)
                    }
                    _ => deck.request(message, &request, &mut report_page),
                };
                let ok = reply.is_ok();
                let mut fields = reply.unwrap_or_else(|fields| fields);
                fields["m"] = json!(message);
                fields["ok"] = json!(ok);
                deck.send(Frame::message(
                    Role::Response(seq),
                    serde_json::to_vec(&fields).expect("replies serialize"),
                ));
                if report_page && deck.protocol.proto == 2 {
                    deck.emit(Event::Page {
                        page: deck.page().0.into(),
                    });
                }
                if ok && message == "layout.get" {
                    deck.send_chunk();
                }
            }
            (Role::Request(seq), Body::Chunk { xfer, idx, data }) => {
                let assets = deck.assets.clone();
                let Some(Transfer::Put(put)) = &mut deck.protocol.transfer else {
                    return;
                };
                if *xfer != put.id {
                    return;
                }
                if matches!(put.target, PutTarget::Asset) {
                    if let Some(body) = assets.lock().store.chunk(*xfer, *idx, data) {
                        put.progress = now;
                        deck.send(Frame {
                            role: Role::Response(seq),
                            body,
                        });
                    }
                    return;
                }
                let left = put.bytes - put.data.len();
                if left != 0 && *idx == put.next && data.len() == left.min(CHUNK_DATA_MAX) {
                    put.data.extend_from_slice(data);
                    put.next += 1;
                }
                put.progress = now;
                let next = put.next;
                deck.send(Frame {
                    role: Role::Response(seq),
                    body: Body::Ack { xfer: *xfer, next },
                });
            }
            (Role::Response(seq), Body::Ack { xfer, next }) => {
                let Some(Transfer::Get(get)) = &mut deck.protocol.transfer else {
                    return;
                };
                if *xfer == get.id && seq == chunk_seq(get.next) && *next == get.next + 1 {
                    get.next = *next;
                    get.progress = now;
                    deck.send_chunk();
                }
            }
            _ => {}
        }
    }

    fn request(&mut self, message: &str, request: &Value, report_page: &mut bool) -> Reply {
        match message {
            "hello" => self.hello(request, report_page),
            "ping" => Ok(json!({"t":self.uptime(),"n":request["n"]})),
            "layout.put" => self.begin_put(request),
            "layout.get" => self.begin_get(request),
            "icon.list" => Ok(self.assets.lock().list_icons(request)),
            "icon.put" => self.begin_icon(request),
            "widget.set" => self.set_widget(request),
            _ if message.starts_with("v2.") && self.protocol.proto != 2 => {
                refuse("not-negotiated", "Select protocol 2 first")
            }
            _ if message.starts_with("v2.") => refuse("unsupported", "Unsupported request"),
            _ => refuse("", "unknown message"),
        }
    }

    fn set_widget(&mut self, request: &Value) -> Reply {
        #[derive(Deserialize)]
        struct Set<'a> {
            tile: &'a str,
            #[serde(default)]
            value: &'a str,
            #[serde(default)]
            caption: &'a str,
            bar: Option<f64>,
            #[serde(default)]
            stale: bool,
        }

        let Ok(set) = Set::deserialize(request) else {
            return refuse("args", "Invalid widget fields");
        };
        let bound = self.layout().pages.iter().any(|page| {
            matches!(page, Page::Grid { tiles, .. } if tiles.iter().any(|tile|
                tile.id == set.tile && tile.render.is_none()
                    && matches!(tile.action, Action::Widget { .. })))
        });
        if !bound {
            return refuse("", "unknown tile");
        }
        let bar = set
            .bar
            .filter(|bar| *bar >= 0.0)
            .map_or(-1.0, |bar| (bar.min(1.0) * 1000.0).round() / 1000.0);
        let widget = WidgetValue {
            value: widget_text(set.value, WIDGET_VALUE_BYTES),
            caption: widget_text(set.caption, WIDGET_CAPTION_BYTES),
            bar,
            stale: set.stale,
        };
        let mut reply = json!(widget);
        reply["tile"] = json!(set.tile);
        let active = slot(self.orientation);
        self.widgets[active].insert(set.tile.into(), widget);
        self.publish_view();
        Ok(reply)
    }

    fn hello(&mut self, request: &Value, report_page: &mut bool) -> Reply {
        let fields = request.as_object().expect("the message has a name");
        if fields.keys().any(|key| key != "m" && key != "proto") {
            return refuse("args", "Invalid protocol selector");
        }
        let proto = match fields.get("proto") {
            None => 1,
            Some(value) if value == 1 => 1,
            Some(value) if value == 2 => 2,
            Some(value) if value.is_i64() || value.is_u64() => {
                return refuse("unsupported", "Unsupported protocol");
            }
            Some(_) => return refuse("args", "Invalid protocol selector"),
        };
        self.protocol.proto = proto;
        self.reset_transfer();
        self.protocol.photo_end = None;
        self.target = None;
        self.cancel_live_input();
        self.pager.release();
        self.live.select();
        self.sync_idle();
        self.publish_view();
        let mut reply = json!({
            "product":"touchdeck", "proto":proto, "protocols":[1,2],
            "version":env!("CARGO_PKG_VERSION"), "elf_sha256":"",
            "running":"virtual", "sinks":["link"], "recovery":false,
            "layout":self.source(),
        });
        if proto == 2 {
            *report_page = true;
            let screen = [u32::from(self.screen.w), u32::from(self.screen.h)];
            reply["id"] = json!(self.id);
            reply["name"] = json!(self.name);
            reply["caps"] = json!(Capabilities {
                anim: Some(assets::animation()),
                ble_hid: None,
                screen,
                grid: [8, 8],
                pages: 8,
                tiles: 64,
                layout_bytes: UPLOAD_MAX as u32,
                layout_schemas: vec![1, 2, 3, 4],
                free_bytes: u32::try_from(self.assets.lock().store.stat().free_bytes)
                    .unwrap_or(u32::MAX),
                tile_kinds: [
                    "static",
                    "gif",
                    "graph",
                    "bar",
                    "now-playing",
                    "meter",
                    "photo-frame",
                    "clock"
                ]
                .map(str::to_owned)
                .to_vec(),
                asset_bytes: assets::MAX_BYTES,
                formats: assets::FORMATS
                    .into_iter()
                    .map(|format| format.name().into())
                    .collect(),
                image: assets::image_size(self.screen),
                gif_frames: assets::GIF_FRAMES,
                gif_pixels: assets::GIF_PIXELS,
                photo_bytes: PHOTO_BYTES_MAX as u32,
                live_hz: live::HZ,
                live_total_hz: live::TOTAL_HZ,
                series: live::SERIES,
                text_bytes: live::TEXT_BYTES,
                streams: live::TILE_STREAMS,
                live_images: Some(live::IMAGES),
                wifi: None,
            });
        }
        Ok(reply)
    }

    fn begin_put(&mut self, request: &Value) -> Reply {
        let Ok(args) = PutArgs::deserialize(request) else {
            return refuse("args", "Invalid layout.put arguments");
        };
        if !(1..=UPLOAD_MAX).contains(&args.bytes) {
            return refuse("size", "Invalid Layout size");
        }
        let id = self.begin_upload(
            args.bytes,
            PutTarget::Layout {
                orientation: args.orientation,
                crc32: args.crc32,
            },
        );
        Ok(json!({"xfer":id}))
    }

    fn begin_icon(&mut self, request: &Value) -> Reply {
        let Some(id) = request["id"]
            .as_str()
            .filter(|id| assets::valid_icon_id(id))
        else {
            return refuse("args", "Invalid icon id");
        };
        let Some(crc32) = request["crc32"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
        else {
            return refuse("args", "Invalid icon CRC");
        };
        if request["bytes"].as_u64() != Some(ICON_BYTES as u64) {
            return refuse("size", "Invalid icon size");
        }
        let xfer = self.begin_upload(
            ICON_BYTES,
            PutTarget::Icon {
                id: id.into(),
                crc32,
            },
        );
        Ok(json!({"xfer":xfer}))
    }

    pub(super) fn begin_upload(&mut self, bytes: usize, target: PutTarget) -> u8 {
        if matches!(target, PutTarget::Asset) {
            // AssetStore cleared its replay when it reserved this upload.
            self.protocol.photo_end = None;
        } else {
            self.clear_end_replays();
        }
        let id = self.protocol.next_xfer();
        self.protocol.transfer = Some(Transfer::Put(Put {
            id,
            target,
            bytes,
            data: Vec::with_capacity(bytes),
            next: 0,
            progress: Instant::now(),
        }));
        id
    }

    fn reset_transfer(&mut self) {
        if matches!(
            self.protocol.transfer.take(),
            Some(Transfer::Put(Put {
                target: PutTarget::Asset,
                ..
            }))
        ) {
            self.assets.lock().store.abort_upload();
        }
    }

    fn clear_end_replays(&mut self) {
        self.protocol.photo_end = None;
        self.assets.lock().store.bulk_opened();
    }

    fn begin_get(&mut self, request: &Value) -> Reply {
        let Ok(orientation) = Orientation::deserialize(&request["orientation"]) else {
            return refuse("args", "Invalid orientation");
        };
        let Some(stored) = &self.slots[slot(orientation)] else {
            return refuse(
                "",
                format!("no stored layout for {}", slot_name(orientation)),
            );
        };
        let (bytes, crc32) = (stored.bytes.len(), crc32(&stored.bytes));
        self.clear_end_replays();
        let id = self.protocol.next_xfer();
        self.protocol.transfer = Some(Transfer::Get(Get {
            id,
            orientation,
            next: 0,
            progress: Instant::now(),
        }));
        Ok(json!({"xfer":id,"bytes":bytes,"crc32":crc32}))
    }

    fn end(deck: &mut MutexGuard<'_, Self>, request: &Value, report_page: &mut bool) -> Reply {
        let Some(id) = request["xfer"]
            .as_u64()
            .and_then(|id| u8::try_from(id).ok())
        else {
            return refuse("args", "Missing transfer id");
        };
        let current = match &deck.protocol.transfer {
            Some(Transfer::Get(get)) => Some(get.id),
            Some(Transfer::Put(Put {
                id,
                target: PutTarget::Layout { .. } | PutTarget::Icon { .. },
                ..
            })) => Some(*id),
            Some(Transfer::Put(Put {
                id: open,
                target: PutTarget::Asset,
                ..
            })) if *open == id => {
                return refuse("transfer", "End an Asset with v2.asset.end");
            }
            _ => None,
        };
        if current != Some(id) {
            return refuse("transfer", "no transfer with that xfer");
        }
        let Some(Transfer::Put(Put {
            target,
            data,
            bytes,
            ..
        })) = deck.protocol.transfer.take()
        else {
            return Ok(json!({}));
        };
        let (orientation, expected_crc) = match target {
            PutTarget::Layout { orientation, crc32 } => (orientation, crc32),
            PutTarget::Icon {
                id,
                crc32: expected_crc,
            } => {
                if data.len() != bytes || crc32(&data) != expected_crc {
                    return refuse("crc", "Incomplete transfer or CRC mismatch");
                }
                let assets = deck.assets.clone();
                if let Err(error) = MutexGuard::unlocked(deck, || assets.lock().save_icon(id, data))
                {
                    return refuse("storage", error);
                }
                deck.publish_view();
                return Ok(json!({}));
            }
            PutTarget::Photo { .. } | PutTarget::Asset => unreachable!("matched a v1 upload"),
        };
        if data.len() != bytes || crc32(&data) != expected_crc {
            return refuse("crc", "incomplete Layout or crc32 mismatch");
        }
        let layout = match parse_slot(&data, orientation) {
            Ok(layout) => layout,
            Err(error) => return refuse("layout", error),
        };
        if layout.schema >= 2 && deck.protocol.proto != 2 {
            return refuse(
                "not-negotiated",
                format!("Select protocol 2 for a schema {} Layout", layout.schema),
            );
        }
        let admission = deck.assets.lock().check_layout(&layout);
        if let Err(reason) = admission {
            // Matches the Firmware: only the animation budget carries a reason.
            return if reason == AssetReason::Size {
                refuse(
                    "size",
                    "This Page has too many animations. Remove an animated Tile.",
                )
            } else {
                refuse("", "Layout references an absent or incompatible Asset")
            };
        }
        if let Some(dir) = &deck.storage {
            let path = dir.join(slot_name(orientation)).with_extension("json");
            // The writer still owns the transfer while the window reads and hits its old Layout.
            let saved =
                MutexGuard::unlocked(deck, || td_core::app_dirs::write_atomic(&path, &data));
            if saved.is_err() {
                return refuse("storage", "Could not save the Layout");
            }
        }
        // The values belong to the Tiles of the Layout this one replaces, as the Firmware
        // clears its widget table when it rebuilds the deck.
        deck.widgets[slot(orientation)].clear();
        if orientation == deck.orientation {
            deck.live.bind(&layout, Some(&data));
        }
        deck.slots[slot(orientation)] = Some(Stored {
            bytes: data,
            layout,
        });
        if orientation == deck.orientation {
            deck.show_layout();
            *report_page = true;
        }
        Ok(json!(deck.layout_state()))
    }

    fn source(&self) -> &'static str {
        if self.active().is_some() {
            "storage"
        } else {
            "builtin"
        }
    }

    fn layout_state(&self) -> LayoutState {
        let layout = self.layout();
        LayoutState {
            source: self.source().into(),
            name: layout.name.clone(),
            orientation: layout.orientation,
            pages: layout.pages.len() as u32,
            tiles: layout
                .pages
                .iter()
                .map(|page| match page {
                    td_core::layout::Page::Grid { tiles, .. } => tiles.len() as u32,
                    _ => 0,
                })
                .sum(),
            icons_loaded: Some(0),
            icons_missing: Some(0),
            bytes: self.active().map(|stored| stored.bytes.len() as u32),
            load_ms: None,
            error: None,
        }
    }

    fn send_chunk(&self) {
        let Some(Transfer::Get(get)) = &self.protocol.transfer else {
            return;
        };
        let Some(stored) = &self.slots[slot(get.orientation)] else {
            return;
        };
        let offset = usize::from(get.next) * CHUNK_DATA_MAX;
        if offset < stored.bytes.len() {
            let end = (offset + CHUNK_DATA_MAX).min(stored.bytes.len());
            self.send(Frame {
                role: Role::Request(chunk_seq(get.next)),
                body: Body::Chunk {
                    xfer: get.id,
                    idx: get.next,
                    data: stored.bytes[offset..end].to_vec(),
                },
            });
        }
    }

    fn send(&self, frame: Frame) {
        if let Some(output) = &self.output {
            let _ = output.send(frame);
        }
    }
}

fn chunk_seq(index: u16) -> u8 {
    (index % u16::from(u8::MAX)) as u8 + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_asset_chunk_refreshes_the_upload_deadline() {
        let (deck, _carrier) = Deck::open(
            "020000000001".into(),
            "Desk".into(),
            td_core::live::ScreenSize { w: 800, h: 480 },
            None,
        )
        .unwrap();
        let mut deck = deck.0.state.lock();
        let start = Instant::now();
        deck.protocol.proto = 2;
        deck.protocol.last_rx = Some(start);
        DeckState::asset_request(
            &mut deck,
            "v2.asset.put",
            &json!({
                "id": "0".repeat(64), "bytes": 2 * CHUNK_DATA_MAX, "format": "tdi1"
            }),
        )
        .unwrap();
        let chunk = Frame {
            role: Role::Request(1),
            body: Body::Chunk {
                xfer: deck.protocol.last_xfer,
                idx: 0,
                data: vec![0; CHUNK_DATA_MAX],
            },
        };
        DeckState::receive(&mut deck, &chunk, start);
        let duplicate_at = start + TRANSFER_TIMEOUT / 2;
        DeckState::receive(&mut deck, &chunk, duplicate_at);
        assert_eq!(
            deck.protocol.transfer.as_ref().unwrap().expires(),
            duplicate_at + TRANSFER_TIMEOUT
        );
    }
}
