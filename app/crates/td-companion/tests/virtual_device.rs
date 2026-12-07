mod virtual_support;

use serde_json::json;
use std::{sync::Arc, time::Duration};
use td_companion::{
    actions::ScriptAnswer,
    companion::{Change, Companion, Config},
    devices::{
        Carrier, DeviceId, LinkState, ShortcutStatus, VirtualDeviceError, VirtualDisplayState,
        VirtualDisplayUnavailable,
    },
    jobs::JobState,
    testing::TestCompanion,
};
use td_core::{
    AppSettings, Orientation,
    app_dirs::Dirs,
    settings::{FloatingBounds, Shortcut, VirtualDisplay},
};
use td_host::{
    monitors::{MonitorSnapshot, Orientation as Rotation},
    testing::FakeMonitorSource,
};
use td_link::xfer;
use virtual_support::{floating_target, monitor, primary, target, wait_display};

const WAIT: Duration = Duration::from_secs(5);

#[tokio::test(flavor = "multi_thread")]
async fn hiding_keeps_the_window_and_link_and_resets_when_the_device_is_replaced() {
    let companion = TestCompanion::start_with_monitors(primary(1920, 1080)).await;
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    let mut hidden = devices.observe_hidden();
    assert!(!*hidden.borrow_and_update());

    let config = devices.add("Desk", VirtualDisplay::Primary).unwrap();
    assert!(!*hidden.borrow_and_update());
    let initial = target(devices).await;
    devices.display_ready(&initial).unwrap();
    let first_link = handle.devices().session(&initial.device_id).unwrap();
    let mut display = devices.observe_display();
    display.borrow_and_update();

    devices.set_hidden(true).unwrap();
    assert!(hidden.has_changed().unwrap());
    assert!(*hidden.borrow_and_update());
    devices.set_hidden(true).unwrap();
    assert!(!hidden.has_changed().unwrap());
    devices.toggle_hidden().unwrap();
    assert!(hidden.has_changed().unwrap());
    assert!(!*hidden.borrow_and_update());
    devices.toggle_hidden().unwrap();
    assert!(*hidden.borrow_and_update());
    assert!(!display.has_changed().unwrap());
    assert!(display.borrow().target().unwrap().same_session(&initial));
    assert!(Arc::ptr_eq(
        &handle.devices().session(&initial.device_id).unwrap(),
        &first_link
    ));

    devices.remove(&config.id).unwrap();
    assert!(hidden.has_changed().unwrap());
    assert!(!*hidden.borrow_and_update());
    assert!(display.borrow().target().is_none());
    assert!(matches!(
        devices.set_hidden(true),
        Err(VirtualDeviceError::NotConfigured)
    ));
    assert!(matches!(
        devices.toggle_hidden(),
        Err(VirtualDeviceError::NotConfigured)
    ));
    assert!(!hidden.has_changed().unwrap());
    let replacement = devices.add("Desk again", VirtualDisplay::Floating).unwrap();
    assert!(!*hidden.borrow_and_update());
    assert!(matches!(
        devices.set_hidden_for(&config.id, true),
        Err(VirtualDeviceError::NotConfigured)
    ));
    assert!(!*hidden.borrow_and_update());
    assert!(!floating_target(devices).await.can_full_screen());
    assert!(matches!(
        devices.full_screen(&replacement.id),
        Err(VirtualDeviceError::NoRememberedMonitor)
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn main_window_cover_is_temporary_and_show_clears_it() {
    let companion = TestCompanion::start_with_monitors(primary(1920, 1080)).await;
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    let config = devices.add("Desk", VirtualDisplay::Primary).unwrap();
    let target = target(devices).await;
    let hidden = devices.observe_hidden();

    devices.cover_by_main_window(&target.device_id);
    assert!(*hidden.borrow());
    assert!(!devices.get().unwrap().hidden);
    devices.clear_main_window_cover();
    assert!(!*hidden.borrow());

    devices.cover_by_main_window(&target.device_id);
    devices.toggle_hidden().unwrap();
    assert!(!*hidden.borrow());
    assert!(!devices.get().unwrap().hidden);

    devices.set_hidden(true).unwrap();
    devices.clear_main_window_cover();
    assert!(*hidden.borrow());
    devices.set_hidden_for(&config.id, false).unwrap();
    assert!(!*hidden.borrow());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_display_change_uncovers_the_deck_but_keeps_a_saved_hide() {
    let first = monitor("fixture-primary", 1, 1920, 1080);
    let second = monitor("fixture-deck", 2, 1280, 720);
    let source = FakeMonitorSource::new(MonitorSnapshot(vec![first.clone(), second.clone()]));
    let companion = TestCompanion::start_with_monitors(source).await;
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    let config = devices
        .add("Desk", VirtualDisplay::Monitor(first.id.clone()))
        .unwrap();
    let hidden = devices.observe_hidden();

    // Open app covered the deck; choosing Floating must bring it back.
    devices.cover_by_main_window(&target(devices).await.device_id);
    assert!(*hidden.borrow());
    devices.float(&config.id).unwrap();
    assert!(!*hidden.borrow(), "Floating shows a covered deck");

    // The same on a move to another monitor.
    devices.full_screen(&config.id).unwrap();
    devices.cover_by_main_window(&target(devices).await.device_id);
    assert!(*hidden.borrow());
    devices
        .set_display(&config.id, VirtualDisplay::Monitor(second.id.clone()))
        .unwrap();
    assert!(!*hidden.borrow(), "another monitor shows a covered deck");

    // A saved Hide outlives both the cover and the display change.
    devices.set_hidden(true).unwrap();
    devices.cover_by_main_window(&target(devices).await.device_id);
    devices.float(&config.id).unwrap();
    assert!(*hidden.borrow(), "the saved Hide stays");
    assert!(devices.get().unwrap().hidden);
}

#[tokio::test(flavor = "multi_thread")]
async fn restoring_or_moving_the_main_window_rechecks_open_apps_cover() {
    let companion = TestCompanion::start_with_monitors(primary(1920, 1080)).await;
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    devices.add("Desk", VirtualDisplay::Primary).unwrap();
    let id = target(devices).await.device_id;
    let hidden = devices.observe_hidden();

    devices.recheck_main_window_cover(&id, true);
    assert!(!*hidden.borrow(), "only Open app's cover is re-applied");

    devices.cover_by_main_window(&id);
    devices.clear_main_window_cover();
    assert!(!*hidden.borrow(), "minimized");
    devices.recheck_main_window_cover(&id, true);
    assert!(*hidden.borrow(), "restored on the deck's monitor");
    devices.recheck_main_window_cover(&id, false);
    assert!(!*hidden.borrow(), "moved off the deck's monitor");
    devices.recheck_main_window_cover(&id, true);
    assert!(
        !*hidden.borrow(),
        "moving back doesn't cover without Open app"
    );

    devices.cover_by_main_window(&id);
    devices.toggle_hidden().unwrap();
    assert!(!*hidden.borrow(), "Show ends the cover");
    devices.recheck_main_window_cover(&id, true);
    assert!(
        !*hidden.borrow(),
        "and a later restore doesn't bring it back"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hidden_device_and_its_shortcut_survive_restart_until_shown() {
    let data = tempfile::tempdir().unwrap();
    let source = primary(1920, 1080);
    let start = || Companion::start(monitored_config(data.path(), &source));
    let companion = start().await.unwrap();
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    let config = devices.add("Desk", VirtualDisplay::Floating).unwrap();
    assert_eq!(devices.shortcut(), Shortcut::default());

    let shortcut = Shortcut::from_key_event("\u{f710}", false, false, false, false).unwrap();
    devices.set_hidden(true).unwrap();
    devices.set_shortcut(shortcut).unwrap();
    assert_eq!(devices.shortcut(), shortcut);
    companion.shutdown().await;

    let companion = start().await.unwrap();
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    assert!(*devices.observe_hidden().borrow());
    assert_eq!(devices.shortcut(), shortcut);
    assert_eq!(
        *devices.observe_shortcut_status().borrow(),
        ShortcutStatus::Suspended
    );
    devices.set_hidden(false).unwrap();
    devices.reset_shortcut().unwrap();
    companion.shutdown().await;

    let companion = start().await.unwrap();
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    assert!(!*devices.observe_hidden().borrow());
    assert_eq!(devices.shortcut(), Shortcut::default());
    devices.remove(&config.id).unwrap();
    companion.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_remember_the_monitor_when_floating_and_restore_it_full_screen() {
    let companion = TestCompanion::start_with_monitors(primary(1920, 1080)).await;
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    let config = devices.add("Desk", VirtualDisplay::Primary).unwrap();
    let VirtualDisplay::Monitor(monitor) = &config.display else {
        panic!("the primary monitor is resolved on add");
    };
    assert!(config.last_monitor.is_none());

    devices.set_hidden(true).unwrap();
    devices
        .set_display(&config.id, VirtualDisplay::Floating)
        .unwrap();
    let dirs = Dirs {
        config: companion.data_dir().join("config"),
    };
    let stored = AppSettings::load(&dirs).unwrap().virtual_device.unwrap();
    assert_eq!(stored.display, VirtualDisplay::Floating);
    assert_eq!(stored.last_monitor.as_ref(), Some(monitor));
    assert!(floating_target(devices).await.can_full_screen());

    assert_eq!(
        devices.full_screen(&config.id).unwrap().display,
        config.display
    );
    assert!(*devices.observe_hidden().borrow());
    assert_eq!(target(devices).await.bounds_px().w, 1920);
}

#[tokio::test(flavor = "multi_thread")]
async fn full_screen_rechecks_the_monitor_and_becomes_available_again_on_reconnect() {
    let primary = monitor("fixture-primary", 1, 1920, 1080);
    let chosen = monitor("fixture-deck", 2, 1280, 720);
    let connected = MonitorSnapshot(vec![primary.clone(), chosen.clone()]);
    let disconnected = MonitorSnapshot(vec![primary]);
    let source = FakeMonitorSource::new(connected.clone());
    let companion = TestCompanion::start_with_monitors(source.clone()).await;
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    let config = devices
        .add("Desk", VirtualDisplay::Monitor(chosen.id.clone()))
        .unwrap();
    let saved = devices.float(&config.id).unwrap();
    let floating = floating_target(devices).await;
    assert!(floating.can_full_screen());
    devices.floating_ready(&floating, 800, 480).unwrap();
    let link = handle.devices().session(&floating.device_id).unwrap();

    // The user can select Full screen before the monitor watch reports the unplug.
    source.set_snapshot_silently(disconnected.clone());
    assert!(matches!(
        devices.full_screen(&config.id),
        Err(VirtualDeviceError::MonitorUnavailable)
    ));
    assert_eq!(devices.get(), Some(saved));
    let dirs = Dirs {
        config: companion.data_dir().join("config"),
    };
    assert_eq!(
        AppSettings::load(&dirs).unwrap().virtual_device,
        devices.get()
    );

    source.set_snapshot(disconnected);
    wait_display(
        devices,
        |state| matches!(state, VirtualDisplayState::Floating(target) if !target.can_full_screen()),
    )
    .await;
    source.set_snapshot(connected);
    let restored = wait_display(
        devices,
        |state| matches!(state, VirtualDisplayState::Floating(target) if target.can_full_screen()),
    )
    .await;
    assert!(restored.target().unwrap().same_floating_window(&floating));
    assert!(Arc::ptr_eq(
        &handle.devices().session(&floating.device_id).unwrap(),
        &link
    ));
    assert_eq!(
        devices.full_screen(&config.id).unwrap().display,
        config.display
    );
    assert_eq!(target(devices).await.bounds_px(), chosen.bounds_px);
}

#[tokio::test(flavor = "multi_thread")]
async fn switching_to_floating_and_back_keeps_the_id_and_layout() {
    let companion = TestCompanion::start_with_monitors(primary(1920, 1080)).await;
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    let config = devices.add("Desk", VirtualDisplay::Primary).unwrap();
    let initial = target(devices).await;
    devices.display_ready(&initial).unwrap();
    let id = &initial.device_id;
    let mut layout = td_virtual::builtin(Orientation::Landscape);
    layout.name = "Saved layout".into();
    let layout = layout.to_canonical_json();
    let job = handle
        .layout_operations()
        .push(
            config.id.clone(),
            Orientation::Landscape,
            layout.clone(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(companion.wait(&job).await.state, JobState::Succeeded);

    let mut previous = initial.clone();
    for display in [VirtualDisplay::Floating, config.display] {
        let saved = devices.set_display(&config.id, display.clone()).unwrap();
        assert_eq!(saved.display, display);
        assert_eq!(saved.id, config.id);
        let current = if display == VirtualDisplay::Floating {
            let floating = floating_target(devices).await;
            devices.floating_ready(&floating, 800, 480).unwrap();
            floating
        } else {
            let monitor = target(devices).await;
            devices.display_ready(&monitor).unwrap();
            monitor
        };
        assert_eq!(&current.device_id, id);
        assert!(!current.same_session(&previous));
        previous = current;
        let bytes = handle
            .devices()
            .call(id, |session| {
                xfer::get_layout(session, Orientation::Landscape)
                    .unwrap()
                    .data
            })
            .await
            .unwrap();
        assert_eq!(bytes, layout);
    }
}

#[tokio::test]
async fn a_settled_resize_reannounces_the_screen_once() {
    let companion = TestCompanion::start_with_monitors(primary(1920, 1080)).await;
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    devices.add("Desk", VirtualDisplay::Floating).unwrap();
    let initial = floating_target(devices).await;
    devices.floating_ready(&initial, 800, 480).unwrap();
    let first_link = handle.devices().session(&initial.device_id).unwrap();
    let mut displays = devices.observe_display();

    tokio::time::pause();
    let (resized, ()) = tokio::join!(
        async {
            tokio::time::timeout(
                WAIT,
                displays.wait_for(|state| {
                    matches!(state, VirtualDisplayState::Floating(target) if !target.same_session(&initial))
                }),
            )
            .await
            .unwrap()
            .unwrap()
            .clone()
        },
        async {
            devices.report_floating_size(&initial, Some((805, 480)));
            tokio::time::advance(Duration::from_millis(100)).await;
            devices.report_floating_size(&initial, None);
            tokio::time::advance(Duration::from_millis(300)).await;

            devices.report_floating_size(&initial, Some((810, 480)));
            tokio::time::advance(Duration::from_millis(100)).await;
            devices.report_floating_size(&initial, Some((830, 490)));
            tokio::time::advance(Duration::from_millis(100)).await;
            devices.report_floating_size(&initial, Some((860, 510)));
        },
    );
    let VirtualDisplayState::Floating(resized) = resized else {
        unreachable!();
    };
    let bounds = resized.bounds_px();
    assert_eq!((bounds.w, bounds.h), (860, 510));
    let deck = devices
        .floating_ready(&resized, bounds.w, bounds.h)
        .unwrap();
    let screen = deck.view().screen;
    assert_eq!((screen.w, screen.h), (860, 510));
    let link = handle.devices().session(&initial.device_id).unwrap();
    assert!(!Arc::ptr_eq(&link, &first_link));
    let device = handle.devices().get(&initial.device_id).unwrap();
    assert_eq!(device.capabilities.unwrap().screen, [860, 510]);
    devices.report_floating_size(&resized, Some((860, 510)));
    assert!(
        tokio::time::timeout(Duration::from_millis(350), displays.changed())
            .await
            .is_err()
    );
    tokio::time::resume();
}

#[tokio::test(flavor = "multi_thread")]
async fn resizing_a_floating_window_keeps_the_page_and_releases_modifiers() {
    use td_core::ModState;
    use td_virtual::ModifierLook;

    let companion = TestCompanion::start_with_monitors(primary(1920, 1080)).await;
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    let config = devices.add("Desk", VirtualDisplay::Floating).unwrap();
    let initial = floating_target(devices).await;
    let id = initial.device_id.clone();
    let deck = devices.floating_ready(&initial, 800, 480).unwrap();
    let first_link = handle.devices().session(&id).unwrap();

    let layout = td_core::Layout::parse(
        &serde_json::to_vec(&json!({
            "schema": 2,
            "orientation": "landscape",
            "name": "Three pages",
            "pages": [
                {
                    "id": "p1",
                    "title": "Page 1",
                    "kind": "grid",
                    "rows": 1,
                    "cols": 2,
                    "tiles": [
                        {
                            "id": "to_p3",
                            "label": "Page 3",
                            "row": 0,
                            "col": 0,
                            "rowSpan": 1,
                            "colSpan": 1,
                            "icon": null,
                            "action": {"type": "page", "page": "p3"}
                        }
                    ]
                },
                {
                    "id": "p2",
                    "title": "Page 2",
                    "kind": "grid",
                    "rows": 1,
                    "cols": 1,
                    "tiles": []
                },
                {
                    "id": "p3",
                    "title": "Page 3",
                    "kind": "grid",
                    "rows": 1,
                    "cols": 2,
                    "tiles": [
                        {
                            "id": "ctrl",
                            "label": "Ctrl",
                            "row": 0,
                            "col": 0,
                            "rowSpan": 1,
                            "colSpan": 1,
                            "icon": null,
                            "action": {"type": "mod", "mod": "ctrl"}
                        },
                        {
                            "id": "key_a",
                            "label": "A",
                            "row": 0,
                            "col": 1,
                            "rowSpan": 1,
                            "colSpan": 1,
                            "icon": null,
                            "action": {"type": "key", "sink": "link", "usage": 4, "mods": []}
                        }
                    ]
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    let bytes = layout.to_canonical_json();
    let job = handle
        .layout_operations()
        .push(config.id.clone(), Orientation::Landscape, bytes, None)
        .await
        .unwrap();
    assert_eq!(companion.wait(&job).await.state, JobState::Succeeded);
    assert_eq!(deck.view().page.title, "Page 1");

    let mut events = handle.observe();
    let jump = deck.view().tiles[0].rect;
    deck.pointer_down(jump.x + 1, jump.y + 1);
    deck.pointer_up(jump.x + 1, jump.y + 1);
    tokio::time::timeout(WAIT, async {
        loop {
            if let Change::DeviceEvent(event) = events.recv().await.unwrap()
                && event.device == id
                && event.event["m"] == "v2.page"
                && event.event["page"] == "p3"
            {
                break;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(deck.view().page.index, 2);

    // Move past the 260 ms Page-slide guard so the modifier tap lands cleanly.
    companion.clock().advance(Duration::from_millis(300));
    let ctrl = deck.view().tiles[0].rect;
    deck.pointer_down(ctrl.x + 1, ctrl.y + 1);
    deck.pointer_up(ctrl.x + 1, ctrl.y + 1);
    assert_eq!(deck.view().modifiers[0], ModState::OneShot);
    assert_eq!(deck.view().tiles[0].modifier, ModifierLook::OneShot);

    let mut displays = devices.observe_display();
    devices.report_floating_size(&initial, Some((920, 540)));
    let VirtualDisplayState::Floating(resized) = tokio::time::timeout(
        WAIT,
        displays.wait_for(|state| {
            matches!(state, VirtualDisplayState::Floating(target) if !target.same_session(&initial))
        }),
    )
    .await
    .unwrap()
    .unwrap()
    .clone() else {
        unreachable!();
    };
    let bounds = resized.bounds_px();
    assert_eq!((bounds.w, bounds.h), (920, 540));
    assert_eq!(deck.view().modifiers, [ModState::Off; 4]);

    let mut events = handle.observe();
    let resized_deck = devices
        .floating_ready(&resized, bounds.w, bounds.h)
        .unwrap();
    let second_link = handle.devices().session(&id).unwrap();
    assert!(!Arc::ptr_eq(&second_link, &first_link));

    let view = resized_deck.view();
    assert_eq!(view.page.index, 2);
    assert_eq!(view.page.title, "Page 3");
    assert_eq!(resized_deck.page_id(), "p3");
    assert_eq!(view.modifiers, [ModState::Off; 4]);
    assert_eq!(view.tiles[0].modifier, ModifierLook::Off);

    let reported = tokio::time::timeout(WAIT, async {
        loop {
            if let Change::DeviceEvent(event) = events.recv().await.unwrap()
                && event.device == id
                && event.event["m"] == "v2.page"
            {
                break event.event["page"].as_str().unwrap().to_owned();
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(reported, "p3");

    // Tapping a plain key after relink must send no modifier and leave nothing held on the PC.
    let key_a = view.tiles[1].rect;
    resized_deck.pointer_down(key_a.x + 1, key_a.y + 1);
    resized_deck.pointer_up(key_a.x + 1, key_a.y + 1);
    let mut reports = Vec::new();
    tokio::time::timeout(WAIT, async {
        while reports.len() < 2 {
            if let Change::DeviceKeyMirror(report) = events.recv().await.unwrap()
                && report.device == id
            {
                reports.push((report.report, report.outcome));
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(
        reports,
        vec![
            ("kbd 0 [4]".to_owned(), "typed".to_owned()),
            ("kbd 0 []".to_owned(), "typed".to_owned()),
        ]
    );
    assert_eq!(companion.input_log(), ["down A", "up A"]);
    assert_eq!(
        handle
            .devices()
            .get(&id)
            .unwrap()
            .capabilities
            .unwrap()
            .screen,
        [920, 540]
    );
}

#[tokio::test]
async fn floating_bounds_are_saved_per_monitor_setup() {
    let primary = monitor("fixture-primary", 1, 1920, 1080);
    let other = monitor("fixture-other", 2, 1280, 720);
    let source = FakeMonitorSource::new(MonitorSnapshot(vec![primary.clone(), other.clone()]));
    let companion = TestCompanion::start_with_monitors(source.clone()).await;
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    devices.add("Desk", VirtualDisplay::Floating).unwrap();
    let both = floating_target(devices).await;
    let bounds = FloatingBounds {
        x: -800,
        y: 24,
        width: 800,
        height: 480,
    };
    devices.save_floating_bounds(&both, bounds).unwrap();

    source.set_snapshot(MonitorSnapshot(vec![primary.clone()]));
    let one = wait_display(devices, |state| {
        state
            .target()
            .and_then(|target| target.floating_monitors())
            .is_some_and(|snapshot| snapshot.0.len() == 1)
    })
    .await;
    let one = one.target().unwrap();
    assert!(!one.same_floating_setup(&both));
    assert_eq!(one.saved_floating_bounds(false), None);
    assert_eq!(one.saved_floating_bounds(true), Some(bounds));
    let smaller = FloatingBounds {
        width: 640,
        height: 360,
        ..bounds
    };
    devices.save_floating_bounds(one, smaller).unwrap();

    source.set_snapshot(MonitorSnapshot(vec![other, primary]));
    let reordered = wait_display(devices, |state| {
        state
            .target()
            .is_some_and(|target| target.same_floating_setup(&both))
    })
    .await;
    assert_eq!(
        reordered.target().unwrap().saved_floating_bounds(false),
        Some(bounds)
    );
    let dirs = Dirs {
        config: companion.data_dir().join("config"),
    };
    let stored = AppSettings::load(&dirs).unwrap().virtual_device.unwrap();
    assert_eq!(stored.floating_bounds.len(), 2);
    assert!(
        stored
            .floating_bounds
            .values()
            .any(|saved| *saved == smaller)
    );
    assert_eq!(serde_json::to_value(stored.display).unwrap(), "floating");
}

fn monitored_config(data: &std::path::Path, source: &FakeMonitorSource) -> Config {
    let mut config = Config::mock(data.into());
    config.monitors = Arc::new(source.clone());
    config
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replug_between_snapshots_repins_without_relinking() {
    let data = tempfile::tempdir().unwrap();
    let primary = monitor("fixture-primary", 1, 1920, 1080);
    let chosen = monitor("fixture-deck", 2, 1280, 720);
    let snapshot = MonitorSnapshot(vec![primary.clone(), chosen.clone()]);
    let source = FakeMonitorSource::new(snapshot.clone());
    let companion = Companion::start(monitored_config(data.path(), &source))
        .await
        .unwrap();
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    devices
        .add("Desk", VirtualDisplay::Monitor(chosen.id))
        .unwrap();
    let initial = target(devices).await;
    devices.display_ready(&initial).unwrap();
    let link = handle.devices().session(&initial.device_id).unwrap();
    let mut placements = devices.observe_display();

    source.set_snapshot_silently(MonitorSnapshot(vec![primary]));
    source.set_snapshot(snapshot);

    tokio::time::timeout(WAIT, placements.changed())
        .await
        .expect("the settled refresh must signal the host to re-pin")
        .unwrap();
    assert_eq!(
        *placements.borrow_and_update(),
        VirtualDisplayState::OnMonitor(initial.clone())
    );
    assert!(Arc::ptr_eq(
        &handle.devices().session(&initial.device_id).unwrap(),
        &link
    ));
    companion.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_watch_still_places_the_deck_and_registers_again() {
    let data = tempfile::tempdir().unwrap();
    let chosen = monitor("fixture-deck", 2, 1280, 720);
    let source = FakeMonitorSource::new(MonitorSnapshot(vec![chosen.clone()]));
    source.fail_watches(2);
    let companion = Companion::start(monitored_config(data.path(), &source))
        .await
        .unwrap();
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    devices
        .add("Desk", VirtualDisplay::Monitor(chosen.id.clone()))
        .unwrap();
    let placed = target(devices).await;
    assert_eq!(placed.bounds_px(), chosen.bounds_px);

    let mut placements = devices.observe_display();
    tokio::time::timeout(WAIT, async {
        while source.active_watchers() == 0 {
            placements
                .changed()
                .await
                .expect("the display watch must stay alive");
        }
    })
    .await
    .expect("the watch registration must be retried");
    companion.shutdown().await;
    assert_eq!(source.active_watchers(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_primary_migration_keeps_the_deck_on_the_primary_monitor() {
    let data = tempfile::tempdir().unwrap();
    let dirs = Dirs {
        config: data.path().join("config"),
    };
    std::fs::create_dir(&dirs.config).unwrap();
    let legacy = json!({
        "virtual_device": { "id": "020000000001", "name": "Desk", "display": "primary" }
    });
    std::fs::write(dirs.app_settings(), legacy.to_string()).unwrap();
    let source = FakeMonitorSource::default();
    let companion = Companion::start(monitored_config(data.path(), &source))
        .await
        .unwrap();
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    wait_display(devices, |state| {
        matches!(state, VirtualDisplayState::Unavailable(_))
    })
    .await;
    // Another writer changes the saved choice, so the migration must not overwrite it.
    let changed = json!({
        "virtual_device": {
            "id": "020000000001", "name": "Desk", "display": { "monitor": "fixture-other" }
        }
    });
    std::fs::write(dirs.app_settings(), changed.to_string()).unwrap();

    let primary = monitor("fixture-primary", 1, 1600, 900);
    source.set_snapshot(MonitorSnapshot(vec![primary.clone()]));
    let placed = target(devices).await;
    assert_eq!(placed.bounds_px(), primary.bounds_px);
    assert_eq!(devices.get().unwrap().display, VirtualDisplay::Primary);
    source.set_snapshot(MonitorSnapshot(vec![primary]));
    let replaced = target(devices).await;
    assert!(replaced.same_session(&placed));
    assert_eq!(
        std::fs::read_to_string(dirs.app_settings()).unwrap(),
        changed.to_string()
    );
    companion.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remove_during_link_up_waits_and_then_ends_the_new_link() {
    let data = tempfile::tempdir().unwrap();
    let chosen = monitor("fixture-deck", 2, 1280, 720);
    let source = FakeMonitorSource::new(MonitorSnapshot(vec![chosen.clone()]));
    let companion = Companion::start(monitored_config(data.path(), &source))
        .await
        .unwrap();
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    let settings = devices
        .add("Desk", VirtualDisplay::Monitor(chosen.id.clone()))
        .unwrap();
    let placed = target(devices).await;
    let id = placed.device_id.clone();

    let (paused, resume) = devices.hold_next_link_up();
    let linking = {
        let handle = handle.clone();
        let placed = placed.clone();
        tokio::task::spawn_blocking(move || handle.virtual_devices().display_ready(&placed))
    };
    tokio::time::timeout(WAIT, tokio::task::spawn_blocking(move || paused.recv()))
        .await
        .expect("the link-up must reach its checkpoint within the test timeout")
        .unwrap()
        .expect("the link-up checkpoint must signal");
    // The link-up holds the configuration, so the remove queues behind it.
    let removing = {
        let handle = handle.clone();
        let device = settings.id.clone();
        tokio::task::spawn_blocking(move || handle.virtual_devices().remove(&device))
    };
    resume.send(()).unwrap();

    let deck = linking.await.unwrap().expect("the held link-up completes");
    removing.await.unwrap().unwrap();
    assert!(devices.get().is_none());
    assert_eq!(
        *devices.observe_display().borrow(),
        VirtualDisplayState::Inactive
    );
    assert!(handle.devices().session(&id).is_err());
    assert!(matches!(
        devices.display_ready(&placed),
        Err(VirtualDeviceError::NotConfigured)
    ));
    drop(deck);
    companion.shutdown().await;
    assert_eq!(source.active_watchers(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn display_ready_falls_back_to_memory_when_the_settings_file_is_corrupt() {
    let data = tempfile::tempdir().unwrap();
    let dirs = Dirs {
        config: data.path().join("config"),
    };
    std::fs::create_dir(&dirs.config).unwrap();
    let initial = json!({
        "virtual_device": {
            "id":"020000000001", "name":"Desk", "display":"primary", "brightness":35
        }
    });
    std::fs::write(dirs.app_settings(), initial.to_string()).unwrap();
    let companion = Companion::start(monitored_config(data.path(), &primary(1920, 1080)))
        .await
        .unwrap();
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    let display = target(devices).await;

    std::fs::write(dirs.app_settings(), b"not json").unwrap();
    let deck = devices.display_ready(&display).unwrap();
    assert_eq!(deck.view().overlay.dim_percent, 65);
    companion.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn virtual_device_settings_reach_the_engine_and_survive_reconnecting() {
    use td_companion::devices::{DeviceSettingsPatch, SettingsField};
    use td_virtual::IdleView;

    let data = tempfile::tempdir().unwrap();
    let dirs = Dirs {
        config: data.path().join("config"),
    };
    std::fs::create_dir(&dirs.config).unwrap();
    let initial = json!({
        "virtual_device": {
            "id":"020000000001", "name":"Desk", "display":"primary",
            "sleep_after_s":5, "future_display_setting":true
        },
        "future_preference":42
    });
    std::fs::write(dirs.app_settings(), initial.to_string()).unwrap();
    let companion = Companion::start(monitored_config(data.path(), &primary(1920, 1080)))
        .await
        .unwrap();
    let handle = companion.handle();
    let service = handle.virtual_devices();
    let id = DeviceId::parse("020000000001").unwrap();
    let display = target(service).await;
    let deck = service.display_ready(&display).unwrap();
    let settings = handle.device_operations();
    let before = settings.settings_get(&id).await.unwrap();
    assert_eq!(before.brightness, Some(100));
    assert_eq!(before.idle_timeout_s, 600);
    assert_eq!(service.get().unwrap().idle.sleep_after_s, 5);

    let mut views = deck.subscribe_view();
    let result = settings
        .settings_patch(
            &id,
            DeviceSettingsPatch {
                idle_timeout_s: Some(1),
                brightness: Some(50),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(result.error.is_none(), "{:?}", result.error);
    assert_eq!(
        result.applied,
        [SettingsField::IdleTimeout, SettingsField::Brightness]
    );
    let read = settings.settings_get(&id).await.unwrap();
    assert_eq!(read, result.settings);
    assert_eq!(read.brightness, Some(50));
    assert_eq!(read.idle_timeout_s, 1);
    assert_eq!(deck.view().overlay.dim_percent, 50);
    tokio::time::timeout(
        WAIT,
        views.wait_for(|view| matches!(view.overlay.idle, IdleView::Clock(_))),
    )
    .await
    .unwrap()
    .unwrap();

    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dirs.app_settings()).unwrap()).unwrap();
    assert_eq!(saved["future_preference"], 42);
    assert_eq!(saved["virtual_device"]["future_display_setting"], true);
    assert_eq!(saved["virtual_device"]["sleep_after_s"], 5);

    service.display_lost(&display).unwrap();
    let deck = service.display_ready(&display).unwrap();
    assert_eq!(settings.settings_get(&id).await.unwrap(), read);
    assert_eq!(deck.view().overlay.dim_percent, 50);
    companion.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn virtual_device_send_tap_approval_and_restart() {
    let data = tempfile::tempdir().unwrap();
    let dirs = Dirs {
        config: data.path().join("config"),
    };
    std::fs::create_dir(&dirs.config).unwrap();
    let initial = json!({"future":{"enabled":true}});
    std::fs::write(dirs.app_settings(), initial.to_string()).unwrap();

    let source =
        FakeMonitorSource::new(MonitorSnapshot(vec![monitor("fixture-desk", 1, 1280, 720)]));
    let companion = Companion::start(monitored_config(data.path(), &source))
        .await
        .unwrap();
    let handle = companion.handle();
    let virtual_devices = handle.virtual_devices();
    let config = virtual_devices
        .add("Desk", VirtualDisplay::Primary)
        .unwrap();
    assert_eq!(config.id.len(), 12);
    assert!(matches!(config.id.as_bytes()[1], b'2' | b'6' | b'a' | b'e'));
    let id = DeviceId::parse(&config.id).unwrap();
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dirs.app_settings()).unwrap()).unwrap();
    assert_eq!(saved["future"], initial["future"]);
    assert!(matches!(
        virtual_devices.add("Extra", VirtualDisplay::Primary),
        Err(VirtualDeviceError::AlreadyConfigured)
    ));
    let summary = handle.devices().get(&id).unwrap();
    assert_eq!(summary.carrier, Some(Carrier::Virtual));
    assert_eq!(summary.link, LinkState::Disconnected);

    let display = target(virtual_devices).await;
    let deck = virtual_devices.display_ready(&display).unwrap();
    let summary = handle.devices().get(&id).unwrap();
    assert_eq!(summary.capabilities.unwrap().screen, [1280, 720]);
    assert_eq!(summary.diagnostics.unwrap().sinks, ["link"]);
    assert!(matches!(
        summary.link,
        LinkState::Connected { protocol: 2, .. }
    ));
    let layout = td_core::Layout::parse(&serde_json::to_vec(&json!({
        "schema":2,"orientation":"landscape","name":"Desk",
        "pages":[{"id":"launchers","title":"Launchers","kind":"grid","rows":1,"cols":2,"tiles":[
            {"id":"editor","label":"Editor","row":0,"col":0,"rowSpan":1,"colSpan":1,"icon":null,
             "action":{"type":"launch","path":"fixture-editor.exe","args":["--fixture"],"cwd":""}}
        ]}]
    })).unwrap()).unwrap();
    let bytes = layout.to_canonical_json();
    let mut events = handle.observe();
    let job = handle
        .layout_operations()
        .push(
            config.id.clone(),
            Orientation::Landscape,
            bytes.clone(),
            None,
        )
        .await
        .unwrap();
    let finished = tokio::time::timeout(WAIT, async {
        loop {
            if let Change::JobUpdated(update) = events.recv().await.unwrap()
                && update.0.id == job.id
                && update.0.state.finished()
            {
                break update.0;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(finished.state, JobState::Succeeded, "{finished:?}");
    let mut updates = handle.observe();
    tokio::time::timeout(WAIT, async {
        loop {
            let layout = handle.devices().get(&id).unwrap().layout;
            if layout.is_some_and(|layout| layout.name == "Desk" && layout.page == Some(0)) {
                break;
            }
            updates.recv().await.unwrap();
        }
    })
    .await
    .unwrap();
    let read = handle
        .devices()
        .call(&id, |session| {
            xfer::get_layout(session, Orientation::Landscape)
                .unwrap()
                .data
        })
        .await
        .unwrap();
    assert_eq!(read, bytes);

    let (started, mut launches) = tokio::sync::mpsc::unbounded_channel();
    handle.actions().set_test_launcher(move |action| {
        started.send(action.clone()).unwrap();
        Ok(23)
    });
    let gap = (1100, 360);
    deck.pointer_down(gap.0, gap.1);
    deck.pointer_up(gap.0, gap.1);
    let tile = deck.view().tiles[0].rect;
    deck.pointer_down(tile.x + 1, tile.y + 1);
    deck.pointer_up(tile.x + 1, tile.y + 1);
    tokio::time::timeout(WAIT, async {
        loop {
            if let Change::DeviceEvent(event) = events.recv().await.unwrap()
                && event.device == id
                && event.event["m"] == "press"
            {
                assert_eq!(event.event["seq"], 1);
                assert_eq!(event.event["tile"], "editor");
                break;
            }
        }
    })
    .await
    .unwrap();
    tokio::time::timeout(WAIT, async {
        while handle.actions().prompted().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(handle.actions().prompted()[0].contains("fixture-editor.exe"));
    assert!(launches.try_recv().is_err());
    assert!(handle.actions().script(vec![ScriptAnswer::Once]));
    let launched = tokio::time::timeout(WAIT, launches.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(launched.program, "fixture-editor.exe");
    assert_eq!(launched.args, ["--fixture"]);

    virtual_devices.display_lost(&display).unwrap();
    let summary = handle.devices().get(&id).unwrap();
    assert_eq!(summary.carrier, Some(Carrier::Virtual));
    assert_eq!(summary.link, LinkState::Disconnected);
    companion.shutdown().await;

    let companion = Companion::start(monitored_config(data.path(), &source))
        .await
        .unwrap();
    let handle = companion.handle();
    let service = handle.virtual_devices();
    assert_eq!(service.get(), Some(config.clone()));
    assert_eq!(
        handle.devices().get(&id).unwrap().link,
        LinkState::Disconnected
    );
    let deck = service.display_ready(&target(service).await).unwrap();
    assert_eq!(deck.view().tiles[0].label, "Editor");
    let storage = data.path().join("virtual-device");
    let slots = storage.join(&config.id);
    assert_eq!(std::fs::read(slots.join("landscape.json")).unwrap(), bytes);
    let mut portrait = layout;
    portrait.orientation = Orientation::Portrait;
    std::fs::write(slots.join("portrait.json"), portrait.to_canonical_json()).unwrap();
    let other = storage.join("other");
    std::fs::create_dir(&other).unwrap();
    std::fs::write(other.join("landscape.json"), b"other Device").unwrap();
    let drafts = data.path().join("editor-drafts-v1");
    std::fs::create_dir(&drafts).unwrap();
    let draft = drafts.join(format!("{}.json", config.id));
    std::fs::write(&draft, b"{\"version\":1,\"drafts\":[]}").unwrap();
    service.remove(&config.id).unwrap();
    assert!(!slots.exists());
    assert!(!draft.exists());
    assert_eq!(
        std::fs::read(other.join("landscape.json")).unwrap(),
        b"other Device"
    );
    assert!(handle.devices().get(&id).is_none());
    assert!(service.get().is_none());
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dirs.app_settings()).unwrap()).unwrap();
    assert_eq!(saved, initial);
    companion.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_chosen_monitor_drives_disconnect_replug_and_new_screen_hellos() {
    let data = tempfile::tempdir().unwrap();
    let primary = monitor("fixture-primary", 1, 1920, 1080);
    let chosen = monitor("fixture-touchscreen", 2, 1280, 720);
    let source = FakeMonitorSource::new(MonitorSnapshot(vec![primary.clone(), chosen.clone()]));
    let companion = Companion::start(monitored_config(data.path(), &source))
        .await
        .unwrap();
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    assert_eq!(
        devices.list_monitors().unwrap().0,
        [primary.clone(), chosen.clone()]
    );
    let config = devices
        .add("Desk", VirtualDisplay::Monitor(chosen.id.clone()))
        .unwrap();
    assert_eq!(config.monitor_name.as_deref(), Some("Display 2"));
    let id = DeviceId::parse(&config.id).unwrap();
    let initial = target(devices).await;
    assert_eq!(source.active_watchers(), 1);
    assert_eq!(initial.device_id, id);
    assert_eq!(initial.bounds_px(), chosen.bounds_px);
    devices.display_ready(&initial).unwrap();
    let first_link = handle.devices().session(&id).unwrap();

    source.set_snapshot(MonitorSnapshot(vec![primary.clone()]));
    wait_display(devices, |state| {
        *state == VirtualDisplayState::Unavailable(VirtualDisplayUnavailable::MonitorDisconnected)
    })
    .await;
    assert_eq!(
        handle.devices().get(&id).unwrap().link,
        LinkState::Disconnected
    );
    assert!(handle.devices().session(&id).is_err());
    assert!(matches!(
        devices.display_ready(&initial),
        Err(VirtualDeviceError::DisplayChanged)
    ));

    let mut returned = monitor("fixture-touchscreen", 3, 1280, 720);
    source.set_snapshot(MonitorSnapshot(vec![primary.clone(), returned.clone()]));
    let replugged = target(devices).await;
    assert_eq!(replugged.device_id, id);
    devices.display_ready(&replugged).unwrap();
    let replugged_link = handle.devices().session(&id).unwrap();
    assert!(!Arc::ptr_eq(&replugged_link, &first_link));

    returned.scale = 1.25;
    source.set_snapshot(MonitorSnapshot(vec![primary.clone(), returned.clone()]));
    let moved = wait_display(devices, |state| {
        matches!(state, VirtualDisplayState::OnMonitor(target) if target.bounds_px() == returned.bounds_px && target.scale == 1.25)
    }).await;
    assert!(
        matches!(moved, VirtualDisplayState::OnMonitor(target) if target.same_session(&replugged))
    );
    assert!(Arc::ptr_eq(
        &handle.devices().session(&id).unwrap(),
        &replugged_link
    ));

    returned.bounds_px.w = 7680;
    returned.bounds_px.h = 4320;
    source.set_snapshot(MonitorSnapshot(vec![primary.clone(), returned.clone()]));
    wait_display(devices, |state| {
        matches!(state, VirtualDisplayState::OnMonitor(target) if target.bounds_px() == returned.bounds_px)
    }).await;
    let resized = target(devices).await;
    assert!(matches!(
        devices.display_ready(&replugged),
        Err(VirtualDeviceError::DisplayChanged)
    ));
    devices.display_ready(&resized).unwrap();
    let resized_link = handle.devices().session(&id).unwrap();
    assert!(!Arc::ptr_eq(&resized_link, &replugged_link));
    let screen = handle
        .devices()
        .get(&id)
        .unwrap()
        .capabilities
        .unwrap()
        .screen;
    assert_eq!(screen, [4096, 2304]);
    assert_eq!(screen[0] * 9, screen[1] * 16);

    // A 180° rotation keeps both physical dimensions, but requires a new session.
    returned.orientation = Rotation::Deg180;
    source.set_snapshot(MonitorSnapshot(vec![primary, returned]));
    wait_display(devices, |state| {
        matches!(state, VirtualDisplayState::OnMonitor(target) if !target.same_session(&resized))
    }).await;
    let rotated = target(devices).await;
    devices.display_ready(&rotated).unwrap();
    assert!(!Arc::ptr_eq(
        &handle.devices().session(&id).unwrap(),
        &resized_link
    ));
    devices.remove(&config.id).unwrap();
    assert_eq!(source.active_watchers(), 0);
    assert_eq!(
        *devices.observe_display().borrow(),
        VirtualDisplayState::Inactive
    );
    assert!(matches!(
        devices.display_ready(&rotated),
        Err(VirtualDeviceError::NotConfigured)
    ));
    assert!(handle.devices().get(&id).is_none());
    companion.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn legacy_primary_is_saved_once_and_restored_by_id_after_renumbering() {
    let data = tempfile::tempdir().unwrap();
    let dirs = Dirs {
        config: data.path().join("config"),
    };
    std::fs::create_dir(&dirs.config).unwrap();
    let legacy = json!({
        "future": { "enabled": true },
        "virtual_device": {
            "id": "020000000001", "name": "Desk", "display": "primary", "later": [1, 2]
        }
    });
    std::fs::write(dirs.app_settings(), legacy.to_string()).unwrap();
    let source = FakeMonitorSource::default();
    let companion = Companion::start(monitored_config(data.path(), &source))
        .await
        .unwrap();
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    wait_display(devices, |state| {
        matches!(state, VirtualDisplayState::Unavailable(_))
    })
    .await;
    assert_eq!(
        std::fs::read_to_string(dirs.app_settings()).unwrap(),
        legacy.to_string()
    );

    let original = monitor("fixture-legacy", 1, 1600, 900);
    source.set_snapshot(MonitorSnapshot(vec![original.clone()]));
    let old_target = target(devices).await;
    let migrated: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dirs.app_settings()).unwrap()).unwrap();
    assert_eq!(
        migrated,
        json!({
            "future": { "enabled": true },
            "virtual_device": {
                "id": "020000000001", "name": "Desk", "display": { "monitor": "fixture-legacy" },
                "monitor_name": "Display 1", "later": [1, 2]
            }
        })
    );
    devices.display_ready(&old_target).unwrap();
    companion.shutdown().await;
    assert_eq!(source.active_watchers(), 0);
    assert_eq!(
        *devices.observe_display().borrow(),
        VirtualDisplayState::Inactive
    );
    assert_eq!(
        handle.devices().get(&old_target.device_id).unwrap().link,
        LinkState::Disconnected
    );

    let replacement = monitor("fixture-new-primary", 1, 1920, 1080);
    source.set_snapshot(MonitorSnapshot(vec![replacement.clone()]));
    let companion = Companion::start(monitored_config(data.path(), &source))
        .await
        .unwrap();
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    wait_display(devices, |state| {
        *state == VirtualDisplayState::Unavailable(VirtualDisplayUnavailable::MonitorDisconnected)
    })
    .await;
    assert_eq!(
        handle.devices().get(&old_target.device_id).unwrap().link,
        LinkState::Disconnected
    );
    assert_eq!(
        devices.get().unwrap().display,
        VirtualDisplay::Monitor(original.id)
    );

    let renumbered = monitor("fixture-legacy", 3, 1400, 900);
    source.set_snapshot(MonitorSnapshot(vec![replacement, renumbered.clone()]));
    let restored = target(devices).await;
    assert_eq!(restored.device_id, old_target.device_id);
    assert_eq!(restored.bounds_px(), renumbered.bounds_px);
    devices.display_ready(&restored).unwrap();
    assert_eq!(
        handle
            .devices()
            .get(&restored.device_id)
            .unwrap()
            .capabilities
            .unwrap()
            .screen,
        [1400, 900]
    );
    assert_eq!(
        devices.get().unwrap().monitor_name.as_deref(),
        Some("Display 1")
    );
    companion.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_renamed_virtual_device_keeps_its_name_everywhere_and_across_restarts() {
    let data = tempfile::tempdir().unwrap();
    let dirs = Dirs {
        config: data.path().join("config"),
    };
    std::fs::create_dir(&dirs.config).unwrap();
    let initial = json!({
        "virtual_device": {
            "id":"020000000001", "name":"Desk", "display":"primary", "later_field":true
        }
    });
    std::fs::write(dirs.app_settings(), initial.to_string()).unwrap();
    let companion = Companion::start(monitored_config(data.path(), &primary(1920, 1080)))
        .await
        .unwrap();
    let handle = companion.handle();
    let service = handle.virtual_devices();
    let id = DeviceId::parse("020000000001").unwrap();

    // Without a link: the settings and the Devices list take the name.
    service.set_name(id.as_str(), "Kitchen").unwrap();
    assert_eq!(service.get().unwrap().name, "Kitchen");
    assert_eq!(
        handle.devices().get(&id).unwrap().name.as_deref(),
        Some("Kitchen")
    );

    // Linked: the deck reports it, and a later link keeps it.
    let display = target(service).await;
    let deck = service.display_ready(&display).unwrap();
    assert_eq!(deck.view().name, "Kitchen");
    service.set_name(id.as_str(), "Studio").unwrap();
    assert_eq!(deck.view().name, "Studio");
    assert_eq!(
        handle.devices().get(&id).unwrap().name.as_deref(),
        Some("Studio")
    );
    service.display_lost(&display).unwrap();
    let deck = service.display_ready(&display).unwrap();
    assert_eq!(deck.view().name, "Studio");
    assert_eq!(
        handle.devices().get(&id).unwrap().name.as_deref(),
        Some("Studio")
    );

    // A name the Device rule refuses changes nothing.
    for bad in ["", "   ", "tab\there", &"x".repeat(49)] {
        assert!(matches!(
            service.set_name(id.as_str(), bad),
            Err(VirtualDeviceError::InvalidName)
        ));
    }
    assert!(matches!(
        service.set_name("020000000002", "Other"),
        Err(VirtualDeviceError::NotConfigured)
    ));
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dirs.app_settings()).unwrap()).unwrap();
    assert_eq!(saved["virtual_device"]["name"], "Studio");
    assert_eq!(saved["virtual_device"]["later_field"], true);
    companion.shutdown().await;

    let companion = Companion::start(monitored_config(data.path(), &primary(1920, 1080)))
        .await
        .unwrap();
    assert_eq!(
        companion
            .handle()
            .devices()
            .get(&id)
            .unwrap()
            .name
            .as_deref(),
        Some("Studio")
    );
    companion.shutdown().await;
}
