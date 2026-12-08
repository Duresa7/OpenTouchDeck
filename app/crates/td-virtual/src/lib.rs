//! The Virtual Device's screen, input and frame-level link.
mod assets;
mod idle;
mod keys;
mod live;
mod pages;
mod protocol;
mod tiles;

pub use tiles::{ModifierLook, Symbol, TileIcon};

pub use assets::gif_decode_limits;
pub use idle::{IdleView, Overlay, Photo};
pub use live::LiveStreamView;
pub use td_core::deck_idle::clock::{ClockLocale, ClockSettings, ClockText};

/// The clock conventions of this PC's locale: the 12 or 24-hour default and the date order.
pub fn system_clock_locale() -> ClockLocale {
    sys_locale::get_locale().map_or_else(ClockLocale::default, |tag| ClockLocale::from_tag(&tag))
}
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::Instant,
};
use td_core::{
    Event, Frame, InputPhase, KeyEngine, Layout, ModState, Orientation, Role,
    layout::{Action, GraphWarning, Page, Tile, TileRender},
    live::{PixelRect, ScreenSize, cell_rect},
};
use tokio::sync::watch;

const BUILTIN: &[u8] = include_bytes!("../../../../schema/examples/builtin.json");

/// Fit a physical display to the protocol's 4096-pixel ceiling.
pub fn screen_size(width: u32, height: u32) -> Option<ScreenSize> {
    if width == 0 || height == 0 {
        return None;
    }
    let (w, h) = td_host::monitors::report_screen(width, height);
    Some(ScreenSize {
        w: w as u16,
        h: h as u16,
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

#[derive(Debug, Clone, PartialEq)]
pub struct TileView {
    pub rect: PixelRect,
    pub label: String,
    pub render: Option<TileRender>,
    pub unit: Option<String>,
    pub warn: Option<GraphWarning>,
    pub style: Option<String>,
    /// The Now playing look's variant: `"spotify"` only when the Spotify Plugin feeds the Tile.
    pub variant: Option<String>,
    pub live: Vec<LiveStreamView>,
    pub asset: Option<String>,
    pub gif: bool,
    /// The label, or what the Tile does when it has none.
    pub name: String,
    pub icon: TileIcon,
    /// A finger is down on the Tile frame and has not left the slop radius.
    pub pressed: bool,
    pub modifier: ModifierLook,
    /// Launch, Open, Command and Widget Tiles fade while the Companion is offline.
    pub dim_when_offline: bool,
    /// A plain Widget Tile (no renderer) draws the built-in widget: its latest `widget.set`
    /// value, or the empty widget until one arrives. `None` for every other Tile.
    pub widget: Option<WidgetValue>,
}

/// The latest value of a Tile that uses the built-in widget.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct WidgetValue {
    pub value: String,
    pub caption: String,
    pub bar: f64,
    pub stale: bool,
}

impl Default for WidgetValue {
    /// The Firmware's empty widget: no value or caption, and no bar.
    fn default() -> Self {
        Self {
            value: String::new(),
            caption: String::new(),
            bar: -1.0,
            stale: false,
        }
    }
}

/// The Page on screen, its title and the pager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageView {
    pub index: usize,
    pub count: usize,
    /// Changes each time the deck applies a Layout.
    pub layout_generation: u32,
    pub title: String,
    /// A full-screen Layout draws no title and no pager.
    pub full_screen: bool,
    /// A new nonzero value nudges the Page. Its sign is the blocked swipe's direction.
    pub bounce: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct View {
    /// The Device name, for the window title.
    pub name: String,
    pub screen: ScreenSize,
    pub online: bool,
    pub page: PageView,
    /// Advances once per opening swipe. Compare with the preceding View for this Deck.
    pub controls: u32,
    pub tiles: Vec<TileView>,
    /// Modifier Tile states in HID bit order: Ctrl, Shift, Alt, Win.
    pub modifiers: [ModState; 4],
    pub overlay: Overlay,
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
        Self::open_with_clock(id, name, screen, storage, Instant::now)
    }

    /// Open with the host's monotonic clock for Live values and Page motion.
    pub fn open_with_clock(
        id: String,
        name: String,
        screen: ScreenSize,
        storage: Option<PathBuf>,
        clock: impl Fn() -> Instant + Send + Sync + 'static,
    ) -> io::Result<(Self, Box<dyn td_link::Carrier>)> {
        Self::open_with_idle(
            id,
            name,
            screen,
            storage,
            idle::Idle::default(),
            None,
            clock,
        )
    }

    /// Open a configured deck whose wire settings are durable in the app settings.
    pub fn open_configured(
        settings: &td_core::settings::VirtualDeviceSettings,
        dirs: td_core::app_dirs::Dirs,
        screen: ScreenSize,
        storage: PathBuf,
        initial_page: Option<&str>,
        clock: impl Fn() -> Instant + Send + Sync + 'static,
    ) -> io::Result<(Self, Box<dyn td_link::Carrier>)> {
        Self::open_with_idle(
            settings.id.clone(),
            settings.name.clone(),
            screen,
            Some(storage),
            idle::Idle::configured(settings, dirs),
            initial_page,
            clock,
        )
    }

    fn open_with_idle(
        id: String,
        name: String,
        screen: ScreenSize,
        storage: Option<PathBuf>,
        idle: idle::Idle,
        initial_page: Option<&str>,
        clock: impl Fn() -> Instant + Send + Sync + 'static,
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
        let builtin = builtin(orientation);
        let clock = Arc::new(clock);
        let live_clock = clock.clone();
        let mut live = live::Live::new(move || live_clock());
        if let Some(stored) = &slots[slot(orientation)] {
            live.bind(&stored.layout, Some(&stored.bytes));
        } else {
            live.bind(&builtin, None);
        }
        let (output, input) = mpsc::channel();
        let assets = Arc::new(Mutex::new(assets::Assets::open(
            storage.as_deref(),
            screen,
        )?));
        let mut state = State {
            id,
            name: name.clone(),
            screen,
            orientation,
            storage,
            slots,
            builtin,
            live,
            widgets: Default::default(),
            view: watch::Sender::new(Arc::new(View {
                name,
                screen,
                online: false,
                page: PageView {
                    index: 0,
                    count: 0,
                    layout_generation: 0,
                    title: String::new(),
                    full_screen: false,
                    bounce: 0,
                },
                controls: 0,
                tiles: Vec::new(),
                modifiers: [ModState::Off; 4],
                overlay: idle.view(),
            })),
            idle,
            target: None,
            bar: None,
            input: live::InputMailbox::default(),
            pager: pages::Pager::new(pages::Config::for_screen(screen), 1),
            edge_swipe: true,
            edge_swipe_offset: 0,
            controls: 0,
            layout_generation: 0,
            clock,
            slide_until: None,
            bounce: 0,
            seq: 0,
            keys: KeyEngine::new(),
            started: Instant::now(),
            protocol: protocol::State::default(),
            assets,
            output: Some(output),
        };
        state.show_layout_at(initial_page);
        let deck = Self(Arc::new(Connection {
            state: Mutex::new(state),
            sending: Mutex::new(()),
        }));
        Ok((deck.clone(), Box::new(protocol::Link { deck, input })))
    }

    /// The snapshot shares its allocation until on-screen content changes.
    pub fn view(&self) -> Arc<View> {
        let mut state = self.0.state.lock();
        state.expire_live();
        state.view.borrow().clone()
    }

    /// Returns the last `widget.set` value accepted for a Tile in the active Layout.
    pub fn widget_value(&self, tile: &str) -> Option<WidgetValue> {
        let state = self.0.state.lock();
        state.widgets[slot(state.orientation)].get(tile).cloned()
    }

    /// The id of the Page currently on screen.
    pub fn page_id(&self) -> String {
        self.0.state.lock().page().0.to_owned()
    }

    /// Starts at the current view and receives the latest snapshot when it changes.
    pub fn subscribe_view(&self) -> watch::Receiver<Arc<View>> {
        self.0.state.lock().view.subscribe()
    }

    /// Applies the Companion's saved screensaver clock. The Firmware protocol never carries it.
    /// Subscribers to the View are woken so the renderer reads [`Deck::clock_settings`] again.
    pub fn set_clock_settings(&self, clock: ClockSettings) {
        self.0.state.lock().set_clock_settings(clock);
    }

    /// Takes a new Device name. The next hello reports it and the View carries it.
    pub fn set_name(&self, name: &str) {
        let mut state = self.0.state.lock();
        state.name = name.into();
        state.publish_view();
    }

    /// The Device name it reports.
    pub fn name(&self) -> String {
        self.0.state.lock().name.clone()
    }

    /// The screensaver clock's face, font and colour, to draw with [`IdleView::Clock`].
    pub fn clock_settings(&self) -> ClockSettings {
        self.0.state.lock().idle.clock_settings()
    }

    /// Applies the Companion's saved sleep timeout without going through the Firmware protocol.
    pub fn set_sleep_after(&self, seconds: u32) {
        self.0.state.lock().set_sleep_after(seconds);
    }

    /// Enables or disables the top-edge swipe for subsequent presses. Enabled by default.
    pub fn set_edge_swipe(&self, enabled: bool) {
        self.0.state.lock().edge_swipe = enabled;
    }

    /// Moves the band's start down by this many design pixels on the 600 px short-side scale.
    /// The default is zero, and the first 12 design pixels of the band take priority over bars.
    pub fn set_edge_swipe_offset(&self, design_px: u16) {
        self.0.state.lock().edge_swipe_offset = design_px;
    }

    /// Returns shared encoded bytes for a `sha256:` Asset or a legacy `file:` icon.
    pub fn asset(&self, reference: &str) -> Option<Arc<[u8]>> {
        let assets = self.0.state.lock().assets.clone();
        assets.lock().get(reference)
    }

    pub fn pointer_down(&self, x: i32, y: i32) {
        let mut state = self.0.state.lock();
        if state.bar.is_some() {
            state.cancel_live_input();
        }
        state.expire_live();
        let now = (state.clock)();
        let caught = state.slide_until.take().is_some_and(|until| now < until);
        if !state.begin_touch() {
            state.pager.release();
            state.publish_view();
            return;
        }
        let start = if state.edge_swipe {
            pages::edge_swipe_start(
                state.screen,
                state.layout().full_screen,
                state.edge_swipe_offset,
                y,
            )
        } else {
            pages::EdgeSwipeStart::Outside
        };
        state.target = if caught { None } else { state.hit(x, y) };
        if start != pages::EdgeSwipeStart::Reserved
            && let Some(tile) = state.target
            && let Some(live::Hit::Bar(bar)) = state.live_hit(tile, (x, y))
        {
            state.bar = Some(bar);
            state.target = None;
        }
        let edge_swipe = start != pages::EdgeSwipeStart::Outside && state.bar.is_none();
        state.pager.press(x, y, edge_swipe);
        state.publish_view();
    }

    /// Updates the captured bar drag, the Page swipe or the swipe to open controls.
    pub fn pointer_move(&self, x: i32, y: i32) {
        let mut state = self.0.state.lock();
        if state.bar.is_some() {
            state.expire_live();
        }
        let slop = state.pager.slop();
        if let Some(bar) = &mut state.bar {
            if let Some(value) = bar.move_to(x, y, slop) {
                let (tile, moves) = (bar.tile, bar.is_bar());
                if moves {
                    state.queue_input(tile, "value", InputPhase::Move, value);
                }
                state.publish_view();
            }
            return;
        }
        state.pointer_move(x, y, true);
    }

    pub fn pointer_cancel(&self) {
        let mut state = self.0.state.lock();
        state.end_touch();
        state.pager.release();
        state.target = None;
        state.cancel_live_input();
        state.publish_view();
    }

    pub fn pointer_up(&self, x: i32, y: i32) {
        let mut state = self.0.state.lock();
        state.end_touch();
        state.expire_live();
        if let Some(bar) = state.bar.take() {
            state.pager.release();
            if let Some(value) = bar.release() {
                if bar.is_bar() {
                    let page = state.pager.index();
                    state.live.settle_bar(page, bar.tile, value);
                }
                state.queue_input(bar.tile, bar.stream, InputPhase::End, value);
            }
            state.publish_view();
            return;
        }
        // The lift point counts as the last move, so a drag whose moves were missed is no tap.
        state.pointer_move(x, y, false);
        let tap = state.pager.release();
        let Some(target) = state.target.take() else {
            return;
        };
        state.publish_view();
        if !tap || state.hit(x, y) != Some(target) {
            return;
        }
        if let Some(live::Hit::Part(part)) = state.live_hit(target, state.pager.origin()) {
            state.emit_press(target, Some(part.name()));
            return;
        }
        let (_, tiles) = state.page();
        let tile = &tiles[target];
        let online = state.online();
        if dim_when_offline(&tile.action) && !online {
            return;
        }
        match &tile.action {
            Action::Page { page } => {
                let page = page.clone();
                state.goto(&page);
            }
            action @ (Action::Key { .. } | Action::Mod { .. } | Action::Consumer { .. }) => {
                let action = action.clone();
                state.press_key(&action);
            }
            Action::Launch { .. } | Action::Open { .. } | Action::Command { .. } => {
                state.emit_press(target, None);
            }
            _ => {}
        }
    }

    /// Ends the link and disables input from any remaining window handles.
    pub fn disconnect(&self) {
        let _sending = self.0.sending.lock();
        let mut state = self.0.state.lock();
        state.target = None;
        state.keys.clear_modifiers();
        state.cancel_live_input();
        state.output = None;
        state.pager.release();
        state.expire_live();
        state.publish_view();
        state.sync_idle();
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

fn dim_when_offline(action: &Action) -> bool {
    matches!(
        action,
        Action::Launch { .. }
            | Action::Open { .. }
            | Action::Command { .. }
            | Action::Widget { .. }
    )
}

struct State {
    id: String,
    name: String,
    screen: ScreenSize,
    orientation: Orientation,
    storage: Option<PathBuf>,
    slots: [Option<Stored>; 2],
    builtin: Layout,
    live: live::Live,
    /// `widget.set` values, one map per orientation's Layout slot, so a Layout never shows
    /// values that belong to the other orientation's.
    widgets: [HashMap<String, WidgetValue>; 2],
    view: watch::Sender<Arc<View>>,
    idle: idle::Idle,
    target: Option<usize>,
    bar: Option<live::BarDrag>,
    input: live::InputMailbox,
    pager: pages::Pager,
    edge_swipe: bool,
    edge_swipe_offset: u16,
    controls: u32,
    layout_generation: u32,
    clock: Arc<dyn Fn() -> Instant + Send + Sync>,
    slide_until: Option<Instant>,
    bounce: i32,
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

    fn emit_press(&mut self, index: usize, part: Option<&str>) {
        if !self.online() {
            return;
        }
        let (page, tiles) = self.page();
        let Some(tile) = tiles.get(index) else {
            return;
        };
        let kind = match &tile.action {
            Action::Key { .. } => "key",
            Action::Mod { .. } => "mod",
            Action::Consumer { .. } => "consumer",
            Action::Page { .. } => "page",
            Action::None => "none",
            Action::Launch { .. } => "launch",
            Action::Open { .. } => "open",
            Action::Command { .. } => "command",
            Action::Widget { .. } => "widget",
        };
        let seq = self.seq.wrapping_add(1);
        let event = Event::Press {
            page: page.into(),
            tile: tile.id.clone(),
            kind: kind.into(),
            part: part.map(str::to_owned),
            seq,
            t: self.uptime(),
        };
        self.seq = seq;
        self.emit(event);
    }

    /// Shows a new Layout from its first Page, as the Firmware's pager starts on Page 0.
    fn show_layout(&mut self) {
        self.show_layout_at(None);
    }

    fn show_layout_at(&mut self, page_id: Option<&str>) {
        self.target = None;
        self.cancel_live_input();
        self.slide_until = None;
        self.bounce = 0;
        self.layout_generation = self.layout_generation.wrapping_add(1);
        let config = pages::Config::for_screen(self.screen);
        self.pager = pages::Pager::new(config, self.layout().pages.len());
        if let Some(index) =
            page_id.and_then(|id| self.layout().pages.iter().position(|page| page.id() == id))
        {
            self.pager.goto(index);
        }
        self.publish_view();
    }

    fn online(&self) -> bool {
        self.output.is_some() && self.protocol.online()
    }

    fn expire_live(&mut self) {
        let online = self.online();
        let changed = self.live.expire(online);
        // Layout and protocol resets cancel separately when they clear the live values.
        // A drag ends when the live value it adjusts goes stale.
        let stale = self.bar.as_ref().is_some_and(|bar| {
            let page = self.pager.index();
            !self.live.stream_is_fresh(page, bar.tile, bar.live)
        });
        if changed && stale {
            self.cancel_live_input();
        }
        if changed || self.view.borrow().online != online {
            self.publish_view();
        }
    }

    fn pointer_move(&mut self, x: i32, y: i32, allow_controls: bool) {
        let moved = self.pager.move_to(x, y);
        if allow_controls && moved.controls {
            self.pager.release();
            self.target = None;
            self.controls = self.controls.wrapping_add(1);
            self.publish_view();
        } else if moved.changed.is_some() {
            self.page_changed();
        } else if moved.blocked != 0 {
            self.target = None;
            self.slide_until = Some((self.clock)() + pages::MOTION_DURATION);
            let sequence = self.bounce.abs().checked_add(1).unwrap_or(1);
            self.bounce = moved.blocked * sequence;
            self.publish_view();
        } else if moved.press != pages::Press::Tap && self.target.take().is_some() {
            self.publish_view();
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

    /// Every Page change reaches the Companion as a page event (ADR 0008).
    fn page_changed(&mut self) {
        self.target = None;
        self.slide_until = Some((self.clock)() + pages::MOTION_DURATION);
        self.keys.clear_one_shot();
        self.publish_view();
        if self.protocol.reports_pages() {
            self.emit(Event::Page {
                page: self.page().0.into(),
            });
        }
    }

    fn publish_view(&self) {
        let layout = self.layout();
        let index = self.pager.index();
        let control = self.control_look();
        let assets = self.assets.lock();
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
                    render: tile.render,
                    unit: tile.unit.clone(),
                    warn: tile.warn,
                    style: tile.style.clone(),
                    variant: tiles::now_playing_variant(tile).map(str::to_owned),
                    live: self.live.views(
                        index,
                        position,
                        control
                            .filter(|(tile, _)| *tile == position)
                            .map(|(_, look)| look),
                    ),
                    asset: tile.asset.clone().or_else(|| {
                        tile.icon
                            .as_ref()
                            .filter(|icon| icon.starts_with("file:") && assets.get(icon).is_some())
                            .cloned()
                    }),
                    gif: tile.render == Some(TileRender::Gif),
                    name: tiles::accessible_name(tile),
                    icon: TileIcon::of(tile),
                    pressed: self.target == Some(position) && control.is_none(),
                    modifier: self.modifier_look(&tile.action),
                    dim_when_offline: dim_when_offline(&tile.action),
                    widget: (tile.render.is_none() && matches!(tile.action, Action::Widget { .. }))
                        .then(|| {
                            self.widgets[slot(self.orientation)]
                                .get(&tile.id)
                                .cloned()
                                .unwrap_or_default()
                        }),
                })
                .collect(),
            Page::Dashboard { .. } => Vec::new(),
        };
        drop(assets);
        let (Page::Grid { title, .. } | Page::Dashboard { title, .. }) = &layout.pages[index];
        let view = View {
            name: self.name.clone(),
            screen: self.screen,
            online: self.online(),
            page: PageView {
                index,
                count: layout.pages.len(),
                layout_generation: self.layout_generation,
                title: title.clone(),
                full_screen: layout.full_screen,
                bounce: self.bounce,
            },
            controls: self.controls,
            tiles,
            modifiers: self.modifiers(),
            overlay: self.idle.view(),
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
        if !self.protocol.online() {
            return;
        }
        if let Some(output) = &self.output {
            let _ = output.send(Frame::message(
                Role::Event,
                serde_json::to_vec(&event).expect("events serialize"),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::screen_size;

    #[test]
    fn screen_size_rounds_like_the_monitor_report() {
        let size = screen_size(5000, 3000).unwrap();
        assert_eq!((size.w, size.h), (4096, 2458));
    }
}
