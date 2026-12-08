use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};

use slint::{Image, Model, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode, VecModel};
use td_core::{layout::TileRender, live::LiveValue};
use td_host::deck_assets::{GifPlayer, Rgba8Image, decode_gif, decode_tdi1};
use td_virtual::{Deck, TileView, View};
use tokio::{
    runtime::Handle,
    sync::watch,
    task::{AbortHandle, Id, JoinSet},
};

use crate::VirtualWindow;

#[cfg(test)]
mod tests;

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// Decoded bytes the cache may hold in all, current and previous Page together. Only the
/// previous Page's entries are evicted to stay under it; the current Page is always kept.
const CACHE_BYTES: usize = 32 * 1024 * 1024;

/// How long after a track change a Now playing Tile waits for the new track's cover, showing the
/// skeleton. After it, a Tile still without one shows the placeholder, and a cover that matches
/// the previous track's (another track from the same album) shows.
const COVER_WAIT: Duration = Duration::from_secs(4);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Source {
    reference: String,
    gif: bool,
}

enum Decoded {
    Still(Pixels),
    Gif {
        frames: Vec<Pixels>,
        player: GifPlayer,
    },
}

fn decode(source: &Source, bytes: &[u8]) -> Option<Decoded> {
    if source.gif {
        let gif = match decode_gif(bytes, td_virtual::gif_decode_limits()) {
            Ok(gif) => gif,
            Err(error) => {
                // The Tile then shows its label, as the Firmware does; say why in the log.
                eprintln!(
                    "Virtual Device: couldn't play GIF {}: {error}",
                    source.reference
                );
                return None;
            }
        };
        return Some(Decoded::Gif {
            frames: gif
                .frames()
                .iter()
                .map(|frame| pixels(&frame.image))
                .collect(),
            player: GifPlayer::new(&gif),
        });
    }
    let image = if bytes.starts_with(b"TDI1") {
        decode_tdi1(bytes).ok()?
    } else {
        image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)
            .ok()?
            .into_rgba8()
    };
    Some(Decoded::Still(pixels(&image)))
}

fn pixels(image: &Rgba8Image) -> Pixels {
    Pixels::clone_from_slice(image.as_raw(), image.width(), image.height())
}

enum Loaded {
    Missing,
    Present(Option<Decoded>),
}

impl Source {
    fn load(&self, deck: &Deck) -> Loaded {
        match deck.asset(&self.reference) {
            Some(bytes) => Loaded::Present(decode(self, &bytes)),
            None => Loaded::Missing,
        }
    }
}

#[derive(Default)]
struct DecodeJobs {
    tasks: JoinSet<Loaded>,
    sources: HashMap<Id, (Source, AbortHandle)>,
}

impl DecodeJobs {
    #[cfg_attr(
        not(windows),
        allow(
            dead_code,
            reason = "only the Windows Virtual Device window uses it; tests use the rest"
        )
    )]
    fn abort_hidden(&self, visible: &HashSet<Source>) {
        for (source, task) in self.sources.values() {
            if !visible.contains(source) {
                // A blocking decode that already started counts toward the cap until joined.
                task.abort();
            }
        }
    }

    fn queue(
        &mut self,
        runtime: &Handle,
        pending: &mut HashSet<Source>,
        load: &(impl Fn(&Source) -> Loaded + Clone + Send + 'static),
    ) {
        pending.retain(|source| {
            if self.tasks.len() >= 3 || self.sources.values().any(|(running, _)| running == source)
            {
                // Retry a missing Asset if the view changed during its lookup.
                return true;
            }
            let load = load.clone();
            let lookup = source.clone();
            let task = self.tasks.spawn_blocking_on(move || load(&lookup), runtime);
            self.sources.insert(task.id(), (source.clone(), task));
            false
        });
    }

    async fn next(&mut self) -> Option<(Source, Option<Decoded>)> {
        let (id, loaded) = match self.tasks.join_next_with_id().await? {
            Ok(done) => done,
            Err(error) => (error.id(), Loaded::Missing),
        };
        let (source, _) = self.sources.remove(&id)?;
        match loaded {
            Loaded::Present(image) => Some((source, image)),
            Loaded::Missing => None,
        }
    }
}

enum Cached {
    Still(Image),
    Gif {
        frames: Vec<Image>,
        player: GifPlayer,
        started: Instant,
    },
}

