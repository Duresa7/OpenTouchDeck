use super::*;
use slint::{Model, platform::PointerEventButton};
use std::sync::Arc;
use td_companion::devices::VirtualMonitor;
use td_core::{AppSettings, Layout, Orientation, app_dirs::Dirs, settings::VirtualDisplay};
use td_host::{
    monitors::{Monitor, MonitorId, MonitorSnapshot, Orientation as MonitorOrientation, RectPx},
    testing::FakeMonitorSource,
};

const NAME: &str = "Desk deck";
const DESK: &str = "Desk touch";
const SECOND: &str = "Second";

fn monitor(name: &str, x: i32) -> Monitor {
    let bounds = RectPx {
        x,
        y: 0,
        w: 1280,
        h: 720,
    };
    Monitor {
        id: MonitorId::new(name),
        friendly_name: name.into(),
        gdi_name: name.into(),
        bounds_px: bounds,
        work_px: bounds,
        scale: 1.0,
        orientation: MonitorOrientation::Deg0,
        primary: x == 0,
    }
}

fn virtual_rig(width: f32) -> (Rig, FakeMonitorSource, DeviceId, td_virtual::Deck) {
    let desk = monitor(DESK, 0);
    let source = FakeMonitorSource::new(MonitorSnapshot(vec![desk.clone(), monitor(SECOND, 1280)]));
    let rig = Rig::start_configured(
        width,
        |config| config.monitors = Arc::new(source.clone()),
        |handle| {
            handle
                .virtual_devices()
                .add(NAME, VirtualDisplay::Monitor(desk.id))
                .unwrap();
        },
    );
    let handle = rig.handle();
    let devices = handle.virtual_devices();
    let id = DeviceId::parse(&devices.get().unwrap().id).unwrap();
    let deck = devices
        .display_ready(&on_monitor(&rig, desk.bounds_px))
        .unwrap();
    (rig, source, id, deck)
}

fn on_monitor(rig: &Rig, bounds: RectPx) -> VirtualMonitor {
    let handle = rig.handle();
    let displays = handle.virtual_devices().observe_display();
    rig.runtime.block_on(wait_for_monitor(displays, |target| {
        target.bounds_px() == bounds
    }))
}

/// Opens the Monitor list and returns the choice labelled `label`.
fn display_choice(rig: &Rig, label: &str) -> ElementHandle {
    rig.until(&format!("the Monitor model to offer {label:?}"), |r| {
        offers(r, label)
    });
    rig.one("Monitor", AccessibleRole::Combobox)
        .invoke_accessible_expand_action();
    settle(&rig.app);
    rig.one(label, AccessibleRole::ListItem)
}

/// Whether the Monitor list offers `label`.
fn offers(rig: &Rig, label: &str) -> bool {
    rig.app
        .ui
        .get_device_displays()
        .iter()
        .any(|choice| choice.label == label)
}

fn choose_display(rig: &Rig, label: &str) {
    display_choice(rig, label).mock_single_click(PointerEventButton::Left);
    settle(&rig.app);
}

fn select(rig: &Rig, label: &str, value: &str) {
    rig.until(&format!("the {label} model to offer {value:?}"), |r| {
        let choices = match label {
            "Start after idle" => r.app.ui.get_after_choices(),
            "Screen off after" => r.app.ui.get_sleep_choices(),
            _ => panic!("unknown Virtual Device setting {label:?}"),
        };
        choices.iter().any(|choice| choice == value)
            && r.has(label)
            && r.one(label, AccessibleRole::Combobox).accessible_enabled() == Some(true)
    });
    rig.one(label, AccessibleRole::Combobox)
        .invoke_accessible_expand_action();
    settle(&rig.app);
    rig.one(value, AccessibleRole::ListItem)
        .mock_single_click(PointerEventButton::Left);
}

