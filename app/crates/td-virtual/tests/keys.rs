use serde_json::{Value, json};
use std::{
    sync::mpsc::RecvTimeoutError,
    time::{Duration, Instant},
};
use td_core::{ModState, Orientation};
use td_link::{Incoming, IncomingReceiver, Session, SessionConfig, xfer};
use td_virtual::{Deck, ModifierLook, screen_size};

const WAIT: Duration = Duration::from_secs(2);

fn tap(deck: &Deck, index: usize) {
    let rect = deck.view().tiles[index].rect;
    deck.pointer_down(rect.x + 1, rect.y + 1);
    deck.pointer_up(rect.x + 1, rect.y + 1);
}

fn expect_reports(incoming: &IncomingReceiver, reports: [Value; 2]) {
    let mut previous_time = 0;
    for expected in reports {
        let Incoming::Event(mut report) = incoming.recv_timeout(WAIT).unwrap() else {
            panic!("expected a key report");
        };
        let time = report.as_object_mut().unwrap().remove("t").unwrap();
        let time = time.as_u64().unwrap();
        assert!(time >= previous_time);
        previous_time = time;
        assert_eq!(report, expected);
    }
}

fn expect_key(incoming: &IncomingReceiver, seq: u32, mods: u8, usage: u8) {
    expect_reports(
        incoming,
        [
            json!({"m":"key.report","seq":seq,"type":"kbd","mods":mods,"keys":[usage]}),
            json!({"m":"key.report","seq":seq+1,"type":"kbd","mods":0,"keys":[]}),
        ],
    );
}

#[test]
fn offline_taps_toggle_modifiers_and_spend_report_sequences() {
    let screen = screen_size(800, 480).unwrap();
    let (deck, carrier) = Deck::open("020000000001".into(), "Desk".into(), screen, None).unwrap();
    let (session, incoming) = Session::over(carrier, SessionConfig::default()).unwrap();

    tap(&deck, 12);
    assert_eq!(deck.view().modifiers[1], ModState::OneShot);
    tap(&deck, 0);
    assert_eq!(deck.view().modifiers, [ModState::Off; 4]);
    assert_eq!(
        incoming.recv_timeout(Duration::from_millis(60)),
        Err(RecvTimeoutError::Timeout)
    );

    assert_eq!(session.identity(WAIT).unwrap().protocol, 2);
    assert_eq!(
        incoming.recv_timeout(WAIT).unwrap(),
        Incoming::Event(json!({"m":"v2.page","page":"fkeys"}))
    );
    tap(&deck, 0);
    expect_key(&incoming, 3, 0, 58);
}

