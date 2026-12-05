use super::*;
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use td_companion::{devices::VirtualDisplayState, jobs::JobState};
use td_core::{Layout, Orientation, settings::VirtualDisplay};
use td_host::{
    monitors::{
        Monitor, MonitorError, MonitorId, MonitorSnapshot, MonitorSource, RectPx, WatchGuard,
    },
    testing::FakeMonitorSource,
};

const ADD: &str = "Add Virtual Device";
const CAN_ADD: &str = "Use a touchscreen monitor on this PC as a Device.";
const ONE_EXISTS: &str = "This PC already has a Virtual Device. You can have one per PC.";
const READY: &str = "Virtual Device is ready. Change its Tiles in Layout.";

fn monitor(id: &str, name: &str, primary: bool) -> Monitor {
    let bounds = RectPx {
        x: if primary { 0 } else { 1920 },
        y: 0,
        w: 1920,
        h: 1080,
    };
    Monitor {
        id: MonitorId::new(id),
        friendly_name: name.into(),
        gdi_name: name.into(),
        bounds_px: bounds,
        work_px: bounds,
        scale: 1.0,
        orientation: td_host::monitors::Orientation::Deg0,
        primary,
    }
}

fn with_monitors(width: f32, desk_name: &str) -> Rig {
    let source = FakeMonitorSource::new(MonitorSnapshot(vec![
        monitor("fixture-desk", desk_name, false),
        monitor("fixture-main", "Main", true),
    ]));
    Rig::start_configured(width, |config| config.monitors = Arc::new(source), |_| {})
}

fn start() -> Rig {
    with_monitors(960.0, "Desk touch")
}

fn open_form(rig: &Rig) {
    rig.until("the Add Virtual Device entry", |r| r.has(ADD));
    rig.press(ADD);
    rig.until("the Add Virtual Device form", |r| {
        r.has("Shows on") && r.has("Starter") && r.has("Floating window")
    });
}

fn choose(rig: &Rig, label: &str) {
    rig.one(label, AccessibleRole::RadioButton)
        .invoke_accessible_default_action();
}

fn connect_display(rig: &Rig) -> td_virtual::Deck {
    let handle = rig.handle();
    let mut displays = handle.virtual_devices().observe_display();
    let target = rig.runtime.block_on(async {
        let state = tokio::time::timeout(
            Duration::from_secs(5),
            displays.wait_for(|state| matches!(state, VirtualDisplayState::OnMonitor(_))),
        )
        .await
        .unwrap()
        .unwrap();
        let VirtualDisplayState::OnMonitor(target) = &*state else {
            unreachable!()
        };
        target.clone()
    });
    handle.virtual_devices().display_ready(&target).unwrap()
}

fn starting_layout(rig: &Rig, orientation: Orientation, bluetooth: bool) -> Layout {
    let handle = rig.handle();
    let action = if bluetooth {
        json!({"type": "consumer", "usage": 205, "sink": "bluetooth"})
    } else {
        json!({"type": "none"})
    };
    let layout = Layout::parse(&serde_json::to_vec(&json!({
        "schema": 1, "orientation": orientation, "name": "Board Layout",
        "pages": [
            {"id": "media", "title": "Media", "kind": "grid", "rows": 1, "cols": 1,
             "tiles": [{"id": "play", "label": "Play", "row": 0, "col": 0, "rowSpan": 1, "colSpan": 1, "icon": null, "action": action}]},
            {"id": "tools", "title": "Tools", "kind": "grid", "rows": 1, "cols": 1,
             "tiles": [{"id": "tool", "label": "Notes", "row": 0, "col": 0, "rowSpan": 1, "colSpan": 1, "icon": null, "action": {"type": "none"}}]}
        ]
    })).unwrap()).unwrap();
    let job = rig
        .runtime
        .block_on(handle.layout_operations().push(
            "mock0001".into(),
            orientation,
            layout.to_canonical_json(),
            None,
        ))
        .unwrap();
    rig.until("the board's Layout to be sent", |_| {
        handle
            .jobs()
            .get(&job.id)
            .is_some_and(|job| job.state.finished())
    });
    let job = handle.jobs().get(&job.id).unwrap();
    assert_eq!(job.state, JobState::Succeeded, "{job:?}");
    layout
}

#[test]
fn home_and_settings_offer_add_virtual_device() {
    let rig = start();
    for page in [Page::Home, Page::Settings] {
        rig.app.ui.set_page(page);
        rig.until("the Add Virtual Device entry", |r| r.has(ADD));
        let button = rig.one(ADD, AccessibleRole::Button);
        assert_eq!(button.accessible_enabled(), Some(true));
        assert_eq!(button.accessible_description().unwrap(), CAN_ADD);
    }
}

