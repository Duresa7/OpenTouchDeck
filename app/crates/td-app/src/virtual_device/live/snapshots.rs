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
