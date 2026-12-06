//! The Device page's Bluetooth keyboard block on mock Devices: shown only for the radio build,
//! turning it on, adding a computer or phone, forgetting after a question, a full list, and the
//! USB-only and older-Firmware states. Keyboard hosts are mock bonds; nothing uses a real radio.
use super::*;
use crate::{BluetoothKeyboard, BluetoothKeyboardView, KeyboardHost, screens::keyboard_view};
use i_slint_backend_testing::AccessibleLiveness;
use td_companion::checkpoints::Checkpoint;
use td_companion::devices::{
    BluetoothBond, BluetoothPairingWindow, BluetoothProblem, BluetoothStack, BluetoothView,
    DeviceSummary,
};

const V1: &[u8] = include_bytes!("../../../td-companion/tests/fixtures/firmware-v1.tdfw");
const RADIO: &[u8] = include_bytes!("../../../td-link/tests/fixtures/touchdeck-test-radio.tdfw");
const DEVICE: &str = "Mock Device mock0001";
// Documentation-only addresses from RFC 7042.
const PHONE: &str = "00:00:5e:00:53:01";
const LAPTOP: &str = "00:00:5e:00:53:02";
/// The Add button's accessible name: it shows "Add" beside "Paired over Bluetooth".
const ADD: &str = "Add a computer or phone over Bluetooth";

fn keyboard(rig: &Rig) -> BluetoothKeyboardView {
    rig.app.ui.global::<BluetoothKeyboard>().get_view()
}

fn hosts(rig: &Rig) -> Option<usize> {
    rig.labelled("Paired over Bluetooth")
        .into_iter()
        .find(|e| e.accessible_role() == Some(AccessibleRole::List))
        .and_then(|list| list.accessible_item_count())
}

fn switch(rig: &Rig) -> ElementHandle {
    rig.one("Bluetooth keyboard", AccessibleRole::Switch)
}

fn announcement(rig: &Rig, text: &str) -> ElementHandle {
    let status = ElementHandle::find_by_element_id(&rig.app.ui, "AddKeyboardHost::adding-status")
        .next()
        .expect("the adding status live region");
    assert_eq!(status.accessible_role(), Some(AccessibleRole::Text));
    assert_eq!(status.accessible_label().as_deref(), Some(text));
    assert_eq!(
        status.accessible_live_region(),
        Some(AccessibleLiveness::Polite)
    );
    status
}

fn adding_group(rig: &Rig) {
    let title = "Adding a computer or phone";
    let group = rig.one(title, AccessibleRole::Groupbox);
    let view = keyboard(rig);
    assert_eq!(
        group.accessible_description().as_deref(),
        Some(view.adding_hint.as_str())
    );
    assert_ne!(
        group.accessible_live_region(),
        Some(AccessibleLiveness::Polite)
    );
    assert!(
        !rig.labelled(title).iter().any(|element| {
            element.accessible_live_region() == Some(AccessibleLiveness::Polite)
        })
    );
    assert!(
        group
            .query_descendants()
            .match_accessible_role(AccessibleRole::Text)
            .match_predicate(move |text| {
                text.accessible_label().as_deref()
                    == Some(format!("{} left", view.countdown).as_str())
            })
            .find_first()
            .is_some()
    );
}

fn enter(rig: &Rig) {
    let window = rig.app.ui.window();
    window.dispatch_event(WindowEvent::KeyPressed {
        text: Key::Return.into(),
    });
    window.dispatch_event(WindowEvent::KeyReleased {
        text: Key::Return.into(),
    });
}

fn reads(deck: &td_link::MockDeck) -> usize {
    deck.received()
        .iter()
        .filter(|r| r["m"] == "ble.state")
        .count()
}

/// The radio Device's Wireless tab, open with its keyboard read.
fn radio_page(rig: &Rig) {
    rig.plug("mock0001", BoardKind::DeviceRadio);
    rig.open_device_settings(DEVICE);
    rig.device_tab("Wireless");
    rig.until("the keyboard read", |r| {
        r.has("Bluetooth keyboard") && switch(r).accessible_enabled() == Some(true)
    });
}

fn turn_on(rig: &Rig) {
    let switch = switch(rig);
    assert_eq!(switch.accessible_checked(), Some(false));
    switch.invoke_accessible_default_action();
    rig.until("the keyboard on", |r| {
        let view = keyboard(r);
        view.on && view.status.starts_with("On.") && view.switch_enabled
    });
}

