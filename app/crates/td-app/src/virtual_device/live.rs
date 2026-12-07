use std::fmt::Write;

use td_core::{
    layout::TileRender,
    live::{
        LiveValue, NowPlayingLayout, ScreenSize, SpotifyMarkKind, format_number, format_time_left,
        now_playing_layout_for,
    },
};
use td_virtual::{LiveStreamView, TileView};

use crate::{DeckLiveData, DeckLiveKind};

#[cfg(all(test, feature = "mock", windows))]
mod snapshots;

pub(super) fn render(tile: &TileView, screen: ScreenSize) -> DeckLiveData {
    let stream = |id| tile.live.iter().find(|stream| stream.id == id);
    let reading = stream("value");
    let unit = f64::from(screen.w.min(screen.h)) / 600.0;
    let mut data = DeckLiveData {
        style: tile
            .style
            .as_deref()
            .or_else(|| tile.render.and_then(TileRender::default_style))
            .unwrap_or_default()
            .into(),
        pressed_part: tile.pressed_part().unwrap_or_default().into(),
        ..DeckLiveData::default()
    };
    match tile.render {
        Some(TileRender::Graph) => {
            data.kind = DeckLiveKind::Graph;
            data.stale = stale(reading);
            // Slint fits this viewbox to the available plot after laying out its text.
            let (w, h) = (tile.rect.w, tile.rect.h);
            data.graph_width = f32::from(w);
            data.graph_height = f32::from(h);
            let unit = tile.unit.as_deref().unwrap_or_default();
            let percent = unit == "%";
            let samples: Vec<_> = reading
                .into_iter()
                .flat_map(LiveStreamView::samples)
                .collect();
            let graph = Graph::new(&samples, 32, percent);
            data.graph_line = graph.path(w, h).into();
            let latest = reading.and_then(|reading| match &reading.value {
                LiveValue::Number(value) => Some(*value),
                LiveValue::Series(values) => values.last().copied(),
                _ => None,
            });
            data.available = latest.is_some();
            data.headline = latest
                .map_or_else(|| "--".into(), |value| format_number(value, unit, false))
                .into();
            data.status = status(data.available, data.stale).into();
            let newest = graph.points(w, h).flatten().last();
            if !percent && newest.is_some() {
                data.ceiling = format_number(graph.high, unit, true).into();
            }
            (data.dot_x, data.dot_y) =
                newest.map_or((-1.0, -1.0), |(x, y)| (f32::from(x), f32::from(y)));
            data.warn_y = tile
                .warn
                .map(f64::from)
                .filter(|warn| {
                    w >= 2
                        && h >= 2
                        && (percent || newest.is_some())
                        && (graph.low..=graph.high).contains(warn)
                })
                .map_or(-1.0, |warn| f32::from(graph.y(warn, h)));
        }
        Some(TileRender::Meter) => {
            data.kind = DeckLiveKind::Meter;
            let latest = number(reading);
            data.available = latest.is_some();
            data.stale = stale(reading);
            data.status = status(data.available, data.stale).into();
            data.headline = latest
                .map_or_else(|| "--".into(), |value| format_number(value, "%", false))
                .into();
            data.meter_level = latest.unwrap_or_default().clamp(0.0, 100.0) as f32;
            data.caption = stream("caption")
                .map(|caption| format_meter_caption(&caption.value))
                .unwrap_or_default()
                .into();
            if TileRender::LIMIT_STYLES.contains(&data.style.as_str()) {
                data.tone = match latest.unwrap_or_default() {
                    level if level >= 90.0 => "critical",
                    level if level >= 80.0 => "warn",
                    _ => "",
                }
                .into();
            }
        }
        Some(TileRender::Bar) => {
            data.kind = DeckLiveKind::Bar;
            data.available = reading.is_some();
            data.stale = stale(reading);
            data.level = tile
                .drag_level()
                .or_else(|| number(reading))
                .unwrap_or_default() as f32;
            data.muted = number(stream("muted")).is_some_and(|muted| muted != 0.0);
        }
        Some(TileRender::NowPlaying) => {
            data.kind = DeckLiveKind::NowPlaying;
            data.variant = tile.variant.as_deref().unwrap_or_default().into();
            let state = number(stream("state"));
            data.state = match state {
                Some(1.0) => 1,
                Some(2.0) => 2,
                Some(_) => 0,
                None => -1,
            };
            data.stale = state.is_none() || tile.live.iter().any(|stream| stream.stale);
            data.title = match data.state {
                -1 => "--",
                0 => "Nothing playing",
                _ => text(stream("title")).unwrap_or("--"),
            }
            .into();
            data.artist = text(stream("artist")).unwrap_or_default().into();
            // The Spotify control row's live states: shuffle 0 off or 1 on, repeat 0 off, 1 all
            // or 2 one.
            data.shuffle = number(stream("shuffle")).is_some_and(|on| on != 0.0);
            data.repeat = repeat_mode(number(stream("repeat")));
            // Volume 0 to 100, absent when the playback device has none.
            let volume = number(stream("volume"));
            data.has_volume = volume.is_some();
            data.volume_level = volume.unwrap_or_default().clamp(0.0, 100.0) as f32;
            // Progress and duration in ms. The look ticks progress on from this sample while
            // playing, so the Tile needs no more requests than the samples it is sent.
            let duration = number(stream("duration")).filter(|ms| *ms > 0.0);
            let progress = number(stream("progress"));
            data.has_progress = duration.is_some() && progress.is_some();
            data.duration_ms = duration.unwrap_or_default() as f32;
            data.progress_ms = progress
                .unwrap_or_default()
                .clamp(0.0, duration.unwrap_or_default()) as f32;
            // 1 liked, 0 not, -1 unknown (no stream, or the Like scope is missing).
            data.liked = number(stream("liked")).map_or(-1, |liked| i32::from(liked != 0.0));
            // Where the finger holds the seek bar or the volume slider, 0 to 1.
            data.drag_level = match data.pressed_part.as_str() {
                "seek" | "volume" => tile.drag_level().unwrap_or(-1.0) as f32,
                _ => -1.0,
            };
            let layout = now_playing_layout_for(
                (f64::from(tile.rect.w) / unit) as u16,
                (f64::from(tile.rect.h) / unit) as u16,
                data.style.as_str(),
                data.variant.as_str(),
            );
            apply_now_playing_layout(&mut data, &layout);
            // The cover arrives as an Asset reference on the "cover" stream. The window's image
            // loader decodes it (`TileView::cover`) and the Tile hands it to the look.
        }
        None => {
            if let Some(widget) = &tile.widget {
                data.kind = DeckLiveKind::Widget;
                data.available = !widget.value.is_empty();
                data.headline = widget.value.as_str().into();
                data.caption = widget.caption.as_str().into();
                data.widget_bar = widget.bar as f32;
                data.stale = widget.stale;
                data.status = if widget.stale { "Stale" } else { "" }.into();
            }
        }
        _ => {}
    }
    data
}

