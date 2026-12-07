use super::*;
use crate::{Flavor, prefs::FlavorPrefs};

impl Rig {
    /// Opens the Device page's `name` tab (General, Screen, Wireless or Firmware), as a click on it
    /// would.
    pub(super) fn device_tab(&self, name: &str) {
        let shown = |r: &Self| {
            r.labelled(name)
                .iter()
                .any(|e| e.accessible_role() == Some(AccessibleRole::Tab))
        };
        // Waiting refreshes the window from the Companion, which would redraw a page a test drew
        // itself: wait only when the tab isn't there yet.
        if !shown(self) {
            self.until(&format!("the {name} tab"), shown);
        }
        self.one(name, AccessibleRole::Tab)
            .invoke_accessible_default_action();
        settle(&self.app);
        assert_eq!(self.app.ui.get_device_tab(), name.to_lowercase());
    }

    /// Shows the Device page for `id` with no Device behind it, so a test can draw its own
    /// `DevicePage`.
    pub(super) fn show_device_page(&self, id: &str) {
        self.app.ui.set_page(Page::Settings);
        self.app.ui.set_settings_device(id.into());
        self.app.ui.set_sub(format!("device:{id}").into());
        settle(&self.app);
    }
}

/// The settings half of `at_the_largest_text_size_setup_and_settings_fit_the_narrowest_window`:
/// every tab of the radio Device's page, with the photo rows on, then the Settings tab, fit
/// `width`. Expects `mock0001` plugged in with a Wi-Fi pairing named Laptop.
pub(super) fn device_settings_fit(rig: &Rig, width: f32) {
    rig.open_device_settings("Mock Device mock0001");
    assert_fits(rig, width, "Device settings, General");
    rig.device_tab("Wireless");
    rig.until("the paired computers", |r| r.has("Forget Laptop"));
    assert_fits(rig, width, "Device settings, Wireless");
    rig.device_tab("Screen");
    // With photos on, its Start after idle and Photo folder rows show too.
    rig.one("Photos", AccessibleRole::RadioButton)
        .invoke_accessible_default_action();
    rig.until("the photo rows", |r| r.has("Choose photo folder"));
    assert_fits(rig, width, "Device settings, Screen");
    rig.device_tab("Firmware");
    assert_fits(rig, width, "Device settings, Firmware");
    rig.go(Page::Settings, "");
    rig.until("the Settings tab", |r| r.app.ui.get_sub().is_empty());
    assert_fits(rig, width, "Settings");
}

#[test]
fn mock_page_opens_the_requested_radio_device() {
    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    rig.ports
        .board("mock0002", BoardKind::DeviceRadio)
        .add_net_pairing([0x21; 16], "Laptop");
    rig.plug("mock0002", BoardKind::DeviceRadio);

    rig.app.open_page("device:mock0002");
    assert_eq!(rig.app.ui.get_page(), Page::Devices);
    assert_eq!(rig.app.ui.get_sub(), "device:mock0002");
    assert_eq!(rig.app.ui.get_settings_device(), "mock0002");
    rig.device_tab("Wireless");
    rig.until("the radio Device's paired computers", |r| {
        r.has("Forget Laptop")
    });
}

