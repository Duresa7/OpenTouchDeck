use super::*;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::Duration,
};
use td_core::{Layout, Request};
use td_link::{
    Incoming, IncomingReceiver, Session, SessionConfig,
    asset::AssetReason,
    photo::{self, PHOTO_BYTES_MAX},
    xfer,
};

const WAIT: Duration = Duration::from_secs(2);

struct Rig {
    deck: crate::Deck,
    session: Session,
    incoming: IncomingReceiver,
    now: Arc<AtomicU64>,
}

impl Rig {
    fn open(settings: DeckIdleSettings) -> Self {
        let now = Arc::new(AtomicU64::new(0));
        let time = now.clone();
        let mut idle = Idle::new(settings, None);
        idle.now = Box::new(move || time.load(Ordering::Relaxed));
        let (deck, carrier) = crate::Deck::open_with_idle(
            "020000000001".into(),
            "Desk".into(),
            ScreenSize { w: 1920, h: 1080 },
            None,
            idle,
            None,
            Instant::now,
        )
        .unwrap();
        let (session, incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
        let identity = session.identity(WAIT).unwrap();
        let caps = identity.capabilities.unwrap();
        assert!(caps.tile_kinds.iter().any(|kind| kind == "photo-frame"));
        assert!(caps.tile_kinds.iter().any(|kind| kind == "clock"));
        assert_eq!(caps.photo_bytes as usize, PHOTO_BYTES_MAX);
        Self {
            deck,
            session,
            incoming,
            now,
        }
    }

    fn at(&self, ms: u64) {
        self.now.store(ms, Ordering::Relaxed);
        self.session
            .request(&Request::Ping { n: None }, WAIT)
            .unwrap();
    }

    fn call(&self, fields: Value) -> td_core::Reply {
        self.session.call(&fields, WAIT).unwrap()
    }

    fn overlay(&self) -> Overlay {
        self.deck.view().overlay.clone()
    }

    fn tap_tile(&self) {
        let rect = self.deck.view().tiles[0].rect;
        self.deck.pointer_down(rect.x + 1, rect.y + 1);
        self.deck.pointer_up(rect.x + 1, rect.y + 1);
    }

    fn next_press(&self) -> Value {
        let deadline = Instant::now() + WAIT;
        loop {
            let incoming = self
                .incoming
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
            if let Incoming::Event(value) = incoming
                && value["m"] == "press"
            {
                return value;
            }
        }
    }
}

#[test]
fn idle_timer_shows_the_clock_then_sleeps_and_touch_only_wakes() {
    let rig = Rig::open(DeckIdleSettings {
        sleep_after_s: 2,
        ..Default::default()
    });
    let layout = Layout::parse(
        br#"{
        "schema":2,"orientation":"landscape","name":"Desk",
        "pages":[{"id":"main","title":"Main","kind":"grid","rows":1,"cols":1,"tiles":[
            {"id":"app","label":"App","row":0,"col":0,"rowSpan":1,"colSpan":1,"icon":null,
             "action":{"type":"launch","path":"fixture.exe","args":[],"cwd":""}}
        ]}]
    }"#,
    )
    .unwrap();
    xfer::put_layout(&rig.session, Orientation::Landscape, &layout).unwrap();
    let settings = rig.call(json!({"m":"settings.put","idle_timeout_s":1,"brightness":0}));
    assert!(settings.ok);
    assert_eq!(settings.fields["orientation"], "landscape");
    assert_eq!(settings.fields["reboot_required"], false);
    let landscape = rig.call(json!({"m":"settings.put","orientation":"landscape"}));
    assert!(landscape.ok);
    assert_eq!(landscape.fields["orientation"], "landscape");
    assert_eq!(landscape.fields["reboot_required"], false);
    assert_eq!(landscape.fields["idle_timeout_s"], 1);
    for orientation in [json!("portrait"), json!("sideways"), json!(1)] {
        let refused =
            rig.call(json!({"m":"settings.put","orientation":orientation,"idle_timeout_s":5}));
        assert!(!refused.ok);
        assert_eq!(
            refused.fields["error"],
            "orientation must be landscape or portrait"
        );
        assert!(refused.fields.get("reason").is_none());
    }
    assert_eq!(
        rig.call(json!({"m":"settings.get"})).fields["idle_timeout_s"],
        1
    );
    assert_eq!(rig.deck.view().screen, ScreenSize { w: 1920, h: 1080 });
    assert_eq!(rig.overlay().dim_percent, 90);
    photo::clock_set(&rig.session, 12 * 3600 + 34 * 60 + 59, 60).unwrap();