#[test]
fn the_keyboard_turns_on_adds_a_host_and_forgets_after_asking() {
    let rig = Rig::start(960.0);
    let deck = rig.ports.board("mock0001", BoardKind::DeviceRadio);
    deck.add_ble_bond(LAPTOP, false, false);
    radio_page(&rig);
    assert_eq!(
        switch(&rig).accessible_description().unwrap(),
        "Off. Turn it on to type on a computer or phone with Mock Device mock0001."
    );
    assert_eq!(
        rig.one(ADD, AccessibleRole::Button).accessible_enabled(),
        Some(false),
        "only while it's on"
    );

    turn_on(&rig);
    assert!(deck.ble_enabled());
    assert_eq!(
        switch(&rig).accessible_description().unwrap(),
        "On. Waiting for a computer or phone to connect."
    );
    assert_eq!(keyboard(&rig).count, "1 of 4");
    assert_eq!(hosts(&rig), Some(1));
    let laptop = rig.one(LAPTOP, AccessibleRole::ListItem);
    assert_eq!(laptop.accessible_description().unwrap(), "Not connected");

    // Adding: the window counts down, and the code shows only on the Device.
    let status = announcement(&rig, "");
    rig.press(ADD);
    rig.until("the window", |r| keyboard(r).adding);
    adding_group(&rig);
    let open = keyboard(&rig);
    let (minutes, seconds) = open.countdown.split_once(':').expect("m:ss");
    assert!(minutes.parse::<u32>().is_ok() && seconds.len() == 2);
    let countdown = rig.one(&format!("{} left", open.countdown), AccessibleRole::Text);
    assert_ne!(
        countdown.accessible_live_region(),
        Some(AccessibleLiveness::Polite)
    );
    assert_ne!(
        countdown.accessible_live_region(),
        Some(AccessibleLiveness::Assertive)
    );
    assert!(!rig.has(ADD));
    assert!(rig.text_containing("Mock Device mock0001 shows a 6-digit code"));
    deck.ble_show_passkey(true);
    rig.until("the code on the Device", |r| {
        keyboard(r).status
            == "Mock Device mock0001 shows a 6-digit code. Type it on the computer or phone."
    });

    assert!(deck.ble_host_pairs(PHONE, false));
    rig.until("the new host", |r| hosts(r) == Some(2));
    assert!(
        !rig.has("Adding a computer or phone"),
        "adding closed the window"
    );
    assert_eq!(keyboard(&rig).count, "2 of 4");
    assert_eq!(
        status.accessible_label().as_deref(),
        Some("A computer or phone was added.")
    );
    assert_eq!(
        rig.one(PHONE, AccessibleRole::ListItem)
            .accessible_description()
            .unwrap(),
        "Connected"
    );
    assert_eq!(
        switch(&rig).accessible_description().unwrap(),
        "On. Connected to a computer or phone."
    );

    // Forget asks first, and Cancel keeps the host.
    let forget_phone = format!("Forget {PHONE}");
    let question = format!("Forget {PHONE}?");
    rig.press(&forget_phone);
    rig.until("the question", |r| r.has(&question));
    rig.press("Cancel");
    rig.until("the question to go", |r| !r.has(&question));
    assert_eq!(deck.ble_bonds().len(), 2);
    assert_eq!(keyboard(&rig).forgot, "");
    announcement(&rig, "A computer or phone was added.");

    rig.press(&forget_phone);
    rig.until("the question", |r| r.has(&question));
    rig.press("Forget");
    rig.until("the host forgotten, and what to do on it", |r| {
        hosts(r) == Some(1) && !keyboard(r).forgot.is_empty()
    });
    assert!(!rig.has(&forget_phone));
    assert_eq!(deck.ble_bonds().len(), 1);
    assert!(rig.text_containing("Settings > Bluetooth & devices"));
    assert_eq!(keyboard(&rig).adding_status, "");
    assert_eq!(status.accessible_label().as_deref(), Some(""));

    // A new visit clears the previous Forget hint before testing Forget All.
    rig.go(Page::Settings, "");
    rig.open_device_settings(DEVICE);
    rig.device_tab("Wireless");
    rig.until("one host and no Forget hint", |r| {
        hosts(r) == Some(1) && keyboard(r).forgot.is_empty()
    });
    // Forget all asks too.
    rig.press("Forget all computers and phones");
    rig.until("the question", |r| {
        r.has("Forget every computer and phone?")
    });
    rig.press("Cancel");
    rig.until("the Forget all question to go", |r| {
        !r.has("Forget every computer and phone?")
    });
    assert_eq!(deck.ble_bonds().len(), 1);
    assert!(
        !deck
            .received()
            .iter()
            .any(|r| r["m"] == "ble.forget" && r.get("address").is_none())
    );
    rig.press("Forget all computers and phones");
    rig.until("the question again", |r| {
        r.has("Forget every computer and phone?")
    });
    rig.press("Forget all computers and phones");
    rig.until(
        "no hosts, a closed confirmation and the new Forget hint",
        |r| {
            keyboard(r).count == "0 of 4"
                && !r.has("Forget every computer and phone?")
                && !keyboard(r).forgot.is_empty()
        },
    );
    assert_eq!(hosts(&rig), None);
    assert!(deck.ble_bonds().is_empty());
    assert!(!rig.has("Forget every computer and phone?"));
    assert!(rig.text_containing("bluetoothctl remove"));

    // Closing the page drops its session; opening it again reads afresh.
    rig.go(Page::Settings, "");
    rig.until("the page closed", |r| !keyboard(r).shown);
    rig.open_device_settings(DEVICE);
    rig.device_tab("Wireless");
    rig.until("the keyboard read again", |r| keyboard(r).count == "0 of 4");
    assert_eq!(keyboard(&rig).forgot, "", "the note was for the last visit");
    assert_eq!(switch(&rig).accessible_checked(), Some(true));
}

