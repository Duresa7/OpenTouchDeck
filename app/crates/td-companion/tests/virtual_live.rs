mod virtual_support;

use std::{
    io,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::json;
use td_companion::{editor::AddTarget, jobs::JobState, testing::TestCompanion};
use td_core::{
    Body, Frame, Item, Layout, Orientation, Reply, Role,
    editing::Capabilities,
    layout::{Page, TileRender},
    live::LiveValue,
    settings::VirtualDisplay,
};
use td_host::integrations::{LiveSample, media::Playback, volume::Snapshot};
use td_link::{Carrier, FrameReader, FrameWriter, LiveSet, Received};
use td_virtual::View;

struct OlderDevice<C> {
    inner: C,
    schema: u8,
    sets: Arc<Mutex<Vec<Reply>>>,
}

impl Carrier for OlderDevice<Box<dyn Carrier>> {
    fn split(self: Box<Self>) -> io::Result<(Box<dyn FrameReader>, Box<dyn FrameWriter>)> {
        let (reader, writer) = self.inner.split()?;
        Ok((
            Box::new(OlderDevice {
                inner: reader,
                schema: self.schema,
                sets: self.sets,
            }),
            writer,
        ))
    }
}

impl FrameReader for OlderDevice<Box<dyn FrameReader>> {
    fn recv(&mut self) -> io::Result<Received> {
        let mut received = self.inner.recv()?;
        if let Received::Items(items) = &mut received {
            for item in items {
                let Item::Frame(Frame {
                    role: Role::Response(_),
                    body: Body::Message(bytes),
                }) = item
                else {
                    continue;
                };
                let mut reply = Reply::parse(bytes).unwrap();
                match reply.m.as_str() {
                    "hello" if reply.fields.contains_key("caps") => {
                        let caps = reply.fields.get_mut("caps").unwrap();
                        caps["layout_schemas"] = json!((1..=self.schema).collect::<Vec<_>>());
                        caps["tile_kinds"]
                            .as_array_mut()
                            .unwrap()
                            .retain(|kind| kind != "meter");
                        *bytes = serde_json::to_vec(&reply).unwrap();
                    }
                    "widget.set" | LiveSet::NAME => self.sets.lock().unwrap().push(reply),
                    _ => {}
                }
            }
        }
        Ok(received)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn downgraded_meters_receive_plain_values_on_a_schema_three_device() {
    assert_downgraded_meter_values(3).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn downgraded_meters_receive_plain_values_on_a_schema_two_device() {
    assert_downgraded_meter_values(2).await;
}

async fn assert_downgraded_meter_values(schema: u8) {
    let companion = TestCompanion::start_with_monitors(virtual_support::primary(1920, 1080)).await;
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    let config = devices.add("Desk", VirtualDisplay::Primary).unwrap();
    let sets = Arc::new(Mutex::new(Vec::new()));
    let device_sets = sets.clone();
    devices.wrap_next_carrier(move |inner| {
        Box::new(OlderDevice {
            inner,
            schema,
            sets: device_sets,
        })
    });
    let display = virtual_support::target(devices).await;
    let deck = devices.display_ready(&display).unwrap();
    let caps = handle
        .devices()
        .get(&display.device_id)
        .unwrap()
        .capabilities
        .unwrap();
    let schemas = (1..=u32::from(schema)).collect::<Vec<_>>();
    assert_eq!(caps.layout_schemas, schemas);

    let mut layout = Layout::parse(include_bytes!(
        "../../../../schema/examples/tile-styles.json"
    ))
    .unwrap();
    let Page::Grid { tiles, .. } = &mut layout.pages[0] else {
        panic!("grid page")
    };
    tiles.clear();
    layout.schema = 1;
    let mut editor = handle.open_editor(&config.id).unwrap();
    editor.start(layout).unwrap();
    let integrations = handle.integrations().summaries();
    let meters = [
        ("cliproxyapi", "five_hour_pct", 24.0, "24%"),
        ("cliproxyapi", "seven_day_pct", 68.0, "68%"),
        ("this_pc", "cpu_pct", 42.0, "42%"),
        ("this_pc", "ram_pct", 57.0, "57%"),
    ];
    let mut expected = Vec::new();
    let inject = |source: &str, stream: &str, value: f64| {
        companion.live_sample(
            source,
            LiveSample {
                account: String::new(),
                stream: stream.into(),
                sample: 1,
                // Long enough that no value goes stale while the test runs.
                ttl_ms: 60_000,
                value: LiveValue::Number(value),
            },
        );
    };
    for (source, field, value, text) in meters {
        let integration = integrations.iter().find(|item| item.id == source).unwrap();
        let preset = integration
            .presets
            .iter()
            .find(|preset| preset.id == field)
            .unwrap();
        assert_eq!(preset.render, Some(TileRender::Meter));
        let tile = editor
            .place_preset(preset, source, &integration.streams, true, AddTarget::Auto)
            .unwrap();
        expected.push((tile, text));
        inject(source, field, value);
    }
    inject("cliproxyapi", "five_hour_reset", 3600.0);
    inject("cliproxyapi", "seven_day_reset", 86400.0);

    let authored = editor.draft().unwrap().layout().clone();
    assert_eq!(authored.schema, 4);
    editor.send(Capabilities::default()).await.unwrap();
    let read = handle
        .layout_operations()
        .read(config.id, Orientation::Landscape)
        .await
        .unwrap();
    assert_eq!(read.layout.schema, schema);
    assert_eq!(read.layout, *authored.for_schemas(&schemas));
    let Page::Grid { tiles, .. } = &read.layout.pages[0] else {
        panic!("grid page")
    };
    assert!(
        tiles
            .iter()
            .all(|tile| tile.render.is_none() && tile.streams.is_none())
    );

    tokio::time::timeout(Duration::from_secs(5), async {
        while sets.lock().unwrap().len() < expected.len() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("schema {schema} set replies: {:?}", sets.lock().unwrap()));
    companion.let_live_rounds_run(2).await;

    let replies = sets.lock().unwrap();
    assert_eq!(replies.len(), expected.len(), "{replies:?}");
    assert!(
        replies
            .iter()
            .all(|reply| reply.m == "widget.set" && reply.ok),
        "{replies:?}"
    );
    for (tile, value) in expected {
        let reply = replies
            .iter()
            .find(|reply| reply.fields["tile"] == tile)
            .unwrap();
        assert_eq!(reply.fields["value"], value);
        assert_eq!(reply.fields["caption"], "");
        let widget = deck.widget_value(&tile).unwrap();
        assert_eq!(widget.value, value);
        assert!(widget.caption.is_empty());
        assert_eq!(widget.bar, -1.0);
        assert!(!widget.stale);
    }
    assert!(deck.view().tiles.iter().all(|tile| tile.live.is_empty()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plain_widget_value_goes_stale_when_its_ttl_lapses() {
    let companion = TestCompanion::start_with_monitors(virtual_support::primary(1920, 1080)).await;
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    let config = devices.add("Desk", VirtualDisplay::Primary).unwrap();
    devices.wrap_next_carrier(move |inner| {
        Box::new(OlderDevice {
            inner,
            schema: 3,
            sets: Arc::default(),
        })
    });
    let display = virtual_support::target(devices).await;
    let deck = devices.display_ready(&display).unwrap();

    let mut layout = Layout::parse(include_bytes!(
        "../../../../schema/examples/tile-styles.json"
    ))
    .unwrap();
    let Page::Grid { tiles, .. } = &mut layout.pages[0] else {
        panic!("grid page")
    };
    tiles.clear();
    layout.schema = 1;
    let mut editor = handle.open_editor(&config.id).unwrap();
    editor.start(layout).unwrap();
    let integrations = handle.integrations().summaries();
    let integration = integrations
        .iter()
        .find(|item| item.id == "cliproxyapi")
        .unwrap();
    let preset = integration
        .presets
        .iter()
        .find(|preset| preset.id == "five_hour_pct")
        .unwrap();
    let tile = editor
        .place_preset(
            preset,
            "cliproxyapi",
            &integration.streams,
            true,
            AddTarget::Auto,
        )
        .unwrap();
    let inject = |sample: u64, value: f64| {
        companion.live_sample(
            "cliproxyapi",
            LiveSample {
                account: String::new(),
                stream: "five_hour_pct".into(),
                sample,
                ttl_ms: 5_000,
                value: LiveValue::Number(value),
            },
        );
    };
    inject(1, 24.0);
    editor.send(Capabilities::default()).await.unwrap();

    let shown = |value: &str, stale: bool| {
        let deck = deck.clone();
        let tile = tile.clone();
        let value = value.to_owned();
        async move {
            tokio::time::timeout(Duration::from_secs(5), async {
                while deck
                    .widget_value(&tile)
                    .is_none_or(|widget| widget.value != value || widget.stale != stale)
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "expected {value:?} with stale {stale}, got {:?}",
                    deck.widget_value(&tile)
                )
            });
        }
    };
    shown("24%", false).await;

    // The source stops reporting: the same sample stays the newest one past its TTL.
    companion.clock().advance(Duration::from_secs(6));
    shown("24%", true).await;
    companion.let_live_rounds_run(2).await;
    assert!(deck.widget_value(&tile).unwrap().stale);

    inject(2, 30.0);
    shown("30%", false).await;
}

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