#[test]
fn the_add_entry_is_hidden_without_platform_support() {
    struct Unsupported(Arc<AtomicBool>);

    impl MonitorSource for Unsupported {
        fn snapshot(&self) -> Result<MonitorSnapshot, MonitorError> {
            self.0.store(true, Ordering::Release);
            Err(MonitorError::NotSupported)
        }

        fn watch(&self, _: Box<dyn Fn() + Send + Sync>) -> Result<WatchGuard, MonitorError> {
            Err(MonitorError::NotSupported)
        }
    }

    let read = Arc::new(AtomicBool::new(false));
    let rig = Rig::start_configured(
        960.0,
        |config| config.monitors = Arc::new(Unsupported(read.clone())),
        |_| {},
    );
    rig.until("monitor discovery", |_| read.load(Ordering::Acquire));
    assert!(!rig.has(ADD));
    rig.app.ui.set_page(Page::Settings);
    rig.until("the Settings list", |r| r.has("Appearance"));
    assert!(!rig.has(ADD));
}

#[test]
fn the_form_lists_monitors_by_name_and_defaults_off_the_main_display() {
    let main = monitor("fixture-main", "Main", true);
    let source = FakeMonitorSource::new(MonitorSnapshot(vec![main.clone()]));
    let rig = Rig::start_configured(
        960.0,
        |config| config.monitors = Arc::new(source.clone()),
        |_| {},
    );
    rig.until("the Add Virtual Device entry", |r| r.has(ADD));
    source.set_snapshot(MonitorSnapshot(vec![
        monitor("fixture-desk", "Desk touch", false),
        main,
    ]));
    open_form(&rig);
    let group = rig.one("Shows on", AccessibleRole::RadioGroup);
    let radios = group
        .query_descendants()
        .match_accessible_role(AccessibleRole::RadioButton)
        .find_all();
    let labels: Vec<_> = radios
        .iter()
        .map(|radio| radio.accessible_label().unwrap())
        .collect();
    assert_eq!(
        labels,
        ["Desk touch", "Main", "Floating window"].map(SharedString::from)
    );
    assert_eq!(radios[0].accessible_checked(), Some(true));
    assert!(
        radios[1]
            .accessible_description()
            .unwrap()
            .contains("covers all of it")
    );
}

#[test]
fn adding_with_the_starter_layout_sends_it() {
    let rig = start();
    open_form(&rig);
    rig.press(ADD);
    let deck = connect_display(&rig);
    rig.until("the Virtual Device page and notice", |r| {
        r.text_containing(READY)
    });
    assert_eq!(
        rig.app.ui.get_device_page().status,
        "Connected · Virtual Device"
    );
    rig.until("the Play/Pause Tile", |_| {
        deck.view()
            .tiles
            .iter()
            .any(|tile| tile.label == "Play/Pause")
    });
}

#[test]
fn adding_blank_sends_one_empty_page() {
    let rig = start();
    open_form(&rig);
    choose(&rig, "Blank");
    rig.press(ADD);
    let deck = connect_display(&rig);
    rig.until("the Virtual Device page and notice", |r| {
        r.text_containing(READY)
    });
    rig.until("the blank Page", |_| deck.view().page.title == "Page 1");
    let view = deck.view();
    assert_eq!(view.page.count, 1);
    assert!(view.tiles.is_empty());
}

#[test]
fn adding_a_copy_keeps_the_boards_pages_and_tiles() {
    let rig = start();
    let board = rig.plug("mock0001", BoardKind::Device);
    rig.open_device_settings("Mock Device mock0001");
    choose(&rig, "Portrait");
    rig.until("the orientation confirmation", |r| r.has("Restart"));
    rig.press("Restart");
    let handle = rig.handle();
    // The board's own setting flips first; wait until it has relinked after the restart.
    rig.until("the board in Portrait", |r| {
        let page = r.app.ui.get_device_page();
        page.orientation == "portrait"
            && page.editable
            && r.deck("mock0001").settings().orientation == Orientation::Portrait
            && handle.devices().get(&board).is_some_and(|d| {
                matches!(d.link, td_companion::devices::LinkState::Connected { .. })
            })
    });
    let source = starting_layout(&rig, Orientation::Portrait, false);
    rig.app.ui.set_page(Page::Home);
    open_form(&rig);
    rig.until("the board's Layout choice", |r| {
        r.has("Copy of Mock Device mock0001")
    });
    choose(&rig, "Copy of Mock Device mock0001");
    rig.press(ADD);
    let _deck = connect_display(&rig);
    rig.until("the Virtual Device page and notice", |r| {
        r.text_containing(READY)
    });
    let id = handle.virtual_devices().get().unwrap().id;
    let copy = rig
        .runtime
        .block_on(handle.layout_operations().read(id, Orientation::Landscape))
        .unwrap()
        .layout;
    assert_eq!(copy.orientation, Orientation::Landscape);
    assert_eq!(copy.pages, source.pages);
}