    rig.at(999);
    assert_eq!(rig.overlay().idle, IdleView::Active);
    // With no incoming frame, the link reader's periodic deadline still drives the timer.
    let deadline = Instant::now() + WAIT;
    rig.now.store(1_000, Ordering::Relaxed);
    while rig.overlay().idle == IdleView::Active && Instant::now() < deadline {
        thread::park_timeout(td_link::READ_TICK);
    }
    assert_eq!(
        rig.overlay().idle,
        IdleView::Clock(Some(ClockTime {
            hour: 13,
            minute: 35,
            second: 0,
            weekday: 4,
            day: 1,
            month: 1,
            year: 1970,
        }))
    );
    rig.tap_tile();
    assert_eq!(rig.overlay().idle, IdleView::Active);
    rig.at(1_249);
    rig.tap_tile();
    rig.at(1_499);
    rig.tap_tile();
    // The two earlier contacts never emitted a press, including the one in the wake guard.
    assert_eq!(rig.next_press()["seq"], 1);

    rig.at(2_499);
    assert!(matches!(rig.overlay().idle, IdleView::Clock(_)));
    rig.at(4_499);
    assert_eq!(rig.overlay().idle, IdleView::Asleep);
    rig.tap_tile();
    assert_eq!(rig.overlay().idle, IdleView::Active);
    rig.at(4_749);
    rig.tap_tile();
    assert_eq!(rig.next_press()["seq"], 2);
}

#[test]
fn the_contact_that_wakes_the_device_cannot_request_controls() {
    let rig = Rig::open(DeckIdleSettings {
        idle_timeout_s: 1,
        sleep_after_s: 1,
        ..Default::default()
    });
    rig.at(2_000);
    assert_ne!(rig.overlay().idle, IdleView::Active);

    rig.deck.pointer_down(200, 0);
    rig.deck.pointer_move(200, 216);
    assert_eq!(rig.overlay().idle, IdleView::Active);
    assert_eq!(rig.deck.view().controls, 0);
    rig.deck.pointer_up(200, 216);

    rig.at(2_250);
    rig.deck.pointer_down(200, 0);
    rig.deck.pointer_move(200, 216);
    assert_eq!(rig.deck.view().controls, 1);
    rig.deck.pointer_up(200, 216);
}

#[test]
fn settings_put_ignores_unknown_keys() {
    let rig = Rig::open(DeckIdleSettings::default());
    let reply = rig.call(json!({
        "m":"settings.put",
        "future_display_setting":{"nested":[1,2]},
        "Idle_Timeout_S":30
    }));
    assert!(reply.ok, "{reply:?}");
    assert_eq!(reply.fields["idle_timeout_s"], 600);
    assert_eq!(reply.fields["orientation"], "landscape");
    assert_eq!(reply.fields["reboot_required"], false);
}

#[test]
fn changing_the_sleep_timeout_applies_to_the_running_deck() {
    let rig = Rig::open(DeckIdleSettings {
        idle_timeout_s: 1,
        ..Default::default()
    });
    rig.at(1_000);
    assert!(matches!(rig.overlay().idle, IdleView::Clock(_)));

    rig.deck.set_sleep_after(2);
    rig.at(2_999);
    assert!(matches!(rig.overlay().idle, IdleView::Clock(_)));
    rig.at(3_000);
    assert_eq!(rig.overlay().idle, IdleView::Asleep);
}

fn jpeg() -> Vec<u8> {
    let mut data = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut data)
        .encode(&[220; 4 * 3 * 3], 4, 3, image::ExtendedColorType::Rgb8)
        .unwrap();
    data
}

