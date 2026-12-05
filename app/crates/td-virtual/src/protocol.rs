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
    Body, Event, Frame, Item, Orientation, Role, frame::CHUNK_DATA_MAX, layout::UPLOAD_MAX,
};
use td_link::{
    Capabilities, FrameReader, FrameWriter, Outbound, READ_TICK, Received, SendWindow,
    photo::PHOTO_BYTES_MAX,
    xfer::{LayoutState, crc32},
};

use crate::{Deck, State as DeckState, Stored, live, parse_slot, slot, slot_name};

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
    photo_end: Option<(u8, Reply)>,
}

impl State {
    pub fn online(&self) -> bool {
        self.proto != 0 && self.last_rx.is_some_and(|rx| rx.elapsed() < LINK_TIMEOUT)
    }

    fn next_xfer(&mut self) -> u8 {
        self.last_xfer = self.last_xfer % u8::MAX + 1;
        self.last_xfer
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

enum PutTarget {
    Layout {
        orientation: Orientation,
        crc32: u32,
    },
    Photo {
        sha256: String,
        entry: u64,
    },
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

pub(crate) fn refuse(reason: &'static str, message: impl Into<String>) -> Reply {
    let mut fields = json!({"error":message.into()});
    if !reason.is_empty() {
        fields["reason"] = json!(reason);
    }
    Err(fields)
}

impl DeckState {
    fn receive(deck: &mut MutexGuard<'_, Self>, frame: &Frame) {
        deck.sync_idle();
        if !deck.protocol.online() {
            deck.protocol.proto = 0;
            deck.protocol.transfer = None;
            deck.target = None;
        }
        let now = Instant::now();
        if deck
            .protocol
            .transfer
            .as_ref()
            .is_some_and(|transfer| transfer.expires() <= now)
        {
            deck.protocol.transfer = None;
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
                if message == live::MESSAGE && deck.protocol.proto == 2 {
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
        self.protocol.transfer = None;
        self.protocol.photo_end = None;
        self.target = None;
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
                anim: None,
                ble_hid: None,
                screen,
                grid: [8, 8],
                pages: 8,
                tiles: 64,
                layout_bytes: UPLOAD_MAX as u32,
                layout_schemas: vec![1, 2],
                free_bytes: 0,
                tile_kinds: [
                    "static",
                    "graph",
                    "bar",
                    "now-playing",
                    "photo-frame",
                    "clock"
                ]
                .map(str::to_owned)
                .to_vec(),
                asset_bytes: 1,
                formats: vec!["tdi1".into()],
                image: [0, 0],
                gif_frames: 0,
                gif_pixels: 0,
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
        self.begin_upload(
            args.bytes,
            PutTarget::Layout {
                orientation: args.orientation,
                crc32: args.crc32,
            },
        )
    }

    fn begin_upload(&mut self, bytes: usize, target: PutTarget) -> Reply {
        if matches!(target, PutTarget::Photo { .. }) {
            if self.protocol.transfer.is_some() {
                return refuse("busy", "Another transfer is open");
            }
        } else {
            self.replace_transfer();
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
        Ok(json!({"xfer":id}))
    }

    /// Closes any open transfer, as the Firmware's buffered Layout transfers do.
    fn replace_transfer(&mut self) {
        self.protocol.transfer = None;
        self.protocol.photo_end = None;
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
        self.replace_transfer();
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
                target: PutTarget::Layout { .. },
                ..
            })) => Some(*id),
            _ => None,
        };
        if current != Some(id) {
            return refuse("transfer", "no transfer with that xfer");
        }
        let Some(Transfer::Put(Put {
            target:
                PutTarget::Layout {
                    orientation,
                    crc32: expected_crc,
                },
            data,
            bytes,
            ..
        })) = deck.protocol.transfer.take()
        else {
            return Ok(json!({}));
        };
        if data.len() != bytes || crc32(&data) != expected_crc {
            return refuse("crc", "incomplete Layout or crc32 mismatch");
        }
        let layout = match parse_slot(&data, orientation) {
            Ok(layout) => layout,
            Err(error) => return refuse("layout", error),
        };
        if layout.schema == 2 && deck.protocol.proto != 2 {
            return refuse("not-negotiated", "Select protocol 2 for a schema 2 Layout");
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
        if orientation == deck.orientation {
            deck.live.bind(&layout, Some(&data));
        }
        deck.slots[slot(orientation)] = Some(Stored {
            bytes: data,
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