#[test]
fn a_virtual_device_page_has_no_board_controls() {
    let (rig, _, _, _) = virtual_rig(960.0);
    rig.open_device_settings(NAME);
    let tabs: Vec<_> = rig
        .app
        .ui
        .root_element()
        .query_descendants()
        .match_accessible_role(AccessibleRole::Tab)
        .find_all()
        .into_iter()
        .filter_map(|tab| tab.accessible_label())
        .map(|label| label.to_string())
        .filter(|label| ["General", "Screen", "Wireless", "Firmware"].contains(&label.as_str()))
        .collect();
    assert_eq!(tabs, ["General", "Screen"]);
    let board_only = [
        "Choose a Firmware file",
        "Restart Desk deck",
        "Paired over Wi-Fi",
        "Bluetooth keyboard",
        "Paired over Bluetooth",
        "Orientation",
    ];
    for tab in ["General", "Screen"] {
        rig.device_tab(tab);
        for label in board_only {
            assert!(!rig.has(label), "unexpected {label} in {tab}");
        }
        assert!(!rig.text_containing("Firmware"), "{tab}");
    }
    rig.device_tab("General");
    assert!(rig.text_containing("Key Tiles can't type into apps running as administrator."));
    // Its name lives on this PC, so it can change.
    assert_eq!(
        rig.one("Name", AccessibleRole::TextInput)
            .accessible_enabled(),
        Some(true)
    );
    for (label, role) in [
        ("Monitor", AccessibleRole::Combobox),
        ("Remove Virtual Device", AccessibleRole::Button),
    ] {
        rig.one(label, role);
    }
    rig.device_tab("Screen");
    for (label, role) in [
        ("Brightness", AccessibleRole::Slider),
        ("Screensaver", AccessibleRole::RadioGroup),
        ("Start after idle", AccessibleRole::Combobox),
        ("Screen off after", AccessibleRole::Combobox),
    ] {
        rig.one(label, role);
    }
}

#[test]
fn a_board_page_keeps_its_controls() {
    let rig = Rig::start(960.0);
    rig.ports
        .board("mock0002", BoardKind::DeviceRadio)
        .add_net_pairing([0x21; 16], "Laptop");
    rig.plug("mock0002", BoardKind::DeviceRadio);
    rig.open_device_settings("Mock Device mock0002");
    assert!(rig.has("Orientation"));
    assert!(!rig.has("Monitor"));
    assert!(!rig.has("Remove Virtual Device"));
    rig.device_tab("Wireless");
    rig.until("the board's Wireless controls", |r| {
        r.has("Paired over Wi-Fi") && r.has("Bluetooth keyboard")
    });
    rig.device_tab("Firmware");
    for label in ["Choose a Firmware file", "Restart Mock Device mock0002"] {
        assert!(rig.has(label), "missing {label}");
    }
    rig.device_tab("Screen");
    assert!(
        !rig.has("Brightness"),
        "the mock Firmware can't set brightness"
    );
}

#[test]
fn changing_the_monitor_moves_the_device() {
    let (rig, _, id, _) = virtual_rig(960.0);
    let second = monitor(SECOND, 1280);
    rig.open_device_settings(NAME);
    choose_display(&rig, SECOND);
    let target = on_monitor(&rig, second.bounds_px);
    let handle = rig.handle();
    let saved = handle.virtual_devices().get().unwrap();
    assert_eq!(saved.display, VirtualDisplay::Monitor(second.id));
    assert_eq!(target.device_id, id);
    assert_eq!(saved.id, id.as_str());
}

#[test]
fn the_monitor_list_tells_screen_readers_its_choice() {
    let (rig, _, _, _) = virtual_rig(960.0);
    rig.open_device_settings(NAME);
    let value = |r: &Rig| {
        r.one("Monitor", AccessibleRole::Combobox)
            .accessible_value()
            .unwrap_or_default()
    };
    rig.until("the current monitor's name", |r| value(r) == DESK);
    choose_display(&rig, SECOND);
    rig.until("the new monitor's name", |r| value(r) == SECOND);
    choose_display(&rig, "Floating window");
    rig.until("the floating window", |r| value(r) == "Floating window");
}