#[test]
fn in_progress_labels_follow_toggle_forget_and_forget_all() {
    let rig = Rig::start(960.0);
    let deck = rig.ports.board("mock0001", BoardKind::DeviceRadio);
    deck.add_ble_bond(PHONE, false, false);
    deck.add_ble_bond(LAPTOP, false, false);
    radio_page(&rig);
    let handle = rig.handle();
    let checkpoints = handle.checkpoints();
    let hold_write = || checkpoints.hold(Checkpoint::BeforeBluetoothWrite);

    let write = hold_write();
    switch(&rig).invoke_accessible_default_action();
    rig.until("Turning on…", |r| keyboard(r).status == "Turning on…");
    assert_eq!(
        switch(&rig).accessible_description().as_deref(),
        Some("Turning on…")
    );
    assert_eq!(switch(&rig).accessible_enabled(), Some(false));
    drop(write);
    rig.until("the keyboard on", |r| keyboard(r).status.starts_with("On."));

    rig.press(&format!("Forget {PHONE}"));
    rig.until("the Forget question", |r| {
        r.has(&format!("Forget {PHONE}?"))
    });
    let write = hold_write();
    rig.press("Forget");
    let forgetting = format!("Forgetting {PHONE}…");
    rig.until("Forgetting the phone…", |r| r.has(&forgetting));
    assert_eq!(
        rig.one(&forgetting, AccessibleRole::Button)
            .accessible_enabled(),
        Some(false)
    );
    assert!(rig.has(&format!("Forget {LAPTOP}")));
    drop(write);
    rig.until("the phone forgotten", |r| hosts(r) == Some(1));

    rig.press("Forget all computers and phones");
    rig.until("the Forget all question", |r| {
        r.has("Forget every computer and phone?")
    });
    let write = hold_write();
    rig.press("Forget all computers and phones");
    rig.until("Forgetting all…", |r| r.has("Forgetting…"));
    assert!(rig.has("Forget every computer and phone?"));
    assert_eq!(
        rig.one("Forgetting…", AccessibleRole::Button)
            .accessible_enabled(),
        Some(false)
    );
    assert_eq!(
        rig.one("Cancel", AccessibleRole::Button)
            .accessible_enabled(),
        Some(false)
    );
    drop(write);
    rig.until("the confirmation closed after forgetting all", |r| {
        !r.has("Forget every computer and phone?") && hosts(r).is_none()
    });

    let write = hold_write();
    switch(&rig).invoke_accessible_default_action();
    rig.until("Turning off…", |r| keyboard(r).status == "Turning off…");
    assert_eq!(
        switch(&rig).accessible_description().as_deref(),
        Some("Turning off…")
    );
    drop(write);
    rig.until("the keyboard off", |r| {
        keyboard(r).status.starts_with("Off.")
    });
}