#[test]
fn the_idle_face_falls_back_to_clock_until_a_photo_arrives_and_again_when_it_expires() {
    let rig = Rig::open(DeckIdleSettings::default());
    assert_eq!(
        photo::idle_get(&rig.session).unwrap(),
        IdleSettings::default()
    );
    let idle = IdleSettings {
        enabled: true,
        timeout_s: 10,
        interval_s: 5,
    };
    assert_eq!(photo::idle_set(&rig.session, idle).unwrap(), idle);

    let data = jpeg();
    let put = |data: &[u8]| photo::put_photo(&rig.session, data, PHOTO_BYTES_MAX);
    rig.at(9_999);
    assert_eq!(rig.overlay().idle, IdleView::Active);
    assert_eq!(put(&data).unwrap_err().reason(), Some(&AssetReason::Idle));
    rig.at(10_000);
    assert_eq!(rig.overlay().idle, IdleView::Clock(None));
    assert_eq!(
        put(b"invalid JPEG").unwrap_err().reason(),
        Some(&AssetReason::Format)
    );
    put(&data).unwrap();
    assert!(
        matches!(rig.overlay().idle, IdleView::Photo(photo) if photo.width == 4 && photo.height == 3)
    );
    assert!(matches!(
        put(&data).unwrap_err(),
        photo::PhotoError::Refused {
            reason: AssetReason::Rate,
            retry_ms: Some(5_000),
            ..
        }
    ));

    rig.at(19_999);
    assert!(matches!(rig.overlay().idle, IdleView::Photo(_)));
    rig.at(20_000);
    assert_eq!(rig.overlay().idle, IdleView::Clock(None));
    put(&data).unwrap();
    photo::idle_set(
        &rig.session,
        IdleSettings {
            enabled: false,
            ..idle
        },
    )
    .unwrap();
    assert_eq!(rig.overlay().idle, IdleView::Active);
    assert_eq!(put(&data).unwrap_err().reason(), Some(&AssetReason::Idle));
}

#[test]
fn a_photo_waits_for_a_layout_but_a_layout_replaces_a_photo_and_waking_cancels_it() {
    let rig = Rig::open(DeckIdleSettings {
        photo_frame_enabled: true,
        photo_timeout_s: 10,
        ..Default::default()
    });
    rig.at(10_000);
    let data = jpeg();
    let photo_put = json!({"m":"v2.photo.put","bytes":data.len(),"sha256":asset_id(&data)});
    let layout_put = json!({"m":"layout.put","orientation":"landscape","bytes":1,"crc32":0});
    let layout = rig.call(layout_put.clone());
    assert!(layout.ok);
    assert_eq!(rig.call(photo_put.clone()).fields["reason"], "busy");
    assert!(
        !rig.call(json!({"m":"xfer.end","xfer":layout.fields["xfer"]}))
            .ok
    );
    let photo = rig.call(photo_put.clone());
    assert!(photo.ok);
    let xfer = &photo.fields["xfer"];
    assert_eq!(
        rig.call(json!({"m":"v2.photo.end","xfer":xfer})).fields["reason"],
        "incomplete"
    );
    let layout = rig.call(layout_put.clone());
    assert!(layout.ok);
    assert_eq!(
        rig.call(json!({"m":"v2.photo.end","xfer":xfer})).fields["reason"],
        "state"
    );
    assert!(
        !rig.call(json!({"m":"xfer.end","xfer":layout.fields["xfer"]}))
            .ok
    );
    let photo = rig.call(photo_put);
    assert!(photo.ok);
    let xfer = &photo.fields["xfer"];
    rig.tap_tile();
    assert_eq!(
        rig.call(json!({"m":"v2.photo.end","xfer":xfer})).fields["reason"],
        "idle"
    );
    assert!(rig.call(layout_put).ok);
}

