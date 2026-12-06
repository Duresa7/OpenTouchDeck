//! Pages over a real link Session: Page Tiles and swipes change the Page and report `v2.page`,
//! as the Firmware's pager does (`firmware/components/td_ui_core/ui_pager.c`).
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::RecvTimeoutError,
    },
    time::{Duration, Instant},
};
use td_core::{Orientation, Request, live::ScreenSize};
use td_link::{Incoming, IncomingReceiver as Receiver, Session, SessionConfig, xfer};
use td_virtual::Deck;

const WAIT: Duration = Duration::from_secs(2);
const QUIET: Duration = Duration::from_millis(60);
/// At 1024 by 600 the Firmware's slop is 16 px and its swipe distance 96 px.
const SCREEN: ScreenSize = ScreenSize { w: 1024, h: 600 };

fn page(id: &str, title: &str, tiles: Value) -> Value {
    json!({"id":id,"title":title,"kind":"grid","rows":2,"cols":2,"tiles":tiles})
}

fn tile(id: &str, col: u8, action: Value) -> Value {
    json!({"id":id,"label":id,"row":0,"col":col,"rowSpan":1,"colSpan":1,"icon":null,"action":action})
}

fn linked() -> (Deck, Session, Receiver) {
    linked_with_clock(Instant::now)
}

