//! Plays each GIF Tile's prepared Asset on the editor canvas, as the Device plays it.
//!
//! The Asset is read from this PC's Asset store and decoded on a blocking thread, once per
//! Asset: the decode that checks it is a prepared GIF also gives the frames. The UI thread
//! keeps the frames while the Page shows them, and a single-shot Slint timer moves each GIF
//! Tile's canvas icon to its next frame at the GIF's own delays.

use crate::CanvasTile;
use slint::{
    Image, Model, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel,
};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::{Rc, Weak},
    time::{Duration, Instant},
};
use td_companion::companion::Handle;
use td_host::deck_assets::GifPlayer;
use tokio::sync::oneshot;

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// Frames decoded off the UI thread; `Image` itself can't cross threads.
struct Decoded {
    frames: Vec<Pixels>,
    player: GifPlayer,
}

/// Blocking. Reads and decodes a prepared GIF. `None` when this PC doesn't hold it or it isn't a
/// prepared GIF the Device can play.
fn load(handle: &Handle, asset: &str) -> Option<Decoded> {
    let gif = handle
        .prepared_gif(asset)?
        .inspect_err(|error| eprintln!("Open TouchDeck: can't preview a GIF: {error}"))
        .ok()?;
    Some(Decoded {
        frames: gif
            .frames()
            .iter()
            .map(|frame| {
                Pixels::clone_from_slice(
                    frame.image.as_raw(),
                    frame.image.width(),
                    frame.image.height(),
                )
            })
            .collect(),
        player: GifPlayer::new(&gif),
    })
}

struct Animation {
    frames: Vec<Image>,
    player: GifPlayer,
    started: Instant,
}

impl Animation {
    /// The frame to show at `now` and, for a GIF with more than one frame, the wait until the next.
    fn frame(&self, now: Instant) -> (&Image, Option<Duration>) {
        let (index, remaining) = self
            .player
            .frame_with_remaining(now.saturating_duration_since(self.started));
        (
            &self.frames[index],
            (self.frames.len() > 1).then_some(remaining),
        )
    }
}

enum Entry {
    Loading {
        result: oneshot::Receiver<Option<Decoded>>,
        task: tokio::task::JoinHandle<()>,
    },
    /// `None` when the Asset isn't on this PC or didn't decode.
    Ready(Option<Animation>),
}

impl Drop for Entry {
    fn drop(&mut self) {
        if let Self::Loading { task, .. } = self {
            task.abort();
        }
    }
}

#[derive(Default)]
struct State {
    entries: HashMap<String, Entry>,
    /// The canvas Tiles that show a GIF, by Tile id, with their Asset.
    rows: Vec<(SharedString, String)>,
    model: Weak<VecModel<CanvasTile>>,
    timer: Timer,
    /// Whether anyone can see the canvas: the Layout page is open and the window is on screen.
    active: bool,
}

impl State {
    /// Moves each GIF Tile to its current frame; returns the wait until the next frame changes.
    fn paint(&self, now: Instant) -> Option<Duration> {
        let model = self.model.upgrade()?;
        let mut next: Option<Duration> = None;
        for index in 0..model.row_count() {
            let Some(mut row) = model.row_data(index) else {
                continue;
            };
            let Some(Entry::Ready(Some(animation))) = self
                .rows
                .iter()
                .find(|(id, _)| *id == row.id)
                .and_then(|(_, asset)| self.entries.get(asset))
            else {
                continue;
            };
            let (frame, wait) = animation.frame(now);
            if !row.has_icon || row.icon != *frame {
                row.icon = frame.clone();
                row.has_icon = true;
                model.set_row_data(index, row);
            }
            if let Some(wait) = wait {
                next = Some(next.map_or(wait, |next| next.min(wait)));
            }
        }
        next
    }
}