impl Cached {
    fn new(image: Decoded) -> Self {
        match image {
            Decoded::Still(pixels) => Self::Still(Image::from_rgba8(pixels)),
            Decoded::Gif { frames, player } => Self::Gif {
                frames: frames.into_iter().map(Image::from_rgba8).collect(),
                player,
                started: Instant::now(),
            },
        }
    }

    /// The decoded RGBA bytes this entry holds.
    fn bytes(&self) -> usize {
        let image_bytes = |image: &Image| {
            let size = image.size();
            [size.width, size.height, 4]
                .into_iter()
                .map(|n| usize::try_from(n).unwrap_or(usize::MAX))
                .fold(1, usize::saturating_mul)
        };
        match self {
            Self::Still(image) => image_bytes(image),
            Self::Gif { frames, .. } => frames
                .iter()
                .map(image_bytes)
                .fold(0, usize::saturating_add),
        }
    }

    fn frame(&self, now: Instant) -> (&Image, Option<Duration>) {
        match self {
            Self::Still(image) => (image, None),
            Self::Gif {
                frames,
                player,
                started,
            } => {
                let (index, remaining) = player.frame_with_remaining(now.duration_since(*started));
                (&frames[index], (frames.len() > 1).then_some(remaining))
            }
        }
    }
}

/// A Now playing Tile's place: Layout generation, Page and Tile index. A held cover never moves
/// to another Tile.
type Place = (u32, usize, usize);

/// The title and artist a Now playing Tile shows. A new track changes them.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Track {
    title: String,
    artist: String,
}

impl Track {
    fn of(tile: &TileView) -> Self {
        let text = |id: &str| {
            tile.live
                .iter()
                .find(|stream| stream.id == id)
                .and_then(|stream| match &stream.value {
                    LiveValue::Text(text) => Some(text.clone()),
                    _ => None,
                })
                .unwrap_or_default()
        };
        Self {
            title: text("title"),
            artist: text("artist"),
        }
    }
}

/// What a Now playing Tile's cover slot shows for the track playing there. A cover is keyed by
/// its Asset reference: live values that leave the reference alone (shuffle, repeat, progress,
/// volume, Like) never reload it, and the slot keeps the cover it drew until a new one for the
/// same track has decoded, so it never goes empty during playback.
struct CoverSlot {
    track: Track,
    /// The last cover decoded and drawn for `track`.
    shown: Option<Source>,
    /// The cover drawn for the track before, which the new track must not show while its own
    /// cover may still come.
    previous: Option<Source>,
    /// When `track` started here.
    since: Instant,
}

impl CoverSlot {
    fn waiting(&self, now: Instant) -> bool {
        now < self.since + COVER_WAIT
    }

    /// Whether `source` may show for this track: anything but the previous track's cover while
    /// this track's own may still come.
    fn allows(&self, source: &Source, now: Instant) -> bool {
        !(self.waiting(now) && self.previous.as_ref() == Some(source))
    }
}

#[derive(Default)]
struct State {
    rows: Vec<Option<Source>>,
    /// Per row, the place of a Now playing Tile, whose cover slot is in `covers`.
    places: Vec<Option<Place>>,
    covers: HashMap<Place, CoverSlot>,
    /// The Assets of the last Page shown with a different set of Assets, so swiping back shows
    /// them at once. A Page without Assets doesn't replace them.
    previous: HashSet<Source>,
    cache: HashMap<Source, Option<Cached>>,
    model: Rc<VecModel<Image>>,
    /// Per row: a Now playing Tile is waiting for its track's cover, so it draws the skeleton.
    loading: Rc<VecModel<bool>>,
    timer: Timer,
}

impl State {
    fn set_rows(&mut self, view: &View) {
        self.set_rows_at(view, Instant::now());
    }

    fn set_rows_at(&mut self, view: &View, now: Instant) {
        let rows: Vec<Option<Source>> = view
            .tiles
            .iter()
            .map(|tile| {
                // A Now playing Tile's image is its cover, which its look draws.
                let reference = tile.asset.as_deref().or_else(|| tile.cover())?;
                Some(Source {
                    reference: reference.into(),
                    gif: tile.gif,
                })
            })
            .collect();
        let current: HashSet<Source> = rows.iter().flatten().cloned().collect();
        let shown: HashSet<Source> = self.rows.iter().flatten().cloned().collect();
        // A press re-renders the same Page, so only a new set of Assets moves the previous one.
        if current != shown {
            self.previous = shown;
        }
        self.rows = rows;
        self.set_covers(view, now);
        self.evict();
        if self.model.row_count() != self.rows.len() {
            self.model.set_vec(vec![Image::default(); self.rows.len()]);
        }
        if self.loading.row_count() != self.rows.len() {
            self.loading.set_vec(vec![false; self.rows.len()]);
        }
    }

