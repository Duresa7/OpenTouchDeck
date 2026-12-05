use serde_json::json;
use std::time::Duration;
use td_core::{Orientation, live::ScreenSize};
use td_host::{deck_assets::decode_tdi1, icon_pack};
use td_link::{Session, SessionConfig, xfer};
use td_virtual::Deck;

#[test]
fn file_icons_reach_the_view_only_when_stored() {
    let (deck, carrier) = Deck::open(
        "020000000001".into(),
        "Desk".into(),
        ScreenSize { w: 1024, h: 600 },
        None,
    )
    .unwrap();
    let (session, _incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
    session.identity(Duration::from_secs(2)).unwrap();

    let mut bytes = b"TDI1\x40\x00\x40\x00\x01\x00\x00\x00".to_vec();
    bytes.resize(icon_pack::FILE_BYTES, 0xff);
    let id = icon_pack::icon_id(&bytes);
    xfer::put_icon(&session, &id, &bytes).unwrap();
    let reference = format!("file:{id}");
    let mut late_bytes = bytes.clone();
    late_bytes[12] = 0;
    let late_id = icon_pack::icon_id(&late_bytes);
    let late_reference = format!("file:{late_id}");
    let layout = json!({"schema":2,"name":"Icons","orientation":"landscape","pages":[
        {"id":"icons","title":"Icons","kind":"grid","rows":1,"cols":3,"tiles":[
            {"id":"stored","label":"Stored","row":0,"col":0,"rowSpan":1,"colSpan":1,
             "icon":reference,"action":{"type":"none"}},
            {"id":"late","label":"Late","row":0,"col":1,"rowSpan":1,"colSpan":1,
             "icon":late_reference,"action":{"type":"none"}},
            {"id":"missing","label":"Missing","row":0,"col":2,"rowSpan":1,"colSpan":1,
             "icon":"file:0000000000000000","action":{"type":"none"}}
        ]}
    ]});
    xfer::put_bytes(
        &session,
        Orientation::Landscape,
        &serde_json::to_vec(&layout).unwrap(),
    )
    .unwrap();

    let view = deck.view();
    let stored = view.tiles[0].asset.as_deref();
    assert_eq!(stored, Some(reference.as_str()));
    let encoded = deck.asset(stored.unwrap()).unwrap();
    assert_eq!(&*encoded, bytes.as_slice());
    assert_eq!(decode_tdi1(&encoded).unwrap().dimensions(), (64, 64));
    assert_eq!(view.tiles[1].asset, None);
    assert_eq!(view.tiles[2].asset, None);
    assert_eq!(view.tiles[2].label, "Missing");

    let mut views = deck.subscribe_view();
    xfer::put_icon(&session, &late_id, &late_bytes).unwrap();
    assert!(views.has_changed().unwrap());
    let view = views.borrow_and_update().clone();
    let late = view.tiles[1].asset.as_deref();
    assert_eq!(late, Some(late_reference.as_str()));
    assert_eq!(view.tiles[2].asset, None);
    assert_eq!(
        deck.asset(late.unwrap()).as_deref(),
        Some(late_bytes.as_slice())
    );
}
