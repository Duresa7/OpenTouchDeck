use std::{
    env, fs,
    path::PathBuf,
    time::{Duration, Instant},
};

use slint::{
    ComponentHandle, PhysicalSize, Timer, TimerMode,
    winit_030::{
        SlintEvent,
        winit::{event_loop::EventLoop, platform::windows::EventLoopBuilderExtWindows},
    },
};
use td_core::{Layout, live::ScreenSize};
use td_link::{Session, SessionConfig, xfer};

use crate::{VirtualWindow, snapshot_timer, virtual_device::render};

#[test]
#[ignore = "renders Virtual Device control strip and pull-tab snapshots via TOUCHDECK_SNAPSHOT_DIR"]
fn control_strip_snapshots() {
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

    let deck_for = |w: u16, h: u16| {
        td_virtual::Deck::open(
            "020000000001".into(),
            "Desk".into(),
            ScreenSize { w, h },
            None,
        )
        .unwrap()
    };

    let full_screen_layout = Layout::parse(include_bytes!(
        "../../../../../schema/examples/full-screen.json"
    ))
    .unwrap();
    let (deck_fs, carrier_fs) = deck_for(800, 480);
    let (session_fs, _incoming_fs) = Session::over(carrier_fs, SessionConfig::default()).unwrap();
    session_fs.identity(Duration::from_secs(2)).unwrap();
    xfer::put_layout(
        &session_fs,
        full_screen_layout.orientation,
        &full_screen_layout,
    )
    .unwrap();

    let long_title = "Streaming & Audio Production Controls — Main Deck";

    let (deck_full, _c1) = deck_for(800, 480);
    let ui_full = VirtualWindow::new().unwrap();
    ui_full.window().set_size(PhysicalSize::new(800, 480));
    render(&ui_full, &deck_full.view());
    ui_full.set_floating(false);
    ui_full.set_can_full_screen(true);
    ui_full.set_show_handle(true);
    ui_full.set_controls_open(true);
    ui_full.show().unwrap();

    let (deck_float, _c2) = deck_for(320, 240);
    let ui_float = VirtualWindow::new().unwrap();
    ui_float.window().set_size(PhysicalSize::new(320, 240));
    render(&ui_float, &deck_float.view());
    ui_float.set_floating(true);
    ui_float.set_can_full_screen(true);
    ui_float.set_controls_open(true);
    ui_float.show().unwrap();

    let ui_handle_title = VirtualWindow::new().unwrap();
    ui_handle_title
        .window()
        .set_size(PhysicalSize::new(800, 480));
    render(&ui_handle_title, &deck_full.view());
    ui_handle_title.set_page_title(long_title.into());
    ui_handle_title.set_show_handle(true);
    ui_handle_title.show().unwrap();

    let ui_handle_no_title = VirtualWindow::new().unwrap();
    ui_handle_no_title
        .window()
        .set_size(PhysicalSize::new(800, 480));
    render(&ui_handle_no_title, &deck_full.view());
    ui_handle_no_title.set_page_title("".into());
    ui_handle_no_title.set_show_handle(true);
    ui_handle_no_title.show().unwrap();

    let ui_handle_fs = VirtualWindow::new().unwrap();
    ui_handle_fs.window().set_size(PhysicalSize::new(800, 480));
    render(&ui_handle_fs, &deck_fs.view());
    ui_handle_fs.set_show_handle(true);
    ui_handle_fs.show().unwrap();

    let ui_handle_hint = VirtualWindow::new().unwrap();
    ui_handle_hint
        .window()
        .set_size(PhysicalSize::new(800, 480));
    render(&ui_handle_hint, &deck_full.view());
    ui_handle_hint.set_page_title(long_title.into());
    ui_handle_hint.set_show_handle(true);
    ui_handle_hint.set_hint_visible(true);
    ui_handle_hint.show().unwrap();

    let (deck_1080, _c3) = deck_for(1920, 1080);
    let ui_handle_1080 = VirtualWindow::new().unwrap();
    ui_handle_1080
        .window()
        .set_size(PhysicalSize::new(1920, 1080));
    render(&ui_handle_1080, &deck_1080.view());
    ui_handle_1080.set_page_title(long_title.into());
    ui_handle_1080.set_show_handle(true);
    ui_handle_1080.show().unwrap();

    let shots: &[(&str, &str, (u32, u32))] = &[
        ("request-full", "strip-800x480.png", (800, 480)),
        ("request-float", "strip-320x240-floating.png", (320, 240)),
        ("request-title", "handle-800x480-title.png", (800, 480)),
        (
            "request-no-title",
            "handle-800x480-no-title.png",
            (800, 480),
        ),
        ("request-fs", "handle-800x480-fullscreen.png", (800, 480)),
        ("request-hint", "handle-800x480-hint.png", (800, 480)),
        ("request-1080", "handle-1920x1080.png", (1920, 1080)),
    ];

    let _timers = [
        snapshot_timer(dir.clone(), "request-full", ui_full.as_weak()),
        snapshot_timer(dir.clone(), "request-float", ui_float.as_weak()),
        snapshot_timer(dir.clone(), "request-title", ui_handle_title.as_weak()),
        snapshot_timer(
            dir.clone(),
            "request-no-title",
            ui_handle_no_title.as_weak(),
        ),
        snapshot_timer(dir.clone(), "request-fs", ui_handle_fs.as_weak()),
        snapshot_timer(dir.clone(), "request-hint", ui_handle_hint.as_weak()),
        snapshot_timer(dir.clone(), "request-1080", ui_handle_1080.as_weak()),
    ];

    for &(_, name, _) in shots {
        let _ = fs::remove_file(dir.join(name));
    }

    let start = Instant::now();
    let mut requested = false;
    let steps = Timer::default();
    steps.start(TimerMode::Repeated, Duration::from_millis(50), {
        let dir = dir.clone();
        move || {
            // Wait for the 200 ms strip/hint animations to settle before snapping.
            if !requested && start.elapsed() >= Duration::from_millis(320) {
                requested = true;
                for &(req, name, _) in shots {
                    fs::write(dir.join(req), name).unwrap();
                }
            }
            if shots.iter().all(|&(_, name, _)| dir.join(name).exists())
                || start.elapsed() > Duration::from_secs(10)
            {
                slint::quit_event_loop().unwrap();
            }
        }
    });
    slint::run_event_loop().unwrap();
    for ui in [
        &ui_full,
        &ui_float,
        &ui_handle_title,
        &ui_handle_no_title,
        &ui_handle_fs,
        &ui_handle_hint,
        &ui_handle_1080,
    ] {
        ui.hide().unwrap();
    }

    for &(_, name, expected) in shots {
        let file = fs::File::open(dir.join(name)).unwrap();
        let png = png::Decoder::new(file).read_info().unwrap();
        assert_eq!((png.info().width, png.info().height), expected, "{name}");
    }
}