#[test]
fn stopping_add_announces_and_keeps_focus_on_add() {
    let rig = Rig::start(960.0);
    radio_page(&rig);
    turn_on(&rig);
    let status = announcement(&rig, "");
    rig.press(ADD);
    rig.until("the window", |r| {
        keyboard(r).adding && keyboard(r).switch_enabled
    });
    adding_group(&rig);

    enter(&rig);
    rig.until("Stop adding to close the window", |r| !keyboard(r).adding);
    assert_eq!(
        status.accessible_label().as_deref(),
        Some("Stopped adding.")
    );
    assert!(!rig.has("Stop adding"));
    assert!(rig.has(ADD));

    enter(&rig);
    rig.until("Add to reopen the window from the keyboard", |r| {
        keyboard(r).adding
    });
    adding_group(&rig);
}

#[test]
fn forget_all_and_turn_off_clear_the_last_adding_announcement() {
    let rig = Rig::start(960.0);
    let deck = rig.ports.board("mock0001", BoardKind::DeviceRadio);
    deck.add_ble_bond(LAPTOP, false, false);
    radio_page(&rig);
    turn_on(&rig);

    let stop_adding = || {
        rig.press(ADD);
        rig.until("the window", |r| keyboard(r).adding);
        rig.press("Stop adding");
        rig.until("the window closed", |r| !keyboard(r).adding);
        announcement(&rig, "Stopped adding.");
    };

    stop_adding();
    rig.press("Forget all computers and phones");
    rig.until("the Forget all question", |r| {
        r.has("Forget every computer and phone?")
    });
    rig.press("Forget all computers and phones");
    rig.until("all hosts forgotten", |r| keyboard(r).count == "0 of 4");
    assert_eq!(keyboard(&rig).adding_status, "");
    assert!(!rig.has("Stopped adding."));

    stop_adding();
    switch(&rig).invoke_accessible_default_action();
    assert_eq!(keyboard(&rig).adding_status, "", "clears on Turn off");
    rig.until("the keyboard off", |r| !keyboard(r).on);
    assert!(!rig.has("Stopped adding."));
}

#[test]
fn only_the_open_adding_window_has_an_accessible_group() {
    let rig = Rig::start(960.0);
    radio_page(&rig);
    turn_on(&rig);

    rig.one(ADD, AccessibleRole::Button);
    assert!(
        rig.app
            .ui
            .root_element()
            .query_descendants()
            .match_accessible_role(AccessibleRole::Groupbox)
            .match_descendants()
            .match_accessible_role(AccessibleRole::Button)
            .match_predicate(|button| button.accessible_label().as_deref() == Some(ADD))
            .find_first()
            .is_none(),
        "the idle Add button sits in a group"
    );
    assert!(!rig.has("Adding a computer or phone"));

    rig.press(ADD);
    rig.until("the adding window", |r| keyboard(r).adding);
    adding_group(&rig);
}

#[test]
fn an_empty_adding_status_leaves_no_space_above_add() {
    let rig = Rig::start(960.0);
    radio_page(&rig);
    turn_on(&rig);
    for text_scale in [1.0, 2.25] {
        look::apply(
            &rig.app.ui,
            &look::Look {
                text_scale,
                ..Default::default()
            },
        );
        settle(&rig.app);
        assert_eq!(keyboard(&rig).adding_status, "");
        assert_eq!(announcement(&rig, "").size().height, 0.0, "{text_scale}x");
        // Add sits in the Paired over Bluetooth row above the block, and the empty block takes
        // no room under it.
        let block = ElementHandle::find_by_element_type_name(&rig.app.ui, "AddKeyboardHost")
            .next()
            .expect("the Add block");
        assert_eq!(block.size().height, 0.0, "{text_scale}x");
        let add = rig.one(ADD, AccessibleRole::Button);
        assert!(
            add.absolute_position().y < block.absolute_position().y,
            "{text_scale}x"
        );
    }
}