#[test]
fn a_virtual_device_appears_in_home_and_settings_without_a_display() {
    use std::sync::Arc;
    use td_host::{
        monitors::{Monitor, MonitorId, MonitorSnapshot, Orientation, RectPx},
        testing::FakeMonitorSource,
    };
    let bounds = RectPx {
        x: 0,
        y: 0,
        w: 1080,
        h: 1920,
    };
    let source = FakeMonitorSource::new(MonitorSnapshot(vec![Monitor {
        id: MonitorId::new("fixture-display"),
        friendly_name: "Desk display".into(),
        gdi_name: "Display 2".into(),
        bounds_px: bounds,
        work_px: bounds,
        scale: 1.0,
        orientation: Orientation::Deg90,
        primary: true,
    }]));
    let rig = Rig::start_configured(960.0, |config| config.monitors = Arc::new(source), |_| {});
    let handle = rig.handle();
    let devices = handle.virtual_devices();
    devices
        .add("Desk display", td_core::settings::VirtualDisplay::Primary)
        .unwrap();
    crate::home::show(&rig.app.ui, &handle.snapshot().devices);
    settle(&rig.app);
    let card = rig.one("Desk display", AccessibleRole::ListItem);
    // The card's line: its state, then its carrier.
    assert_eq!(
        card.accessible_description().unwrap(),
        "No display · Virtual"
    );

    rig.go(Page::Settings, "");
    rig.until("the Virtual Device in Settings", |r| r.has("Desk display"));
    rig.press("Desk display");
    rig.until("its Settings page", |r| {
        r.app.ui.get_device_page().virtual_device
    });
    assert_eq!(
        rig.app.ui.get_device_page().status,
        "Virtual Device · No display"
    );
    assert!(!rig.text_containing("Firmware"));
    let target = rig
        .runtime
        .block_on(wait_for_monitor(devices.observe_display(), |_| true));
    let _deck = devices.display_ready(&target).unwrap();
    rig.until("the display to connect", |r| {
        r.app.ui.get_device_page().status == "Connected · Virtual Device"
    });
}

#[test]
fn refreshing_device_settings_before_their_first_read_queues_one_load() {
    // Keep screen tasks queued until navigation and repeated refreshes have run.
    let screen_runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let rig = Rig::launch(960.0, None, |_| {}, |_| {}, Some(screen_runtime.handle()));
    let id = rig.plug("mock0001", BoardKind::Device);
    let handle = rig.handle();
    let session = handle.device_operations().settings_session(&id);
    let mut views = session.subscribe();
    let deck = rig.deck("mock0001");
    let reads = || {
        deck.received()
            .iter()
            .filter(|request| request["m"] == "settings.get")
            .count()
    };
    let before = reads();

    rig.go(Page::Settings, "device:mock0001");
    assert_eq!(session.view().load, td_companion::devices::Load::Idle);
    let queued = screen_runtime.metrics().num_alive_tasks();
    rig.screens.refresh();
    rig.screens.refresh();
    assert_eq!(
        screen_runtime.metrics().num_alive_tasks(),
        queued,
        "refresh queued another Settings load"
    );

    screen_runtime.block_on(async {
        tokio::time::timeout(TEST_TIMEOUT, views.wait_for(|view| view.editable()))
            .await
            .unwrap()
            .unwrap();
    });
    rig.until("editable Device Settings", |r| {
        r.app.ui.get_device_page().editable
    });
    assert_eq!(reads(), before + 1);
}

#[test]
fn a_rename_saves_or_rolls_back_to_what_the_device_keeps() {
    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    rig.open_device_settings("Mock Device mock0001");
    let name = rig.one("Name", AccessibleRole::TextInput);
    assert_eq!(name.accessible_value().unwrap(), "Mock Device mock0001");
    // Wide enough for a full 48-byte name.
    assert!(
        name.size().width >= 300.0,
        "the Name field is {} px wide",
        name.size().width
    );

    rig.type_and_enter("Name", "tab\there");
    rig.until("the name problem", |r| {
        r.app.ui.get_device_page().name_invalid
    });
    assert!(rig.text_containing("Remove tabs, line breaks and other special characters."));

    rig.type_and_enter("Name", "Desk left");
    rig.until("Saved and the new Device name", |r| {
        let page = r.app.ui.get_device_page();
        page.notice == "Saved" && page.name == "Desk left" && page.name_value == "Desk left"
    });
    assert_eq!(rig.app.ui.get_device_page().name, "Desk left");
    // The save shows as "Saved" in the Name row, not as a bar, and fades after a moment.
    rig.until("the row's Saved mark", |r| r.has("Saved"));
    assert_eq!(rig.labelled("Saved").len(), 1, "the mark alone, no bar");
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(2000));
    rig.until("the mark to fade", |r| {
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(100));
        !r.has("Saved")
    });

    // This write gets no answer. Keep heartbeats working so the rollback is for the
    // missing write, even if a heartbeat gets to the Device ahead of it.
    let deck = rig.deck("mock0001");
    deck.drop_next_name_set();
    rig.type_and_enter("Name", "Too slow");
    rig.until("the failure", |r| {
        r.app.ui.get_device_page().notice_kind == "error"
    });
    let page = rig.app.ui.get_device_page();
    assert_eq!(
        page.notice,
        "Couldn't save to Desk left. Check that it's plugged in, then retry."
    );
    assert!(!page.notice_detail.is_empty(), "Details");
    assert!(
        deck.received()
            .iter()
            .any(|request| { request["m"] == "v2.name.set" && request["name"] == "Too slow" })
    );
    assert_eq!(deck.device_name(), "Desk left");
    assert_eq!(page.name_value, "Desk left");
    assert_eq!(
        rig.one("Name", AccessibleRole::TextInput)
            .accessible_value()
            .unwrap(),
        "Desk left"
    );
}

