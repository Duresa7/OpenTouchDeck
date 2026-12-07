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
        assert!(data.shuffle_repeat, "a 2x2 Tile has room for shuffle and repeat");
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
}
