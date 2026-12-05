use serde_json::json;
use std::time::Duration;
use td_core::{Reply, live::ScreenSize};
use td_host::icon_pack;
use td_link::{
    Session, SessionConfig,
    asset::{self, ASSET_BYTES_MAX, AssetFormat},
    xfer,
};
use td_virtual::Deck;

const WAIT: Duration = Duration::from_secs(2);

fn open() -> (Deck, Session) {
    let (deck, carrier) = Deck::open(
        "020000000001".into(),
        "Desk".into(),
        ScreenSize { w: 1920, h: 1080 },
        None,
    )
    .unwrap();
    let (session, _incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
    (deck, session)
}

fn icon() -> Vec<u8> {
    let mut icon = b"TDI1\x40\x00\x40\x00\x01\x00\x00\x00".to_vec();
    icon.resize(icon_pack::FILE_BYTES, 0xff);
    icon
}

#[test]
fn asset_stat_refuses_an_extra_id_field() {
    let (_, session) = open();
    session.identity(WAIT).unwrap();
    let reply = session
        .call(&json!({"m": "v2.asset.stat", "id": "0".repeat(64)}), WAIT)
        .unwrap();
    assert!(!reply.ok);
    assert_eq!(reply.fields["reason"], "args");
    assert_eq!(reply.fields["error"], "Invalid request fields");
}

#[test]
fn assets_round_trip_over_the_virtual_link() {
    let (deck, session) = open();
    let caps = session.identity(WAIT).unwrap().capabilities.unwrap();
    assert!(caps.gif_enabled());
    assert_eq!(caps.screen, [1920, 1080]);
    assert_eq!(caps.asset_bytes as usize, ASSET_BYTES_MAX);

    let empty = asset::asset_space(&session).unwrap();
    assert_eq!(empty.total_bytes, empty.free_bytes);
    assert_eq!(empty.free_bytes, u64::from(caps.free_bytes));
    assert_eq!(empty.used_bytes, 0);

    let icon = icon();
    let id = asset::asset_id(&icon);
    let oversized = session
        .call(
            &json!({
                "m": "v2.asset.put", "id": id, "bytes": ASSET_BYTES_MAX + 1, "format": "gif"
            }),
            WAIT,
        )
        .unwrap();
    assert!(!oversized.ok);
    assert_eq!(oversized.fields["reason"], "size");
    assert_eq!(oversized.fields["error"], "Asset too large");
    assert_eq!(asset::asset_space(&session).unwrap(), empty);

    let report = asset::put_asset(&session, &icon, AssetFormat::Tdi1).unwrap();
    assert!(report.sent && report.chunks > 1);
    assert_eq!(report.id, id);
    assert!(
        !asset::put_asset(&session, &icon, AssetFormat::Tdi1)
            .unwrap()
            .sent
    );
    let page = asset::list_asset_page(&session, None).unwrap();
    assert_eq!(
        page.items,
        [asset::AssetItem {
            id: id.clone(),
            bytes: icon.len() as u64,
            format: AssetFormat::Tdi1,
        }]
    );
    assert_eq!(page.next, None);
    assert_eq!(
        asset::asset_space(&session).unwrap(),
        asset::AssetSpace {
            total_bytes: empty.total_bytes,
            used_bytes: icon.len() as u64,
            reserved_bytes: 0,
            free_bytes: empty.total_bytes - icon.len() as u64,
        }
    );
    let reference = format!("sha256:{id}");
    assert_eq!(deck.asset(&reference).as_deref(), Some(icon.as_slice()));
    assert!(asset::delete_asset(&session, &id).unwrap());
    assert!(!asset::delete_asset(&session, &id).unwrap());
    assert!(asset::list_assets(&session).unwrap().is_empty());
    assert!(deck.asset(&reference).is_none());
    assert_eq!(asset::asset_space(&session).unwrap(), empty);

    let legacy = icon_pack::icon_id(&icon);
    xfer::put_icon(&session, &legacy, &icon).unwrap();
    assert_eq!(xfer::list_icons(&session).unwrap(), [legacy.clone()].into());
    assert_eq!(
        deck.asset(&format!("file:{legacy}")).as_deref(),
        Some(icon.as_slice())
    );
}

#[test]
fn asset_and_layout_put_share_the_slot_and_transfer_sequence() {
    let (_, session) = open();
    session.identity(WAIT).unwrap();
    let call = |value| session.call(&value, WAIT).unwrap();
    let layout_put = || {
        call(json!({
            "m": "layout.put", "orientation": "landscape", "bytes": 20, "crc32": 0
        }))
    };
    let icon = icon();
    let put = || {
        call(json!({
            "m": "v2.asset.put", "id": asset::asset_id(&icon), "bytes": icon.len(), "format": "tdi1"
        }))
    };
    let open_id = |reply: Reply| {
        assert!(reply.ok, "{reply:?}");
        reply.fields["xfer"].as_u64().unwrap()
    };
    let busy = |reply: Reply| {
        assert!(!reply.ok);
        assert_eq!(reply.fields["reason"], "busy");
    };

    let layout = open_id(layout_put());
    busy(put());
    assert!(!call(json!({"m": "xfer.end", "xfer": layout})).ok);
    let asset = open_id(put());
    assert_eq!(asset, layout + 1);
    assert_eq!(
        asset::asset_space(&session).unwrap().reserved_bytes,
        icon.len() as u64
    );
    assert_eq!(
        call(json!({"m": "v2.asset.end", "xfer": asset})).fields["reason"],
        "incomplete",
    );
    assert!(!call(json!({"m": "xfer.end", "xfer": asset})).ok);
    busy(put());

    // A Layout put replaces the open Asset upload, as the Firmware's buffered begin does.
    assert_eq!(open_id(layout_put()), asset + 1);
    assert_eq!(asset::asset_space(&session).unwrap().reserved_bytes, 0);
    assert_eq!(
        call(json!({"m": "v2.asset.end", "xfer": asset})).fields["reason"],
        "state"
    );
}