/// Copies Rust-computed now-playing geometry onto `DeckLiveData` so Slint draws art, mark, the
/// title link and transport parts at the exact hit-tested rectangles.
pub(super) fn apply_now_playing_layout(data: &mut DeckLiveData, layout: &NowPlayingLayout) {
    if let Some(art) = layout.art {
        data.art_x = art.x as f32;
        data.art_y = art.y as f32;
        data.art_size = f32::from(art.w);
    } else {
        data.art_x = 0.0;
        data.art_y = 0.0;
        data.art_size = 0.0;
    }
    data.art_radius = f32::from(layout.art_radius);
    data.text_x = layout.text_x as f32;
    data.text_y = layout.text_y as f32;
    data.text_width = f32::from(layout.text_w);
    data.text_height = f32::from(layout.text_h);
    data.controls = layout.controls;
    if let Some(controls) = layout.controls_rect {
        data.controls_x = controls.x as f32;
        data.controls_y = controls.y as f32;
        data.controls_width = f32::from(controls.w);
        data.controls_height = f32::from(controls.h);
    } else {
        data.controls_x = 0.0;
        data.controls_y = layout
            .parts
            .first()
            .map_or(0.0, |(_, first)| first.y as f32);
        data.controls_width = 0.0;
        data.controls_height = 0.0;
    }
    if let Some(mark) = layout.mark {
        data.mark_x = mark.x as f32;
        data.mark_y = mark.y as f32;
        data.mark_width = f32::from(mark.w);
        data.mark_height = f32::from(mark.h);
        data.mark_full = matches!(layout.mark_kind, Some(SpotifyMarkKind::FullLogo));
    } else {
        data.mark_x = 0.0;
        data.mark_y = 0.0;
        data.mark_width = 0.0;
        data.mark_height = 0.0;
        data.mark_full = false;
    }
    data.shuffle_repeat = layout.shuffle_repeat;
    let progress = rect_fields(layout.progress);
    data.progress_x = progress[0];
    data.progress_y = progress[1];
    data.progress_width = progress[2];
    data.progress_height = progress[3];
    let time = rect_fields(layout.time);
    data.time_x = time[0];
    data.time_y = time[1];
    data.time_width = time[2];
    data.time_height = time[3];
    let volume = rect_fields(layout.volume);
    data.volume_x = volume[0];
    data.volume_y = volume[1];
    data.volume_width = volume[2];
    data.volume_height = volume[3];
    // The volume steps: beside the slider, or on their own on a wide one-row Tile.
    let [down, up] = layout.volume_steps.map_or([None; 2], |steps| steps.map(Some));
    let down = rect_fields(down);
    data.volume_down_x = down[0];
    data.volume_steps_y = down[1];
    data.volume_step_width = down[2];
    data.volume_steps_height = down[3];
    data.volume_up_x = rect_fields(up)[0];
    let like = rect_fields(layout.like);
    data.like_x = like[0];
    data.like_y = like[1];
    data.like_size = like[2];
}

/// A rect's x, y, width and height for the look, or zeros when the layout has none.
fn rect_fields(rect: Option<td_core::live::PixelRect>) -> [f32; 4] {
    match rect {
        Some(r) => [r.x as f32, r.y as f32, f32::from(r.w), f32::from(r.h)],
        None => [0.0; 4],
    }
}

/// The repeat mode a Tile draws from its `repeat` stream: 0 off, 1 all, 2 one.
fn repeat_mode(value: Option<f64>) -> i32 {
    match value {
        Some(1.0) => 1,
        Some(2.0) => 2,
        _ => 0,
    }
}

fn number(stream: Option<&LiveStreamView>) -> Option<f64> {
    match &stream?.value {
        LiveValue::Number(number) => Some(*number),
        _ => None,
    }
}

fn text(stream: Option<&LiveStreamView>) -> Option<&str> {
    match &stream?.value {
        LiveValue::Text(text) => Some(text),
        _ => None,
    }
}

fn stale(stream: Option<&LiveStreamView>) -> bool {
    stream.is_some_and(|stream| stream.stale)
}

fn status(available: bool, stale: bool) -> &'static str {
    match (available, stale) {
        (false, _) => "No data",
        (true, true) => "Stale",
        (true, false) => "",
    }
}

fn format_meter_caption(value: &LiveValue) -> String {
    match value {
        LiveValue::Text(text) => text.clone(),
        LiveValue::Number(seconds) => format_time_left(*seconds),
        _ => String::new(),
    }
}