fn transfer_rig() -> Rig {
    let rig = Rig::open(DeckIdleSettings {
        photo_frame_enabled: true,
        photo_timeout_s: 10,
        ..Default::default()
    });
    let layout = crate::builtin(Orientation::Landscape);
    xfer::put_layout(&rig.session, Orientation::Landscape, &layout).unwrap();
    rig.at(10_000);
    rig
}

fn bulk_put(message: &str, data: &[u8]) -> Value {
    match message {
        "v2.photo.put" => json!({"m":message,"bytes":data.len(),"sha256":asset_id(data)}),
        "v2.asset.put" => {
            json!({"m":message,"bytes":data.len(),"id":asset_id(data),"format":"jpeg"})
        }
        _ => unreachable!("expected a photo or Asset upload"),
    }
}

fn opened(reply: td_core::Reply) -> u8 {
    assert!(reply.ok, "{reply:?}");
    reply.fields["xfer"].as_u64().unwrap().try_into().unwrap()
}

fn assert_refused(reply: td_core::Reply, reason: &str) {
    assert!(!reply.ok, "{reply:?}");
    assert_eq!(reply.fields["reason"], reason);
}

fn finish_upload(rig: &Rig, put: &str, end: &str, data: &[u8]) -> (u8, td_core::Reply) {
    let xfer = opened(rig.call(bulk_put(put, data)));
    {
        let transfer = rig.session.transfer().unwrap();
        for (index, chunk) in data.chunks(td_core::frame::CHUNK_DATA_MAX).enumerate() {
            transfer
                .send_chunk(xfer, index.try_into().unwrap(), chunk)
                .unwrap();
        }
    }
    let first = rig.call(json!({"m":end,"xfer":xfer}));
    assert!(first.ok, "{first:?}");
    (xfer, first)
}

const BULK: [(&str, &str); 2] = [
    ("v2.photo.put", "v2.photo.end"),
    ("v2.asset.put", "v2.asset.end"),
];

fn assert_replaces_upload_and_replay(replacement: Value) {
    let data = jpeg();
    for (put, end) in BULK {
        for finished in [false, true] {
            let rig = transfer_rig();
            let xfer = opened(rig.call(bulk_put(put, &data)));
            let end = json!({"m":end,"xfer":xfer});
            if finished {
                {
                    let transfer = rig.session.transfer().unwrap();
                    for (index, chunk) in data.chunks(td_core::frame::CHUNK_DATA_MAX).enumerate() {
                        transfer
                            .send_chunk(xfer, index.try_into().unwrap(), chunk)
                            .unwrap();
                    }
                }
                let first = rig.call(end.clone());
                assert!(first.ok, "{first:?}");
                let replay = rig.call(end.clone());
                assert!(replay.ok, "{replay:?}");
                assert_eq!(replay.fields, first.fields);
            } else {
                assert_refused(rig.call(end.clone()), "incomplete");
            }

            assert_ne!(opened(rig.call(replacement.clone())), xfer);
            assert_refused(rig.call(end), "state");
            assert_eq!(
                td_link::asset::asset_space(&rig.session)
                    .unwrap()
                    .reserved_bytes,
                0
            );
        }
    }
}

#[test]
fn layout_put_replaces_open_uploads_and_clears_end_replays() {
    assert_replaces_upload_and_replay(
        json!({"m":"layout.put","orientation":"landscape","bytes":1,"crc32":0}),
    );
}

#[test]
fn icon_put_replaces_open_uploads_and_clears_end_replays() {
    assert_replaces_upload_and_replay(
        json!({"m":"icon.put","id":"0000000000000001","bytes":xfer::ICON_BYTES,"crc32":0}),
    );
}

#[test]
fn layout_get_replaces_open_uploads_and_clears_end_replays() {
    assert_replaces_upload_and_replay(json!({"m":"layout.get","orientation":"landscape"}));
}

#[test]
fn photo_and_asset_put_reply_busy_while_a_layout_upload_is_open() {
    let rig = transfer_rig();
    let data = jpeg();
    let layout = rig.call(json!({"m":"layout.put","orientation":"landscape","bytes":1,"crc32":0}));
    assert!(layout.ok, "{layout:?}");
    for (put, _) in BULK {
        assert_refused(rig.call(bulk_put(put, &data)), "busy");
    }
}

