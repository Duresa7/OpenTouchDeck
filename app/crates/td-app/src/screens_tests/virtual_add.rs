use super::*;
use serde_json::json;
use slint::Model;
use std::sync::Arc;
use td_companion::{
    devices::{LayoutSource, LinkState},
    jobs::JobState,
};
use td_core::{Layout, Orientation, settings::VirtualDisplay};
use td_host::{
    monitors::{
        Monitor, MonitorError, MonitorId, MonitorSnapshot, MonitorSource, RectPx, WatchGuard,
    },
    testing::FakeMonitorSource,
};

const ADD: &str = "Add Virtual Device";
/// The dialog's own Add button.
const CONFIRM: &str = "Add";
const CAN_ADD: &str = "A Device this PC draws on a touchscreen monitor. One per PC.";
const ONE_EXISTS: &str = "This PC already has one. One per PC.";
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
    rig.until("the Add Virtual Device dialog", form_open);
    rig.one(ADD, AccessibleRole::Groupbox);
    // The dialog appears before the background monitor read sets the initial choice.
    rig.until("the initial Monitor choice", |r| {
        !r.app.ui.get_virtual_form().display.is_empty()
    });
}

fn form_open(rig: &Rig) -> bool {
    rig.app.ui.get_adding_virtual()
        && rig
            .labelled("Monitor")
            .iter()
            .any(|e| e.accessible_role() == Some(AccessibleRole::Combobox))
}

/// Opens a dropdown of the dialog (Monitor or Layout), waiting for its choices.
fn open_choices(rig: &Rig, field: &str, what: &str) -> ElementHandle {
    let list = format!("{field} options");
    if !rig.has(&list) {
        rig.one(field, AccessibleRole::Combobox)
            .invoke_accessible_default_action();
    }
    rig.until(what, |r| r.has(&list));
    rig.one(&list, AccessibleRole::List)
}

/// Picks `label` in a dropdown of the dialog, as a person would: open it, then choose.
/// Settings' Add Virtual Device entry says why it is greyed.
fn one_per_pc_shown(rig: &Rig) -> bool {
    rig.labelled(ADD).iter().any(|e| {
        e.accessible_role() == Some(AccessibleRole::Button)
            && e.accessible_description().is_some_and(|d| d == ONE_EXISTS)
    })
}

fn choose(rig: &Rig, field: &str, label: &str) {
    rig.until(&format!("the {field} model to offer {label:?}"), |r| {
        let choices = match field {
            "Monitor" => r.app.ui.get_add_displays(),
            "Layout" => r.app.ui.get_add_layouts(),
            _ => panic!("unknown Add Virtual Device field {field:?}"),
        };
        choices.iter().any(|choice| choice.label == label)
    });
    open_choices(rig, field, &format!("the {field} choices"));
    rig.until(&format!("the choice {label:?}"), |r| r.has(label));
    rig.one(label, AccessibleRole::ListItem)
        .invoke_accessible_default_action();
    rig.until("the dropdown to close", |r| {
        !r.has(&format!("{field} options"))
    });
}

fn connect_display(rig: &Rig) -> td_virtual::Deck {
    // Subscribe and start the host before Add begins its wait for a connected Device.
    let handle = rig.handle();
    let displays = handle.virtual_devices().observe_display();
    let host = rig.runtime.spawn(async move {
        let target = wait_for_monitor(displays, |_| true).await;
        handle.virtual_devices().display_ready(&target).unwrap()
    });
    rig.press(CONFIRM);
    rig.runtime.block_on(host).unwrap()
}

