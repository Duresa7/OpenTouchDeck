use std::{
    env, fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use slint::{
    ComponentHandle, PhysicalSize, Timer, TimerMode,
    winit_030::{
        SlintEvent,
        winit::{event_loop::EventLoop, platform::windows::EventLoopBuilderExtWindows},
    },
};
use td_core::{
    Layout,
    live::{LiveValue, ScreenSize},
};
use td_link::{
    Session, SessionConfig,
    live::{LiveSet, layout_ref, set_live},
    xfer,
};

use crate::{VirtualWindow, snapshot_timer, virtual_device::render};

#[test]
#[ignore = "renders two native Windows snapshots via TOUCHDECK_SNAPSHOT_DIR"]
fn live_tile_snapshots() {
    let dir = PathBuf::from(env::var_os("TOUCHDECK_SNAPSHOT_DIR").expect("snapshot directory"));
    fs::create_dir_all(&dir).unwrap();
    let mut builder = EventLoop::<SlintEvent>::with_user_event();
    builder.with_any_thread(true);
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .with_winit_event_loop_builder(builder)
        .select()
        .unwrap();

    let layout = Layout::parse(include_bytes!(
        "../../../../td-virtual/tests/fixtures/live.json"
    ))
    .unwrap();
    let size = ScreenSize { w: 1920, h: 1080 };
    let elapsed = Arc::new(AtomicU64::new(0));
    let clock = elapsed.clone();
    let start = Instant::now();
    let (deck, carrier) = td_virtual::Deck::open_with_clock(
        "020000000001".into(),
        "Desk".into(),
        size,
        None,
        move || start + Duration::from_millis(clock.load(Ordering::Relaxed)),
    )
    .unwrap();
    let (session, _incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
    session.identity(Duration::from_secs(2)).unwrap();
    xfer::put_layout(&session, layout.orientation, &layout).unwrap();
    let reference = layout_ref(&layout.to_canonical_json());
    for (tile, stream, value) in [
        (
            "cpu",
            "value",
            LiveValue::Series(vec![
                18.0, 22.0, 20.0, 32.0, 41.0, 32.0, 38.0, 30.0, 39.0, 51.0, 36.0, 31.0, 25.0, 40.0,
                56.0, 46.0, 74.0, 87.0, 72.0, 69.0, 79.0, 56.0, 58.0, 47.0, 57.0, 48.0, 32.0, 37.0,
                28.0, 34.0, 48.0, 37.0,
            ]),
        ),
        ("volume", "value", LiveValue::Number(0.67)),
        ("volume", "muted", LiveValue::Number(1.0)),
        (
            "playing",
            "title",
            LiveValue::Text("Night Drive (Extended Studio Session)".into()),
        ),
        (
            "playing",
            "artist",
            LiveValue::Text("The Midnight Signals".into()),
        ),
        ("playing", "state", LiveValue::Number(2.0)),
        (
            "playing",
            "cover",
            LiveValue::Image(Some(format!("sha256:{}", "a".repeat(64)))),
        ),
    ] {
        set_live(
            &session,
            &LiveSet {
                layout: &reference,
                page: "live",
                tile,
                stream,
                n: 1,
                ttl_ms: 1000,
                value: &value,
            },
        )
        .unwrap();
    }

    let ui = VirtualWindow::new().unwrap();
    ui.window()
        .set_size(PhysicalSize::new(u32::from(size.w), u32::from(size.h)));
    render(&ui, &deck.view());
    ui.show().unwrap();
    let _snapshots = snapshot_timer(dir.clone(), "request", ui.as_weak());
    let fresh = dir.join("live-fresh.png");
    let stale = dir.join("live-stale.png");
    assert!(
        !fresh.exists() && !stale.exists(),
        "use a fresh snapshot directory"
    );
    fs::write(dir.join("request"), "live-fresh.png").unwrap();
    let weak = ui.as_weak();
    let steps = Timer::default();
    steps.start(TimerMode::Repeated, Duration::from_millis(40), move || {
        if fresh.exists() && elapsed.load(Ordering::Relaxed) == 0 {
            elapsed.store(1000, Ordering::Relaxed);
            render(&weak.unwrap(), &deck.view());
            fs::write(dir.join("request"), "live-stale.png").unwrap();
        }
        if stale.exists() || start.elapsed() > Duration::from_secs(5) {
            slint::quit_event_loop().unwrap();
        }
    });
    slint::run_event_loop().unwrap();
    ui.hide().unwrap();

    let dir = PathBuf::from(env::var_os("TOUCHDECK_SNAPSHOT_DIR").unwrap());
    for name in ["live-fresh.png", "live-stale.png"] {
        let file = fs::File::open(dir.join(name)).unwrap();
        let png = png::Decoder::new(file).read_info().unwrap();
        assert_eq!((png.info().width, png.info().height), (1920, 1080));
    }
}

/// Generates a vivid 256x256 synthetic square album cover with a crisp outer frame and geometric
/// horizon so any accidental cropping, blurring or stretching is immediately visible in snapshots.
fn synthetic_album_art() -> slint::Image {
    use slint::{Rgba8Pixel, SharedPixelBuffer};

    const SIDE: u32 = 256;
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(SIDE, SIDE);
    let pixels = buf.make_mut_slice();
    for y in 0..SIDE {
        for x in 0..SIDE {
            let border = x < 6 || y < 6 || x >= SIDE - 6 || y >= SIDE - 6;
            let inner_ring = x < 12 || y < 12 || x >= SIDE - 12 || y >= SIDE - 12;
            let dx = x as f32 - 128.0;
            let dy = y as f32 - 104.0;
            let dist = (dx * dx + dy * dy).sqrt();
            let (r, g, b) = if border {
                // Distinct bright teal outer frame — disappears if the artwork is cropped.
                (40, 220, 195)
            } else if inner_ring {
                (18, 24, 38)
            } else if dist < 44.0 {
                // Warm amber sun.
                (250, 196, 72)
            } else if dist < 52.0 {
                // Sun halo ring.
                (244, 114, 96)
            } else if y > 160 {
                // Deep ocean horizon with subtle horizontal bands.
                let band = if (y / 8) % 2 == 0 { 16 } else { 0 };
                (24 + band, 44 + band, 92 + band)
            } else {
                // Sunset sky gradient.
                let t = y as f32 / 160.0;
                (
                    (36.0 + 180.0 * t) as u8,
                    (28.0 + 64.0 * t) as u8,
                    (96.0 + 48.0 * (1.0 - t)) as u8,
                )
            };
            pixels[(y * SIDE + x) as usize] = Rgba8Pixel { r, g, b, a: 255 };
        }
    }
    slint::Image::from_rgba8(buf)
}

#[test]
#[ignore = "renders 36 Spotify look snapshots (4 looks x mixed/one-row/4x4 grid x light/dark/high-contrast) via TOUCHDECK_SNAPSHOT_DIR"]
// Each snapshot has a stale Tile; the check after rendering proves its mark is never dimmed.
fn spotify_tile_look_snapshots() {
    use slint::{ModelRc, VecModel, language::ColorScheme};
    use td_core::live::{cell_rect, now_playing_layout_for};

    use crate::{DeckLiveData, DeckLiveKind, DeckTile, Theme};

    let dir = PathBuf::from(env::var_os("TOUCHDECK_SNAPSHOT_DIR").expect("snapshot directory"));
    fs::create_dir_all(&dir).unwrap();

    let mut builder = EventLoop::<SlintEvent>::with_user_event();
    builder.with_any_thread(true);
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .with_winit_event_loop_builder(builder)
        .select()
        .unwrap();

    let screen = ScreenSize { w: 1920, h: 1080 };
    let cover = synthetic_album_art();

    /// The look a case draws: "split", or "split-rows" for the one-row snapshot and
    /// "split-4x4" for the 4x4 grid one.
    fn look(case: &str) -> &str {
        case.split('-').next().unwrap_or(case)
    }

    /// The grid a case's Page uses: 4x4 for the operator's sizes, otherwise 3 rows of 4.
    fn grid(case: &str) -> [u8; 2] {
        if case.ends_with("-4x4") {
            [4, 4]
        } else {
            [3, 4]
        }
    }

    /// The Tiles of one snapshot: (cell, state, pressed part, stale).
    fn specs(case: &str) -> Vec<([u8; 4], i32, &'static str, bool)> {
        let style = look(case);
        if case.ends_with("-4x4") {
            // The wide Tiles of a 4x4 grid: 4x2 (968x226 design px) with the volume slider, 4x1
            // (968x105) with the volume steps, and two 2x1, one of them paused.
            return vec![
                ([0, 0, 2, 4], 2, "", false),
                ([2, 0, 1, 4], 2, "", false),
                ([3, 0, 1, 2], 2, "", false),
                ([3, 2, 1, 2], 1, "", false),
            ];
        }
        if case.ends_with("-rows") {
            // One-row Tiles: 4x1, 3x1 beside a 1x1, and two 2x1, one of them paused.
            return vec![
                ([0, 0, 1, 4], 2, "", false),
                ([1, 0, 1, 3], 2, "", false),
                ([1, 3, 1, 1], 2, "", false),
                ([2, 0, 1, 2], 2, "", false),
                ([2, 2, 1, 2], 1, "", false),
            ];
        }
        let mut specs = vec![
            // Large 2x2 (476x306 design px): 8 px radius, full logo, five controls.
            ([0, 0, 2, 2], 2, "", false),
            // Medium 2x1 (476x145 design px): 4 px radius (text omits art in limited space).
            ([0, 2, 1, 2], 2, "", false),
            // Medium 2x1 Paused and stale: the content dims, the official mark doesn't.
            ([2, 0, 1, 2], 1, "", true),
        ];
        // Add a tall-narrow 1x2 (230x306, standalone Spotify icon) for vertical-friendly looks,
        // or a second 2x1 Paused tile for side-by-side split. Both show a pressed title link.
        if td_core::live::spotify_variant_fits(ScreenSize { w: 230, h: 306 }, style) {
            specs.push(([1, 2, 2, 1], 2, "open", false));
        } else {
            specs.push(([1, 2, 1, 2], 1, "open", false));
        }
        // Small 1x1 (230x145): too small for the Spotify look; shows icon + "Make this Tile larger".
        specs.push(([2, 3, 1, 1], 2, "", false));
        specs
    }

    fn build_tiles(case: &str, screen: ScreenSize) -> ModelRc<DeckTile> {
        let style = look(case);
        let unit = f64::from(screen.w.min(screen.h)) / 600.0;
        let long_title =
            "Midnight Transmission Over The Pacific (Extended Anniversary Studio Remaster)";
        let long_artist = "The Electronic Cartographers featuring Aurora Borealis Chamber Ensemble";

        let tiles: Vec<DeckTile> = specs(case)
            .into_iter()
            .map(|(cell, state, pressed, stale)| {
                let rect = cell_rect(screen, false, grid(case), cell).unwrap();
                let dw = (f64::from(rect.w) / unit) as u16;
                let dh = (f64::from(rect.h) / unit) as u16;
                let layout = now_playing_layout_for(dw, dh, style, "spotify");
                let mut live = DeckLiveData {
                    kind: DeckLiveKind::NowPlaying,
                    style: style.into(),
                    variant: "spotify".into(),
                    title: long_title.into(),
                    artist: long_artist.into(),
                    state,
                    stale,
                    pressed_part: pressed.into(),
                    // Playing Tiles show shuffle lit; repeat shows one, or all on a paused Tile.
                    shuffle: state == 2,
                    repeat: if state == 2 { 2 } else { 1 },
                    // Volume, a track 1:12 into 3:20 and Like, where the size draws them.
                    has_volume: true,
                    volume_level: 36.0,
                    has_progress: true,
                    progress_ms: 72_000.0,
                    duration_ms: 200_000.0,
                    liked: i32::from(state == 2),
                    drag_level: -1.0,
                    ..DeckLiveData::default()
                };
                super::apply_now_playing_layout(&mut live, &layout);
                DeckTile {
                    left: rect.x as f32 / f32::from(screen.w),
                    top: rect.y as f32 / f32::from(screen.h),
                    width: f32::from(rect.w) / f32::from(screen.w),
                    height: f32::from(rect.h) / f32::from(screen.h),
                    name: format!("Spotify {style}").into(),
                    label: format!("Spotify {style}").into(),
                    live,
                    ..DeckTile::default()
                }
            })
            .collect();
        ModelRc::new(VecModel::from(tiles))
    }

    fn apply_case(
        ui: &VirtualWindow,
        style: &str,
        theme_name: &str,
        scheme: ColorScheme,
        hc: bool,
        screen: ScreenSize,
        cover: &slint::Image,
    ) {
        ui.set_appearance(scheme);
        ui.global::<Theme>().set_high_contrast(hc);
        ui.set_page_title(format!("Spotify · {style} · {theme_name}").into());
        ui.set_tiles(build_tiles(style, screen));
        // The cover reaches each look the way a sent cover does: through the image loader's row.
        let covers = vec![cover.clone(); specs(style).len()];
        ui.set_tile_images(ModelRc::new(VecModel::from(covers)));
    }

    let looks = ["split", "poster", "pads", "text"];
    let rows = ["split-rows", "poster-rows", "pads-rows", "text-rows"];
    let grid4 = ["split-4x4", "poster-4x4", "pads-4x4", "text-4x4"];
    let cases: Vec<(&'static str, &'static str, ColorScheme, bool, String)> = looks
        .into_iter()
        .chain(rows)
        .chain(grid4)
        .flat_map(|style| {
            [
                ("light", ColorScheme::Light, false),
                ("dark", ColorScheme::Dark, false),
                ("high-contrast", ColorScheme::Dark, true),
            ]
            .into_iter()
            .map(move |(theme_name, scheme, hc)| {
                (
                    style,
                    theme_name,
                    scheme,
                    hc,
                    format!("{style}-{theme_name}.png"),
                )
            })
        })
        .collect();

    for (_, _, _, _, filename) in &cases {
        let path = dir.join(filename);
        if path.exists() {
            fs::remove_file(&path).unwrap();
        }
    }

    let ui = VirtualWindow::new().unwrap();
    ui.window()
        .set_size(PhysicalSize::new(u32::from(screen.w), u32::from(screen.h)));
    ui.set_screen_w(f32::from(screen.w));
    ui.set_screen_h(f32::from(screen.h));
    ui.set_page_index(0);
    ui.set_page_count(1);
    ui.set_strips(true);

    let first = &cases[0];
    apply_case(&ui, first.0, first.1, first.2, first.3, screen, &cover);
    ui.show().unwrap();
    let _snapshots = snapshot_timer(dir.clone(), "request", ui.as_weak());
    fs::write(dir.join("request"), &first.4).unwrap();

    let weak = ui.as_weak();
    let started = Instant::now();
    let index = std::cell::Cell::new(0usize);
    let cases_for_timer = cases.clone();
    let dir_for_timer = dir.clone();
    let cover_for_timer = cover.clone();
    let steps = Timer::default();
    steps.start(TimerMode::Repeated, Duration::from_millis(50), move || {
        let current = index.get();
        if started.elapsed() > Duration::from_secs(30) {
            slint::quit_event_loop().unwrap();
            return;
        }
        if dir_for_timer.join(&cases_for_timer[current].4).exists() {
            let next = current + 1;
            if next >= cases_for_timer.len() {
                slint::quit_event_loop().unwrap();
            } else {
                index.set(next);
                let case = &cases_for_timer[next];
                apply_case(
                    &weak.unwrap(),
                    case.0,
                    case.1,
                    case.2,
                    case.3,
                    screen,
                    &cover_for_timer,
                );
                fs::write(dir_for_timer.join("request"), &case.4).unwrap();
            }
        }
    });
    slint::run_event_loop().unwrap();
    ui.hide().unwrap();

    for (style, theme_name, _, hc, filename) in &cases {
        let path = dir.join(filename);
        assert!(path.exists(), "missing snapshot {}", path.display());
        // Only the mixed snapshots have the stale Tile.
        if style.contains('-') {
            continue;
        }
        let file = fs::File::open(&path).unwrap();
        let mut png = png::Decoder::new(file).read_info().unwrap();
        assert_eq!((png.info().width, png.info().height), (1920, 1080));
        let mut pixels = vec![0; png.output_buffer_size()];
        let frame = png.next_frame(&mut pixels).unwrap();
        let channels = frame.color_type.samples();
        // The stale Tile's mark keeps the official colour at full strength: green on dark,
        // black on light, white in dark High contrast. Dimming would leave none of it.
        let official: [u8; 3] = match (*hc, *theme_name) {
            (true, _) => [255, 255, 255],
            (false, "dark") => [0x1e, 0xd7, 0x60],
            _ => [0, 0, 0],
        };
        let unit = f64::from(screen.w.min(screen.h)) / 600.0;
        let rect = cell_rect(screen, false, [3, 4], [2, 0, 1, 2]).unwrap();
        let layout = now_playing_layout_for(
            (f64::from(rect.w) / unit) as u16,
            (f64::from(rect.h) / unit) as u16,
            style,
            "spotify",
        );
        let mark = layout.mark.expect("the stale Tile draws the mark");
        let at = |design: i32, origin: i32| origin + (f64::from(design) * unit) as i32;
        let (x0, y0) = (at(mark.x, rect.x), at(mark.y, rect.y));
        let (x1, y1) = (
            at(mark.x + i32::from(mark.w), rect.x),
            at(mark.y + i32::from(mark.h), rect.y),
        );
        let full = (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .filter(|(x, y)| {
                let i = (*y as usize * frame.width as usize + *x as usize) * channels;
                pixels[i..i + 3]
                    .iter()
                    .zip(official)
                    .all(|(got, want)| got.abs_diff(want) <= 2)
            })
            .count();
        assert!(
            full > 20,
            "{filename}: the stale Tile's mark is dimmed ({full} official pixels)"
        );
    }
}