#[test]
fn leaving_settings_stops_polling_and_returning_reads_fresh() {
    let rig = Rig::start(960.0);
    let deck = rig.ports.board("mock0001", BoardKind::DeviceRadio);
    deck.add_ble_bond(LAPTOP, false, false);
    radio_page(&rig);
    turn_on(&rig);
    rig.press(ADD);
    let before = reads(&deck);
    rig.until("pairing-window polling", |r| {
        keyboard(r).adding && reads(&deck) > before
    });
    rig.press("Forget all computers and phones");
    assert!(rig.has("Forget every computer and phone?"));

    let session_view = rig
        .screens
        .subscribe_bluetooth()
        .expect("an open Bluetooth session");
    rig.one("Devices", AccessibleRole::Tab)
        .invoke_accessible_default_action();
    slint::platform::update_timers_and_animations();
    settle(&rig.app);
    assert_eq!(rig.app.ui.get_page(), Page::Devices);
    assert_eq!(rig.app.ui.get_sub(), "");
    assert!(
        !keyboard(&rig).shown,
        "navigation refresh closes the page session"
    );
    assert_eq!(
        rig.app.ui.global::<BluetoothKeyboard>().get_confirming(),
        ""
    );
    // The watch closes once both BluetoothSession and its polling Worker have dropped.
    rig.until("the Bluetooth polling worker to stop", |_| {
        session_view.has_changed().is_err()
    });
    let before = reads(&deck);
    assert!(deck.ble_host_pairs(PHONE, false));
    assert_eq!(reads(&deck), before, "no polling on Devices");

    rig.one("Settings", AccessibleRole::Tab)
        .invoke_accessible_default_action();
    settle(&rig.app);
    assert_eq!(reads(&deck), before, "no polling on the Settings tab");
    rig.open_device_settings(DEVICE);
    rig.device_tab("Wireless");
    rig.until("a fresh read on return", |r| keyboard(r).count == "2 of 4");
    assert!(reads(&deck) > before);
    assert!(!rig.has("Forget every computer and phone?"));
}

