use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use td_core::{
    Layout,
    live::{LiveValue, ScreenSize},
};
use td_link::{
    Session, SessionConfig,
    live::{LiveError, LiveSet, layout_ref, set_live},
    xfer,
};
use td_virtual::Deck;

const WAIT: Duration = Duration::from_secs(2);
const FIXTURE: &[u8] = include_bytes!("fixtures/live.json");

struct Link {
    deck: Deck,
    session: Session,
    clock: Arc<AtomicU64>,
    reference: String,
}

impl Link {
    fn open(layout: &Layout) -> Self {
        let clock = Arc::new(AtomicU64::new(0));
        let time = clock.clone();
        let start = Instant::now();
        let (deck, carrier) = Deck::open_with_clock(
            "020000000001".into(),
            "Desk".into(),
            ScreenSize { w: 1920, h: 1080 },
            None,
            move || start + Duration::from_millis(time.load(Ordering::Relaxed)),
        )
        .unwrap();
        let (session, _incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
        let caps = session.identity(WAIT).unwrap().capabilities.unwrap();
        assert_eq!(caps.layout_schemas, [1, 2, 3, 4]);
        assert_eq!(
            caps.tile_kinds,
            [
                "static",
                "gif",
                "graph",
                "bar",
                "now-playing",
                "meter",
                "photo-frame",
                "clock"
            ]
        );
        assert_eq!(
            (
                caps.live_hz,
                caps.live_total_hz,
                caps.series,
                caps.text_bytes,
                caps.streams,
                caps.live_images
            ),
            (2, 16, 32, 128, 4, Some(4))
        );
        xfer::put_layout(&session, layout.orientation, layout).unwrap();
        Self {
            deck,
            session,
            clock,
            reference: layout_ref(&layout.to_canonical_json()),
        }
    }

    fn at(&self, ms: u64) {
        self.clock.store(ms, Ordering::Relaxed);
    }
}

#[test]
fn live_sets_use_firmware_address_shape_and_size_refusals() {
    let layout = Layout::parse(FIXTURE).unwrap();
    let link = Link::open(&layout);
    let valid = LiveSet {
        layout: &link.reference,
        page: "live",
        tile: "volume",
        stream: "value",
        n: 1,
        ttl_ms: 1_000,
        value: &LiveValue::Number(0.5),
    };
    for (invalid, expected) in [
        (
            LiveSet {
                layout: "builtin",
                ..valid
            },
            "layout",
        ),
        (
            LiveSet {
                page: "missing",
                ..valid
            },
            "page",
        ),
        (
            LiveSet {
                tile: "missing",
                ..valid
            },
            "tile",
        ),
        (
            LiveSet {
                stream: "missing",
                ..valid
            },
            "stream",
        ),
        (LiveSet { n: 0, ..valid }, "args"),
        (
            LiveSet {
                ttl_ms: 999,
                ..valid
            },
            "args",
        ),
        (
            LiveSet {
                ttl_ms: 60_001,
                ..valid
            },
            "args",
        ),
        (
            LiveSet {
                value: &LiveValue::Number(1.01),
                ..valid
            },
            "args",
        ),
        (
            LiveSet {
                value: &LiveValue::Text("50".into()),
                ..valid
            },
            "type",
        ),
        (
            LiveSet {
                tile: "cpu",
                value: &LiveValue::Series(Vec::new()),
                ..valid
            },
            "args",
        ),
        (
            LiveSet {
                tile: "cpu",
                value: &LiveValue::Series(vec![1.0; 33]),
                ..valid
            },
            "size",
        ),
        (
            LiveSet {
                tile: "cpu",
                value: &LiveValue::Series(vec![1e10]),
                ..valid
            },
            "args",
        ),
        (
            LiveSet {
                tile: "playing",
                stream: "title",
                value: &LiveValue::Text("é".repeat(65)),
                ..valid
            },
            "size",
        ),
        (
            LiveSet {
                tile: "playing",
                stream: "cover",
                value: &LiveValue::Image(Some("sha256:bad".into())),
                ..valid
            },
            "args",
        ),
    ] {
        let error = set_live(&link.session, &invalid).unwrap_err();
        assert!(
            matches!(error, LiveError::Refused { reason, error, retry_ms: None }
            if reason.name() == expected && error == "Request refused")
        );
    }
    let raw = String::from_utf8(valid.to_payload()).unwrap();
    for (payload, message) in [
        (
            raw.replace("\"n\":1", "\"n\":1e0"),
            "Invalid request fields",
        ),
        (
            raw.replace("\"n\":1", "\"n\":1,\"n\":2"),
            "Invalid live value",
        ),
        (
            raw.replace("\"value\":0.5", "\"value\":null"),
            "Invalid live value",
        ),
        (
            raw.replace("\"page\":\"live\"", "\"page\":\"li\\u0000ve\""),
            "Invalid request fields",
        ),
    ] {
        let reply = link
            .session
            .call_payload(LiveSet::NAME, payload.into_bytes(), WAIT)
            .unwrap();
        assert!(!reply.ok);
        assert_eq!(reply.fields["reason"], "args");
        assert_eq!(reply.fields["error"], message);
    }

    let image = LiveValue::Image(Some(format!("sha256:{}", "a".repeat(64))));
    let cover = LiveSet {
        tile: "playing",
        stream: "cover",
        value: &image,
        ..valid
    };
    assert_eq!(set_live(&link.session, &cover).unwrap(), 1);
    let view = link.deck.view();
    assert_eq!(view.tiles[2].live[0].value, image);
    assert_eq!(
        set_live(
            &link.session,
            &LiveSet {
                n: 2,
                value: &LiveValue::Image(None),
                ..cover
            }
        )
        .unwrap(),
        2
    );
    assert_eq!(
        link.deck.view().tiles[2].live[0].value,
        LiveValue::Image(None)
    );
}

#[test]
fn retries_do_not_refresh_ttl_and_layout_and_session_reset_the_streams() {
    let mut layout = Layout::parse(FIXTURE).unwrap();
    let link = Link::open(&layout);
    let valid = LiveSet {
        layout: &link.reference,
        page: "live",
        tile: "volume",
        stream: "value",
        n: 1,
        ttl_ms: 1_000,
        value: &LiveValue::Number(0.5),
    };
    assert_eq!(set_live(&link.session, &valid).unwrap(), 1);
    let second = LiveSet {
        n: 2,
        value: &LiveValue::Number(0.75),
        ..valid
    };
    assert_eq!(set_live(&link.session, &second).unwrap(), 2);
    let error = set_live(&link.session, &LiveSet { n: 2, ..valid }).unwrap_err();
    assert_eq!(error.reason().unwrap().name(), "sequence");

    link.at(999);
    assert_eq!(set_live(&link.session, &second).unwrap(), 2);
    let third = LiveSet { n: 3, ..valid };
    assert!(
        matches!(set_live(&link.session, &third), Err(LiveError::Refused { reason, retry_ms: Some(1), .. })
        if reason.name() == "rate")
    );
    let fresh = link.deck.view();
    assert!(!fresh.tiles[1].live[0].stale);
    assert_eq!(
        fresh.tiles[1].live[0].samples().collect::<Vec<_>>(),
        [0.5, 0.75]
    );

    link.at(1000);
    let stale = link.deck.view();
    assert!(stale.tiles[1].live[0].stale);
    assert_eq!(stale.tiles[1].live[0].value, LiveValue::Number(0.75));
    assert_eq!(set_live(&link.session, &third).unwrap(), 3);
    assert!(!link.deck.view().tiles[1].live[0].stale);

    layout.name = "Replacement".into();
    xfer::put_layout(&link.session, layout.orientation, &layout).unwrap();
    assert!(link.deck.view().tiles[1].live.is_empty());
    assert_eq!(
        set_live(&link.session, &third)
            .unwrap_err()
            .reason()
            .unwrap()
            .name(),
        "layout"
    );
    let reference = layout_ref(&layout.to_canonical_json());
    let new_layout = LiveSet {
        layout: &reference,
        ..valid
    };
    assert_eq!(set_live(&link.session, &new_layout).unwrap(), 1);
    link.session.identity(WAIT).unwrap();
    assert!(link.deck.view().tiles[1].live.is_empty());
    assert_eq!(set_live(&link.session, &new_layout).unwrap(), 1);
}

#[test]
fn stale_number_graphs_keep_the_latest_value_and_insert_missing_samples() {
    let mut fixture: serde_json::Value = serde_json::from_slice(FIXTURE).unwrap();
    fixture["pages"][0]["tiles"][0]["streams"]["value"] = "number".into();
    let layout = Layout::parse(&serde_json::to_vec(&fixture).unwrap()).unwrap();
    let link = Link::open(&layout);
    let set = LiveSet {
        layout: &link.reference,
        page: "live",
        tile: "cpu",
        stream: "value",
        n: 1,
        ttl_ms: 1_000,
        value: &LiveValue::Number(42.0),
    };
    set_live(&link.session, &set).unwrap();
    link.at(2_500);
    let view = link.deck.view();
    let graph = &view.tiles[0].live[0];
    assert!(graph.stale);
    assert_eq!(graph.value, LiveValue::Number(42.0));
    let samples = graph.samples().collect::<Vec<_>>();
    assert_eq!(samples.len(), 3);
    assert_eq!(samples[0], 42.0);
    assert!(samples[1..].iter().all(|sample| sample.is_nan()));

    set_live(
        &link.session,
        &LiveSet {
            n: 2,
            value: &LiveValue::Number(43.0),
            ..set
        },
    )
    .unwrap();
    let view = link.deck.view();
    let graph = &view.tiles[0].live[0];
    assert!(!graph.stale);
    let samples = graph.samples().collect::<Vec<_>>();
    assert_eq!(samples.len(), 4);
    assert!(samples[1..3].iter().all(|sample| sample.is_nan()));
    assert_eq!(samples[3], 43.0);
}

#[test]
fn losing_the_link_marks_live_values_stale() {
    let layout = Layout::parse(FIXTURE).unwrap();
    let link = Link::open(&layout);
    let set = LiveSet {
        layout: &link.reference,
        page: "live",
        tile: "volume",
        stream: "value",
        n: 1,
        ttl_ms: 60_000,
        value: &LiveValue::Number(0.5),
    };
    assert_eq!(set_live(&link.session, &set).unwrap(), 1);
    assert!(!link.deck.view().tiles[1].live[0].stale);

    drop(link.session);
    assert!(link.deck.view().tiles[1].live[0].stale);
}
