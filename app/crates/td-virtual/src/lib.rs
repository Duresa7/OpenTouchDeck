//! The Virtual Device's screen, input and frame-level link.
mod assets;
mod keys;
mod protocol;

pub use assets::gif_decode_limits;

use parking_lot::Mutex;
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::Instant,
};
use td_core::{
    Event, Frame, KeyEngine, Layout, ModState, Orientation, Role,
    layout::{Action, Page, Tile},
    live::{PixelRect, ScreenSize, cell_rect},
};
use tokio::sync::watch;

const BUILTIN: &[u8] = include_bytes!("../../../../schema/examples/builtin.json");

/// Fit a physical display to the protocol's 4096-pixel ceiling.
pub fn screen_size(width: u32, height: u32) -> Option<ScreenSize> {
    if width == 0 || height == 0 {
        return None;
    }
    let divisor = u64::from(width.max(height).max(4096));
    let fit = |side| (u64::from(side) * 4096 / divisor).max(1) as u16;
    Some(ScreenSize {
        w: fit(width),
        h: fit(height),
    })
}

/// The Layout slot currently displayed at this resolution.
pub fn orientation(width: u32, height: u32) -> Orientation {
    if width >= height {
        Orientation::Landscape
    } else {
        Orientation::Portrait
    }
}

pub fn builtin(orientation: Orientation) -> Layout {
    let mut layout = Layout::parse(BUILTIN).expect("the built-in Layout is valid");
    layout.orientation = orientation;
    layout
}

fn slot(orientation: Orientation) -> usize {
    match orientation {
        Orientation::Landscape => 0,
        Orientation::Portrait => 1,
    }
}

fn slot_name(orientation: Orientation) -> &'static str {
    match orientation {
        Orientation::Landscape => "landscape",
        Orientation::Portrait => "portrait",
    }
}