#[test]
fn touch_key_reports_match_firmware_over_the_link() {
    let screen = screen_size(800, 480).unwrap();
    let now = Instant::now();
    let (deck, carrier) = Deck::open_with_clock(
        "020000000001".into(),
        "Desk".into(),
        screen,
        None,
        move || now,
    )
    .unwrap();
    let (session, incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
    assert_eq!(session.hello(WAIT).unwrap().sinks, ["link"]);
    assert_eq!(session.identity(WAIT).unwrap().protocol, 2);
    assert_eq!(
        incoming.recv_timeout(WAIT).unwrap(),
        Incoming::Event(json!({"m":"v2.page","page":"fkeys"}))
    );
    let actions = [
        json!({"type":"key","sink":"link","usage":23,"mods":["ctrl","shift"]}),
        json!({"type":"mod","mod":"shift"}),
        json!({"type":"mod","mod":"ctrl"}),
        json!({"type":"key","usage":4,"mods":[]}),
        json!({"type":"key","usage":5,"mods":[]}),
        json!({"type":"consumer","usage":205}),
        json!({"type":"key","sink":"bluetooth","usage":6,"mods":[]}),
        json!({"type":"consumer","sink":"bluetooth","usage":205}),
    ];
    let tiles: Vec<_> = actions
        .into_iter()
        .enumerate()
        .map(|(i, action)| {
            json!({"id":format!("t{i}"),"label":format!("Tile {i}"),"row":i/4,"col":i%4,
                   "rowSpan":1,"colSpan":1,"icon":null,"action":action})
        })
        .collect();
    let layout = json!({"schema":2,"name":"Keys","orientation":"landscape","pages":[
        {"id":"keys","title":"Keys","kind":"grid","rows":2,"cols":4,"tiles":tiles},
        {"id":"other","title":"Other","kind":"grid","rows":1,"cols":2,"tiles":[
            {"id":"other_ctrl","label":"Ctrl","row":0,"col":0,"rowSpan":1,"colSpan":1,
             "icon":null,"action":{"type":"mod","mod":"ctrl"}},
            {"id":"other_key","label":"A","row":0,"col":1,"rowSpan":1,"colSpan":1,
             "icon":null,"action":{"type":"key","sink":"link","usage":4,"mods":[]}}
        ]}
    ]});
    xfer::put_bytes(
        &session,
        Orientation::Landscape,
        &serde_json::to_vec(&layout).unwrap(),
    )
    .unwrap();
    assert_eq!(
        incoming.recv_timeout(WAIT).unwrap(),
        Incoming::Event(json!({"m":"v2.page","page":"keys"}))
    );

    // Firmware key_engine.c's KEY_EV_CHORD sends the chord, then an empty keyboard report.
    // key_sink_link.c numbers all reports in one sequence starting at 1.
    tap(&deck, 0);
    expect_key(&incoming, 1, 0b0011, 23);

    // tap_mod arms Shift without a report. The next KEY_EV_KEY_TAP consumes it.
    let mut views = deck.subscribe_view();
    tap(&deck, 1);
    assert!(views.has_changed().unwrap());
    let one_shot = [
        ModState::Off,
        ModState::OneShot,
        ModState::Off,
        ModState::Off,
    ];
    assert_eq!(views.borrow_and_update().modifiers, one_shot);
    tap(&deck, 6);
    tap(&deck, 7);
    // Press feedback updates the view even though the unsupported sink leaves modifiers alone.
    assert_eq!(views.borrow_and_update().modifiers, one_shot);
    tap(&deck, 3);
    expect_key(&incoming, 3, 0b0010, 4);
    assert!(views.has_changed().unwrap());
    assert_eq!(views.borrow_and_update().modifiers, [ModState::Off; 4]);
    tap(&deck, 4);
    expect_key(&incoming, 5, 0, 5);

    // Two quick modifier taps lock Ctrl. Both keys include Ctrl and still release all HID keys.
    let ctrl = deck.view().tiles[2].rect;
    deck.pointer_down(ctrl.x + 1, ctrl.y + 1);
    assert!(deck.view().tiles[2].pressed);
    deck.pointer_up(ctrl.x + 1, ctrl.y + 1);
    assert_eq!(deck.view().tiles[2].modifier, ModifierLook::OneShot);
    tap(&deck, 2);
    assert_eq!(deck.view().tiles[2].modifier, ModifierLook::Locked);
    assert_eq!(deck.view().modifiers[0], ModState::Locked);
    tap(&deck, 3);
    expect_key(&incoming, 7, 0b0001, 4);
    tap(&deck, 4);
    expect_key(&incoming, 9, 0b0001, 5);
    assert_eq!(deck.view().modifiers[0], ModState::Locked);
    tap(&deck, 2);
    assert_eq!(deck.view().tiles[2].modifier, ModifierLook::Off);
    assert_eq!(deck.view().modifiers, [ModState::Off; 4]);

    // KEY_EV_CONSUMER_TAP sends the media usage followed by the zero-usage release.
    tap(&deck, 5);
    expect_reports(
        &incoming,
        [
            json!({"m":"key.report","seq":11,"type":"con","usage":205}),
            json!({"m":"key.report","seq":12,"type":"con","usage":0}),
        ],
    );

    tap(&deck, 1);
    assert_eq!(deck.view().tiles[1].modifier, ModifierLook::OneShot);
    tap(&deck, 2);
    tap(&deck, 2);
    deck.pointer_down(400, 240);
    deck.pointer_move(200, 240);
    deck.pointer_up(200, 240);
    assert_eq!(
        incoming.recv_timeout(WAIT).unwrap(),
        Incoming::Event(json!({"m":"v2.page","page":"other"}))
    );
    let other = deck.view();
    assert_eq!(other.modifiers[1], ModState::Off);
    assert_eq!(other.tiles[0].modifier, ModifierLook::Locked);

    tap(&deck, 1);
    assert_eq!(
        incoming.recv_timeout(Duration::from_millis(60)),
        Err(RecvTimeoutError::Timeout)
    );
    tap(&deck, 1);
    expect_key(&incoming, 13, 0b0001, 4);
}
