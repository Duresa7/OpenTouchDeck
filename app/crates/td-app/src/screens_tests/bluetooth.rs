//! The Device page's Bluetooth keyboard block on mock Devices: shown only for the radio build,
//! turning it on, adding a computer or phone, forgetting after a question, a full list, and the
//! USB-only and older-Firmware states. Keyboard hosts are mock bonds; nothing uses a real radio.
use super::*;
use crate::{BluetoothKeyboard, BluetoothKeyboardView, KeyboardHost, screens::keyboard_view};
use td_companion::devices::{
    BluetoothBond, BluetoothPairingWindow, BluetoothProblem, BluetoothStack, BluetoothView,
};

const V1: &[u8] = include_bytes!("../../../td-companion/tests/fixtures/firmware-v1.tdfw");
const RADIO: &[u8] = include_bytes!("../../../td-link/tests/fixtures/touchdeck-test-radio.tdfw");
const DEVICE: &str = "Mock Device mock0001";
// Documentation-only addresses from RFC 7042.
const PHONE: &str = "00:00:5e:00:53:01";
const LAPTOP: &str = "00:00:5e:00:53:02";

fn keyboard(rig: &Rig) -> BluetoothKeyboardView {
    rig.app.ui.global::<BluetoothKeyboard>().get_view()
}

fn hosts(rig: &Rig) -> Option<usize> {
    rig.labelled("Keyboard hosts")
        .into_iter()
        .find(|e| e.accessible_role() == Some(AccessibleRole::List))
        .and_then(|list| list.accessible_item_count())
}

fn switch(rig: &Rig) -> ElementHandle {
    rig.one("Bluetooth keyboard", AccessibleRole::Switch)
}

/// The radio Device's page, open with its keyboard read.
fn radio_page(rig: &Rig) {
    rig.plug("mock0001", BoardKind::DeviceRadio);
    rig.open_device_settings(DEVICE);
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
    assert!(!rig.has("Add a computer or phone"), "only while it's on");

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
    rig.press_when_enabled("Add a computer or phone");
    rig.until("the window", |r| r.has("Adding a computer or phone"));
    let open = keyboard(&rig);
    let (minutes, seconds) = open
        .countdown
        .strip_suffix(" left")
        .and_then(|time| time.split_once(':'))
        .expect("m:ss left");
    assert!(minutes.parse::<u32>().is_ok() && seconds.len() == 2);
    assert!(
        !rig.text_containing(&open.countdown),
        "the countdown isn't read out every second"
    );
    assert!(!rig.has("Add a computer or phone"));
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
    rig.press_when_enabled(&forget_phone);
    rig.until("the question", |r| r.has(&question));
    rig.press("Cancel");
    rig.until("the question to go", |r| !r.has(&question));
    assert_eq!(deck.ble_bonds().len(), 2);
    assert_eq!(keyboard(&rig).forgot, "");

    rig.press(&forget_phone);
    rig.until("the question", |r| r.has(&question));
    rig.press("Forget");
    rig.until("the host forgotten, and what to do on it", |r| {
        hosts(r) == Some(1) && !keyboard(r).forgot.is_empty()
    });
    assert!(!rig.has(&forget_phone));
    assert_eq!(deck.ble_bonds().len(), 1);
    assert!(rig.text_containing("Settings > Bluetooth & devices"));

    // Forget all asks too.
    rig.press_when_enabled("Forget all computers and phones");
    rig.until("the question", |r| {
        r.has("Forget every computer and phone?")
    });
    rig.press("Forget all computers and phones");
    rig.until("no hosts", |r| keyboard(r).count == "0 of 4");
    assert_eq!(hosts(&rig), None);
    assert!(deck.ble_bonds().is_empty());
    assert!(!rig.has("Forget every computer and phone?"));
    assert!(rig.text_containing("bluetoothctl remove"));

    // Closing the page drops its session; opening it again reads afresh.
    rig.app.ui.set_settings_device(SharedString::new());
    rig.until("the page closed", |r| !keyboard(r).shown);
    rig.open_device_settings(DEVICE);
    rig.until("the keyboard read again", |r| keyboard(r).count == "0 of 4");
    assert_eq!(keyboard(&rig).forgot, "", "the note was for the last visit");
    assert_eq!(switch(&rig).accessible_checked(), Some(true));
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
    let add = rig.one("Add a computer or phone", AccessibleRole::Button);
    assert_eq!(add.accessible_enabled(), Some(false));
    assert_eq!(add.accessible_description().unwrap(), full);
    assert!(rig.text_containing(full));

    rig.press(&format!("Forget {PHONE}"));
    rig.until("the question", |r| r.has(&format!("Forget {PHONE}?")));
    rig.press("Forget");
    rig.until("room for one more", |r| {
        r.one("Add a computer or phone", AccessibleRole::Button)
            .accessible_enabled()
            == Some(true)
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
    assert!(rig.has("Wireless"));
    assert!(rig.text_containing(
        "Mock Device mock0001's Firmware can't change this yet. See Firmware, below."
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
    look::apply(
        &rig.app.ui,
        &look::Look {
            text_scale: 2.25,
            ..Default::default()
        },
    );
    rig.app.ui.set_page(Page::Settings);
    rig.app.ui.set_settings_device("mock0001".into());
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
    let locked = switch(&rig);
    assert_eq!(locked.accessible_enabled(), Some(false));
    assert_eq!(
        locked.accessible_description().unwrap(),
        "Plug in Desk with a USB cable to change its Bluetooth keyboard."
    );
    assert!(!rig.has("Add a computer or phone"));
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
        assert_fits(&rig, 500.0, &format!("Bluetooth keyboard, {name}"));
    }
}