/// Removes the saved Layout slots of a disconnected deck.
pub fn remove_saved_layouts(storage: &Path) -> io::Result<()> {
    for orientation in [Orientation::Landscape, Orientation::Portrait] {
        let path = storage.join(slot_name(orientation)).with_extension("json");
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    assets::remove_saved(storage)?;
    match fs::remove_dir(storage) {
        Ok(()) => Ok(()),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
            ) =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct TileView {
    pub rect: PixelRect,
    pub label: String,
    pub asset: Option<String>,
    pub gif: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct View {
    pub screen: ScreenSize,
    pub tiles: Vec<TileView>,
    /// Modifier Tile states in HID bit order: Ctrl, Shift, Alt, Win.
    pub modifiers: [ModState; 4],
}

/// A display host's handle to the deck. A new display connection has its own carrier.
#[derive(Clone)]
pub struct Deck(Arc<Connection>);

struct Connection {
    state: Mutex<State>,
    // Disconnect waits for an in-flight Layout write before the next link can open its slots.
    sending: Mutex<()>,
}

impl Deck {
    /// Load existing slots, then open the Device end of a new in-memory link.
    /// The storage directory, if given, belongs to this identity.
    pub fn open(
        id: String,
        name: String,
        screen: ScreenSize,
        storage: Option<PathBuf>,
    ) -> io::Result<(Self, Box<dyn td_link::Carrier>)> {
        let orientation = orientation(u32::from(screen.w), u32::from(screen.h));
        let mut slots = [None, None];
        if let Some(dir) = &storage {
            for side in [Orientation::Landscape, Orientation::Portrait] {
                match fs::read(dir.join(slot_name(side)).with_extension("json")) {
                    Ok(bytes) => {
                        let layout = parse_slot(&bytes, side).map_err(io::Error::other)?;
                        slots[slot(side)] = Some(Stored { bytes, layout });
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
        }
        let (output, input) = mpsc::channel();
        let assets = Arc::new(Mutex::new(assets::Assets::open(
            storage.as_deref(),
            screen,
        )?));
        let mut state = State {
            id,
            name,
            screen,
            orientation,
            storage,
            slots,
            builtin: builtin(orientation),
            view: watch::Sender::new(Arc::new(View {
                screen,
                tiles: Vec::new(),
                modifiers: [ModState::Off; 4],
            })),
            target: None,
            seq: 0,
            keys: KeyEngine::new(),
            started: Instant::now(),
            protocol: protocol::State::default(),
            assets,
            output: Some(output),
        };
        state.refresh();
        let deck = Self(Arc::new(Connection {
            state: Mutex::new(state),
            sending: Mutex::new(()),
        }));
        Ok((deck.clone(), Box::new(protocol::Link { deck, input })))
    }

    /// The snapshot shares its allocation until the screen view changes.
    pub fn view(&self) -> Arc<View> {
        self.0.state.lock().view.borrow().clone()
    }

    /// Starts at the current view and receives the latest snapshot when it changes.
    pub fn subscribe_view(&self) -> watch::Receiver<Arc<View>> {
        self.0.state.lock().view.subscribe()
    }

    /// Returns shared encoded bytes for a `sha256:` Asset or a legacy `file:` icon.
    pub fn asset(&self, reference: &str) -> Option<Arc<[u8]>> {
        let assets = self.0.state.lock().assets.clone();
        assets.lock().get(reference)
    }

    pub fn pointer_down(&self, x: i32, y: i32) {
        let mut state = self.0.state.lock();
        state.target = state.hit(x, y);
    }

    pub fn pointer_cancel(&self) {
        self.0.state.lock().target = None;
    }

    pub fn pointer_up(&self, x: i32, y: i32) {
        let mut state = self.0.state.lock();
        let Some(target) = state.target.take() else {
            return;
        };
        if state.hit(x, y) != Some(target) || state.output.is_none() || !state.protocol.online() {
            return;
        }
        let (page, tiles) = state.page();
        let tile = &tiles[target];
        let action = &tile.action;
        let kind = match action {
            Action::Key { .. } | Action::Mod { .. } | Action::Consumer { .. } => {
                let action = action.clone();
                state.press_key(&action);
                return;
            }
            Action::Launch { .. } => "launch",
            Action::Open { .. } => "open",
            Action::Command { .. } => "command",
            _ => return,
        };
        let seq = state.seq.wrapping_add(1);
        let event = Event::Press {
            page: page.into(),
            tile: tile.id.clone(),
            kind: kind.into(),
            part: None,
            seq,
            t: state.uptime(),
        };
        state.seq = seq;
        state.emit(event);
    }

    /// Ends the link and disables input from any remaining window handles.
    pub fn disconnect(&self) {
        let _sending = self.0.sending.lock();
        let mut state = self.0.state.lock();
        state.target = None;
        state.output = None;
        state.assets.lock().store.abort_upload();
    }
}

struct Stored {
    bytes: Vec<u8>,
    layout: Layout,
}

fn parse_slot(bytes: &[u8], orientation: Orientation) -> Result<Layout, String> {
    let layout = Layout::parse(bytes).map_err(|errors| format!("invalid layout: {}", errors[0]))?;
    if layout.orientation != orientation {
        return Err("layout orientation does not match its storage slot".into());
    }
    Ok(layout)
}

struct State {
    id: String,
    name: String,
    screen: ScreenSize,
    orientation: Orientation,
    storage: Option<PathBuf>,
    slots: [Option<Stored>; 2],
    builtin: Layout,
    view: watch::Sender<Arc<View>>,
    target: Option<usize>,
    seq: u32,
    keys: KeyEngine,
    started: Instant,
    protocol: protocol::State,
    assets: Arc<Mutex<assets::Assets>>,
    output: Option<mpsc::Sender<Frame>>,
}

impl State {
    fn active(&self) -> Option<&Stored> {
        self.slots[slot(self.orientation)].as_ref()
    }

    fn layout(&self) -> &Layout {
        self.active().map_or(&self.builtin, |stored| &stored.layout)
    }

    fn page(&self) -> (&str, &[Tile]) {
        match &self.layout().pages[0] {
            Page::Grid { id, tiles, .. } => (id, tiles),
            Page::Dashboard { id, .. } => (id, &[]),
        }
    }

    fn hit(&self, x: i32, y: i32) -> Option<usize> {
        self.view
            .borrow()
            .tiles
            .iter()
            .position(|tile| tile.rect.contains(x, y))
    }

    fn refresh(&mut self) {
        self.target = None;
        let layout = self.layout();
        let tiles = match &layout.pages[0] {
            Page::Grid {
                rows, cols, tiles, ..
            } => tiles
                .iter()
                .map(|tile| TileView {
                    rect: cell_rect(
                        self.screen,
                        layout.full_screen,
                        [*rows, *cols],
                        [tile.row, tile.col, tile.row_span, tile.col_span],
                    )
                    .unwrap_or(PixelRect {
                        x: 0,
                        y: 0,
                        w: 0,
                        h: 0,
                    }),
                    label: tile.label.clone(),
                    asset: tile.asset.clone().or_else(|| {
                        tile.icon
                            .as_ref()
                            .filter(|icon| icon.starts_with("file:"))
                            .cloned()
                    }),
                    gif: tile.render == Some(td_core::layout::TileRender::Gif),
                })
                .collect(),
            Page::Dashboard { .. } => Vec::new(),
        };
        let view = View {
            screen: self.screen,
            tiles,
            modifiers: self.modifiers(),
        };
        self.view.send_if_modified(|current| {
            if **current == view {
                return false;
            }
            *current = Arc::new(view);
            true
        });
    }

    fn uptime(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn emit(&self, event: Event) {
        if let Some(output) = &self.output {
            let _ = output.send(Frame::message(
                Role::Event,
                serde_json::to_vec(&event).expect("events serialize"),
            ));
        }
    }
}