fn starting_layout(rig: &Rig, board: &str, orientation: Orientation, bluetooth: bool) -> Layout {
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
            board.into(),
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
fn devices_and_settings_offer_add_virtual_device() {
    let rig = start();
    for page in [Page::Devices, Page::Settings] {
        rig.go(page, "");
        rig.until("the Add Virtual Device entry", |r| r.has(ADD));
        let button = rig.one(ADD, AccessibleRole::Button);
        assert_eq!(button.accessible_enabled(), Some(true));
        assert_eq!(button.accessible_description().unwrap(), CAN_ADD);
    }
}

#[test]
fn the_add_entry_is_hidden_without_platform_support() {
    struct Unsupported;

    impl MonitorSource for Unsupported {
        fn snapshot(&self) -> Result<MonitorSnapshot, MonitorError> {
            Err(MonitorError::NotSupported)
        }

        fn watch(&self, _: Box<dyn Fn() + Send + Sync>) -> Result<WatchGuard, MonitorError> {
            Err(MonitorError::NotSupported)
        }
    }

    let rig = Rig::start_configured(
        960.0,
        |config| config.monitors = Arc::new(Unsupported),
        |_| {},
    );
    rig.until("the screen to apply the monitor support result", |r| {
        r.screens.virtual_add_support() == Some(false)
    });
    assert!(!rig.app.ui.get_virtual_add().shown);
    assert!(!rig.has(ADD));
    rig.go(Page::Settings, "");
    rig.until("the Settings list", |r| r.has("Theme"));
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
    let list = open_choices(&rig, "Monitor", "the monitors");
    let items = list
        .query_descendants()
        .match_accessible_role(AccessibleRole::ListItem)
        .find_all();
    let labels: Vec<_> = items
        .iter()
        .map(|item| item.accessible_label().unwrap())
        .collect();
    assert_eq!(
        labels,
        ["Desk touch", "Main", "Floating window"].map(SharedString::from)
    );
    assert_eq!(items[0].accessible_item_selected(), Some(true));
    assert_eq!(items[1].accessible_item_selected(), Some(false));
    assert!(
        items[1]
            .accessible_description()
            .unwrap()
            .contains("covers all of it")
    );
}

#[test]
fn adding_with_the_starter_layout_sends_it() {
    let rig = start();
    open_form(&rig);
    let deck = connect_display(&rig);
    rig.until("the connected Virtual Device page and notice", |r| {
        r.text_containing(READY)
            && r.app.ui.get_device_page().status == "Connected · Virtual Device"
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
fn completed_add_opens_the_connected_device_even_with_a_stale_refresh_snapshot() {
    let rig = start();
    open_form(&rig);
    let handle = rig.handle();
    let before_add = handle.devices().summaries();
    let _deck = connect_display(&rig);
    rig.runtime.block_on(async {
        tokio::time::timeout(TEST_TIMEOUT, rig.screens.await_virtual_add_for_test())
            .await
            .unwrap();
    });
    let id = handle.virtual_devices().get().unwrap().id;
    rig.screens.set_refresh_device_fixture(Some(before_add));
    rig.screens.refresh();
    rig.screens.set_refresh_device_fixture(None);

    assert_eq!(
        rig.app.ui.get_settings_device(),
        id.as_str(),
        "the first refresh dropped the new page"
    );
    let page = rig.app.ui.get_device_page();
    assert_eq!(page.status, "Connected · Virtual Device");
    assert_eq!(page.notice, READY);
}

#[test]
fn adding_blank_sends_one_empty_page() {
    let rig = start();
    open_form(&rig);
    choose(&rig, "Layout", "Blank");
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
    let deck = rig.deck("mock0001");
    let handle = rig.handle();
    let LinkState::Connected {
        since_ms: initial_link,
        ..
    } = handle.devices().get(&board).unwrap().link
    else {
        unreachable!("the board was connected by plug")
    };
    rig.open_device_settings("Mock Device mock0001");
    rig.one("Portrait", AccessibleRole::RadioButton)
        .invoke_accessible_default_action();
    rig.until("the orientation confirmation", |r| r.has("Restart"));
    rig.press("Restart");
    rig.until("the board to reboot and reconnect in Portrait", |r| {
        let page = r.app.ui.get_device_page();
        deck.reboots() == 1
            && page.orientation == "portrait"
            && page.editable
            && deck.settings().orientation == Orientation::Portrait
            && handle.devices().get(&board).is_some_and(|d| {
                matches!(d.link, LinkState::Connected { since_ms, .. } if since_ms != initial_link)
            })
    });
    let source = starting_layout(&rig, "mock0001", Orientation::Portrait, false);
    let shown = deck.layout_state();
    assert_eq!(shown.orientation, Orientation::Portrait);
    assert_eq!(shown.name, source.name);
    // Copy discovery uses the reported Layout orientation. The push can finish before it changes.
    rig.until("the board to report its new Portrait Layout", |_| {
        handle
            .devices()
            .get(&board)
            .and_then(|device| device.layout)
            .is_some_and(|layout| {
                layout.orientation == Orientation::Portrait && layout.name == source.name
            })
    });
    rig.go(Page::Devices, "");
    open_form(&rig);
    choose(&rig, "Layout", "Copy of Mock Device mock0001");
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
fn an_open_layout_list_offers_a_boards_layout_when_it_arrives() {
    let rig = start();
    let board = rig.plug("mock0001", BoardKind::Device);
    let first = rig.plug("mock0002", BoardKind::Device);
    let initial_layout = starting_layout(&rig, "mock0002", Orientation::Landscape, false);
    let handle = rig.handle();
    rig.until("the board's built-in Layout", |_| {
        handle
            .devices()
            .get(&board)
            .and_then(|device| device.layout)
            .is_some_and(|layout| layout.source == LayoutSource::Builtin)
    });
    rig.until("the second board's stored Layout", |_| {
        handle
            .devices()
            .get(&first)
            .and_then(|device| device.layout)
            .is_some_and(|layout| layout.name == initial_layout.name)
    });
    rig.until("the Add Virtual Device entry", |r| r.has(ADD));
    rig.press(ADD);
    open_choices(&rig, "Layout", "the Layout choices");
    rig.until("the first board copy", |r| {
        r.has("Copy of Mock Device mock0002")
    });
    assert!(!rig.has("Copy of Mock Device mock0001"));

    starting_layout(&rig, "mock0001", Orientation::Landscape, false);
    rig.until("the choice \"Copy of Mock Device mock0001\"", |r| {
        r.has("Layout options") && r.has("Copy of Mock Device mock0001")
    });
    let choices = rig.app.ui.get_add_layouts();
    assert_eq!(choices.row_data(2).unwrap().value.as_str(), "copy:mock0002");
    assert_eq!(choices.row_data(3).unwrap().value.as_str(), "copy:mock0001");
}

#[test]
fn an_unselected_virtual_add_copy_follows_orientation_and_kind_changes_in_place() {
    let rig = start();
    let id = rig.plug("mock0001", BoardKind::Device);
    let initial = starting_layout(&rig, id.as_str(), Orientation::Landscape, false);
    let handle = rig.handle();
    let deck = rig.deck(id.as_str());
    open_form(&rig);
    rig.until("the original copy", |r| {
        r.screens.virtual_add_copy_for_test(&id).as_ref() == Some(&initial)
    });
    let mut summaries = handle.devices().summaries();
    let board = summaries.iter_mut().find(|device| device.id == id).unwrap();
    let layout = board.layout.as_mut().unwrap();
    layout.orientation = Orientation::Portrait;

    for (kind, name) in [
        (LayoutSource::Storage, "Portrait"),
        (LayoutSource::Builtin, "Built in"),
    ] {
        let mut next = initial.clone();
        next.orientation = Orientation::Portrait;
        next.name = name.into();
        deck.seed_layout(Orientation::Portrait, Some(next.to_canonical_json()));
        let cached = rig
            .runtime
            .block_on(
                handle
                    .layout_operations()
                    .read(id.to_string(), Orientation::Portrait),
            )
            .unwrap();
        assert_eq!(cached.layout, next);
        let report = summaries
            .iter_mut()
            .find(|device| device.id == id)
            .unwrap()
            .layout
            .as_mut()
            .unwrap();
        report.source = kind;
        report.name = name.into();
        rig.screens
            .set_refresh_device_fixture(Some(summaries.clone()));
        rig.screens.refresh();
        assert!(
            rig.screens.virtual_add_copy_read_pending_for_test()
                || rig.screens.virtual_add_copy_for_test(&id).as_ref() == Some(&next),
            "the changed Layout source did not trigger a new copy read: {kind:?}"
        );
        rig.until("the refreshed copy", |r| {
            r.screens.virtual_add_copy_for_test(&id).as_ref() == Some(&next)
        });
        let choices = rig.app.ui.get_add_layouts();
        assert_eq!(choices.row_count(), 3);
        assert_eq!(choices.row_data(2).unwrap().value, "copy:mock0001");
    }
}

#[test]
fn a_selected_virtual_add_copy_keeps_its_layout_and_follows_the_device_name() {
    let rig = start();
    let id = rig.plug("mock0001", BoardKind::Device);
    let initial = starting_layout(&rig, id.as_str(), Orientation::Landscape, false);
    open_form(&rig);
    choose(&rig, "Layout", "Copy of Mock Device mock0001");

    let handle = rig.handle();
    let mut summaries = handle.devices().summaries();
    let summary = summaries.iter_mut().find(|device| device.id == id).unwrap();
    summary.name = Some("Desk keys".into());
    let report = summary.layout.as_mut().unwrap();
    report.orientation = Orientation::Portrait;
    report.source = LayoutSource::Builtin;
    rig.screens.set_refresh_device_fixture(Some(summaries));
    rig.screens.refresh();
    let choices = rig.app.ui.get_add_layouts();
    let copy = choices.row_data(2).unwrap();
    assert_eq!(copy.label, "Copy of Desk keys");
    assert_eq!(copy.value, "copy:mock0001");
    assert_eq!(rig.app.ui.get_virtual_form().layout, copy.value);
    assert!(!rig.screens.virtual_add_copy_read_pending_for_test());
    assert_eq!(rig.screens.virtual_add_copy_for_test(&id), Some(initial));
}

#[test]
fn a_copy_with_bluetooth_tiles_is_kept_but_not_sent() {
    let rig = start();
    rig.plug("mock0001", BoardKind::DeviceRadio);
    let source = starting_layout(&rig, "mock0001", Orientation::Landscape, true);
    open_form(&rig);
    choose(&rig, "Layout", "Copy of Mock Device mock0001");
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
    choose(&rig, "Monitor", "Floating window");
    rig.press(CONFIRM);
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
    rig.press(CONFIRM);
    assert!(!rig.app.ui.get_virtual_form().busy);
    rig.until("the name problem", |r| r.text_containing("Enter a name."));
    assert!(rig.handle().virtual_devices().get().is_none());
}

#[test]
fn one_per_pc_disables_the_entry_and_says_why() {
    let rig = start();
    open_form(&rig);
    let _deck = connect_display(&rig);
    rig.until("the Virtual Device page and notice", |r| {
        r.text_containing(READY)
    });
    // Settings keeps the entry, greyed, and says why; Devices leaves its card out.
    rig.go(Page::Settings, "");
    rig.until("the one-per-PC note", one_per_pc_shown);
    let button = rig.one(ADD, AccessibleRole::Button);
    assert_eq!(button.accessible_enabled(), Some(false));
    assert_eq!(button.accessible_description().unwrap(), ONE_EXISTS);
    rig.go(Page::Devices, "");
    rig.until("the one-per-PC state", |r| {
        !r.app.ui.get_virtual_add().enabled
    });
    assert!(!rig.has(ADD));
}

#[test]
fn cancel_returns_to_where_add_was_opened() {
    let rig = start();
    for page in [Page::Devices, Page::Settings] {
        rig.go(page, "");
        for escape in [false, true] {
            open_form(&rig);
            if escape {
                // The Name field has focus and nothing typed, so Esc closes the dialog.
                let text: SharedString = Key::Escape.into();
                let window = rig.app.ui.window();
                window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
                window.dispatch_event(WindowEvent::KeyReleased { text });
            } else {
                rig.press("Cancel");
            }
            rig.until("the Add Virtual Device entry again", |r| {
                r.has(ADD) && !form_open(r)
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

    rig.one("Settings", AccessibleRole::Tab)
        .invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    settle(&rig.app);
    assert_eq!(rig.app.ui.get_page(), Page::Settings);
    assert!(!rig.app.ui.get_adding_virtual());

    rig.go(Page::Devices, "");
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
    for page in [Page::Devices, Page::Settings] {
        rig.go(page, "");
        rig.until("the Add Virtual Device entry", |r| r.has(ADD));
        assert_fits(&rig, 500.0, "Add Virtual Device entry");
    }
    rig.go(Page::Devices, "");
    open_form(&rig);
    let mut form = rig.app.ui.get_virtual_form();
    form.error = "That monitor isn't connected anymore. Choose another.".into();
    form.monitors_problem =
        "Couldn't read this PC's monitors. You can still use a floating window.".into();
    rig.app.ui.set_virtual_form(form);
    settle(&rig.app);
    open_choices(&rig, "Monitor", "the monitors");
    assert!(rig.has("Portable Touch Display 15.6 inch"));
    assert!(rig.text_containing("Choose another."));
    assert!(rig.text_containing("You can still use a floating window."));
    assert_fits(&rig, 500.0, "Add Virtual Device form");

    rig.handle()
        .virtual_devices()
        .add("Existing", VirtualDisplay::Primary)
        .unwrap();
    rig.go(Page::Settings, "");
    rig.until("the one-per-PC note", one_per_pc_shown);
    assert_fits(&rig, 500.0, "Disabled Add Virtual Device entry");
}