fn linked_with_clock(
    clock: impl Fn() -> Instant + Send + Sync + 'static,
) -> (Deck, Session, Receiver) {
    let (deck, carrier) =
        Deck::open_with_clock("020000000001".into(), "Desk".into(), SCREEN, None, clock).unwrap();
    let (session, incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
    session.identity(WAIT).unwrap();
    assert_eq!(
        incoming.recv_timeout(WAIT),
        Ok(Incoming::Event(json!({"m":"v2.page","page":"fkeys"})))
    );
    put_layout(&session);
    assert_eq!(page_event(&incoming), "desk");
    (deck, session, incoming)
}

fn put_layout(session: &Session) {
    put_layout_with_strips(session, true);
}

fn put_layout_with_strips(session: &Session, strips: bool) {
    let launch = json!({"type":"launch","path":"fixture.exe","args":[],"cwd":""});
    let layout = json!({
        "schema": 2, "name": "Pages", "orientation": "landscape",
        "fullScreen": !strips,
        "pages": [
            page("desk", "Desk", json!([
                tile("launch", 0, launch.clone()),
                tile("jump", 1, json!({"type":"page","page":"media"})),
            ])),
            page("media", "Media", json!([tile("back", 0, json!({"type":"page","page":"desk"}))])),
            page("last", "Last", json!([tile("run", 0, launch)])),
        ]
    });
    xfer::put_bytes(
        session,
        Orientation::Landscape,
        &serde_json::to_vec(&layout).unwrap(),
    )
    .unwrap();
}

fn page_event(incoming: &Receiver) -> String {
    match incoming.recv_timeout(WAIT) {
        Ok(Incoming::Event(event)) if event["m"] == "v2.page" => {
            event["page"].as_str().unwrap().to_owned()
        }
        other => panic!("expected v2.page, got {other:?}"),
    }
}

fn quiet(incoming: &Receiver) {
    assert_eq!(incoming.recv_timeout(QUIET), Err(RecvTimeoutError::Timeout));
}

fn launch_event(incoming: &Receiver, tile: &str) {
    match incoming.recv_timeout(WAIT) {
        Ok(Incoming::Event(event)) => {
            assert_eq!(
                (&event["m"], &event["tile"]),
                (&json!("press"), &json!(tile))
            );
        }
        other => panic!("expected a press, got {other:?}"),
    }
}

fn centre(deck: &Deck, index: usize) -> (i32, i32) {
    let rect = deck.view().tiles[index].rect;
    (
        rect.x + i32::from(rect.w) / 2,
        rect.y + i32::from(rect.h) / 2,
    )
}

fn tap(deck: &Deck, (x, y): (i32, i32)) {
    deck.pointer_down(x, y);
    deck.pointer_up(x, y);
}

fn swipe(deck: &Deck, (x, y): (i32, i32), dx: i32) {
    deck.pointer_down(x, y);
    for step in 1..=4 {
        deck.pointer_move(x + dx * step / 4, y);
    }
    deck.pointer_up(x + dx, y);
}

#[test]
fn page_tiles_switch_pages_and_report_each_change() {
    let start = Instant::now();
    let elapsed = Arc::new(AtomicU64::new(0));
    let clock = elapsed.clone();
    let (deck, _session, incoming) =
        linked_with_clock(move || start + Duration::from_millis(clock.load(Ordering::Relaxed)));
    let view = deck.view();
    assert_eq!((view.page.index, view.page.count), (0, 3));
    assert_eq!(view.page.title, "Desk");

    tap(&deck, centre(&deck, 1));
    assert_eq!(page_event(&incoming), "media");
    let view = deck.view();
    assert_eq!((view.page.index, view.page.title.as_str()), (1, "Media"));
    assert_eq!(view.tiles[0].label, "back");

    elapsed.store(260, Ordering::Relaxed);
    tap(&deck, centre(&deck, 0));
    assert_eq!(page_event(&incoming), "desk");
    quiet(&incoming);
}

#[test]
fn an_offline_app_tile_is_dimmed_and_ignores_taps() {
    // A Device takes a Layout only after hello, so store one first, then reopen offline.
    let storage = std::env::temp_dir().join(format!("td-virtual-offline-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&storage);
    {
        let (_deck, carrier) = Deck::open(
            "020000000001".into(),
            "Desk".into(),
            SCREEN,
            Some(storage.clone()),
        )
        .unwrap();
        let (session, incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
        session.identity(WAIT).unwrap();
        assert_eq!(page_event(&incoming), "fkeys");
        put_layout(&session);
        assert_eq!(page_event(&incoming), "desk");
    }
    let (deck, carrier) = Deck::open(
        "020000000001".into(),
        "Desk".into(),
        SCREEN,
        Some(storage.clone()),
    )
    .unwrap();
    let (session, incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
    assert!(!deck.view().online);
    assert_eq!(
        deck.view().tiles.len(),
        2,
        "the stored Layout opens offline"
    );
    tap(&deck, centre(&deck, 0));
    quiet(&incoming);

    session.identity(WAIT).unwrap();
    assert_eq!(page_event(&incoming), "desk");
    let connected = deck.view();
    assert!(connected.online);
    assert!(connected.tiles[0].dim_when_offline);
    assert!(!connected.tiles[1].dim_when_offline);
    tap(&deck, centre(&deck, 0));
    launch_event(&incoming, "launch");

    deck.disconnect();
    assert!(!deck.view().online);
    drop((deck, session));
    let _ = std::fs::remove_dir_all(&storage);
}

#[test]
fn a_swipe_changes_the_page_on_the_move_and_presses_nothing() {
    let now = Instant::now();
    let (deck, _session, incoming) = linked_with_clock(move || now);
    let start = centre(&deck, 0);
    deck.pointer_down(start.0, start.1);
    assert!(deck.view().tiles[0].pressed);
    deck.pointer_move(start.0 - 17, start.1);
    assert!(
        !deck.view().tiles[0].pressed,
        "leaving the slop releases the look"
    );
    deck.pointer_move(start.0 - 96, start.1);
    assert_eq!(page_event(&incoming), "media");
    assert_eq!(deck.view().page.index, 1);
    deck.pointer_up(start.0 - 300, start.1);
    quiet(&incoming);

    swipe(&deck, start, -200);
    assert_eq!(page_event(&incoming), "last");
    // Past the last Page a swipe leaves the Page in place and reports nothing.
    swipe(&deck, start, -200);
    assert_eq!(deck.view().page.index, 2);
    quiet(&incoming);
    swipe(&deck, start, 200);
    assert_eq!(page_event(&incoming), "media");
    swipe(&deck, start, 96);
    assert_eq!(page_event(&incoming), "desk");
    quiet(&incoming);
}

#[test]
fn a_tap_during_a_slide_sends_no_action() {
    let now = Instant::now();
    let (deck, _session, incoming) = linked_with_clock(move || now);
    let start = centre(&deck, 0);
    swipe(&deck, start, -200);
    assert_eq!(page_event(&incoming), "media");
    swipe(&deck, start, -200);
    assert_eq!(page_event(&incoming), "last");

    let run = centre(&deck, 0);
    tap(&deck, run);
    quiet(&incoming);

    // Catching the slide settles it immediately, so the next tap can act.
    tap(&deck, run);
    launch_event(&incoming, "run");
}

#[test]
fn a_swipe_shorter_than_the_threshold_presses_nothing() {
    let (deck, _session, incoming) = linked();
    let launch = centre(&deck, 0);
    swipe(&deck, launch, -95);
    swipe(&deck, launch, 95);
    // Down here and up 40 px away with no move in between is no tap either.
    deck.pointer_down(launch.0, launch.1);
    deck.pointer_up(launch.0 + 40, launch.1);
    // A mostly vertical drag never swipes.
    deck.pointer_down(launch.0, launch.1);
    deck.pointer_move(launch.0 - 30, launch.1 + 40);
    deck.pointer_move(launch.0 - 200, launch.1 + 40);
    deck.pointer_up(launch.0 - 200, launch.1 + 40);
    quiet(&incoming);
    assert_eq!(deck.view().page.index, 0);
    assert!(deck.view().tiles.iter().all(|tile| !tile.pressed));

    // A tap that stays inside the slop still presses.
    deck.pointer_down(launch.0, launch.1);
    deck.pointer_move(launch.0 + 16, launch.1 - 16);
    deck.pointer_up(launch.0 + 16, launch.1 - 16);
    launch_event(&incoming, "launch");
}

#[test]
fn a_swipe_from_the_title_strip_requests_controls_once_at_the_scaled_threshold() {
    let (deck, _carrier) = Deck::open(
        "020000000001".into(),
        "Desk".into(),
        ScreenSize { w: 800, h: 480 },
        None,
    )
    .unwrap();
    assert!(!deck.view().page.full_screen);
    let mut views = deck.subscribe_view();
    assert_eq!(views.borrow_and_update().controls, 0);

    // At this scale the title strip is 44 px high and the swipe needs 96 px.
    deck.pointer_down(200, 43);
    deck.pointer_move(200, 138);
    assert!(!views.has_changed().unwrap());
    deck.pointer_move(200, 139);
    assert!(views.has_changed().unwrap());
    assert_eq!(views.borrow_and_update().controls, 1);
    deck.pointer_move(200, 179);
    deck.pointer_up(200, 209);
    assert!(!views.has_changed().unwrap());

    deck.pointer_down(200, 43);
    deck.pointer_move(200, 139);
    assert_eq!(views.borrow_and_update().controls, 2);
    deck.pointer_up(200, 139);
}

#[test]
fn a_drag_classified_as_sideways_stays_a_page_swipe() {
    let (deck, _session, incoming) = linked();
    deck.pointer_down(300, 30);
    deck.pointer_move(280, 30);
    deck.pointer_move(270, 150);
    assert_eq!(deck.view().controls, 0);
    deck.pointer_move(190, 150);
    assert_eq!(page_event(&incoming), "media");
    deck.pointer_up(190, 150);
    assert_eq!(deck.view().controls, 0);
}

#[test]
fn below_band_equal_axes_and_a_lift_without_a_move_do_not_request_controls() {
    let (deck, session, incoming) = linked();
    put_layout_with_strips(&session, false);
    assert_eq!(page_event(&incoming), "desk");

    deck.pointer_down(200, 40);
    deck.pointer_move(200, 160);
    deck.pointer_up(200, 160);
    assert_eq!(deck.view().controls, 0);

    deck.pointer_down(200, 39);
    deck.pointer_up(200, 159);
    assert_eq!(deck.view().controls, 0);

    deck.pointer_down(200, 39);
    deck.pointer_move(205, 60);
    deck.pointer_move(320, 159);
    assert_eq!(deck.view().controls, 0);
    deck.pointer_move(319, 159);
    assert_eq!(deck.view().controls, 1);
    deck.pointer_up(319, 159);
}

#[test]
fn the_offset_moves_the_band_and_the_host_can_disable_it() {
    let (deck, _session, _incoming) = linked();
    deck.set_edge_swipe_offset(8);
    for y in [7, 64] {
        deck.pointer_down(200, y);
        deck.pointer_move(200, y + 120);
        deck.pointer_up(200, y + 120);
        assert_eq!(deck.view().controls, 0);
    }

    deck.set_edge_swipe(false);
    deck.pointer_down(200, 8);
    deck.pointer_move(200, 128);
    deck.pointer_up(200, 128);
    assert_eq!(deck.view().controls, 0);

    deck.set_edge_swipe(true);
    deck.pointer_down(200, 63);
    deck.pointer_move(200, 183);
    deck.pointer_up(200, 183);
    assert_eq!(deck.view().controls, 1);
}

#[test]
fn the_opening_press_releases_the_tile_and_emits_no_action_even_if_it_returns() {
    let (deck, session, incoming) = linked();
    put_layout_with_strips(&session, false);
    assert_eq!(page_event(&incoming), "desk");

    deck.pointer_down(200, 10);
    assert!(deck.view().tiles[0].pressed);
    deck.pointer_move(200, 130);
    let view = deck.view();
    assert_eq!(view.controls, 1);
    assert!(!view.tiles[0].pressed);
    deck.pointer_move(200, 10);
    deck.pointer_up(200, 10);

    session.request(&Request::Ping { n: None }, WAIT).unwrap();
    assert_eq!(
        incoming.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Empty)
    );
    tap(&deck, (200, 10));
    launch_event(&incoming, "launch");
}
