mod virtual_support;

use std::time::Duration;

use td_companion::{jobs::JobState, testing::TestCompanion};
use td_core::{Layout, Orientation, live::LiveValue, settings::VirtualDisplay};
use td_host::integrations::{LiveSample, media::Playback, volume::Snapshot};
use td_virtual::View;

#[tokio::test(flavor = "multi_thread")]
async fn companion_routes_graph_volume_and_media_to_a_virtual_device() {
    let companion = TestCompanion::start_with_monitors(virtual_support::primary(1920, 1080)).await;
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    let config = devices.add("Desk", VirtualDisplay::Primary).unwrap();
    let display = virtual_support::target(devices).await;
    let deck = devices.display_ready(&display).unwrap();
    let mut views = deck.subscribe_view();

    let layout =
        Layout::parse(include_bytes!("../../td-virtual/tests/fixtures/live.json")).unwrap();
    let job = handle
        .layout_operations()
        .push(
            config.id,
            Orientation::Landscape,
            layout.to_canonical_json(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(companion.wait(&job).await.state, JobState::Succeeded);

    let series = LiveValue::Series(vec![22.0, 35.0, 18.0, 81.0, 66.0, 50.0]);
    companion.live_sample(
        "this_pc",
        LiveSample {
            account: String::new(),
            stream: "cpu_pct".into(),
            sample: 1,
            ttl_ms: 5_000,
            value: series.clone(),
        },
    );
    let (volume, media) = companion.control_fakes();
    companion.until(|_| media.running()).await;
    let generation = media.begin();
    media.metadata(generation, "Test track", "Test artist", Playback::Playing);
    volume
        .publish(Some(Snapshot {
            level: 0.67,
            muted: true,
        }))
        .unwrap();

    let expected = [
        (0, "value", series),
        (1, "value", LiveValue::Number(0.67)),
        (1, "muted", LiveValue::Number(1.0)),
        (2, "title", LiveValue::Text("Test track".into())),
        (2, "artist", LiveValue::Text("Test artist".into())),
        (2, "state", LiveValue::Number(2.0)),
        (2, "cover", LiveValue::Image(None)),
    ];
    let matches = |view: &View, stale| {
        expected.iter().all(|(index, id, expected)| {
            view.tiles.get(*index).is_some_and(|tile| {
                tile.live.iter().any(|stream| {
                    stream.id == *id && stream.value == *expected && stream.stale == stale
                })
            })
        })
    };

    tokio::time::timeout(Duration::from_secs(5), async {
        while !matches(&views.borrow_and_update(), false) {
            views.changed().await.unwrap();
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "fresh values did not reach the Virtual Device: {:?}",
            deck.view()
        )
    });

    companion.clock().advance(Duration::from_secs(61));
    tokio::time::timeout(Duration::from_secs(1), async {
        while !matches(&views.borrow_and_update(), true) {
            views.changed().await.unwrap();
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "expected the retained values to be stale: {:?}",
            deck.view()
        )
    });
}