#[test]
fn a_board_whose_firmware_cannot_keep_a_name_keeps_it_on_this_pc() {
    let rig = Rig::start(960.0);
    let id = rig.plug("mock0001", BoardKind::DeviceV1);
    let before = rig.handle().devices().get(&id).unwrap();
    let shown = crate::home::row(&before).name.to_string();
    rig.open_device_settings(&shown);
    rig.until("the Firmware's answer", |r| {
        r.app.ui.get_device_page().name_hint == "Kept on this PC."
    });
    let name = rig.one("Name", AccessibleRole::TextInput);
    assert_eq!(name.accessible_enabled(), Some(true));

    rig.type_and_enter("Name", "");
    rig.until("the name problem", |r| {
        r.app.ui.get_device_page().name_invalid
    });
    assert!(rig.text_containing("Give the Device a name."));
    assert_eq!(rig.handle().devices().pc_name(&id), None);

    rig.type_and_enter("Name", "Desk left");
    rig.until("the saved name to appear", |r| {
        let page = r.app.ui.get_device_page();
        page.name_saved == 1 && page.name == "Desk left" && page.notice == "Saved"
    });
    let page = rig.app.ui.get_device_page();
    assert!(!page.name_invalid);
    assert_eq!(page.name, "Desk left");
    assert_eq!(page.name_value, "Desk left");
    assert_eq!(page.name_hint, "Kept on this PC.");
    assert_eq!(page.notice, "Saved");
    assert_eq!(
        rig.handle().devices().pc_name(&id).as_deref(),
        Some("Desk left")
    );
    rig.go(Page::Settings, "");
    rig.until("the kept name in Settings", |r| r.has("Desk left"));
}

#[test]
fn an_orientation_asks_first_then_restarts_the_device() {
    let rig = Rig::start(960.0);
    let id = rig.plug("mock0001", BoardKind::Device);
    rig.open_device_settings("Mock Device mock0001");
    let handle = rig.handle();
    let LinkState::Connected {
        since_ms: initial_link,
        ..
    } = handle.devices().get(&id).unwrap().link
    else {
        panic!("the Device was connected by plug");
    };
    let deck = rig.deck("mock0001");
    let initial_reboots = deck.reboots();
    let question = "Restart Mock Device mock0001 to switch to Portrait?";

    rig.one("Portrait", AccessibleRole::RadioButton)
        .invoke_accessible_default_action();
    rig.until("the question", |r| r.has(question));
    rig.press("Cancel");
    rig.until("the question to go", |r| !r.has(question));
    assert_eq!(rig.app.ui.get_device_page().orientation, "landscape");
    assert_eq!(
        rig.one("Landscape", AccessibleRole::RadioButton)
            .accessible_checked(),
        Some(true)
    );

    rig.one("Portrait", AccessibleRole::RadioButton)
        .invoke_accessible_default_action();
    rig.until("the question", |r| r.has(question));
    rig.press("Restart");
    rig.until("the restart and the new orientation", |r| {
        let page = r.app.ui.get_device_page();
        deck.reboots() == initial_reboots + 1
            && handle.devices().get(&id).is_some_and(|device| {
                matches!(device.link, LinkState::Connected { since_ms, .. } if since_ms != initial_link)
            })
            && page.orientation == "portrait"
            && page.editable
            && deck.settings().orientation == td_core::Orientation::Portrait
    });
}