#[test]
fn a_copy_with_bluetooth_tiles_is_kept_but_not_sent() {
    let rig = start();
    rig.plug("mock0001", BoardKind::DeviceRadio);
    let source = starting_layout(&rig, Orientation::Landscape, true);
    open_form(&rig);
    rig.until("the board's Layout choice", |r| {
        r.has("Copy of Mock Device mock0001")
    });
    choose(&rig, "Copy of Mock Device mock0001");
    rig.press(ADD);
    let deck = connect_display(&rig);
    rig.until("the Bluetooth destination notice", |r| {
        r.text_containing("wasn't sent")
    });
    assert!(rig.text_containing("Bluetooth keyboard"));
    let handle = rig.handle();
    let id = handle.virtual_devices().get().unwrap().id;
    let editor = handle.open_editor(&id).unwrap();
    assert_eq!(editor.draft().unwrap().layout().pages, source.pages);
    assert!(!deck.view().tiles.iter().any(|tile| tile.label == "Play"));
}

#[test]
fn adding_a_floating_window() {
    let rig = start();
    open_form(&rig);
    choose(&rig, "Floating window");
    rig.press(ADD);
    let handle = rig.handle();
    rig.until("the Virtual Device to be added", |_| {
        handle.virtual_devices().get().is_some()
    });
    assert_eq!(
        handle.virtual_devices().get().unwrap().display,
        VirtualDisplay::Floating
    );
}

#[test]
fn a_bad_name_stops_add() {
    let rig = start();
    open_form(&rig);
    rig.one("Name", AccessibleRole::TextInput)
        .set_accessible_value("");
    rig.press(ADD);
    assert!(!rig.app.ui.get_virtual_form().busy);
    rig.until("the name problem", |r| r.text_containing("Enter a name."));
    assert!(rig.handle().virtual_devices().get().is_none());
}

#[test]
fn one_per_pc_disables_the_entry_and_says_why() {
    let rig = start();
    open_form(&rig);
    rig.press(ADD);
    let _deck = connect_display(&rig);
    rig.until("the Virtual Device page and notice", |r| {
        r.text_containing(READY)
    });
    rig.press("Settings");
    for page in [Page::Settings, Page::Home] {
        rig.app.ui.set_page(page);
        rig.until("the one-per-PC note", |r| r.text_containing(ONE_EXISTS));
        let button = rig.one(ADD, AccessibleRole::Button);
        assert_eq!(button.accessible_enabled(), Some(false));
        assert_eq!(button.accessible_description().unwrap(), ONE_EXISTS);
    }
}

#[test]
fn cancel_returns_to_where_add_was_opened() {
    let rig = start();
    for page in [Page::Home, Page::Settings] {
        rig.app.ui.set_page(page);
        for exit in ["Cancel", "Settings"] {
            open_form(&rig);
            rig.press(exit);
            rig.until("the Add Virtual Device entry again", |r| {
                r.has(ADD) && !r.has("Shows on")
            });
            assert_eq!(rig.app.ui.get_page(), page);
            assert!(rig.app.ui.get_settings_device().is_empty());
        }
    }
}

#[test]
fn the_form_opens_fresh_after_leaving_through_navigation() {
    let rig = start();
    open_form(&rig);
    rig.one("Name", AccessibleRole::TextInput)
        .set_accessible_value("Discarded");

    rig.one("Home", AccessibleRole::Tab)
        .invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    settle(&rig.app);
    assert_eq!(rig.app.ui.get_page(), Page::Home);
    assert!(!rig.app.ui.get_adding_virtual());

    open_form(&rig);
    assert_eq!(rig.app.ui.get_virtual_form().name, "Virtual Device");
}

#[test]
fn at_the_largest_text_size_the_add_form_fits() {
    let rig = with_monitors(500.0, "Portable Touch Display 15.6 inch");
    rig.app
        .ui
        .window()
        .set_size(LogicalSize::new(500.0, 12000.0));
    look::apply(
        &rig.app.ui,
        &look::Look {
            text_scale: 2.25,
            ..Default::default()
        },
    );
    for page in [Page::Home, Page::Settings] {
        rig.app.ui.set_page(page);
        rig.until("the Add Virtual Device entry", |r| r.has(ADD));
        assert_fits(&rig, 500.0, "Add Virtual Device entry");
    }
    open_form(&rig);
    let mut form = rig.app.ui.get_virtual_form();
    form.error = "That monitor isn't connected anymore. Choose another.".into();
    form.monitors_problem =
        "Couldn't read this PC's monitors. You can still use a floating window.".into();
    rig.app.ui.set_virtual_form(form);
    settle(&rig.app);
    assert!(rig.has("Portable Touch Display 15.6 inch"));
    assert!(rig.text_containing("Choose another."));
    assert!(rig.text_containing("You can still use a floating window."));
    assert_fits(&rig, 500.0, "Add Virtual Device form");

    rig.handle()
        .virtual_devices()
        .add("Existing", VirtualDisplay::Primary)
        .unwrap();
    for page in [Page::Settings, Page::Home] {
        rig.app.ui.set_page(page);
        rig.until("the one-per-PC note", |r| r.text_containing(ONE_EXISTS));
        assert_fits(&rig, 500.0, "Disabled Add Virtual Device entry");
    }
}
