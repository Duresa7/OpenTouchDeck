//! The Virtual Device's screen, input and frame-level link.
mod pages;
mod protocol;
mod tiles;

pub use tiles::{ModifierLook, Symbol, TileIcon};

use parking_lot::Mutex;
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::Instant,
};
use td_core::{
    Event, Frame, Layout, Orientation, Role,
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
    /// The label, or what the Tile does when it has none.
    pub name: String,
    pub icon: TileIcon,
    /// A finger is down on this Tile and has not left the slop radius.
    pub pressed: bool,
    pub modifier: ModifierLook,
}

/// The Page on screen, its title and the pager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageView {
    pub index: usize,
    pub count: usize,
    pub title: String,
    /// A full-screen Layout draws no title and no pager.
    pub full_screen: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct View {
    pub screen: ScreenSize,
    pub page: PageView,
    pub tiles: Vec<TileView>,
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
                page: PageView {
                    index: 0,
                    count: 0,
                    title: String::new(),
                    full_screen: false,
                },
                tiles: Vec::new(),
            })),
            target: None,
            pager: pages::Pager::new(pages::Config::for_screen(screen), 1),
            seq: 0,
            started: Instant::now(),
            protocol: protocol::State::default(),
            output: Some(output),
        };
        state.show_layout();
        let deck = Self(Arc::new(Connection {
            state: Mutex::new(state),
            sending: Mutex::new(()),
        }));
        Ok((deck.clone(), Box::new(protocol::Link { deck, input })))
    }

    /// The snapshot shares its allocation until the on-screen Layout changes.
    pub fn view(&self) -> Arc<View> {
        self.0.state.lock().view.borrow().clone()
    }

    /// Starts at the current view and receives the latest snapshot when it changes.
    pub fn subscribe_view(&self) -> watch::Receiver<Arc<View>> {
        self.0.state.lock().view.subscribe()
    }

    pub fn pointer_down(&self, x: i32, y: i32) {
        let mut state = self.0.state.lock();
        state.pager.press(x, y);
        state.target = state.hit(x, y);
        state.refresh();
    }

    /// A finger that leaves the slop radius presses nothing; one that travels the swipe
    /// distance sideways changes the Page at once, as the Firmware's pager does.
    pub fn pointer_move(&self, x: i32, y: i32) {
        self.0.state.lock().pointer_move(x, y);
    }

    pub fn pointer_cancel(&self) {
        let mut state = self.0.state.lock();
        state.pager.release();
        state.target = None;
        state.refresh();
    }

    pub fn pointer_up(&self, x: i32, y: i32) {
        let mut state = self.0.state.lock();
        // The lift point counts as the last move, so a drag whose moves were missed is no tap.
        state.pointer_move(x, y);
        let tap = state.pager.release();
        let Some(target) = state.target.take() else {
            return;
        };
        state.refresh();
        if !tap || state.hit(x, y) != Some(target) {
            return;
        }
        let (page, tiles) = state.page();
        let tile = &tiles[target];
        let kind = match &tile.action {
            Action::Page { page } => {
                let page = page.clone();
                state.goto(&page);
                return;
            }
            _ if !state.protocol.online() => return,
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
    pager: pages::Pager,
    seq: u32,
    started: Instant,
    protocol: protocol::State,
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
        match &self.layout().pages[self.pager.index()] {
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

    /// Shows a new Layout from its first Page, as the Firmware's pager starts on Page 0.
    fn show_layout(&mut self) {
        self.target = None;
        let config = pages::Config::for_screen(self.screen);
        self.pager = pages::Pager::new(config, self.layout().pages.len());
        self.refresh();
    }

    fn pointer_move(&mut self, x: i32, y: i32) {
        let moved = self.pager.move_to(x, y);
        if moved.press != pages::Press::Tap && self.target.take().is_some() {
            self.refresh();
        }
        if moved.changed.is_some() {
            self.page_changed();
        }
    }

    /// A Page Tile's jump. Nothing happens for an unknown Page or the one on screen.
    fn goto(&mut self, page: &str) {
        let Some(index) = self.layout().pages.iter().position(|p| p.id() == page) else {
            return;
        };
        if index != self.pager.index() && self.pager.goto(index) {
            self.page_changed();
        }
    }

    /// Every Page change reaches the Companion as `v2.page` (ADR 0008).
    fn page_changed(&mut self) {
        self.target = None;
        self.refresh();
        if self.protocol.reports_pages() {
            self.emit(Event::Page {
                page: self.page().0.into(),
            });
        }
    }

    fn refresh(&mut self) {
        let layout = self.layout();
        let index = self.pager.index();
        let tiles = match &layout.pages[index] {
            Page::Grid {
                rows, cols, tiles, ..
            } => tiles
                .iter()
                .enumerate()
                .map(|(position, tile)| TileView {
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
                    name: tiles::accessible_name(tile),
                    icon: TileIcon::of(tile),
                    pressed: self.target == Some(position),
                    modifier: ModifierLook::Off,
                })
                .collect(),
            Page::Dashboard { .. } => Vec::new(),
        };
        let (Page::Grid { title, .. } | Page::Dashboard { title, .. }) = &layout.pages[index];
        let view = View {
            screen: self.screen,
            page: PageView {
                index,
                count: layout.pages.len(),
                title: title.clone(),
                full_screen: layout.full_screen,
            },
            tiles,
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