#[test]
fn changing_to_a_floating_window_and_back() {
    let (rig, _, id, _) = virtual_rig(960.0);
    let handle = rig.handle();
    let layouts = handle.layout_operations();
    let devices = handle.virtual_devices();
    let layout = Layout::parse(br#"{"schema":2,"orientation":"landscape","name":"Desk","pages":[{"id":"home","title":"Home","kind":"grid","rows":1,"cols":1,"tiles":[]}]}"#).unwrap();
    let job = rig
        .runtime
        .block_on(layouts.push(
            id.to_string(),
            Orientation::Landscape,
            layout.to_canonical_json(),
            None,
        ))
        .unwrap();
    rig.until("the Layout to be sent", |_| {
        handle
            .jobs()
            .get(&job.id)
            .is_some_and(|job| job.state.finished())
    });
    let last_seen = || {
        rig.runtime
            .block_on(layouts.last_seen(id.to_string(), Orientation::Landscape))
            .unwrap()
            .layout
            .to_canonical_json()
    };
    assert_eq!(last_seen(), layout.to_canonical_json());

    rig.open_device_settings(NAME);
    for (choice, display) in [
        ("Floating window", VirtualDisplay::Floating),
        (DESK, VirtualDisplay::Monitor(monitor(DESK, 0).id)),
    ] {
        choose_display(&rig, choice);
        rig.until(choice, |_| devices.get().unwrap().display == display);
        assert_eq!(devices.get().unwrap().id, id.as_str());
        assert_eq!(last_seen(), layout.to_canonical_json());
    }
}

#[test]
fn changing_brightness_reaches_the_device() {
    let (rig, _, id, deck) = virtual_rig(960.0);
    let handle = rig.handle();
    rig.open_device_settings(NAME);
    rig.device_tab("Screen");
    let brightness = |r: &Rig| {
        r.one("Brightness", AccessibleRole::Slider)
            .accessible_value()
            .unwrap_or_default()
            .to_string()
    };
    // The arrow keys step the slider down, one choice at a time.
    for _ in 0..10 {
        rig.until("Brightness to be enabled", |r| {
            r.has("Brightness")
                && r.one("Brightness", AccessibleRole::Slider)
                    .accessible_enabled()
                    == Some(true)
        });
        let before = brightness(&rig);
        if before == "50%" {
            break;
        }
        let choices = rig.app.ui.get_brightness_choices();
        let index = choices
            .iter()
            .position(|choice| choice == before.as_str())
            .unwrap();
        let next = choices.row_data(index + 1).unwrap();
        let percent: u8 = next.trim_end_matches('%').parse().unwrap();
        rig.one("Brightness", AccessibleRole::Slider)
            .invoke_accessible_decrement_action();
        rig.until(&format!("Brightness {next} saved by the Device"), |r| {
            brightness(r) == next.as_str()
                && deck.view().overlay.dim_percent == 100 - percent
                && handle
                    .device_operations()
                    .settings_session(&id)
                    .view()
                    .saved
                    .is_some_and(|settings| settings.brightness == Some(percent))
        });
    }
    rig.until("brightness to reach the Device", |_| {
        deck.view().overlay.dim_percent == 50
    });
    rig.go(Page::Settings, "");
    rig.open_device_settings(NAME);
    rig.device_tab("Screen");
    rig.until("the saved brightness", |r| brightness(r) == "50%");
}

#[test]
fn start_after_sets_both_idle_timeouts() {
    let (rig, _, id, _) = virtual_rig(960.0);
    let handle = rig.handle();
    rig.open_device_settings(NAME);
    rig.device_tab("Screen");
    assert_eq!(
        rig.one("Clock", AccessibleRole::RadioButton)
            .accessible_checked(),
        Some(true)
    );
    select(&rig, "Start after idle", "5 min");
    rig.until("both idle timeouts", |_| {
        let settings = rig
            .runtime
            .block_on(handle.device_operations().settings_get(&id))
            .unwrap();
        settings.idle_timeout_s == 300
            && settings
                .photo_frame
                .is_some_and(|frame| frame.timeout_s == 300)
    });
}

#[test]
fn renaming_the_virtual_device_saves_it_and_every_list_follows() {
    use slint::Model;
    let (rig, _, id, deck) = virtual_rig(960.0);
    let handle = rig.handle();
    rig.open_device_settings(NAME);
    assert_eq!(rig.app.ui.get_device_page().name_saved, 0);

    // The Device rule holds: nothing is saved and the field says why.
    rig.type_and_enter("Name", "   ");
    rig.until("the name problem", |r| {
        r.app.ui.get_device_page().name_invalid
    });
    assert!(rig.text_containing("Give the Device a name."));
    assert_eq!(handle.virtual_devices().get().unwrap().name, NAME);

    rig.type_and_enter("Name", "Kitchen deck");
    rig.until("the new name to be saved", |r| {
        r.app.ui.get_device_page().name_saved == 1
    });
    let page = rig.app.ui.get_device_page();
    assert!(!page.name_invalid);
    assert_eq!(page.name, "Kitchen deck");
    assert_eq!(page.name_value, "Kitchen deck");
    assert_eq!(handle.virtual_devices().get().unwrap().name, "Kitchen deck");
    assert_eq!(
        handle.devices().get(&id).unwrap().name.as_deref(),
        Some("Kitchen deck")
    );
    // The window title reads the deck's view.
    assert_eq!(deck.view().name, "Kitchen deck");
    let dirs = Dirs {
        config: rig.dir.path().join("data").join("config"),
    };
    let saved = AppSettings::load(&dirs).unwrap().virtual_device.unwrap();
    assert_eq!(saved.name, "Kitchen deck");
    // Settings > Devices and the editor's Device picker.
    rig.go(Page::Settings, "");
    rig.until("the renamed Device in Settings", |r| r.has("Kitchen deck"));
    assert!(!rig.has(NAME));
    let editor: Vec<String> = rig
        .app
        .ui
        .get_editor_devices()
        .iter()
        .map(|d| d.name.to_string())
        .collect();
    assert!(editor.contains(&"Kitchen deck".to_string()), "{editor:?}");

    // Escape puts back the saved name and saves nothing.
    rig.open_device_settings("Kitchen deck");
    let field = rig.one("Name", AccessibleRole::TextInput);
    field.set_accessible_value("Not this");
    field.mock_single_click(PointerEventButton::Left);
    let window = rig.app.ui.window();
    window.dispatch_event(slint::platform::WindowEvent::KeyPressed {
        text: slint::platform::Key::Escape.into(),
    });
    window.dispatch_event(slint::platform::WindowEvent::KeyReleased {
        text: slint::platform::Key::Escape.into(),
    });
    settle(&rig.app);
    assert_eq!(
        rig.one("Name", AccessibleRole::TextInput)
            .accessible_value()
            .unwrap(),
        "Kitchen deck"
    );
    assert_eq!(handle.virtual_devices().get().unwrap().name, "Kitchen deck");
}

#[test]
fn go_dark_after_is_saved() {
    let (rig, _, _, _) = virtual_rig(960.0);
    let handle = rig.handle();
    rig.open_device_settings(NAME);
    rig.device_tab("Screen");
    select(&rig, "Screen off after", "15 min");
    rig.until("Screen off after to be saved", |_| {
        handle.virtual_devices().get().unwrap().idle.sleep_after_s == 900
    });
    let dirs = Dirs {
        config: rig.dir.path().join("data").join("config"),
    };
    let saved = AppSettings::load(&dirs).unwrap().virtual_device.unwrap();
    assert_eq!(saved.idle.sleep_after_s, 900);
}

#[test]
fn the_photo_frame_folder_is_chosen() {
    let (rig, _, _, _) = virtual_rig(960.0);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_str().unwrap().to_owned();
    rig.screens.set_picker(Arc::new({
        let path = path.clone();
        move || Ok(Some(path.clone()))
    }));
    rig.open_device_settings(NAME);
    rig.device_tab("Screen");
    rig.one("Photos", AccessibleRole::RadioButton)
        .invoke_accessible_default_action();
    rig.until("the photo frame on", |r| {
        r.app.ui.get_device_page().photo_on
    });
    rig.press("Choose photo folder");
    rig.until("the folder", |r| {
        r.app.ui.get_device_page().folder == path.as_str()
    });
}

#[test]
fn an_unplugged_monitor_says_why() {
    let (rig, source, _, _) = virtual_rig(960.0);
    rig.open_device_settings(NAME);
    source.set_snapshot(MonitorSnapshot(vec![monitor(SECOND, 1280)]));
    rig.until("the disconnected monitor", |r| {
        r.text_containing("Its monitor isn't connected")
            && r.app.ui.get_device_page().display == "missing"
    });
    assert_ne!(
        rig.one("Monitor", AccessibleRole::Combobox)
            .accessible_enabled(),
        Some(false)
    );
    let choice = display_choice(&rig, DESK);
    assert_eq!(choice.accessible_item_selected(), Some(true));
    assert_eq!(
        choice.accessible_description().as_deref(),
        Some("Not connected")
    );
    assert_eq!(
        display_choice(&rig, SECOND).accessible_item_selected(),
        Some(false)
    );

    source.set_snapshot(MonitorSnapshot(vec![
        monitor(SECOND, 1280),
        monitor("Third", 2560),
    ]));
    display_choice(&rig, "Third");
}

#[test]
fn remove_asks_first_then_forgets_it() {
    let (rig, _, id, _) = virtual_rig(960.0);
    let handle = rig.handle();
    let devices = handle.virtual_devices();
    rig.open_device_settings(NAME);
    rig.press("Remove Virtual Device");
    rig.until("the remove question", |r| r.has("Remove Desk deck?"));
    rig.press("Cancel");
    rig.until("the remove question to close", |r| {
        r.has("Remove Virtual Device")
    });
    assert_eq!(devices.get().unwrap().id, id.as_str());

    rig.press("Remove Virtual Device");
    rig.until("the remove question", |r| r.has("Remove Desk deck?"));
    rig.press("Remove Desk deck");
    rig.until("the Settings list", |r| {
        r.app.ui.get_settings_device().is_empty() && r.has("Add Virtual Device")
    });
    assert!(!rig.app.ui.get_confirming_remove());
    assert!(devices.get().is_none());
    assert_eq!(
        rig.one("Add Virtual Device", AccessibleRole::Button)
            .accessible_enabled(),
        Some(true)
    );
}

#[test]
fn remove_returns_to_the_list_when_layout_cleanup_fails() {
    let (rig, _, id, _) = virtual_rig(960.0);
    let handle = rig.handle();
    let storage = rig
        .dir
        .path()
        .join("data")
        .join("virtual-device")
        .join(id.as_str());
    // A directory at the slot path makes removing the Layout file fail.
    std::fs::create_dir_all(storage.join("landscape.json")).unwrap();
    assert!(td_virtual::remove_saved_layouts(&storage).is_err());

    rig.open_device_settings(NAME);
    rig.press("Remove Virtual Device");
    rig.until("the remove question", |r| r.has("Remove Desk deck?"));
    rig.press("Remove Desk deck");
    rig.until("the Settings list", |r| {
        r.app.ui.get_settings_device().is_empty() && r.has("Add Virtual Device")
    });
    assert!(!rig.app.ui.get_confirming_remove());
    assert!(handle.virtual_devices().get().is_none());
}

#[test]
fn at_the_largest_text_size_the_virtual_device_page_fits() {
    let (rig, _, _, _) = virtual_rig(500.0);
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
    rig.open_device_settings(NAME);
    rig.until("the display choices", |r| offers(r, "Floating window"));
    let mut page = rig.app.ui.get_device_page();
    page.photo_on = true;
    page.screensaver = "photos".into();
    page.offline =
        "Its monitor isn't connected. Plug it in again, or choose another under Monitor.".into();
    page.notice = "Couldn't save to Desk deck. Check that it's plugged in, then retry.".into();
    page.notice_kind = "error".into();
    page.notice_detail = "The display changed.".into();
    rig.app.ui.set_device_page(page.clone());
    settle(&rig.app);
    assert!(rig.has("Remove Virtual Device"));
    assert_fits(&rig, 500.0, "Virtual Device settings, General");
    rig.device_tab("Screen");
    assert!(rig.has("Choose photo folder"));
    assert_fits(&rig, 500.0, "Virtual Device settings, Screen, Photos");
    page.screensaver = "clock".into();
    page.photo_on = false;
    rig.app.ui.set_device_page(page.clone());
    settle(&rig.app);
    assert!(rig.has("Clock face"));
    assert_fits(&rig, 500.0, "Virtual Device settings, Screen, Clock");
    rig.device_tab("General");

    rig.app.ui.set_confirming_remove(true);
    page.removing = true;
    rig.app.ui.set_device_page(page);
    settle(&rig.app);
    assert!(rig.has("Removing…"));
    assert_fits(&rig, 500.0, "Removing a Virtual Device");

    rig.app.ui.set_virtual_hidden(true);
    rig.app.ui.set_shortcut_text("Ctrl+Alt+Shift+D".into());
    rig.app
        .ui
        .set_shortcut_error("Shortcut in use by another app".into());
    settle(&rig.app);
    assert!(rig.has("Hidden"));
    assert!(rig.has("Show"));
    assert!(rig.has("Change"));
    assert!(rig.has("Reset to default"));
    assert_fits(&rig, 500.0, "Hidden Virtual Device with Shortcut");
}

#[test]
fn hidden_virtual_device_shows_note_and_show_button_at_startup_and_clears_on_show() {
    let (rig, _, _, _) = virtual_rig(960.0);
    // Start already hidden (persisted across restart).
    let (hidden_tx, hidden_rx) = tokio::sync::watch::channel(true);
    let shown = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    rig.screens.bind_virtual_hidden(hidden_rx, {
        let hidden_tx = hidden_tx.clone();
        let shown = shown.clone();
        move || {
            shown.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let _ = hidden_tx.send(false);
        }
    });

    rig.open_device_settings(NAME);
    rig.until("the Hidden note and Show button at startup", |r| {
        r.has("Hidden") && r.has("Show")
    });
    assert!(rig.text_containing("Desk deck is hidden."));
    // The page's header agrees with its Devices card: hidden, not "Connected".
    assert!(rig.text_containing("Hidden · Virtual Device"));
    assert!(!rig.text_containing("Connected · Virtual Device"));
    // The Devices card hears it too, off this page.
    assert!(rig.app.ui.get_virtual_device_hidden());
    rig.one("Hidden", AccessibleRole::Groupbox);
    rig.press("Show");
    assert_eq!(shown.load(std::sync::atomic::Ordering::Relaxed), 1);
    rig.until("the Hidden note to clear", |r| {
        !r.has("Hidden") && !r.has("Show")
    });
    assert!(rig.text_containing("Connected · Virtual Device"));
    assert!(!rig.app.ui.get_virtual_device_hidden());
}

#[test]
fn shortcut_row_shows_text_error_records_modifiers_cancels_and_resets() {
    use crate::screens::virtual_page::{ShortcutAction, ShortcutView};
    use std::cell::RefCell;

    let (rig, _, _, _) = virtual_rig(960.0);
    let (tx, rx) = tokio::sync::watch::channel(ShortcutView {
        text: "Ctrl+Alt+Shift+D".into(),
        error: "Shortcut in use by another app".into(),
        recording: false,
    });
    let actions = Rc::new(RefCell::new(Vec::<ShortcutAction>::new()));
    rig.screens.bind_virtual_shortcut(rx, {
        let tx = tx.clone();
        let actions = actions.clone();
        move |action| {
            actions.borrow_mut().push(action.clone());
            let mut next = tx.borrow().clone();
            match action {
                ShortcutAction::Change => {
                    next.recording = true;
                    next.error.clear();
                }
                ShortcutAction::Cancel | ShortcutAction::Reset | ShortcutAction::Recorded(_) => {
                    next.recording = false;
                }
            }
            let _ = tx.send(next);
        }
    });

    rig.open_device_settings(NAME);
    rig.until("the Shortcut row", |r| {
        r.has("Ctrl+Alt+Shift+D") && r.has("Shortcut in use by another app")
    });

    // Change enters recording mode and shows the prompt.
    rig.press("Change");
    rig.until("recording state", |r| {
        r.app.ui.get_shortcut_recording() && r.text_containing("Press a shortcut…")
    });
    assert_eq!(*actions.borrow(), [ShortcutAction::Change]);

    // Lone modifier presses do not raise shortcut-recorded.
    actions.borrow_mut().clear();
    let window = rig.app.ui.window();
    for modifier in [
        Key::Control,
        Key::ControlR,
        Key::Alt,
        Key::AltGr,
        Key::Shift,
        Key::ShiftR,
        Key::Meta,
        Key::MetaR,
    ] {
        window.dispatch_event(WindowEvent::KeyPressed {
            text: modifier.into(),
        });
        window.dispatch_event(WindowEvent::KeyReleased {
            text: modifier.into(),
        });
    }
    assert!(
        actions.borrow().is_empty(),
        "lone modifiers must not record: {:?}",
        *actions.borrow()
    );

    // Pressing Ctrl+Alt+Shift+k raises shortcut-recorded with the exact modifier flags.
    for modifier in [Key::Control, Key::Alt, Key::Shift] {
        window.dispatch_event(WindowEvent::KeyPressed {
            text: modifier.into(),
        });
    }
    window.dispatch_event(WindowEvent::KeyPressed { text: "k".into() });
    window.dispatch_event(WindowEvent::KeyReleased { text: "k".into() });
    for modifier in [Key::Shift, Key::Alt, Key::Control] {
        window.dispatch_event(WindowEvent::KeyReleased {
            text: modifier.into(),
        });
    }
    assert_eq!(
        *actions.borrow(),
        [ShortcutAction::Recorded(
            td_core::settings::Shortcut::from_key_event("k", true, true, true, false)
        )]
    );
    rig.until("recording to end", |r| !r.app.ui.get_shortcut_recording());

    // Entering recording again and pressing Esc raises shortcut-cancel.
    actions.borrow_mut().clear();
    rig.press("Change");
    rig.until("recording state again", |r| {
        r.app.ui.get_shortcut_recording()
    });
    actions.borrow_mut().clear();
    window.dispatch_event(WindowEvent::KeyPressed {
        text: Key::Escape.into(),
    });
    window.dispatch_event(WindowEvent::KeyReleased {
        text: Key::Escape.into(),
    });
    assert_eq!(*actions.borrow(), [ShortcutAction::Cancel]);
    rig.until("recording to cancel", |r| {
        !r.app.ui.get_shortcut_recording()
    });

    // Leaving the page cancels and asks the tray to resume the saved shortcut.
    rig.press("Change");
    rig.until("recording before leaving Settings", |r| {
        r.app.ui.get_shortcut_recording()
    });
    actions.borrow_mut().clear();
    rig.go(Page::Settings, "about");
    rig.until("recording to cancel after navigation", |r| {
        !r.app.ui.get_shortcut_recording()
    });
    assert_eq!(*actions.borrow(), [ShortcutAction::Cancel]);
    rig.screens.go_back();
    rig.until("the shortcut row to return", |r| r.has("Change"));
    assert!(!rig.app.ui.get_shortcut_recording());

    // Another window taking the focus cancels too: its keys can't reach the recorder.
    rig.press("Change");
    rig.until("recording before losing focus", |r| {
        r.app.ui.get_shortcut_recording()
    });
    actions.borrow_mut().clear();
    rig.app.state.focus_lost();
    rig.until("recording to cancel after losing focus", |r| {
        !r.app.ui.get_shortcut_recording()
    });
    assert_eq!(*actions.borrow(), [ShortcutAction::Cancel]);

    // Reset to default raises shortcut-reset.
    actions.borrow_mut().clear();
    rig.press("Reset to default");
    assert_eq!(*actions.borrow(), [ShortcutAction::Reset]);
}

/// Opens the Screen tab of the Virtual Device with its clock rows.
fn clock_rows(rig: &Rig) {
    rig.open_device_settings(NAME);
    rig.device_tab("Screen");
    rig.until("the clock rows", |r| r.has("Clock face"));
}

fn press_key(rig: &Rig, key: Key) {
    let window = rig.app.ui.window();
    window.dispatch_event(WindowEvent::KeyPressed { text: key.into() });
    window.dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    settle(&rig.app);
}

#[test]
fn a_typed_hex_colour_saves_and_a_bad_one_reverts() {
    use td_core::deck_idle::clock::ClockColour;
    let (rig, _, _, deck) = virtual_rig(1280.0);
    let handle = rig.handle();
    clock_rows(&rig);
    rig.one("Colour, #58A8FF", AccessibleRole::Button)
        .invoke_accessible_expand_action();
    settle(&rig.app);
    assert!(rig.has("Saturation and brightness"));
    assert!(rig.has("Hue"));

    // Three digits expand; the clock on the Virtual Device takes the colour.
    rig.type_and_enter("Hex colour", "b38");
    let purple = ClockColour::from_rgb(0xbb3388);
    rig.until("the typed colour to be saved", |r| {
        handle.virtual_devices().get().unwrap().clock.colour == purple && r.has("Colour, #BB3388")
    });
    assert_eq!(deck.clock_settings().colour, purple);

    // Not a colour: the field goes back and nothing is saved.
    rig.type_and_enter("Hex colour", "zz12");
    settle(&rig.app);
    assert_eq!(
        rig.one("Hex colour", AccessibleRole::TextInput)
            .accessible_value()
            .unwrap(),
        "BB3388"
    );
    assert_eq!(handle.virtual_devices().get().unwrap().clock.colour, purple);
}

#[test]
fn closing_the_colour_picker_keeps_a_custom_colour_among_the_recent_ones() {
    use slint::Model;
    let (rig, _, _, _) = virtual_rig(1280.0);
    let handle = rig.handle();
    clock_rows(&rig);
    rig.one("Colour, #58A8FF", AccessibleRole::Button)
        .invoke_accessible_expand_action();
    settle(&rig.app);
    assert!(!rig.has("Recent, #123456"));
    rig.type_and_enter("Hex colour", "#123456");
    rig.until("the colour to be saved", |r| r.has("Colour, #123456"));
    assert!(
        handle
            .virtual_devices()
            .get()
            .unwrap()
            .clock
            .recent
            .is_empty(),
        "nothing is kept while the picker is open"
    );

    // Esc closes the picker, which keeps the colour.
    press_key(&rig, Key::Escape);
    rig.until("the recent colour", |r| {
        r.app.ui.get_virtual_clock().recent.row_count() == 1
    });
    let recent = handle.virtual_devices().get().unwrap().clock.recent;
    assert_eq!(recent.as_slice()[0].hex(), "#123456");
    assert!(!rig.has("Saturation and brightness"), "the picker closed");

    // It shows as a chip the next time the picker opens; a preset is never kept.
    rig.one("Colour, #123456", AccessibleRole::Button)
        .invoke_accessible_expand_action();
    settle(&rig.app);
    assert!(rig.has("Recent, #123456"));
    rig.one("Green", AccessibleRole::RadioButton)
        .invoke_accessible_default_action();
    rig.until("the preset to be saved", |r| r.has("Colour, #40D890"));
    press_key(&rig, Key::Escape);
    rig.until("the picker to close", |r| !r.has("Hue"));
    let recent = handle.virtual_devices().get().unwrap().clock.recent;
    assert_eq!(recent.as_slice().len(), 1);
}

#[test]
fn a_colour_drag_shows_on_the_virtual_device_without_saving() {
    use td_core::deck_idle::clock::ClockColour;
    let (rig, _, _, deck) = virtual_rig(1280.0);
    let handle = rig.handle();
    clock_rows(&rig);
    let mut value = rig.app.ui.get_virtual_clock();
    value.colour = "#FF0000".into();
    value.preview = true;
    rig.app.ui.invoke_set_virtual_clock(value);
    rig.until("the preview on the Virtual Device", |_| {
        deck.clock_settings().colour == ClockColour::from_rgb(0xff0000)
    });
    assert_eq!(
        handle.virtual_devices().get().unwrap().clock.colour,
        ClockColour::BLUE,
        "a preview isn't saved"
    );
    assert!(rig.has("Colour, #58A8FF"));
}

#[test]
fn at_large_text_the_font_list_stays_below_the_tab_bar() {
    let (rig, _, _, _) = virtual_rig(1280.0);
    look::apply(
        &rig.app.ui,
        &look::Look {
            text_scale: 2.25,
            ..Default::default()
        },
    );
    clock_rows(&rig);
    // Put the Font row at the window's foot, so the list has to open above it.
    let font = rig.one("Font, Archivo", AccessibleRole::Combobox);
    let height = font.absolute_position().y + font.size().height + 16.0;
    rig.app
        .ui
        .window()
        .set_size(LogicalSize::new(1280.0, height));
    settle(&rig.app);
    let font = rig.one("Font, Archivo", AccessibleRole::Combobox);
    let font_top = font.absolute_position().y;
    font.invoke_accessible_expand_action();
    settle(&rig.app);
    let tab = rig.one("Devices", AccessibleRole::Tab);
    let tabs_bottom = tab.absolute_position().y + tab.size().height;
    // The list sizes itself to the room above its button, so it fits between the tab bar and
    // the button only if it stops below the tab bar. (A popup reports its own position as 0.)
    let list = rig.one("Font", AccessibleRole::List);
    let room = font_top - tabs_bottom;
    assert!(
        list.size().height <= room,
        "the Font list ({}) is taller than the room under the tab bar ({room})",
        list.size().height
    );
}

#[test]
fn the_font_list_offers_twelve_fonts_and_saves_the_choice() {
    use td_core::deck_idle::clock::ClockFont;
    let (rig, _, _, deck) = virtual_rig(1280.0);
    let handle = rig.handle();
    clock_rows(&rig);
    rig.one("Font, Archivo", AccessibleRole::Combobox)
        .invoke_accessible_expand_action();
    settle(&rig.app);
    let list = rig.one("Font", AccessibleRole::List);
    assert_eq!(list.accessible_item_count(), Some(12));
    for font in ClockFont::ALL {
        rig.one(font.label(), AccessibleRole::ListItem);
    }
    rig.one("Bebas Neue", AccessibleRole::ListItem)
        .invoke_accessible_default_action();
    rig.until("the font to be saved", |r| {
        handle.virtual_devices().get().unwrap().clock.font == ClockFont::Bebas
            && r.has("Font, Bebas Neue")
    });
    assert_eq!(deck.clock_settings().font, ClockFont::Bebas);
    assert!(!rig.has("Orbitron"), "the list closed");

    // Another face keeps the font.
    rig.one("Analogue", AccessibleRole::RadioButton)
        .invoke_accessible_default_action();
    rig.until("the face to be saved", |_| {
        handle.virtual_devices().get().unwrap().clock.face
            == td_core::deck_idle::clock::ClockFaceKind::Analogue
    });
    assert!(rig.has("Font, Bebas Neue"));
}