    /// Follows each Now playing Tile's track. A new track starts with no cover shown and
    /// remembers the old track's, so the slot shows the skeleton rather than the old art.
    fn set_covers(&mut self, view: &View, now: Instant) {
        let mut covers = HashMap::new();
        self.places = view
            .tiles
            .iter()
            .enumerate()
            .map(|(index, tile)| {
                if tile.render != Some(TileRender::NowPlaying) {
                    return None;
                }
                let place = (view.page.layout_generation, view.page.index, index);
                let track = Track::of(tile);
                let slot = match self.covers.remove(&place) {
                    Some(slot) if slot.track == track => slot,
                    Some(slot) => CoverSlot {
                        track,
                        shown: None,
                        previous: slot.shown.or(slot.previous),
                        since: now,
                    },
                    None => CoverSlot {
                        track,
                        shown: None,
                        previous: None,
                        since: now,
                    },
                };
                covers.insert(place, slot);
                Some(place)
            })
            .collect();
        self.covers = covers;
        self.note_shown(now);
    }

    /// Records the cover each Now playing Tile can draw now: its decoded current cover.
    fn note_shown(&mut self, now: Instant) {
        for (source, place) in self.rows.iter().zip(&self.places) {
            let (Some(source), Some(place)) = (source, place) else {
                continue;
            };
            let Some(slot) = self.covers.get_mut(place) else {
                continue;
            };
            if matches!(self.cache.get(source), Some(Some(_))) && slot.allows(source, now) {
                slot.shown = Some(source.clone());
            }
        }
    }

    /// Keeps one entry per Asset of the current Page, including failed decodes, and the
    /// previous Page's while they fit the byte cap, so walking through Pages can't grow the cache.
    fn evict(&mut self) {
        // A Now playing Tile's held cover stays while its next one decodes.
        let current: HashSet<&Source> = self
            .rows
            .iter()
            .flatten()
            .chain(self.covers.values().filter_map(|slot| slot.shown.as_ref()))
            .collect();
        let previous = &self.previous;
        self.cache
            .retain(|source, _| current.contains(&source) || previous.contains(source));
        let mut bytes = self.cached_bytes();
        if bytes <= CACHE_BYTES {
            return;
        }
        // Largest first, so one big GIF goes before many small icons.
        let mut older: Vec<(usize, Source)> = self
            .cache
            .iter()
            .filter(|(source, _)| !current.contains(source))
            .map(|(source, image)| (image.as_ref().map_or(0, Cached::bytes), source.clone()))
            .collect();
        older.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        for (_, source) in older {
            if bytes <= CACHE_BYTES {
                break;
            }
            if let Some(Some(image)) = self.cache.remove(&source) {
                bytes = bytes.saturating_sub(image.bytes());
            }
        }
    }

    fn cached_bytes(&self) -> usize {
        self.cache
            .values()
            .flatten()
            .map(Cached::bytes)
            .fold(0, usize::saturating_add)
    }

    fn pending(&self) -> HashSet<Source> {
        self.rows
            .iter()
            .flatten()
            .filter(|source| !self.cache.contains_key(*source))
            .cloned()
            .collect()
    }

    fn cache(&mut self, source: Source, image: Option<Decoded>) {
        self.cache_at(source, image, Instant::now());
    }

    fn cache_at(&mut self, source: Source, image: Option<Decoded>, now: Instant) {
        if self.rows.iter().flatten().any(|row| row == &source) {
            self.cache.insert(source, image.map(Cached::new));
            self.note_shown(now);
            self.evict();
        }
    }