#[test]
fn photo_and_asset_put_clear_each_others_end_replay() {
    let data = jpeg();
    for (put, end, other, _) in [
        (
            "v2.photo.put",
            "v2.photo.end",
            "v2.asset.put",
            "v2.asset.end",
        ),
        (
            "v2.asset.put",
            "v2.asset.end",
            "v2.photo.put",
            "v2.photo.end",
        ),
    ] {
        let rig = transfer_rig();
        let (xfer, first) = finish_upload(&rig, put, end, &data);
        let replay = rig.call(json!({"m":end,"xfer":xfer}));
        assert!(replay.ok, "{replay:?}");
        assert_eq!(replay.fields, first.fields);

        assert!(rig.call(bulk_put(other, &data)).ok);
        assert_refused(rig.call(json!({"m":end,"xfer":xfer})), "state");
    }
}

#[test]
fn invalid_layout_get_keeps_the_open_upload() {
    let data = jpeg();
    for (put, end) in BULK {
        let rig = transfer_rig();
        let xfer = opened(rig.call(bulk_put(put, &data)));
        for orientation in ["sideways", "portrait"] {
            let reply = rig.call(json!({"m":"layout.get","orientation":orientation}));
            assert!(!reply.ok, "{reply:?}");
            assert_refused(rig.call(json!({"m":end,"xfer":xfer})), "incomplete");
        }
    }
}

#[test]
fn photo_and_asset_put_refuse_an_occupied_transfer_slot() {
    let data = jpeg();
    for (put, end) in BULK {
        let rig = transfer_rig();
        let xfer = opened(rig.call(bulk_put(put, &data)));
        for (other, _) in BULK {
            assert_refused(rig.call(bulk_put(other, &data)), "busy");
        }
        assert_refused(rig.call(json!({"m":end,"xfer":xfer})), "incomplete");
    }
}

#[test]
fn the_clock_settings_show_seconds_only_when_chosen_and_wake_the_renderer() {
    let rig = Rig::open(DeckIdleSettings {
        idle_timeout_s: 1,
        ..Default::default()
    });
    photo::clock_set(&rig.session, 12 * 3600 + 34 * 56, 0).unwrap();
    rig.at(1_000);
    let deadline = Instant::now() + WAIT;
    while rig.overlay().idle == IdleView::Active && Instant::now() < deadline {
        thread::park_timeout(td_link::READ_TICK);
    }
    let IdleView::Clock(Some(time)) = rig.overlay().idle else {
        panic!("the clock shows");
    };
    assert_eq!(time.second, 0, "hidden seconds stay still");
    assert_eq!(rig.deck.clock_settings(), ClockSettings::default());

    let mut views = rig.deck.subscribe_view();
    views.mark_unchanged();
    let chosen = ClockSettings {
        show_seconds: true,
        ..ClockSettings::default()
    };
    rig.deck.set_clock_settings(chosen);
    assert!(views.has_changed().unwrap());
    assert_eq!(rig.deck.clock_settings(), chosen);
    let IdleView::Clock(Some(time)) = rig.overlay().idle else {
        panic!("the clock shows");
    };
    assert_ne!(time.second, 0);

    views.mark_unchanged();
    rig.deck.set_clock_settings(chosen);
    assert!(
        !views.has_changed().unwrap(),
        "an unchanged face doesn't redraw"
    );
}

#[test]
fn a_configured_virtual_device_starts_with_its_saved_clock() {
    // Opening the idle state reads nothing from disk.
    let dirs = Dirs {
        config: std::env::temp_dir().join("td-virtual-unused"),
    };
    let settings: VirtualDeviceSettings = serde_json::from_value(json!({
        "id": "020000000001", "name": "Desk", "display": "floating",
        "clock": { "face": "corner", "show_seconds": true },
    }))
    .unwrap();
    let idle = Idle::configured(&settings, dirs);
    assert_eq!(idle.clock_settings(), settings.clock);
    assert!(idle.clock_settings().show_seconds);
}
