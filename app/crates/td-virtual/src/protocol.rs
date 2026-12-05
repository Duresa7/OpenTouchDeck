use std::{
    io::{self, ErrorKind},
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

use parking_lot::MutexGuard;
use serde::Deserialize;
use serde_json::{Value, json};
use td_core::{
    Body, Event, Frame, Item, Orientation, Role, frame::CHUNK_DATA_MAX, layout::UPLOAD_MAX,
};
use td_link::{
    AssetReason, Capabilities, FrameReader, FrameWriter, Outbound, READ_TICK, Received, SendWindow,
    xfer::{ICON_BYTES, LayoutState, crc32},
};

use crate::{Deck, State as DeckState, Stored, assets, parse_slot, slot, slot_name};

const LINK_TIMEOUT: Duration = Duration::from_secs(5);
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) struct Link {
    pub deck: Deck,
    pub input: Receiver<Frame>,
}

impl td_link::Carrier for Link {
    fn split(self: Box<Self>) -> io::Result<(Box<dyn FrameReader>, Box<dyn FrameWriter>)> {
        Ok((Box::new(Reader(self.input)), Box::new(Writer(self.deck))))
    }
}

struct Reader(Receiver<Frame>);

impl FrameReader for Reader {
    fn recv(&mut self) -> io::Result<Received> {
        match self.0.recv_timeout(READ_TICK) {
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
        if Instant::now() >= window.deadline() {
            return Err(ErrorKind::TimedOut.into());
        }
        DeckState::receive(&mut deck, frame);
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct State {
    last_rx: Option<Instant>,
    proto: u32,
    last_xfer: u8,
    transfer: Option<Transfer>,
}

impl State {
    pub fn online(&self) -> bool {
        self.proto != 0 && self.last_rx.is_some_and(|rx| rx.elapsed() < LINK_TIMEOUT)
    }

    fn peek_xfer(&self) -> u8 {
        self.last_xfer % u8::MAX + 1
    }

    fn next_xfer(&mut self) -> u8 {
        self.last_xfer = self.peek_xfer();
        self.last_xfer
    }

    pub(super) fn available_xfer(&self) -> Option<u8> {
        self.transfer.is_none().then(|| self.peek_xfer())
    }

    pub(super) fn start_asset(&mut self) {
        self.transfer = Some(Transfer::Asset {
            id: self.next_xfer(),
            next: 0,
            progress: Instant::now(),
        });
    }

    pub(super) fn finish_asset(&mut self, id: u8) -> bool {
        if matches!(self.transfer, Some(Transfer::Asset { id: open, .. }) if open == id) {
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
    Asset {
        id: u8,
        next: u16,
        progress: Instant,
    },
}

impl Transfer {
    fn expires(&self) -> Instant {
        match self {
            Transfer::Put(put) => put.progress + TRANSFER_TIMEOUT,
            Transfer::Get(get) => get.progress + TRANSFER_TIMEOUT,
            Transfer::Asset { progress, .. } => *progress + TRANSFER_TIMEOUT,
        }
    }
}

struct Put {
    id: u8,
    target: PutTarget,
    bytes: usize,
    crc32: u32,
    data: Vec<u8>,
    next: u16,
    progress: Instant,
}

enum PutTarget {
    Layout(Orientation),
    Icon(String),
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

pub(super) type Reply = Result<Value, (String, String)>;

fn refuse(reason: &str, message: impl Into<String>) -> Reply {
    Err((reason.into(), message.into()))
}

impl DeckState {
    fn receive(deck: &mut MutexGuard<'_, Self>, frame: &Frame) {
        if !deck.protocol.online() {
            deck.protocol.proto = 0;
            deck.reset_transfer();
            deck.target = None;
        }
        let now = Instant::now();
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
                let Ok(request) = serde_json::from_slice::<Value>(bytes) else {
                    return;
                };
                let Some(message) = request["m"].as_str() else {
                    return;
                };
                let mut report_page = false;
                let reply = match message {
                    "xfer.end" => Self::end(deck, &request, &mut report_page),
                    _ if message.starts_with("v2.asset.") && deck.protocol.proto == 2 => {
                        Self::asset_request(deck, message, &request)
                    }
                    _ => deck.request(message, &request, &mut report_page),
                };
                let ok = reply.is_ok();
                let mut fields = reply.unwrap_or_else(|(reason, error)| {
                    if reason.is_empty() {
                        json!({"error":error})
                    } else {
                        json!({"reason":reason,"error":error})
                    }
                });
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
                if let Some(Transfer::Asset { next, progress, .. }) = &mut deck.protocol.transfer {
                    if let Some(body @ Body::Ack { next: ack, .. }) =
                        assets.lock().store.chunk(*xfer, *idx, data)
                    {
                        if ack > *next {
                            *next = ack;
                            *progress = now;
                        }
                        deck.send(Frame {
                            role: Role::Response(seq),
                            body,
                        });
                    }
                    return;
                }
                let Some(Transfer::Put(put)) = &mut deck.protocol.transfer else {
                    return;
                };
                if *xfer != put.id {
                    return;
                }
                let left = put.bytes - put.data.len();
                if left != 0 && *idx == put.next && data.len() == left.min(CHUNK_DATA_MAX) {
                    put.data.extend_from_slice(data);
                    put.next += 1;
                    put.progress = now;
                }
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
            _ if message.starts_with("v2.") && self.protocol.proto != 2 => {
                refuse("not-negotiated", "Select protocol 2 first")
            }
            _ if message.starts_with("v2.") => refuse("unsupported", "Unsupported request"),
            _ => refuse("", "unknown message"),
        }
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
        self.target = None;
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
                layout_schemas: vec![1, 2],
                free_bytes: self.assets.lock().store.stat().free_bytes as u32,
                tile_kinds: vec!["static".into(), "gif".into()],
                asset_bytes: assets::MAX_BYTES,
                formats: assets::FORMATS
                    .into_iter()
                    .map(|format| format.name().into())
                    .collect(),
                image: assets::image_size(self.screen),
                gif_frames: assets::GIF_FRAMES,
                gif_pixels: assets::GIF_PIXELS,
                photo_bytes: 0,
                live_hz: 0,
                live_total_hz: 0,
                series: 0,
                text_bytes: 0,
                streams: 0,
                live_images: None,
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
        self.begin_buffered(PutTarget::Layout(args.orientation), args.bytes, args.crc32)
    }

    fn begin_icon(&mut self, request: &Value) -> Reply {
        let Some(id) = request["id"]
            .as_str()
            .filter(|id| assets::valid_icon_id(id))
        else {
            return refuse("args", "Invalid icon id");
        };
        let Some(crc) = request["crc32"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
        else {
            return refuse("args", "Invalid icon CRC");
        };
        if request["bytes"].as_u64() != Some(ICON_BYTES as u64) {
            return refuse("size", "Invalid icon size");
        }
        self.begin_buffered(PutTarget::Icon(id.into()), ICON_BYTES, crc)
    }

    fn begin_buffered(&mut self, target: PutTarget, bytes: usize, crc32: u32) -> Reply {
        if matches!(self.protocol.transfer, Some(Transfer::Asset { .. })) {
            return refuse("busy", "Another transfer is open");
        }
        self.reset_transfer();
        let id = self.protocol.next_xfer();
        self.protocol.transfer = Some(Transfer::Put(Put {
            id,
            target,
            bytes,
            crc32,
            data: Vec::with_capacity(bytes),
            next: 0,
            progress: Instant::now(),
        }));
        Ok(json!({"xfer":id}))
    }

    fn begin_get(&mut self, request: &Value) -> Reply {
        let Ok(orientation) = Orientation::deserialize(&request["orientation"]) else {
            return refuse("args", "Invalid orientation");
        };
        if matches!(self.protocol.transfer, Some(Transfer::Asset { .. })) {
            return refuse("busy", "Another transfer is open");
        }
        let Some((bytes, crc)) = self.slots[slot(orientation)]
            .as_ref()
            .map(|stored| (stored.bytes.len(), crc32(&stored.bytes)))
        else {
            return refuse(
                "",
                format!("no stored layout for {}", slot_name(orientation)),
            );
        };
        self.reset_transfer();
        let id = self.protocol.next_xfer();
        self.protocol.transfer = Some(Transfer::Get(Get {
            id,
            orientation,
            next: 0,
            progress: Instant::now(),
        }));
        Ok(json!({"xfer":id,"bytes":bytes,"crc32":crc}))
    }

    fn reset_transfer(&mut self) {
        self.protocol.transfer = None;
        self.assets.lock().store.abort_upload();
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
            Some(Transfer::Put(put)) => Some(put.id),
            Some(Transfer::Asset { id: open, .. }) if *open == id => {
                return refuse("transfer", "End an Asset with v2.asset.end");
            }
            _ => None,
        };
        if current != Some(id) {
            return refuse("transfer", "no transfer with that xfer");
        }
        let Some(Transfer::Put(put)) = deck.protocol.transfer.take() else {
            return Ok(json!({}));
        };
        if put.data.len() != put.bytes || crc32(&put.data) != put.crc32 {
            return refuse("crc", "Incomplete transfer or CRC mismatch");
        }
        let orientation = match put.target {
            PutTarget::Layout(orientation) => orientation,
            PutTarget::Icon(id) => {
                let assets = deck.assets.clone();
                if let Err(error) =
                    MutexGuard::unlocked(deck, || assets.lock().save_icon(id, put.data))
                {
                    return refuse("storage", error);
                }
                deck.view.send_modify(|_| {});
                return Ok(json!({}));
            }
        };
        let layout = match parse_slot(&put.data, orientation) {
            Ok(layout) => layout,
            Err(error) => return refuse("layout", error),
        };
        if layout.schema == 2 && deck.protocol.proto != 2 {
            return refuse("not-negotiated", "Select protocol 2 for a schema 2 Layout");
        }
        let admission = deck.assets.lock().check_layout(&layout);
        if let Err(reason) = admission {
            let message = if reason == AssetReason::Size {
                "Page exceeds the GIF Tile or pixel limit"
            } else {
                "Layout references an absent or incompatible Asset"
            };
            return refuse(reason.name(), message);
        }
        if let Some(dir) = &deck.storage {
            let path = dir.join(slot_name(orientation)).with_extension("json");
            // The writer still owns the transfer while the window reads and hits its old Layout.
            let saved =
                MutexGuard::unlocked(deck, || td_core::app_dirs::write_atomic(&path, &put.data));
            if saved.is_err() {
                return refuse("storage", "Could not save the Layout");
            }
        }
        deck.slots[slot(orientation)] = Some(Stored {
            bytes: put.data,
            layout,
        });
        if orientation == deck.orientation {
            deck.refresh();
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