#[test]
fn pairings_retry_cancel_and_reconcile() {
    let rig = Rig::start(960.0);
    rig.ports.board("mock0001", BoardKind::DeviceRadio);
    let deck = rig.deck("mock0001");
    deck.add_net_pairing([0x21; 16], "Laptop");
    deck.add_net_pairing([0x42; 16], "Studio PC");
    rig.plug("mock0001", BoardKind::DeviceRadio);
    rig.open_device_settings("Mock Device mock0001");
    rig.device_tab("Wireless");
    rig.until("the paired computers", |r| {
        r.app.ui.get_device_page().pairings_count == "2 of 4"
    });
    let list = rig.one("Paired over Wi-Fi", AccessibleRole::List);
    assert_eq!(list.accessible_item_count(), Some(2));

    // Forget all asks first, and Cancel keeps everything.
    rig.press("Forget all Wi-Fi computers");
    rig.until("the question", |r| r.has("Forget every paired computer?"));
    rig.press("Cancel");
    rig.until("the question to go", |r| {
        !r.has("Forget every paired computer?")
    });
    assert_eq!(deck.net_pairings().len(), 2);

    // The answer to a forget is lost: one quiet read settles it.
    deck.lose_net_forget_replies(1);
    rig.press("Forget Laptop");
    rig.until("the reconciled list", |r| {
        r.app.ui.get_device_page().pairings_count == "1 of 4"
    });
    assert_eq!(rig.app.ui.get_device_page().pairings_error, "");
    assert_eq!(deck.net_pairings().len(), 1);

    // The Device can't erase: it says so, and Forget again retries.
    deck.fail_net_storage(true);
    rig.press("Forget Studio PC");
    rig.until("the error", |r| {
        r.app.ui.get_device_page().pairings_error
            == "Mock Device mock0001 couldn't erase that. Try again."
    });
    deck.fail_net_storage(false);
    rig.press("Forget Studio PC");
    rig.until("an empty list", |r| {
        r.app.ui.get_device_page().pairings_count == "0 of 4"
    });
    assert!(rig.text_containing("No apps are paired."));
    assert_eq!(rig.app.ui.get_device_page().pairings_error, "");
}

#[test]
fn reopening_a_device_page_while_its_settings_load_reads_its_pairings_again() {
    use td_companion::checkpoints::Checkpoint;
    let rig = Rig::start(960.0);
    rig.ports.board("mock0001", BoardKind::DeviceRadio);
    let deck = rig.deck("mock0001");
    deck.add_net_pairing([0x21; 16], "Laptop");
    rig.plug("mock0001", BoardKind::DeviceRadio);
    rig.open_device_settings("Mock Device mock0001");
    rig.device_tab("Wireless");
    rig.until("the paired computer", |r| {
        r.app.ui.get_device_page().pairings_count == "1 of 4"
    });

    // The Device comes back while its page is open, so the page reads its settings again, without
    // Pairings: hold that read.
    let checkpoints = rig.handle().checkpoints().clone();
    let hold = checkpoints.hold_once(Checkpoint::BeforeSettingsRead);
    deck.hang_up();
    rig.until("the settings read held", |_| {
        checkpoints.waiting(Checkpoint::BeforeSettingsRead)
    });

    // Another app pairs while the page is closed. Opening it again during the read asks for
    // Pairings, which the read fetches once it finishes.
    rig.go(Page::Settings, "");
    deck.add_net_pairing([0x42; 16], "Studio PC");
    rig.go(Page::Settings, "device:mock0001");
    hold.release(false);
    rig.until("the new paired computer", |r| {
        r.app.ui.get_device_page().pairings_count == "2 of 4"
    });
}

