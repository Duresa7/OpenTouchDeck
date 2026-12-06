use serde_json::json;
use std::{sync::mpsc::RecvTimeoutError, time::Duration};
use td_core::Orientation;
use td_link::{Incoming, Session, SessionConfig, xfer};
use td_virtual::{Deck, screen_size};

const WAIT: Duration = Duration::from_secs(2);

#[test]
fn layout_bytes_and_taps_cross_a_real_frame_session() {
    let screen = screen_size(5120, 2880).unwrap();
    let (deck, carrier) = Deck::open("020000000001".into(), "Desk".into(), screen, None).unwrap();
    let mut views = deck.subscribe_view();
    assert!(!views.has_changed().unwrap());
    let (session, incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
    let hello = session.call(&json!({"m":"hello"}), WAIT).unwrap();
    assert_eq!(hello.fields["sinks"], json!(["link"]));
    assert!(hello.fields.get("carrier").is_none());
    let unsupported = json!({"m":"v2.asset.stat"});
    assert_eq!(
        session.call(&unsupported, WAIT).unwrap().fields["reason"],
        "not-negotiated"
    );
    let identity = session.identity(WAIT).unwrap();
    assert_eq!(identity.protocol, 2);
    assert_eq!(identity.id.as_deref(), Some("020000000001"));
    assert_eq!(identity.capabilities.unwrap().screen, [4096, 2304]);
    assert_eq!(
        incoming.recv_timeout(WAIT),
        Ok(Incoming::Event(json!({"m":"v2.page","page":"fkeys"})))
    );
    assert_eq!(
        session
            .call(&json!({"m":"v2.unknown"}), WAIT)
            .unwrap()
            .fields["reason"],
        "unsupported"
    );
    let unknown = session.call(&json!({"m":"unknown"}), WAIT).unwrap();
    assert_eq!(unknown.fields["error"], "unknown message");
    assert!(unknown.fields.get("reason").is_none());
    assert!(session.send_line("layout state").is_err());
    assert!(session.is_open());

    let mut layout = serde_json::to_vec_pretty(&json!({
        "schema": 2, "name": "Virtual tracer", "orientation": "landscape",
        "pages": [{"id":"desk","title":"Desk","kind":"grid","rows":1,"cols":3,"tiles":[
            {"id":"launch","label":"Launch","row":0,"col":0,"rowSpan":1,"colSpan":1,"icon":null,
                "action":{"type":"launch","path":"fixture.exe","args":[],"cwd":""}},
            {"id":"open","label":"Open","row":0,"col":1,"rowSpan":1,"colSpan":1,"icon":null,
                "action":{"type":"open","target":"https://example.com"}},
            {"id":"command","label":"Command","row":0,"col":2,"rowSpan":1,"colSpan":1,"icon":null,
                "action":{"type":"command","program":"fixture","args":[],"cwd":"","shell":false}}
        ]}]
    }))
    .unwrap();
    // Noncanonical bytes split across several chunks.
    layout.extend_from_slice(&[b' '; 2200]);
    let put = xfer::put_bytes(&session, Orientation::Landscape, &layout).unwrap();
    assert!(put.chunks > 1);
    assert_eq!(put.state.name, "Virtual tracer");
    assert!(views.has_changed().unwrap());
    assert_eq!(views.borrow_and_update().tiles[0].label, "Launch");
    assert_eq!(
        xfer::get_layout(&session, Orientation::Landscape)
            .unwrap()
            .data,
        layout
    );
    assert_eq!(
        incoming.recv_timeout(WAIT),
        Ok(Incoming::Event(json!({"m":"v2.page","page":"desk"})))
    );

    assert!(xfer::put_bytes(&session, Orientation::Landscape, b"{}").is_err());
    assert!(!views.has_changed().unwrap());
    assert_eq!(
        xfer::get_layout(&session, Orientation::Landscape)
            .unwrap()
            .data,
        layout
    );
    let view = deck.view();
    let first = &view.tiles[0].rect;
    let (gap_x, gap_y) = (first.x + i32::from(first.w), first.y + 1);
    assert!(gap_x < view.tiles[1].rect.x);
    deck.pointer_down(gap_x, gap_y);
    deck.pointer_up(gap_x, gap_y);
    assert_eq!(
        incoming.recv_timeout(Duration::from_millis(60)),
        Err(RecvTimeoutError::Timeout)
    );
    for (index, tile) in deck.view().tiles.iter().enumerate() {
        let (x, y) = (tile.rect.x + 1, tile.rect.y + 1);
        let kind = tile.label.to_ascii_lowercase();
        deck.pointer_down(x, y);
        deck.pointer_up(x, y);
        let Incoming::Event(mut event) = incoming.recv_timeout(WAIT).unwrap() else {
            panic!("expected press event");
        };
        let uptime = event.as_object_mut().unwrap().remove("t").unwrap();
        assert!(uptime.is_u64());
        assert_eq!(
            event,
            json!({"m":"press","page":"desk","tile":kind,"kind":kind,"seq":index+1})
        );
    }
    deck.disconnect();
    assert!(matches!(
        incoming.recv_timeout(WAIT),
        Ok(Incoming::Closed(_))
    ));
}

#[test]
fn malformed_unicode_in_a_request_gets_the_firmwares_field_error() {
    let screen = screen_size(800, 480).unwrap();
    let (_deck, carrier) = Deck::open("020000000001".into(), "Desk".into(), screen, None).unwrap();
    let (session, _incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
    let payload = br#"{"m":"v2.idle.get","bad":"\ud800"}"#.to_vec();

    let reply = session.call_payload("v2.idle.get", payload, WAIT).unwrap();
    assert!(!reply.ok);
    assert_eq!(reply.fields["reason"], "args");
    assert_eq!(reply.fields["error"], "Invalid request fields");
}

#[test]
fn a_renamed_deck_reports_the_new_name_and_shows_it_in_its_view() {
    let screen = screen_size(1920, 1080).unwrap();
    let (deck, carrier) = Deck::open("020000000002".into(), "Desk".into(), screen, None).unwrap();
    let (session, _incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
    assert_eq!(
        session.identity(WAIT).unwrap().name.as_deref(),
        Some("Desk")
    );
    assert_eq!(deck.view().name, "Desk");

    let mut views = deck.subscribe_view();
    deck.set_name("Kitchen");
    assert!(views.has_changed().unwrap());
    assert_eq!(views.borrow_and_update().name, "Kitchen");
    assert_eq!(deck.name(), "Kitchen");
    assert_eq!(
        session.identity(WAIT).unwrap().name.as_deref(),
        Some("Kitchen")
    );
}
