use serde_json::json;
use std::time::Duration;
use td_companion::{
    actions::ScriptAnswer,
    companion::{Change, Companion, Config},
    devices::{Carrier, DeviceId, LinkState, VirtualDeviceError},
    jobs::JobState,
};
use td_core::{Orientation, app_dirs::Dirs, settings::VirtualDisplay};
use td_link::xfer;

const WAIT: Duration = Duration::from_secs(5);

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
    let companion = Companion::start(Config::mock(data.path().into()))
        .await
        .unwrap();
    let handle = companion.handle();
    let service = handle.virtual_devices();
    let id = DeviceId::parse("020000000001").unwrap();
    let deck = service.display_ready(id.as_str(), 1920, 1080).unwrap();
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

    service.display_lost(id.as_str()).unwrap();
    let deck = service.display_ready(id.as_str(), 1920, 1080).unwrap();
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

    let companion = Companion::start(Config::mock(data.path().into()))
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

    let deck = virtual_devices
        .display_ready(&config.id, 1280, 720)
        .unwrap();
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

    virtual_devices.display_lost(&config.id).unwrap();
    let summary = handle.devices().get(&id).unwrap();
    assert_eq!(summary.carrier, Some(Carrier::Virtual));
    assert_eq!(summary.link, LinkState::Disconnected);
    companion.shutdown().await;

    let companion = Companion::start(Config::mock(data.path().into()))
        .await
        .unwrap();
    let handle = companion.handle();
    let service = handle.virtual_devices();
    assert_eq!(service.get(), Some(config.clone()));
    assert_eq!(
        handle.devices().get(&id).unwrap().link,
        LinkState::Disconnected
    );
    let deck = service.display_ready(&config.id, 1280, 720).unwrap();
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
    service.remove(&config.id).unwrap();
    assert!(!slots.exists());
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