#[test]
fn a_device_without_pairings_has_no_wireless_group() {
    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    rig.open_device_settings("Mock Device mock0001");
    assert!(!rig.app.ui.get_device_page().pairings_shown);
    assert!(!rig.has("Paired over Wi-Fi"));
    rig.device_tab("Screen");
    rig.one("Screensaver", AccessibleRole::RadioGroup);
}

#[test]
fn the_photo_frame_switch_and_folder_reach_the_device() {
    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_str().unwrap().to_owned();
    rig.screens
        .set_picker(std::sync::Arc::new(move || Ok(Some(path.clone()))));
    rig.open_device_settings("Mock Device mock0001");
    rig.device_tab("Screen");
    rig.one("Photos", AccessibleRole::RadioButton)
        .invoke_accessible_default_action();
    rig.until("the photo frame on in the app and on the Device", |r| {
        r.app.ui.get_device_page().photo_on && r.deck("mock0001").idle_settings().enabled
    });
    rig.press("Choose photo folder");
    let expected = folder.path().to_str().unwrap().to_owned();
    rig.until("the folder", move |r| {
        r.app.ui.get_device_page().folder == expected.as_str()
    });
}

#[test]
fn pc_settings_keep_the_update_switch_and_appearance() {
    let rig = Rig::start(960.0);
    // Check automatically sits in About, beside Check now.
    const UPDATES: &str = "Check for updates automatically";
    rig.go(Page::Settings, "about");
    rig.until("the update switch", |r| r.has(UPDATES));
    let updates = rig.one(UPDATES, AccessibleRole::Switch);
    assert_eq!(updates.accessible_checked(), Some(true));
    updates.invoke_accessible_default_action();
    rig.until("the switch off", |r| {
        r.one(UPDATES, AccessibleRole::Switch).accessible_checked() == Some(false)
    });
    let dirs = td_core::app_dirs::Dirs {
        config: rig.dir.path().join("config"),
    };
    assert!(
        !td_core::settings::AppSettings::load(&dirs)
            .unwrap()
            .automatic_update_checks
    );

    rig.go(Page::Settings, "");
    rig.until("the Settings tab", |r| r.has("Start at sign-in"));
    let start = rig.one("Start at sign-in", AccessibleRole::Switch);
    rig.until("Start at sign-in read", |r| {
        r.one("Start at sign-in", AccessibleRole::Switch)
            .accessible_enabled()
            == Some(true)
    });
    drop(start);
    rig.one("Start at sign-in", AccessibleRole::Switch)
        .invoke_accessible_default_action();
    let handle = rig.handle();
    rig.until("Start at sign-in on", |_| {
        matches!(handle.start_at_sign_in(), Ok(true))
    });

    rig.one("Light", AccessibleRole::RadioButton)
        .invoke_accessible_default_action();
    rig.until("light", |r| !r.app.ui.global::<Theme>().get_dark());
    assert_eq!(
        Prefs::load(&rig.dir.path().join("data")).value.appearance,
        crate::prefs::Appearance::Light
    );
    rig.one("Dark", AccessibleRole::RadioButton)
        .invoke_accessible_default_action();
    rig.until("dark", |r| r.app.ui.global::<Theme>().get_dark());
}

fn look_ids(ui: &crate::AppWindow) -> [SharedString; 6] {
    let flavor = ui.global::<Flavor>();
    [
        flavor.get_switches(),
        flavor.get_buttons(),
        flavor.get_send(),
        flavor.get_tabs(),
        flavor.get_empty(),
        flavor.get_cards(),
    ]
}