// The Firmware (ui_graph.c) rounds the positive and negative bounds independently
// to the next 1/2/5 decade and right-aligns samples in a 32-slot plot.
struct Graph<'a> {
    samples: &'a [f64],
    cap: usize,
    low: f64,
    high: f64,
}

impl<'a> Graph<'a> {
    fn new(samples: &'a [f64], cap: usize, percent: bool) -> Self {
        let samples = &samples[samples.len().saturating_sub(cap)..];
        let (low, high) = if percent {
            (0.0, 100.0)
        } else {
            let (min, max) = samples
                .iter()
                .copied()
                .filter(|sample| sample.is_finite())
                .fold((0.0_f64, 0.0_f64), |(min, max), sample| {
                    (min.min(sample), max.max(sample))
                });
            if min == max {
                (0.0, 1.0)
            } else {
                (-ceiling(-min), ceiling(max))
            }
        };
        Self {
            samples,
            cap,
            low,
            high,
        }
    }

    fn y(&self, sample: f64, h: u16) -> u16 {
        let bottom = f64::from(h - 1);
        let sample = sample.clamp(self.low, self.high);
        (bottom - ((sample - self.low) * bottom / (self.high - self.low)).round()) as u16
    }

    fn points(&self, w: u16, h: u16) -> impl Iterator<Item = Option<(u16, u16)>> + '_ {
        self.samples
            .iter()
            .enumerate()
            .take(if w < 2 || h < 2 {
                0
            } else {
                self.samples.len()
            })
            .map(move |(index, &sample)| {
                if !sample.is_finite() {
                    return None;
                }
                let slot = self.cap - self.samples.len() + index;
                let x = if self.cap == 1 {
                    w - 1
                } else {
                    (slot * usize::from(w - 1) / (self.cap - 1)) as u16
                };
                Some((x, self.y(sample, h)))
            })
    }

    fn path(&self, w: u16, h: u16) -> String {
        let mut commands = String::new();
        let mut command = 'M';
        let mut points = self.points(w, h).peekable();
        while let Some(point) = points.next() {
            if let Some((x, y)) = point {
                write!(&mut commands, "{command} {x} {y} ").expect("writing to a String");
                if command == 'M' && !matches!(points.peek(), Some(Some(_))) {
                    // A short segment lets the round stroke caps draw an isolated sample. Half a
                    // viewbox unit stays long enough for every renderer to keep it once the plot
                    // is scaled down, and points inward at the right edge.
                    commands.push_str(if x + 1 >= w { "l -0.5 0 " } else { "l 0.5 0 " });
                }
                command = 'L';
            } else {
                command = 'M';
            }
        }
        commands
    }
}

