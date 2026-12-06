use super::*;
use slint::platform::PointerEventButton;
use std::sync::Arc;
use td_companion::devices::{VirtualDisplayState, VirtualMonitor};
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
    let mut display = handle.virtual_devices().observe_display();
    rig.runtime.block_on(async {
        let state = tokio::time::timeout(Duration::from_secs(5), display.wait_for(|state| {
            matches!(state, VirtualDisplayState::OnMonitor(target) if target.bounds_px() == bounds)
        })).await.unwrap().unwrap();
        match &*state {
            VirtualDisplayState::OnMonitor(target) => target.clone(),
            _ => unreachable!(),
        }
    })
}

fn choose_display(rig: &Rig, label: &str) {
    rig.until(label, |r| r.has(label));
    rig.one(label, AccessibleRole::RadioButton)
        .invoke_accessible_default_action();
}

fn select(rig: &Rig, label: &str, value: &str) {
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
    for label in [
        "Firmware…",
        "Update from a file…",
        "Restart Desk deck",
        "Paired apps",
        "Bluetooth keyboard",
        "Keyboard hosts",
        "Orientation",
        "Name",
    ] {
        assert!(!rig.has(label), "unexpected {label}");
    }
    assert!(!rig.text_containing("Firmware"));
    assert!(rig.text_containing("Key Tiles can't type into apps running as administrator."));
    for (label, role) in [
        ("Shows on", AccessibleRole::RadioGroup),
        ("Brightness", AccessibleRole::Combobox),
        ("Photo frame", AccessibleRole::Switch),
        ("Start after", AccessibleRole::Combobox),
        ("Go dark after", AccessibleRole::Combobox),
        ("Remove Virtual Device", AccessibleRole::Button),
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
    rig.until("the board's Wireless controls", |r| {
        r.has("Paired apps") && r.has("Bluetooth keyboard")
    });
    for label in [
        "Update from a file…",
        "Restart Mock Device mock0002",
        "Orientation",
    ] {
        assert!(rig.has(label), "missing {label}");
    }
    for label in ["Shows on", "Brightness", "Remove Virtual Device"] {
        assert!(!rig.has(label), "unexpected {label}");
    }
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
    let (rig, _, _, deck) = virtual_rig(960.0);
    rig.open_device_settings(NAME);
    select(&rig, "Brightness", "50%");
    rig.until("brightness to reach the Device", |_| {
        deck.view().overlay.dim_percent == 50
    });
    rig.press("Settings");
    rig.open_device_settings(NAME);
    rig.until("the saved brightness", |r| {
        r.one("Brightness", AccessibleRole::Combobox)
            .accessible_value()
            .as_deref()
            == Some("50%")
    });
}

#[test]
fn start_after_sets_both_idle_timeouts() {
    let (rig, _, id, _) = virtual_rig(960.0);
    let handle = rig.handle();
    rig.open_device_settings(NAME);
    assert_eq!(
        rig.one("Photo frame", AccessibleRole::Switch)
            .accessible_checked(),
        Some(false)
    );
    select(&rig, "Start after", "5 min");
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
fn go_dark_after_is_saved() {
    let (rig, _, _, _) = virtual_rig(960.0);
    let handle = rig.handle();
    rig.open_device_settings(NAME);
    select(&rig, "Go dark after", "15 min");
    rig.until("Go dark after to be saved", |_| {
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
    rig.one("Photo frame", AccessibleRole::Switch)
        .invoke_accessible_default_action();
    rig.until("the photo frame on", |r| {
        r.app.ui.get_device_page().photo_on
    });
    rig.press("Choose folder");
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
            && r.labelled(DESK)
                .iter()
                .any(|choice| choice.accessible_description().as_deref() == Some("Not connected"))
    });
    let choice = rig.one(DESK, AccessibleRole::RadioButton);
    assert_eq!(choice.accessible_checked(), Some(true));
    assert_eq!(
        choice.accessible_description().as_deref(),
        Some("Not connected")
    );
    assert_ne!(
        rig.one("Shows on", AccessibleRole::RadioGroup)
            .accessible_enabled(),
        Some(false)
    );
    assert_eq!(
        rig.one(SECOND, AccessibleRole::RadioButton)
            .accessible_enabled(),
        Some(true)
    );
    assert_eq!(rig.app.ui.get_device_page().display, "missing");

    source.set_snapshot(MonitorSnapshot(vec![
        monitor(SECOND, 1280),
        monitor("Third", 2560),
    ]));
    rig.until("the newly connected monitor", |r| r.has("Third"));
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
    rig.until("the display choices", |r| r.has("Floating window"));
    let mut page = rig.app.ui.get_device_page();
    page.photo_on = true;
    page.offline =
        "Its monitor isn't connected. Plug it in again, or choose another under Shows on.".into();
    page.notice = "Couldn't save to Desk deck. Check that it's plugged in, then retry.".into();
    page.notice_kind = "error".into();
    page.notice_detail = "The display changed.".into();
    rig.app.ui.set_device_page(page.clone());
    settle(&rig.app);
    assert!(rig.has("Choose folder"));
    assert!(rig.has("Remove Virtual Device"));
    assert_fits(&rig, 500.0, "Virtual Device settings");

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
    rig.one("Hidden", AccessibleRole::Groupbox);
    rig.press("Show");
    assert_eq!(shown.load(std::sync::atomic::Ordering::Relaxed), 1);
    rig.until("the Hidden note to clear", |r| {
        !r.has("Hidden") && !r.has("Show")
    });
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
    rig.app.ui.set_page(Page::About);
    rig.until("recording to cancel after navigation", |r| {
        !r.app.ui.get_shortcut_recording()
    });
    assert_eq!(*actions.borrow(), [ShortcutAction::Cancel]);
    rig.app.ui.set_page(Page::Settings);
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
