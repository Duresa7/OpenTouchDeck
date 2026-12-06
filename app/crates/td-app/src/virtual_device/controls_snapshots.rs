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
use td_core::live::ScreenSize;

use crate::{VirtualWindow, snapshot_timer, virtual_device::render};

#[test]
#[ignore = "renders Virtual Device control strip snapshots via TOUCHDECK_SNAPSHOT_DIR"]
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

    let (deck_full, _c1) = deck_for(800, 480);
    let ui_full = VirtualWindow::new().unwrap();
    ui_full.window().set_size(PhysicalSize::new(800, 480));
    render(&ui_full, &deck_full.view());
    ui_full.set_floating(false);
    ui_full.set_can_full_screen(true);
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

    let _snap_full = snapshot_timer(dir.clone(), "request-full", ui_full.as_weak());
    let _snap_float = snapshot_timer(dir.clone(), "request-float", ui_float.as_weak());

    let full_png = dir.join("strip-800x480.png");
    let float_png = dir.join("strip-320x240-floating.png");
    let _ = fs::remove_file(&full_png);
    let _ = fs::remove_file(&float_png);

    let start = Instant::now();
    let mut requested = false;
    let steps = Timer::default();
    steps.start(TimerMode::Repeated, Duration::from_millis(50), {
        let dir = dir.clone();
        let full_png = full_png.clone();
        let float_png = float_png.clone();
        move || {
            // Wait for the 200 ms slide-down animation to settle before snapping.
            if !requested && start.elapsed() >= Duration::from_millis(320) {
                requested = true;
                fs::write(dir.join("request-full"), "strip-800x480.png").unwrap();
                fs::write(dir.join("request-float"), "strip-320x240-floating.png").unwrap();
            }
            if (full_png.exists() && float_png.exists()) || start.elapsed() > Duration::from_secs(5)
            {
                slint::quit_event_loop().unwrap();
            }
        }
    });
    slint::run_event_loop().unwrap();
    ui_full.hide().unwrap();
    ui_float.hide().unwrap();

    for (name, expected) in [
        ("strip-800x480.png", (800, 480)),
        ("strip-320x240-floating.png", (320, 240)),
    ] {
        let file = fs::File::open(dir.join(name)).unwrap();
        let png = png::Decoder::new(file).read_info().unwrap();
        assert_eq!((png.info().width, png.info().height), expected, "{name}");
    }
}