fn ceiling(magnitude: f64) -> f64 {
    if magnitude == 0.0 {
        return 0.0;
    }
    let mut power = 1.0;
    while power < magnitude {
        power *= 10.0;
    }
    while power / 10.0 >= magnitude {
        power /= 10.0;
    }
    let tenth = power / 10.0;
    if magnitude <= tenth * 2.0 {
        tenth * 2.0
    } else if magnitude <= tenth * 5.0 {
        tenth * 5.0
    } else {
        power
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_path_matches_shared_vectors() {
        let vectors: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../schema/live/graph-vectors.json"
        ))
        .expect("graph vectors are valid JSON");
        for case in vectors["cases"].as_array().expect("cases is an array") {
            let name = case["name"].as_str().expect("name is a string");
            let cap = case["cap"].as_u64().expect("cap is an integer") as usize;
            let samples: Vec<f64> = case["samples"]
                .as_array()
                .expect("samples is an array")
                .iter()
                .map(|sample| {
                    if sample.is_null() {
                        f64::NAN
                    } else {
                        sample.as_f64().expect("sample is a number")
                    }
                })
                .collect();
            let w = case["w"].as_u64().expect("w is an integer") as u16;
            let h = case["h"].as_u64().expect("h is an integer") as u16;
            let graph = Graph::new(&samples, cap, case["unit"].as_str() == Some("%"));
            let expected: Vec<Option<(u16, u16)>> = serde_json::from_value(case["points"].clone())
                .expect("points are coordinates or null");
            assert_eq!(graph.points(w, h).collect::<Vec<_>>(), expected, "{name}");
            let range: [f64; 2] = serde_json::from_value(case["range"].clone()).expect("range");
            assert_eq!([graph.low, graph.high], range, "{name}");
            assert_eq!(
                graph
                    .path(w, h)
                    .split_whitespace()
                    .step_by(3)
                    .collect::<Vec<_>>(),
                expected
                    .split(Option::is_none)
                    .flat_map(|run| {
                        std::iter::once("M")
                            .chain(std::iter::repeat(if run.len() == 1 { "l" } else { "L" }))
                            .take(run.len() + usize::from(run.len() == 1))
                    })
                    .collect::<Vec<_>>(),
                "{name} path runs"
            );
        }
    }

    #[test]
    fn styled_tiles_render_live_meter_values_and_preserve_media_styles() {
        use std::{
            sync::{
                Arc,
                atomic::{AtomicU64, Ordering},
            },
            time::{Duration, Instant},
        };
        use td_core::Layout;
        use td_link::{
            Session, SessionConfig,
            live::{LiveSet, layout_ref, set_live},
            xfer,
        };

        let layout = Layout::parse(include_bytes!(
            "../../../../../schema/examples/tile-styles.json"
        ))
        .unwrap();
        let screen = ScreenSize { w: 1024, h: 600 };
        let elapsed = Arc::new(AtomicU64::new(0));
        let clock = elapsed.clone();
        let start = Instant::now();
        let (deck, carrier) = td_virtual::Deck::open_with_clock(
            "020000000001".into(),
            "Deck".into(),
            screen,
            None,
            move || start + Duration::from_millis(clock.load(Ordering::Relaxed)),
        )
        .unwrap();
        let (session, _incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
        session.identity(Duration::from_secs(2)).unwrap();
        xfer::put_layout(&session, layout.orientation, &layout).unwrap();
        let reference = layout_ref(&layout.to_canonical_json());
        let mut count = 0;
        let mut send = |stream, number| {
            count += 1;
            set_live(
                &session,
                &LiveSet {
                    layout: &reference,
                    page: "page",
                    tile: "limits",
                    stream,
                    n: count,
                    ttl_ms: 1000,
                    value: &LiveValue::Number(number),
                },
            )
            .unwrap();
            elapsed.fetch_add(500, Ordering::Relaxed);
        };
        let missing = render(&deck.view().tiles[0], screen);
        assert_eq!(missing.kind, DeckLiveKind::Meter);
        assert_eq!(missing.status, "No data");
        assert_eq!(missing.headline, "--");

        send("caption", 1080.0);
        for (raw, level, tone, headline) in [
            (-1.0, 0.0, "", "-1%"),
            (79.0, 79.0, "", "79%"),
            (80.0, 80.0, "warn", "80%"),
            (90.0, 90.0, "critical", "90%"),
            (101.0, 100.0, "critical", "101%"),
        ] {
            send("value", raw);
            let live = render(&deck.view().tiles[0], screen);
            assert_eq!(live.style, "bar");
            assert_eq!(live.meter_level, level);
            assert_eq!(live.tone, tone);
            assert_eq!(live.headline, headline);
            assert!(live.status.is_empty());
        }
        let view = deck.view();
        let mut meter = view.tiles[0].clone();
        meter.style = Some("split".into());
        assert!(render(&meter, screen).tone.is_empty());
        meter.style = None;
        assert_eq!(render(&meter, screen).style, "bar");
        let mut bar = view.tiles[2].clone();
        let mut playing = view.tiles[3].clone();
        assert_eq!(render(&bar, screen).style, "rail");
        assert_eq!(render(&playing, screen).style, "poster");
        bar.style = None;
        playing.style = None;
        assert_eq!(render(&bar, screen).style, "pill");
        assert_eq!(render(&playing, screen).style, "split");

        elapsed.fetch_add(500, Ordering::Relaxed);
        let stale = render(&deck.view().tiles[0], screen);
        assert_eq!(stale.status, "Stale");
        assert_eq!(stale.caption, "18 min left");
    }

    #[test]
    fn meter_caption_formats_seconds_and_preserves_text() {
        for (seconds, caption) in [
            (0.0, "0 min left"),
            (1.0, "1 min left"),
            (18.0 * 60.0, "18 min left"),
            (3599.0, "59 min left"),
            (3600.0, "1 hr left"),
            (3.0 * 3600.0, "3 hr left"),
            (86399.0, "23 hr left"),
            (86400.0, "Resets in 1 day"),
            (4.0 * 86400.0, "Resets in 4 days"),
        ] {
            assert_eq!(format_meter_caption(&LiveValue::Number(seconds)), caption);
        }
        assert_eq!(
            format_meter_caption(&LiveValue::Text("At midnight".into())),
            "At midnight"
        );
    }

    #[test]
    fn apply_now_playing_layout_maps_spotify_geometry_fields() {
        let layout = now_playing_layout_for(476, 306, "poster", "spotify");
        let mut data = DeckLiveData {
            kind: DeckLiveKind::NowPlaying,
            style: "poster".into(),
            variant: "spotify".into(),
            ..DeckLiveData::default()
        };
        apply_now_playing_layout(&mut data, &layout);
        assert_eq!(data.art_radius, 8.0);
        assert!(data.art_size >= 48.0);
        assert!(data.mark_width >= 70.0);
        assert!(data.mark_full);
        assert!(
            data.shuffle_repeat,
            "a 2x2 Tile has room for shuffle and repeat"
        );
        assert!(data.controls);
        assert!(data.controls_width > 0.0 && data.controls_height > 0.0);

        // Applying a too-small (1x1) layout zeroes every stale Spotify rect.
        let small = now_playing_layout_for(230, 145, "poster", "spotify");
        apply_now_playing_layout(&mut data, &small);
        assert_eq!(data.art_size, 0.0);
        assert_eq!(data.mark_width, 0.0);
        assert_eq!(data.mark_height, 0.0);
        assert!(!data.mark_full);
        assert!(!data.shuffle_repeat);
        assert_eq!(data.controls_width, 0.0);
    }

    #[test]
    fn too_small_spotify_tile_draws_mark_and_copy_and_never_blank() {
        use crate::{DeckTile, VirtualWindow};
        use i_slint_backend_testing::ElementHandle;
        use slint::{ComponentHandle, LogicalSize, ModelRc, VecModel};

        crate::ui_tests::init();
        let ui = VirtualWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(1024.0, 600.0));
        ui.set_screen_w(1024.0);
        ui.set_screen_h(600.0);

        let layout = now_playing_layout_for(230, 145, "split", "spotify");
        let mut live = DeckLiveData {
            kind: DeckLiveKind::NowPlaying,
            style: "split".into(),
            variant: "spotify".into(),
            state: 2,
            ..DeckLiveData::default()
        };
        apply_now_playing_layout(&mut live, &layout);
        ui.set_tiles(ModelRc::new(VecModel::from(vec![DeckTile {
            left: 0.05,
            top: 0.15,
            width: 230.0 / 1024.0,
            height: 145.0 / 600.0,
            name: "Spotify".into(),
            label: "Spotify".into(),
            live,
            ..DeckTile::default()
        }])));
        ui.show().unwrap();

        let marks: Vec<_> =
            ElementHandle::find_by_element_id(&ui, "NowPlayingSpotify::too-small-mark").collect();
        let reasons: Vec<_> =
            ElementHandle::find_by_element_id(&ui, "NowPlayingSpotify::too-small-reason").collect();
        assert_eq!(
            marks.len(),
            1,
            "1x1 Spotify tile must draw the Spotify mark"
        );
        assert_eq!(
            reasons.len(),
            1,
            "1x1 Spotify tile must draw the resize reason"
        );
        assert!(marks[0].size().width >= 21.0 && marks[0].size().height >= 21.0);
        assert!(reasons[0].size().width > 0.0 && reasons[0].size().height > 0.0);
    }

    /// Shows one playing Spotify Now playing Tile of `w`x`h` design pixels on a 1024x600 Virtual
    /// Device, after `edit` adjusts what it draws.
    fn spotify_window(
        w: u16,
        h: u16,
        style: &str,
        edit: impl FnOnce(&mut DeckLiveData),
    ) -> crate::VirtualWindow {
        use crate::{DeckTile, VirtualWindow};
        use slint::{ComponentHandle, LogicalSize, ModelRc, VecModel};

        crate::ui_tests::init();
        let ui = VirtualWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(1024.0, 600.0));
        ui.set_screen_w(1024.0);
        ui.set_screen_h(600.0);
        let layout = now_playing_layout_for(w, h, style, "spotify");
        let mut live = DeckLiveData {
            kind: DeckLiveKind::NowPlaying,
            style: style.into(),
            variant: "spotify".into(),
            title: "Track".into(),
            artist: "Artist".into(),
            state: 2,
            ..DeckLiveData::default()
        };
        apply_now_playing_layout(&mut live, &layout);
        edit(&mut live);
        ui.set_tiles(ModelRc::new(VecModel::from(vec![DeckTile {
            left: 0.02,
            top: 0.15,
            width: f32::from(w) / 1024.0,
            height: f32::from(h) / 600.0,
            name: "Spotify".into(),
            label: "Spotify".into(),
            live,
            ..DeckTile::default()
        }])));
        ui.show().unwrap();
        ui
    }

    #[test]
    fn spotify_tile_controls_use_the_shared_playback_icons() {
        use i_slint_backend_testing::ElementHandle;

        let icons = |w: u16, h: u16| {
            let ui = spotify_window(w, h, "pads", |_| {});
            let id = "NowPlayingSpotify::control-icon";
            let icons: Vec<_> = ElementHandle::find_by_element_id(&ui, id).collect();
            assert!(icons.iter().all(|icon| icon.size().width > 0.0));
            icons.len()
        };
        // Shuffle, previous, pause, next and repeat are the shared MediaGlyphs paths, not font
        // glyphs: five on a 4x1 row and a 2x2 Tile, the three core ones on a 1x2 Tile.
        assert_eq!(icons(968, 145), 5, "4x1");
        assert_eq!(icons(476, 306), 5, "2x2");
        assert_eq!(icons(230, 306), 3, "1x2");
    }

    #[test]
    fn spotify_tile_lights_shuffle_and_repeat_from_the_live_values() {
        use i_slint_backend_testing::ElementHandle;

        let lit = |shuffle: bool, repeat: i32| {
            let ui = spotify_window(968, 145, "pads", |live| {
                live.shuffle = shuffle;
                live.repeat = repeat;
            });
            ElementHandle::find_by_element_id(&ui, "NowPlayingSpotify::lit-mark").count()
        };
        assert_eq!(lit(false, 0), 0, "both off");
        assert_eq!(lit(true, 0), 1, "shuffle on");
        assert_eq!(lit(false, 1), 1, "repeat all");
        assert_eq!(lit(true, 2), 2, "shuffle on, repeat one");
        // The `repeat` stream: 0 off, 1 all, 2 one; anything else draws off.
        assert_eq!(
            [None, Some(0.0), Some(1.0), Some(2.0), Some(3.0)].map(repeat_mode),
            [0, 0, 1, 2, 0]
        );
    }

    #[test]
    fn the_spotify_cover_and_title_are_named_open_in_spotify() {
        use i_slint_backend_testing::ElementHandle;

        let named = |state: i32, w: u16, h: u16, style: &str| {
            let ui = spotify_window(w, h, style, |live| live.state = state);
            ElementHandle::find_by_accessible_label(&ui, "Open in Spotify").count()
        };
        assert_eq!(named(2, 476, 306, "split"), 2, "the cover and the title");
        assert_eq!(named(1, 476, 306, "pads"), 2, "paused");
        assert_eq!(
            named(2, 230, 306, "text"),
            1,
            "no cover: the title is the link"
        );
        assert_eq!(
            named(0, 476, 306, "split"),
            0,
            "nothing playing opens nothing"
        );
    }

    /// Every accessible value labelled `label` in the window.
    fn accessible_values(ui: &crate::VirtualWindow, label: &str) -> Vec<String> {
        i_slint_backend_testing::ElementHandle::find_by_accessible_label(ui, label)
            .map(|element| element.accessible_value().unwrap_or_default().to_string())
            .collect()
    }

    #[test]
    fn spotify_progress_ticks_on_while_playing_and_holds_while_paused() {
        use std::time::Duration;

        for (state, after) in [(2, "1:15 / 3:20"), (1, "1:12 / 3:20")] {
            let ui = spotify_window(476, 306, "split", |live| {
                live.state = state;
                live.has_progress = true;
                live.progress_ms = 72_000.0;
                live.duration_ms = 200_000.0;
            });
            let label = "Playback position";
            assert_eq!(accessible_values(&ui, label), ["1:12 / 3:20"], "{state}");
            for _ in 0..3 {
                i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(1_000));
            }
            assert_eq!(accessible_values(&ui, label), [after], "state {state}");
        }
    }

    #[test]
    fn spotify_volume_and_like_show_with_their_live_values() {
        use i_slint_backend_testing::ElementHandle;

        let ui = spotify_window(476, 306, "split", |live| {
            live.has_volume = true;
            live.volume_level = 36.0;
            live.liked = 1;
        });
        assert_eq!(accessible_values(&ui, "Volume"), ["36%"]);
        for label in ["Volume down", "Volume up", "Liked"] {
            assert_eq!(
                ElementHandle::find_by_accessible_label(&ui, label).count(),
                1,
                "{label}"
            );
        }
        // Not liked yet: the outline heart, named Like.
        let ui = spotify_window(476, 306, "split", |live| live.liked = 0);
        assert_eq!(
            ElementHandle::find_by_accessible_label(&ui, "Like").count(),
            1
        );
        // Volume and Like unknown: neither is drawn.
        let ui = spotify_window(476, 306, "split", |live| live.liked = -1);
        for label in ["Volume", "Volume down", "Volume up", "Like", "Liked"] {
            assert_eq!(
                ElementHandle::find_by_accessible_label(&ui, label).count(),
                0,
                "{label}"
            );
        }
    }

    #[test]
    fn spotify_extras_follow_the_tile_size() {
        let known = |live: &mut DeckLiveData| {
            live.has_volume = true;
            live.volume_level = 36.0;
            live.has_progress = true;
            live.progress_ms = 72_000.0;
            live.duration_ms = 200_000.0;
            live.liked = 1;
        };
        // 2x2: everything. 4x1: the seek bar only. 1x2: none of them.
        for (w, h, extras) in [(476, 306, 3), (968, 145, 1), (230, 306, 0)] {
            let ui = spotify_window(w, h, "pads", known);
            let drawn = ["Playback position", "Volume", "Liked"]
                .into_iter()
                .filter(|label| !accessible_values(&ui, label).is_empty())
                .count();
            assert_eq!(drawn, extras, "{w}x{h}");
        }
    }

    #[test]
    fn render_reads_the_spotify_live_values() {
        use std::time::{Duration, Instant};
        use td_core::{
            Layout,
            layout::{Action, Page, StreamType},
        };
        use td_link::{
            Session, SessionConfig,
            live::{LiveSet, layout_ref, set_live},
            xfer,
        };

        let mut layout =
            Layout::parse(include_bytes!("../../../../../schema/examples/media.json")).unwrap();
        let Page::Grid { tiles, .. } = &mut layout.pages[0] else {
            panic!("media grid")
        };
        tiles[2].action = Action::Widget {
            source: "spotify".into(),
            field: "title".into(),
            account: String::new(),
        };
        let streams = tiles[2].streams.get_or_insert_with(Default::default);
        for id in [
            "shuffle", "repeat", "volume", "progress", "duration", "liked",
        ] {
            streams.insert(id.into(), StreamType::Number);
        }
        let screen = ScreenSize { w: 1024, h: 600 };
        let start = Instant::now();
        let (deck, carrier) = td_virtual::Deck::open_with_clock(
            "020000000001".into(),
            "Deck".into(),
            screen,
            None,
            move || start,
        )
        .unwrap();
        let (session, _incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
        session.identity(Duration::from_secs(2)).unwrap();
        xfer::put_layout(&session, layout.orientation, &layout).unwrap();
        let reference = layout_ref(&layout.to_canonical_json());
        for (stream, value) in [
            ("state", 2.0),
            ("shuffle", 1.0),
            ("repeat", 2.0),
            ("volume", 36.0),
            ("progress", 72_000.0),
            ("duration", 200_000.0),
            ("liked", 1.0),
        ] {
            set_live(
                &session,
                &LiveSet {
                    layout: &reference,
                    page: "media",
                    tile: "playing",
                    stream,
                    n: 1,
                    ttl_ms: 1_000,
                    value: &LiveValue::Number(value),
                },
            )
            .unwrap();
        }
        let data = render(&deck.view().tiles[2], screen);
        assert_eq!(data.variant, "spotify");
        assert!(data.shuffle);
        assert_eq!(data.repeat, 2);
        assert!(data.has_volume);
        assert_eq!(data.volume_level, 36.0);
        assert!(data.has_progress);
        assert_eq!((data.progress_ms, data.duration_ms), (72_000.0, 200_000.0));
        assert_eq!(data.liked, 1);
        assert_eq!(data.drag_level, -1.0);
        // The 2x2 Tile has room for all of them.
        assert!(data.progress_width > 0.0 && data.volume_width > 0.0 && data.like_size > 0.0);
    }

    #[test]
    fn plain_poster_keeps_cached_cover_when_state_stream_is_missing() {
        use crate::{DeckTile, VirtualWindow};
        use i_slint_backend_testing::ElementHandle;
        use slint::{
            ComponentHandle, Image, LogicalSize, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel,
        };

        crate::ui_tests::init();
        let ui = VirtualWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(1024.0, 600.0));
        ui.set_screen_w(1024.0);
        ui.set_screen_h(600.0);

        let cover = Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::new(32, 32));
        let layout = now_playing_layout_for(476, 306, "poster", "");
        let mut live = DeckLiveData {
            kind: DeckLiveKind::NowPlaying,
            style: "poster".into(),
            variant: "".into(),
            state: -1,
            cover: cover.clone(),
            ..DeckLiveData::default()
        };
        apply_now_playing_layout(&mut live, &layout);
        ui.set_tiles(ModelRc::new(VecModel::from(vec![DeckTile {
            left: 0.05,
            top: 0.15,
            width: 476.0 / 1024.0,
            height: 306.0 / 600.0,
            name: "Poster".into(),
            label: "Poster".into(),
            live: live.clone(),
            ..DeckTile::default()
        }])));
        ui.show().unwrap();
        assert_eq!(
            ElementHandle::find_by_element_id(&ui, "NowPlayingPoster::poster-cover").count(),
            1,
            "plain Poster must keep cached cover when state is -1"
        );

        live.state = 0;
        ui.set_tiles(ModelRc::new(VecModel::from(vec![DeckTile {
            left: 0.05,
            top: 0.15,
            width: 476.0 / 1024.0,
            height: 306.0 / 600.0,
            name: "Poster".into(),
            label: "Poster".into(),
            live,
            ..DeckTile::default()
        }])));
        assert_eq!(
            ElementHandle::find_by_element_id(&ui, "NowPlayingPoster::poster-cover").count(),
            0,
            "plain Poster hides cover when stopped (state == 0)"
        );
    }

    /// A Virtual Device whose one Page is a `rows`x4 grid holding only a Spotify Now playing
    /// Tile at `cell` (row, column, rows, columns) that declares every stream the Spotify look
    /// draws, after `values` reach it over td-link.
    struct SpotifyDeck {
        deck: td_virtual::Deck,
        _session: td_link::Session,
        _incoming: td_link::IncomingReceiver,
    }

    impl SpotifyDeck {
        fn open(rows: u8, cell: [u8; 4], values: &[(&str, LiveValue)]) -> Self {
            use std::time::{Duration, Instant};
            use td_link::{
                Session, SessionConfig,
                live::{LiveSet, layout_ref, set_live},
                xfer,
            };

            let [row, col, row_span, col_span] = cell;
            let layout = td_core::Layout::parse(
                &serde_json::to_vec(&serde_json::json!({
                    "schema": 4, "name": "Spotify", "orientation": "landscape",
                    "pages": [{"id": "page", "title": "Spotify", "kind": "grid",
                        "rows": rows, "cols": 4,
                        "tiles": [{"id": "spotify", "label": "Spotify", "row": row,
                            "col": col, "rowSpan": row_span, "colSpan": col_span,
                            "icon": null, "render": "now-playing", "style": "split",
                            "streams": {"title": "text", "artist": "text", "cover": "image",
                                "state": "number", "shuffle": "number", "repeat": "number",
                                "volume": "number", "progress": "number",
                                "duration": "number", "liked": "number"},
                            "action": {"type": "widget", "source": "spotify",
                                "field": "title", "account": ""}}]}]
                }))
                .unwrap(),
            )
            .unwrap();
            let start = Instant::now();
            let (deck, carrier) = td_virtual::Deck::open_with_clock(
                "020000000001".into(),
                "Deck".into(),
                ScreenSize { w: 1024, h: 600 },
                None,
                move || start,
            )
            .unwrap();
            let (session, incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
            session.identity(Duration::from_secs(2)).unwrap();
            xfer::put_layout(&session, layout.orientation, &layout).unwrap();
            let reference = layout_ref(&layout.to_canonical_json());
            for (stream, value) in values {
                set_live(
                    &session,
                    &LiveSet {
                        layout: &reference,
                        page: "page",
                        tile: "spotify",
                        stream,
                        n: 1,
                        ttl_ms: 5_000,
                        value,
                    },
                )
                .unwrap();
            }
            Self {
                deck,
                _session: session,
                _incoming: incoming,
            }
        }

        /// The Virtual Device window drawing this Device's Page, as the app draws it.
        fn window(&self) -> crate::VirtualWindow {
            use slint::{ComponentHandle, LogicalSize};

            crate::ui_tests::init();
            let ui = crate::VirtualWindow::new().unwrap();
            ui.window().set_size(LogicalSize::new(1024.0, 600.0));
            super::super::tiles::render(&ui, &self.deck.view());
            ui.show().unwrap();
            ui
        }
    }

    /// A track playing with shuffle on, repeat one and every extra known; `volume` leaves the
    /// volume out, as for a playback device without volume control.
    fn playing_values(volume: bool) -> Vec<(&'static str, LiveValue)> {
        let mut values = vec![
            ("title", LiveValue::Text("Track".into())),
            ("artist", LiveValue::Text("Artist".into())),
            ("state", LiveValue::Number(2.0)),
            ("shuffle", LiveValue::Number(1.0)),
            ("repeat", LiveValue::Number(2.0)),
            ("progress", LiveValue::Number(72_000.0)),
            ("duration", LiveValue::Number(200_000.0)),
            ("liked", LiveValue::Number(1.0)),
        ];
        if volume {
            values.push(("volume", LiveValue::Number(36.0)));
        }
        values
    }

    #[test]
    fn a_virtual_device_lights_shuffle_and_repeat_one_from_their_streams() {
        use i_slint_backend_testing::ElementHandle;

        // The operator's wide Tiles on a 4x4 grid: 4x2 and 4x1.
        for cell in [[0, 0, 2, 4], [0, 0, 1, 4]] {
            let deck = SpotifyDeck::open(4, cell, &playing_values(true));
            let data = render(&deck.deck.view().tiles[0], ScreenSize { w: 1024, h: 600 });
            assert!(data.shuffle_repeat, "{cell:?} draws shuffle and repeat");
            assert!(data.shuffle && data.repeat == 2, "{cell:?}");
            let ui = deck.window();
            let count = |id| ElementHandle::find_by_element_id(&ui, id).count();
            assert_eq!(
                count("NowPlayingSpotify::lit-mark"),
                2,
                "{cell:?} shuffle and repeat draw lit"
            );
            assert_eq!(
                count("NowPlayingSpotify::repeat-one"),
                1,
                "{cell:?} repeat one keeps its 1"
            );
        }
        // Off: nothing lit, and repeat all has no 1.
        let mut values = playing_values(true);
        values.retain(|(stream, _)| *stream != "shuffle");
        values.push(("shuffle", LiveValue::Number(0.0)));
        values.retain(|(stream, _)| *stream != "repeat");
        values.push(("repeat", LiveValue::Number(1.0)));
        let ui = SpotifyDeck::open(4, [0, 0, 2, 4], &values).window();
        let count = |id| ElementHandle::find_by_element_id(&ui, id).count();
        assert_eq!(count("NowPlayingSpotify::lit-mark"), 1, "repeat all only");
        assert_eq!(count("NowPlayingSpotify::repeat-one"), 0);
    }

    #[test]
    fn the_operators_wide_tiles_on_a_4x4_grid_show_volume() {
        use i_slint_backend_testing::ElementHandle;

        let count = |ui: &crate::VirtualWindow, label| {
            ElementHandle::find_by_accessible_label(ui, label).count()
        };
        // 4x2 (968x226): the slider and its steps, the seek bar and Like.
        let ui = SpotifyDeck::open(4, [0, 0, 2, 4], &playing_values(true)).window();
        assert_eq!(accessible_values(&ui, "Volume"), ["36%"]);
        assert_eq!(
            accessible_values(&ui, "Playback position"),
            ["1:12 / 3:20"]
        );
        for label in ["Volume down", "Volume up", "Liked"] {
            assert_eq!(count(&ui, label), 1, "4x2 {label}");
        }
        // 4x1 (968x105): no room for the slider, so the volume steps beside the controls.
        let ui = SpotifyDeck::open(4, [0, 0, 1, 4], &playing_values(true)).window();
        assert!(accessible_values(&ui, "Volume").is_empty(), "4x1 slider");
        for label in ["Volume down", "Volume up"] {
            assert_eq!(count(&ui, label), 1, "4x1 {label}");
        }
        // A playback device without volume control sends no volume: nothing for volume shows.
        for cell in [[0, 0, 2, 4], [0, 0, 1, 4]] {
            let ui = SpotifyDeck::open(4, cell, &playing_values(false)).window();
            for label in ["Volume", "Volume down", "Volume up"] {
                assert_eq!(count(&ui, label), 0, "{cell:?} {label}");
            }
        }
    }

    #[test]
    fn a_loading_cover_draws_the_skeleton_and_a_decoded_one_replaces_it() {
        use i_slint_backend_testing::ElementHandle;
        use slint::{Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};

        let shown = |loading: bool, cover: Option<Image>| {
            let ui = spotify_window(476, 306, "split", |_| {});
            ui.set_tile_cover_loading(ModelRc::new(VecModel::from(vec![loading])));
            let images = vec![cover.unwrap_or_default()];
            ui.set_tile_images(ModelRc::new(VecModel::from(images)));
            let count = |id| ElementHandle::find_by_element_id(&ui, id).count();
            (
                count("SpotifyArt::cover-skeleton"),
                count("SpotifyArt::spotify-cover"),
            )
        };
        let cover = Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::new(32, 32));
        assert_eq!(shown(true, None), (1, 0), "loading: the skeleton, no art");
        assert_eq!(shown(false, None), (0, 0), "no cover: the placeholder");
        assert_eq!(shown(false, Some(cover)), (0, 1), "decoded: the cover");
    }

    #[test]
    fn the_lit_accent_reads_on_every_spotify_surface() {
        use slint::{Color, ComponentHandle, language::ColorScheme};

        // WCAG relative luminance and contrast ratio.
        fn luminance(color: Color) -> f64 {
            let channel = |value: u8| {
                let value = f64::from(value) / 255.0;
                if value <= 0.040_45 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * channel(color.red())
                + 0.7152 * channel(color.green())
                + 0.0722 * channel(color.blue())
        }
        fn contrast(a: Color, b: Color) -> f64 {
            let (a, b) = (luminance(a), luminance(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        }

        crate::ui_tests::init();
        let ui = crate::VirtualWindow::new().unwrap();
        for (scheme, high_contrast) in [
            (ColorScheme::Light, false),
            (ColorScheme::Dark, false),
            (ColorScheme::Light, true),
            (ColorScheme::Dark, true),
        ] {
            ui.set_appearance(scheme);
            slint::platform::update_timers_and_animations();
            let theme = ui.global::<crate::Theme>();
            theme.set_high_contrast(high_contrast);
            let accent = theme.get_accent().color();
            // The surfaces a lit control sits on: the Tile, the Poster dock and the Pads pad
            // (SpotifyTheme's bg, panel-bg and pad-bg), or High contrast's window and buttons.
            let surfaces = if high_contrast {
                let colors = theme.get_contrast();
                vec![colors.window, colors.button_face]
            } else if theme.get_dark() {
                vec![
                    Color::from_rgb_u8(0x00, 0x00, 0x00),
                    Color::from_rgb_u8(0x19, 0x14, 0x14),
                    Color::from_rgb_u8(0x20, 0x20, 0x20),
                ]
            } else {
                vec![
                    Color::from_rgb_u8(0xff, 0xff, 0xff),
                    Color::from_rgb_u8(0xf3, 0xf4, 0xf6),
                    Color::from_rgb_u8(0xee, 0xf0, 0xf3),
                ]
            };
            for surface in surfaces {
                let ratio = contrast(accent, surface);
                assert!(
                    ratio >= 3.0,
                    "{scheme:?} high contrast {high_contrast}: {accent:?} on {surface:?} is \
                     {ratio:.2}:1"
                );
            }
        }
    }
}