fn paint_and_schedule(state: &Rc<RefCell<State>>) {
    let inner = state.borrow();
    if !inner.active {
        inner.timer.stop();
        return;
    }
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

#[derive(Default)]
pub(super) struct GifPreviews {
    state: Rc<RefCell<State>>,
}

impl GifPreviews {
    /// Moves finished decodes into the cache. Call on the UI thread before [`Self::frame`].
    pub(super) fn drain_loaded(&self) {
        let now = Instant::now();
        let mut state = self.state.borrow_mut();
        for entry in state.entries.values_mut() {
            let Entry::Loading { result, .. } = entry else {
                continue;
            };
            let decoded = match result.try_recv() {
                Ok(decoded) => decoded,
                Err(oneshot::error::TryRecvError::Empty) => continue,
                Err(oneshot::error::TryRecvError::Closed) => None,
            };
            *entry = Entry::Ready(decoded.map(|decoded| Animation {
                frames: decoded.frames.into_iter().map(Image::from_rgba8).collect(),
                player: decoded.player,
                started: now,
            }));
        }
    }

    /// The frame `asset` shows now, starting its decode on `runtime` the first time it's asked
    /// for while the canvas is active. `wake` runs on the decode thread once the frames are ready.
    pub(super) fn frame(
        &self,
        asset: &str,
        handle: &Handle,
        runtime: &tokio::runtime::Handle,
        wake: fn(),
    ) -> Option<Image> {
        let mut state = self.state.borrow_mut();
        if !state.active {
            return None;
        }
        match state.entries.get(asset) {
            Some(Entry::Ready(animation)) => {
                return animation
                    .as_ref()
                    .map(|animation| animation.frame(Instant::now()).0.clone());
            }
            Some(Entry::Loading { .. }) => return None,
            None => {}
        }
        let (reply, result) = oneshot::channel();
        let (handle, reference) = (handle.clone(), asset.to_owned());
        let task = runtime.spawn_blocking(move || {
            let decoded = load(&handle, &reference);
            let _ = reply.send(decoded);
            wake();
        });
        state
            .entries
            .insert(asset.to_owned(), Entry::Loading { result, task });
        None
    }

    /// Plays the GIFs only while `active`. A canvas nobody sees costs no timer wake-ups and
    /// holds no frames: they're dropped, and decoded again once the canvas is back.
    pub(super) fn set_active(&self, active: bool) {
        {
            let mut state = self.state.borrow_mut();
            if state.active == active {
                return;
            }
            state.active = active;
            if !active {
                state.entries.clear();
            }
        }
        paint_and_schedule(&self.state);
    }

    #[cfg(test)]
    pub(super) fn cached(&self) -> usize {
        self.state.borrow().entries.len()
    }

    #[cfg(test)]
    pub(super) fn playing(&self) -> bool {
        self.state.borrow().timer.running()
    }

    /// Plays the GIF Tiles `rows` (Tile id and Asset) in `model`, and forgets the frames of
    /// Assets the Page no longer shows, so walking through Pages can't grow the cache.
    pub(super) fn show(&self, model: &Rc<VecModel<CanvasTile>>, rows: Vec<(SharedString, String)>) {
        {
            let mut state = self.state.borrow_mut();
            let shown: HashSet<&str> = rows.iter().map(|(_, asset)| asset.as_str()).collect();
            state
                .entries
                .retain(|asset, _| shown.contains(asset.as_str()));
            state.rows = rows;
            state.model = Rc::downgrade(model);
        }
        paint_and_schedule(&self.state);
    }
}

impl Drop for GifPreviews {
    fn drop(&mut self) {
        self.state.borrow().timer.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::load;
    use td_companion::companion::{Companion, Config};
    use td_host::{
        deck_assets::{AssetError, decode_gif},
        testing::gif_decodes,
    };

    /// A 4 by 4 GIF of two 100 ms frames. With `looping` it is one the editor could have
    /// prepared; without, the Asset store refuses it, but it still decodes.
    fn two_frames(looping: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = gif::Encoder::new(&mut bytes, 4, 4, &[255, 0, 0, 0, 0, 255]).unwrap();
            if looping {
                encoder.set_repeat(gif::Repeat::Infinite).unwrap();
            }
            for index in 0..2 {
                encoder
                    .write_frame(&gif::Frame {
                        width: 4,
                        height: 4,
                        delay: 10,
                        buffer: std::borrow::Cow::Owned(vec![index; 16]),
                        ..gif::Frame::default()
                    })
                    .unwrap();
            }
        }
        bytes
    }

    fn with_companion(test: impl FnOnce(&td_companion::companion::Handle, &std::path::Path)) {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let companion = runtime
            .block_on(Companion::start(Config::mock(data.clone())))
            .unwrap();
        test(&companion.handle(), &data);
        runtime.block_on(companion.shutdown());
    }

    #[test]
    fn a_prepared_gif_is_decoded_once_for_its_preview() {
        with_companion(|handle, _| {
            let id = handle.put_asset(&two_frames(true)).unwrap();
            // The counter is per thread: it sees these decodes because `load` decodes on the
            // calling thread. A decode moved to another thread would need a shared counter.
            let before = gif_decodes();
            let decoded = load(handle, &format!("sha256:{id}")).expect("the preview's frames");
            assert_eq!(gif_decodes() - before, 1, "decodes for one preview");
            assert_eq!(decoded.frames.len(), 2);
            assert_eq!(decoded.frames[1].as_bytes()[..4], [0, 0, 255, 255]);
        });
    }

    #[test]
    fn a_stored_file_that_is_not_a_prepared_gif_has_no_preview() {
        with_companion(|handle, data| {
            // Written past the store's own check, named by its hash as a stored Asset is.
            let file = two_frames(false);
            let id = td_link::asset::asset_id(&file);
            let assets = data.join("assets");
            std::fs::create_dir_all(&assets).unwrap();
            std::fs::write(assets.join(format!("{id}.bin")), &file).unwrap();
            let reference = format!("sha256:{id}");
            // Only the prepared-GIF check refuses it: the plain decode takes it.
            assert!(decode_gif(&file, td_virtual::gif_decode_limits()).is_ok());
            assert!(matches!(
                handle.prepared_gif(&reference),
                Some(Err(AssetError::InvalidGif))
            ));
            assert!(load(handle, &reference).is_none());
        });
    }
}