#[test]
fn changing_and_resetting_looks_updates_the_window_and_file() {
    const DEFAULTS: [&str; 6] = ["detent", "bevel", "lights", "tray", "device", "sheen"];
    let rig = Rig::start(960.0);
    rig.go(Page::Settings, "");
    let data_dir = rig.dir.path().join("data");
    let prefs = Prefs::load(&data_dir);
    assert_eq!(look_ids(&rig.app.ui), DEFAULTS);
    assert!(prefs.value.flavor.is_default());

    let mut expected = FlavorPrefs::default();
    let mut ids = DEFAULTS;
    for (index, (spot, id)) in [
        ("switches", "square"),
        ("buttons", "keycap"),
        ("send", "plane"),
        ("tabs", "sheet"),
        ("empty", "halo"),
        ("cards", "bay"),
    ]
    .into_iter()
    .enumerate()
    {
        rig.screens.set_look(spot, id);
        ids[index] = id;
        expected = expected.with_look(spot, id).unwrap();
        assert_eq!(look_ids(&rig.app.ui), ids);
        let saved = Prefs::load(&data_dir).value.flavor;
        assert_eq!(saved, expected);
        assert!(!saved.is_default());
    }

    let saved_file = std::fs::read(prefs.path()).unwrap();
    rig.screens.set_look("switches", "halo");
    rig.screens.set_look("unknown", "square");
    assert_eq!(look_ids(&rig.app.ui), ids);
    assert_eq!(std::fs::read(prefs.path()).unwrap(), saved_file);

    let reopened = App::new(Options {
        data_dir: data_dir.clone(),
        config: td_core::app_dirs::Dirs {
            config: rig.dir.path().join("config"),
        },
        close_to_tray: false,
    })
    .unwrap();
    assert_eq!(look_ids(&reopened.ui), ids);

    rig.screens.reset_looks();
    assert_eq!(look_ids(&rig.app.ui), DEFAULTS);
    assert!(Prefs::load(&data_dir).value.flavor.is_default());
}

#[test]
fn a_damaged_update_setting_is_left_alone_and_explained() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("config")).unwrap();
    std::fs::write(dir.path().join("config/app-settings.json"), b"{broken").unwrap();
    let rig = Rig::start(960.0);
    // The rig made its own folder; point a second window at the damaged one.
    crate::ui_tests::init();
    let app = App::new(Options {
        data_dir: dir.path().join("data"),
        config: td_core::app_dirs::Dirs {
            config: dir.path().join("config"),
        },
        close_to_tray: false,
    })
    .unwrap();
    app.ui.window().set_size(LogicalSize::new(960.0, 2000.0));
    app.ui.show().unwrap();
    let _screens = app.connect(&rig.handle(), rig.runtime.handle());
    app.ui.set_page(Page::Settings);
    settle(&app);
    let pc = app.ui.get_pc();
    assert!(!pc.update_enabled);
    assert!(pc.update_problem.contains("doesn't check for updates"));
    assert_eq!(
        std::fs::read(dir.path().join("config/app-settings.json")).unwrap(),
        b"{broken"
    );
}

