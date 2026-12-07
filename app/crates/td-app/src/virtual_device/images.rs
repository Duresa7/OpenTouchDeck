use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};

use slint::{Image, Model, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode, VecModel};
use td_host::deck_assets::{GifPlayer, Rgba8Image, decode_gif, decode_tdi1};
use td_virtual::{Deck, View};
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

#[derive(Default)]
struct State {
    rows: Vec<Option<Source>>,
    /// The Assets of the last Page shown with a different set of Assets, so swiping back shows
    /// them at once. A Page without Assets doesn't replace them.
    previous: HashSet<Source>,
    cache: HashMap<Source, Option<Cached>>,
    model: Rc<VecModel<Image>>,
    timer: Timer,
}

impl State {
    fn set_rows(&mut self, view: &View) {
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
        self.evict();
        if self.model.row_count() != self.rows.len() {
            self.model.set_vec(vec![Image::default(); self.rows.len()]);
        }
    }

    /// Keeps one entry per Asset of the current Page, including failed decodes, and the
    /// previous Page's while they fit the byte cap, so walking through Pages can't grow the cache.
    fn evict(&mut self) {
        let current: HashSet<&Source> = self.rows.iter().flatten().collect();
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
        if self.rows.iter().flatten().any(|row| row == &source) {
            self.cache.insert(source, image.map(Cached::new));
            self.evict();
        }
    }

    fn paint(&self, now: Instant) -> Option<Duration> {
        let mut next = None;
        for (index, source) in self.rows.iter().enumerate() {
            let frame = source
                .as_ref()
                .and_then(|source| self.cache.get(source)?.as_ref());
            let (image, wait) = frame
                .map(|image| image.frame(now))
                .map_or((Image::default(), None), |(image, wait)| {
                    (image.clone(), wait)
                });
            if self.model.row_data(index).as_ref() != Some(&image) {
                self.model.set_row_data(index, image);
            }
            if let Some(wait) = wait {
                next = Some(next.map_or(wait, |next: Duration| next.min(wait)));
            }
        }
        next
    }
}

fn paint_and_schedule(state: &Rc<RefCell<State>>) {
    let inner = state.borrow();
    let Some(delay) = inner.paint(Instant::now()) else {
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