    /// The image row `index` draws, whether it waits for a cover, and when it next changes on
    /// its own: a GIF's next frame, or the end of a Now playing Tile's wait for its cover.
    fn frame(&self, index: usize, now: Instant) -> (Option<&Cached>, bool, Option<Duration>) {
        let source = self.rows[index].as_ref();
        let decoded = |source: &Source| self.cache.get(source)?.as_ref();
        let slot = self
            .places
            .get(index)
            .copied()
            .flatten()
            .and_then(|place| self.covers.get(&place));
        let Some(slot) = slot else {
            return (source.and_then(decoded), false, None);
        };
        let usable = source.filter(|source| slot.allows(source, now));
        // A decoded cover for this track, or a failed one, which shows the placeholder.
        if let Some(cached) = usable.and_then(|source| self.cache.get(source)) {
            return (cached.as_ref(), false, None);
        }
        // Until the new cover has decoded, the one drawn for this track stays.
        if let Some(held) = slot.shown.as_ref().and_then(decoded) {
            return (Some(held), false, None);
        }
        // This track's cover is decoding, or may still be sent: the skeleton.
        let waiting = slot.waiting(now);
        let loading = usable.is_some() || waiting;
        let end = waiting.then(|| slot.since + COVER_WAIT - now);
        (None, loading, end)
    }

    fn paint(&self, now: Instant) -> Option<Duration> {
        let mut next = None;
        for index in 0..self.rows.len() {
            let (frame, loading, end) = self.frame(index, now);
            let (image, wait) = frame
                .map(|image| image.frame(now))
                .map_or((Image::default(), None), |(image, wait)| {
                    (image.clone(), wait)
                });
            if self.model.row_data(index).as_ref() != Some(&image) {
                self.model.set_row_data(index, image);
            }
            if self.loading.row_data(index) != Some(loading) {
                self.loading.set_row_data(index, loading);
            }
            for wait in [wait, end].into_iter().flatten() {
                next = Some(next.map_or(wait, |next: Duration| next.min(wait)));
            }
        }
        next
    }
}

fn paint_and_schedule(state: &Rc<RefCell<State>>) {
    let now = Instant::now();
    // A cover held back while a new track waited for its own may show once the wait is over.
    state.borrow_mut().note_shown(now);
    let inner = state.borrow();
    let Some(delay) = inner.paint(now) else {
        inner.timer.stop();
        return;
    };
    let weak = Rc::downgrade(state);
    inner.timer.start(TimerMode::SingleShot, delay, move || {
        if let Some(state) = weak.upgrade() {
            paint_and_schedule(&state);
        }
    });
}

#[cfg_attr(
    not(windows),
    allow(
        dead_code,
        reason = "only the Windows Virtual Device window uses it; tests use the rest"
    )
)]
pub(super) struct Images {
    state: Rc<RefCell<State>>,
    wake: watch::Sender<()>,
    task: Option<slint::JoinHandle<()>>,
}

#[cfg_attr(
    not(windows),
    allow(
        dead_code,
        reason = "only the Windows Virtual Device window uses it; tests use the rest"
    )
)]
impl Images {
    pub(super) fn new(
        ui: &VirtualWindow,
        deck: Deck,
        runtime: Handle,
    ) -> Result<Self, slint::EventLoopError> {
        let state = Rc::new(RefCell::new(State::default()));
        ui.set_tile_images(state.borrow().model.clone().into());
        let loading = state.borrow().loading.clone();
        ui.set_tile_cover_loading(loading.into());
        let (wake, mut work) = watch::channel(());
        let current = state.clone();
        let task = slint::spawn_local(async move {
            let load = move |source: &Source| source.load(&deck);
            let mut jobs = DecodeJobs::default();
            let mut pending = HashSet::new();
            loop {
                tokio::select! {
                    changed = work.changed() => {
                        if changed.is_err() { break; }
                        pending = current.borrow().pending();
                        jobs.abort_hidden(&pending);
                    }
                    loaded = jobs.next(), if !jobs.tasks.is_empty() => {
                        if let Some((source, image)) = loaded {
                            pending.remove(&source);
                            current.borrow_mut().cache(source, image);
                            paint_and_schedule(&current);
                        }
                    }
                }
                jobs.queue(&runtime, &mut pending, &load);
            }
        })?;
        Ok(Self {
            state,
            wake,
            task: Some(task),
        })
    }

    pub(super) fn update(&self, view: &View) {
        self.state.borrow_mut().set_rows(view);
        paint_and_schedule(&self.state);
        self.wake.send_replace(());
    }
}

impl Drop for Images {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
        self.state.borrow().timer.stop();
    }
}