#[test]
fn at_the_largest_text_size_every_device_settings_state_fits() {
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
    rig.show_device_page("mock0001");
    rig.app
        .ui
        .set_paired_apps(slint::ModelRc::new(slint::VecModel::from(vec![
            PairedApp {
                app: "21".repeat(16).into(),
                name: "Laptop".into(),
                this_app: true,
                forgetting: true,
            },
        ])));
    rig.app
        .ui
        .set_after_choices(slint::ModelRc::new(slint::VecModel::from(vec![
            SharedString::from("30 s"),
            SharedString::from("1 min"),
        ])));
    let page = |firmware: &str| {
        DevicePage {
        id: "mock0001".into(),
        name: "Desk".into(),
        status: "Connected over USB".into(),
        offline: "Plug in Desk to change its settings.".into(),
        editable: true,
        name_value: "Desk".into(),
        name_hint: "That name is too long for the Device.".into(),
        name_invalid: true,
        orientation: "landscape".into(),
        confirm: "portrait".into(),
        confirm_title: "Restart Desk to switch to Portrait?".into(),
        photo_on: true,
        photo_enabled: true,
        photo_hint: "Pictures from this PC when Desk sits idle.".into(),
        folder: "C:/Users/Pictures".into(),
        folder_hint: "Nothing is stored on Desk.".into(),
        folder_problem: "That folder isn't on this PC anymore. Choose another.".into(),
        can_pick: true,
        pairings_shown: true,
        pairings_count: "1 of 4".into(),
        pairings_status: "Four apps are paired. Forget one to pair another.".into(),
        pairings_listed: true,
        pairings_editable: true,
        pairings_error: "Desk couldn't erase that. Try again.".into(),
        firmware_title: "Firmware 1.2.0".into(),
        firmware_status: "1.3.0 available".into(),
        firmware_offer: firmware == "idle",
        firmware_usb: true,
        restart_enabled: true,
        firmware_step: firmware.into(),
        firmware_pct: 42,
        firmware_file_enabled: true,
        firmware_hint: "Keep Desk plugged in. Takes about a minute. Desk restarts once.".into(),
        firmware_result: "Declined on this PC. Desk still runs 1.2.0.".into(),
        firmware_log: "Sending 42%".into(),
        firmware_waiting: if firmware == "waiting" {
            "Answer the Open TouchDeck Firmware dialog on this PC. Nothing changes on Desk until you confirm."
        } else {
            ""
        }
        .into(),
        build_shown: true,
        build_title: "Radio build".into(),
        build_note: "Adds Wi-Fi and Bluetooth, both off until you set them up. The normal build has no radio code.".into(),
        build_action: "Switch to the normal build".into(),
        build_enabled: true,
        build_confirm_title: "Switch Desk back to the normal build?".into(),
        build_confirm_note: "The Wi-Fi and Bluetooth setup stays stored on Desk but unused. Desk restarts once.".into(),
        build_confirm_action: "Switch".into(),
        notice: "Couldn't save to Desk. Check that it's plugged in, then retry.".into(),
        notice_kind: "error".into(),
        notice_detail: "The Device didn't reply in time.".into(),
        ..Default::default()
    }
    };
    for tab in ["General", "Screen"] {
        rig.app.ui.set_device_page(page("idle"));
        rig.device_tab(tab);
        assert_fits(&rig, 500.0, &format!("Device settings, {tab}"));
    }
    for confirming in [false, true] {
        rig.app.ui.set_confirming_forget_all(confirming);
        rig.app.ui.set_confirming_build(confirming);
        rig.app.ui.set_device_page(page("idle"));
        rig.device_tab("Wireless");
        assert_eq!(rig.has("Forget every paired computer?"), confirming);
        assert_fits(
            &rig,
            500.0,
            &format!("Device settings, Wireless, forget all {confirming}"),
        );
        rig.device_tab("Firmware");
        for firmware in [
            "idle",
            "choosing",
            "waiting",
            "running",
            "done",
            "failed",
            "cancelled",
        ] {
            rig.app.ui.set_device_page(page(firmware));
            settle(&rig.app);
            assert_eq!(
                rig.has("Update Firmware"),
                firmware == "idle",
                "Update, Firmware {firmware}"
            );
            assert!(rig.has("Choose a Firmware file"));
            assert_eq!(rig.has("Cancel the update"), firmware == "waiting");
            assert_eq!(rig.has("Switch Desk back to the normal build?"), confirming);
            assert_fits(
                &rig,
                500.0,
                &format!("Device settings, Firmware {firmware}, build switch {confirming}"),
            );
        }
    }
}

/// The settings half of `at_the_largest_text_size_setup_and_settings_fit_the_narrowest_window`,
/// on its own: every tab of a radio Device's page, and the Settings tab, at 2.25×.
#[test]
fn at_the_largest_text_size_every_device_tab_and_settings_fit_the_narrowest_window() {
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
    rig.ports
        .board("mock0001", BoardKind::DeviceRadio)
        .add_net_pairing([0x21; 16], "Laptop");
    rig.plug("mock0001", BoardKind::DeviceRadio);
    device_settings_fit(&rig, 500.0);
}
