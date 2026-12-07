use serde_json::{Value, json};
use std::time::Duration;
use td_core::Orientation;
use td_link::{Session, SessionConfig, xfer};
use td_virtual::{Deck, WidgetValue, screen_size};

const WAIT: Duration = Duration::from_secs(2);

fn layout(orientation: &str, label: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "schema": 2, "name": "Widgets", "orientation": orientation,
        "pages": [{"id":"desk","title":"Desk","kind":"grid","rows":1,"cols":2,"tiles":[
            {"id":"cpu","label":label,"row":0,"col":0,"rowSpan":1,"colSpan":1,"icon":null,
                "action":{"type":"widget","source":"pc","account":"","field":"cpu"}},
            {"id":"mute","label":"Mute","row":0,"col":1,"rowSpan":1,"colSpan":1,"icon":null,
                "action":{"type":"none"}}
        ]}]
    }))
    .unwrap()
}

fn set(session: &Session, fields: Value) -> Value {
    Value::Object(session.call(&fields, WAIT).unwrap().fields)
}

#[test]
fn a_widget_value_is_drawn_and_cleared_when_its_layout_is_replaced() {
    let screen = screen_size(1024, 600).unwrap();
    let (deck, carrier) = Deck::open("020000000002".into(), "Desk".into(), screen, None).unwrap();
    let (session, _incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
    session.identity(WAIT).unwrap();
    xfer::put_bytes(
        &session,
        Orientation::Landscape,
        &layout("landscape", "CPU"),
    )
    .unwrap();

    // Before any value, the plain widget Tile draws the empty widget and the other Tile none.
    let view = deck.view();
    assert_eq!(view.tiles[0].widget, Some(WidgetValue::default()));
    assert_eq!(view.tiles[1].widget, None);

    let mut views = deck.subscribe_view();
    views.borrow_and_update();
    let reply = set(
        &session,
        json!({"m":"widget.set","tile":"cpu","value":"62%","caption":"CPU","bar":0.62}),
    );
    assert_eq!(reply["value"], "62%");
    let stored = WidgetValue {
        value: "62%".into(),
        caption: "CPU".into(),
        bar: 0.62,
        stale: false,
    };
    assert_eq!(deck.widget_value("cpu"), Some(stored.clone()));
    assert!(
        views.has_changed().unwrap(),
        "a widget.set redraws the deck"
    );
    assert_eq!(views.borrow_and_update().tiles[0].widget, Some(stored));

    let reply = set(
        &session,
        json!({"m":"widget.set","tile":"cpu","value":"62%","caption":"CPU","stale":true}),
    );
    assert_eq!(reply["stale"], true);
    let stale = deck.view().tiles[0].widget.clone().unwrap();
    assert!(stale.stale);
    assert_eq!(stale.bar, -1.0);

    // A Layout for the other orientation doesn't touch the values on screen.
    xfer::put_bytes(&session, Orientation::Portrait, &layout("portrait", "CPU")).unwrap();
    assert!(deck.widget_value("cpu").is_some_and(|value| value.stale));

    // A new Layout for this orientation starts with empty widgets, as the Firmware's rebuild does.
    xfer::put_bytes(
        &session,
        Orientation::Landscape,
        &layout("landscape", "Load"),
    )
    .unwrap();
    assert_eq!(deck.widget_value("cpu"), None);
    assert_eq!(deck.view().tiles[0].widget, Some(WidgetValue::default()));
}

#[test]
fn a_rotated_deck_never_shows_the_other_orientations_values() {
    let storage = std::env::temp_dir().join(format!("td-virtual-widgets-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&storage);
    let open = |w, h| {
        let screen = screen_size(w, h).unwrap();
        let (deck, carrier) = Deck::open(
            "020000000003".into(),
            "Desk".into(),
            screen,
            Some(storage.clone()),
        )
        .unwrap();
        let (session, incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
        session.identity(WAIT).unwrap();
        (deck, session, incoming)
    };

    let (deck, session, _incoming) = open(1024, 600);
    xfer::put_bytes(
        &session,
        Orientation::Landscape,
        &layout("landscape", "CPU"),
    )
    .unwrap();
    xfer::put_bytes(&session, Orientation::Portrait, &layout("portrait", "CPU")).unwrap();
    set(
        &session,
        json!({"m":"widget.set","tile":"cpu","value":"62%"}),
    );
    assert!(deck.widget_value("cpu").is_some());
    drop((deck, session));

    // The display turns: the deck reopens on the portrait Layout, whose Tile has the same id.
    let (deck, session, _incoming) = open(600, 1024);
    assert_eq!(deck.view().page.title, "Desk");
    assert_eq!(deck.widget_value("cpu"), None);
    assert_eq!(deck.view().tiles[0].widget, Some(WidgetValue::default()));
    drop((deck, session));
    let _ = std::fs::remove_dir_all(&storage);
}