fn reload_after(change: impl FnOnce(&mut DeviceSummary)) {
    let rig = Rig::start(960.0);
    radio_page(&rig);
    turn_on(&rig);
    let deck = rig.deck("mock0001");
    let mut summary = rig
        .handle()
        .devices()
        .get(&DeviceId::parse("mock0001").unwrap())
        .unwrap();
    change(&mut summary);
    deck.add_ble_bond(PHONE, false, false);
    let started = Instant::now();
    loop {
        rig.screens.refresh_bluetooth(&rig.app.ui, Some(&summary));
        if keyboard(&rig).count == "1 of 4" {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "expected a new keyboard read"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_replacement_usb_link_reloads_the_open_page() {
    // Feed consecutive connected snapshots to the open page, with no offline refresh.
    reload_after(|summary| {
        let LinkState::Connected { since_ms, .. } = &mut summary.link else {
            panic!("expected the USB link");
        };
        *since_ms += 1;
    });
}

#[test]
fn a_same_version_firmware_rebuild_reloads_the_open_page() {
    // Isolate the build change from link, version, and channel changes.
    reload_after(|summary| summary.firmware.as_mut().unwrap().build = "rebuilt".into());
}

#[test]
fn a_full_list_disables_add_until_one_is_forgotten() {
    let rig = Rig::start(960.0);
    let deck = rig.ports.board("mock0001", BoardKind::DeviceRadio);
    for address in [PHONE, LAPTOP, "00:00:5e:00:53:03", "00:00:5e:00:53:04"] {
        deck.add_ble_bond(address, false, false);
    }
    radio_page(&rig);
    turn_on(&rig);
    assert_eq!(keyboard(&rig).count, "4 of 4");
    let full = "Mock Device mock0001 keeps 4 computers and phones. Forget one to add another.";
    let add = rig.one(ADD, AccessibleRole::Button);
    assert_eq!(add.accessible_enabled(), Some(false));
    assert_eq!(add.accessible_description().unwrap(), full);
    assert!(rig.text_containing(full));

    rig.press(&format!("Forget {PHONE}"));
    rig.until("the question", |r| r.has(&format!("Forget {PHONE}?")));
    rig.press("Forget");
    rig.until("room for one more", |r| {
        r.one(ADD, AccessibleRole::Button).accessible_enabled() == Some(true)
    });
    assert_eq!(keyboard(&rig).full, "");
}

#[test]
fn a_normal_device_has_no_keyboard_block() {
    let rig = Rig::start_with(960.0, |handle| handle.firmware().set_bundles(None, None));
    rig.plug("mock0001", BoardKind::Device);
    rig.open_device_settings(DEVICE);
    assert!(!keyboard(&rig).shown);
    assert!(!rig.has("Bluetooth keyboard"));
    assert!(!rig.has("Wireless"));
    assert!(
        !rig.deck("mock0001")
            .received()
            .iter()
            .any(|r| r["m"].as_str().is_some_and(|m| m.starts_with("ble.")))
    );
}

#[test]
fn with_the_radio_build_bundled_a_normal_device_points_to_firmware() {
    let rig = Rig::start_with(960.0, |handle| {
        handle.firmware().set_bundles(Some(V1), Some(RADIO));
    });
    rig.plug("mock0001", BoardKind::Device);
    rig.open_device_settings(DEVICE);
    rig.until("the older Firmware", |r| !keyboard(r).needs.is_empty());
    rig.device_tab("Wireless");
    assert!(rig.text_containing(
        "Mock Device mock0001's Firmware can't change this yet. See the Firmware tab."
    ));
    assert!(
        !rig.labelled("Bluetooth keyboard")
            .iter()
            .any(|e| e.accessible_role() == Some(AccessibleRole::Switch)),
        "no switch it can't use"
    );
}

/// The Device page with a Bluetooth keyboard block drawn from `view`, as `screens` maps it.
fn draw(rig: &Rig, view: &BluetoothView, usb: bool, forgot: bool, confirming: &str) {
    let keyboard = rig.app.ui.global::<BluetoothKeyboard>();
    keyboard.set_view(keyboard_view(view, "Desk", true, usb, forgot));
    keyboard.set_hosts(slint::ModelRc::new(slint::VecModel::from(
        view.hosts
            .iter()
            .map(|host| KeyboardHost {
                address: host.address.as_str().into(),
                connected: host.connected,
            })
            .collect::<Vec<_>>(),
    )));
    keyboard.set_confirming(confirming.into());
    settle(&rig.app);
}

fn on(hosts: usize) -> BluetoothView {
    BluetoothView {
        shown: true,
        enabled: true,
        stack: Some(BluetoothStack::On),
        hosts: (0..hosts)
            .map(|i| BluetoothBond {
                address: format!("00:00:5e:00:53:0{}", i + 1),
                random: false,
                connected: i == 0,
            })
            .collect(),
        hosts_full: hosts >= 4,
        ..BluetoothView::default()
    }
}

#[test]
fn usb_only_and_every_keyboard_state_fit_at_the_largest_text_size() {
    let rig = Rig::start(500.0);
    // Tall enough for the whole page: the search skips what is outside the window.
    rig.app
        .ui
        .window()
        .set_size(LogicalSize::new(500.0, 12000.0));
    // A step past the largest text size (2.25), so the layout keeps room for wider fonts than
    // this platform's: Linux's UI font is wider than Windows'.
    look::apply(
        &rig.app.ui,
        &look::Look {
            text_scale: 2.5,
            ..Default::default()
        },
    );
    rig.show_device_page("mock0001");
    slint::platform::update_timers_and_animations();
    rig.app.ui.set_device_page(DevicePage {
        id: "mock0001".into(),
        name: "Desk".into(),
        status: "Connected over USB".into(),
        editable: true,
        ..Default::default()
    });

    // Over Wi-Fi it says to plug in, and nothing can change.
    let usb_only = BluetoothView {
        shown: true,
        problem: Some(BluetoothProblem::UsbOnly),
        ..BluetoothView::default()
    };
    draw(&rig, &usb_only, true, false, "");
    rig.device_tab("Wireless");
    let locked = switch(&rig);
    assert_eq!(locked.accessible_enabled(), Some(false));
    assert_eq!(
        locked.accessible_description().unwrap(),
        "Plug in Desk with a USB cable to change its Bluetooth keyboard."
    );
    assert_ne!(
        rig.one(ADD, AccessibleRole::Button).accessible_enabled(),
        Some(true)
    );
    assert_fits(&rig, 500.0, "Bluetooth keyboard, USB only");

    let mut adding = on(3);
    adding.pairing_window = BluetoothPairingWindow::Open;
    adding.seconds_left = 102;
    adding.showing_passkey = true;
    let mut failed = on(1);
    failed.stack = Some(BluetoothStack::Failed);
    let mut problem = on(2);
    problem.problem = Some(BluetoothProblem::Other(
        "The Device didn't answer. The change may have gone through.".into(),
    ));
    let mut expired = on(2);
    expired.pairing_window = BluetoothPairingWindow::Expired;
    let needs = BluetoothView {
        shown: true,
        problem: Some(BluetoothProblem::NeedsFirmware),
        ..BluetoothView::default()
    };
    let states = [
        ("full", on(4), ""),
        ("adding", adding, ""),
        ("failed", failed, ""),
        ("problem", problem, ""),
        ("expired", expired, ""),
        ("forget one", on(4), "00:00:5e:00:53:02"),
        ("forget all", on(4), "all"),
        ("older Firmware", needs, ""),
    ];
    for (name, view, confirming) in states {
        draw(&rig, &view, true, true, confirming);
        assert!(rig.has("Wireless"), "{name}");
        if name == "expired" {
            announcement(&rig, "No computer or phone was added in time.");
        }
        assert_fits(&rig, 500.0, &format!("Bluetooth keyboard, {name}"));
    }
}
