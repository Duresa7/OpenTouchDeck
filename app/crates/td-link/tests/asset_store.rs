use td_core::frame::{Body, CHUNK_DATA_MAX};
use td_host::gif_normalize::AnimLimits;
use td_host::icon_pack::{FILE_BYTES, SIDE, pack};
use td_link::{
    AssetFormat, AssetReason,
    asset::{AssetCommitted, AssetDeleted, AssetItem, AssetSpace, PutOpened, asset_id},
    asset_store::AssetStore,
};

const ICON_BYTES: u64 = FILE_BYTES as u64;

fn icon(alpha: u8) -> Vec<u8> {
    pack(&image::RgbaImage::from_pixel(
        SIDE,
        SIDE,
        image::Rgba([0, 0, 0, alpha]),
    ))
}

fn open(store: &mut AssetStore, id: &str) -> u8 {
    let opened = store.put(id, ICON_BYTES, AssetFormat::Tdi1).unwrap();
    assert!(!opened.present);
    opened.xfer.unwrap()
}

fn send(store: &mut AssetStore, xfer: u8, data: &[u8]) {
    for (idx, chunk) in data.chunks(CHUNK_DATA_MAX).enumerate() {
        let idx = idx as u16;
        assert_eq!(
            store.chunk(xfer, idx, chunk),
            Some(Body::Ack {
                xfer,
                next: idx + 1
            })
        );
    }
}

#[test]
fn asset_round_trip_has_firmware_replies_and_updates_space() {
    let mut store = AssetStore::new(ICON_BYTES, FILE_BYTES, None, None);
    let data = icon(255);
    let id = asset_id(&data);
    let reference = format!("sha256:{id}");
    assert_eq!(
        store.stat(),
        AssetSpace {
            total_bytes: ICON_BYTES,
            used_bytes: 0,
            reserved_bytes: 0,
            free_bytes: ICON_BYTES,
        }
    );
    let xfer = open(&mut store, &id);
    assert_eq!(store.stat().reserved_bytes, ICON_BYTES);
    assert_eq!(store.stat().free_bytes, 0);
    assert!(store.list(None).unwrap().items.is_empty());
    assert_eq!(store.get(&reference), None);
    assert_eq!(
        store.put(&id, ICON_BYTES, AssetFormat::Tdi1),
        Err(AssetReason::Busy)
    );
    assert_eq!(store.delete(&id, false), Err(AssetReason::Busy));
    assert_eq!(store.end(xfer), Err(AssetReason::Incomplete));

    let first = &data[..CHUNK_DATA_MAX];
    let ack_zero = Some(Body::Ack { xfer, next: 0 });
    let ack_one = Some(Body::Ack { xfer, next: 1 });
    assert_eq!(store.chunk(0, 0, first), None);
    assert_eq!(store.chunk(xfer, 1, first), ack_zero);
    assert_eq!(store.chunk(xfer, 0, &first[..1]), ack_zero);
    assert_eq!(store.chunk(xfer, 0, first), ack_one);
    assert_eq!(store.chunk(xfer, 0, first), ack_one);
    send(&mut store, xfer, &data);

    let committed = AssetCommitted {
        id: id.clone(),
        bytes: ICON_BYTES,
    };
    assert_eq!(store.end(xfer), Ok(committed.clone()));
    assert_eq!(store.end(xfer), Ok(committed));
    assert_eq!(store.stat().used_bytes, ICON_BYTES);
    assert_eq!(store.stat().reserved_bytes, 0);
    assert_eq!(store.get(&reference), Some(data.as_slice()));
    let page = store.list(None).unwrap();
    assert_eq!(
        page.items,
        [AssetItem {
            id: id.clone(),
            bytes: ICON_BYTES,
            format: AssetFormat::Tdi1
        }]
    );
    assert_eq!(page.next, None);
    assert_eq!(
        store.put(&id, ICON_BYTES, AssetFormat::Tdi1),
        Ok(PutOpened {
            present: true,
            xfer: None
        })
    );
    assert_eq!(
        store.put(&id, ICON_BYTES - 1, AssetFormat::Tdi1),
        Err(AssetReason::Format)
    );
    assert_eq!(
        store.put(&asset_id(&icon(0)), ICON_BYTES, AssetFormat::Tdi1),
        Err(AssetReason::Full)
    );
    assert_eq!(store.delete(&id, true), Err(AssetReason::InUse));
    assert_eq!(store.delete(&id, false), Ok(AssetDeleted { deleted: true }));
    assert_eq!(
        store.delete(&id, false),
        Ok(AssetDeleted { deleted: false })
    );
    assert_eq!(store.get(&reference), None);
    assert_eq!(store.stat().free_bytes, ICON_BYTES);
}

#[test]
fn stored_jpeg_is_listed_and_counted_in_used_space() {
    let mut data = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut data)
        .encode(&[255, 0, 0], 1, 1, image::ExtendedColorType::Rgb8)
        .unwrap();
    let id = asset_id(&data);
    let bytes = data.len() as u64;
    let mut store = AssetStore::new(bytes, data.len(), None, Some((1, 1)));
    let xfer = store
        .put(&id, bytes, AssetFormat::Jpeg)
        .unwrap()
        .xfer
        .unwrap();
    send(&mut store, xfer, &data);
    store.end(xfer).unwrap();
    assert_eq!(store.get(&format!("sha256:{id}")), Some(data.as_slice()));
    assert_eq!(
        store.list(None).unwrap().items,
        [AssetItem {
            id,
            bytes,
            format: AssetFormat::Jpeg
        }]
    );
    assert_eq!(store.stat().used_bytes, bytes);
}

#[test]
fn asset_refusals_release_space_and_keep_failed_end_retryable() {
    let mut store = AssetStore::new(ICON_BYTES, FILE_BYTES, None, None);
    let id = asset_id(&icon(0));
    assert_eq!(
        store.put(&id, ICON_BYTES + 1, AssetFormat::Tdi1),
        Err(AssetReason::Size)
    );
    assert_eq!(
        store.put(&format!("sha256:{id}"), ICON_BYTES, AssetFormat::Tdi1),
        Err(AssetReason::Args)
    );
    assert_eq!(store.end(0), Err(AssetReason::Args));
    let xfer = open(&mut store, &id);
    send(&mut store, xfer, &icon(255));
    assert_eq!(store.end(xfer), Err(AssetReason::Hash));
    store.abort_upload();
    assert_eq!(store.end(xfer), Err(AssetReason::Hash));
    assert!(store.list(None).unwrap().items.is_empty());
    assert_eq!(store.stat().free_bytes, ICON_BYTES);

    let mut malformed = icon(0);
    malformed[10] = 1;
    let next = open(&mut store, &asset_id(&malformed));
    assert_ne!(xfer, next);
    assert_eq!(store.end(xfer), Err(AssetReason::State));
    send(&mut store, next, &malformed);
    assert_eq!(store.end(next), Err(AssetReason::Format));
    store.bulk_opened();
    assert_eq!(store.end(next), Err(AssetReason::State));
    let cancelled = open(&mut store, &id);
    store.abort_upload();
    assert_eq!(store.end(cancelled), Err(AssetReason::State));
    assert_eq!(store.stat().free_bytes, ICON_BYTES);
}

#[test]
fn td_link_asset_put_refuses_an_oversized_tdi1_with_size() {
    let bytes = ICON_BYTES + 1;
    let mut store = AssetStore::new(bytes, FILE_BYTES + 1, None, None);
    let before = store.stat();
    let mut data = icon(255);
    data.push(0);
    let id = asset_id(&data);
    assert_eq!(
        store.put(&id, bytes, AssetFormat::Tdi1),
        Err(AssetReason::Size)
    );
    assert_eq!(store.stat(), before);
}

#[test]
fn asset_list_pages_in_hash_order_after_a_deleted_cursor() {
    let mut store = AssetStore::new(ICON_BYTES * 5, FILE_BYTES, None, None);
    let mut ids = Vec::new();
    for alpha in 0..5 {
        let data = icon(alpha);
        let id = asset_id(&data);
        let xfer = open(&mut store, &id);
        send(&mut store, xfer, &data);
        store.end(xfer).unwrap();
        ids.push(id);
    }
    ids.sort();
    let first = store.list(None).unwrap();
    assert_eq!(
        first
            .items
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        ids[..4]
    );
    assert_eq!(first.next.as_ref(), Some(&ids[3]));
    store.delete(&ids[3], false).unwrap();
    let last = store.list(first.next.as_deref()).unwrap();
    assert_eq!(last.items.len(), 1);
    assert_eq!(last.items[0].id, ids[4]);
    assert_eq!(last.next, None);
    assert_eq!(store.list(Some("invalid")), Err(AssetReason::Args));
}

#[test]
fn gif_assets_require_normalized_bytes_and_follow_the_advertised_limits() {
    // One opaque 1×1 frame with an infinite repeat extension and a 100 ms delay.
    let gif = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\xff\xff\xff\x00\x00\x00\
        !\xff\x0bNETSCAPE2.0\x03\x01\x00\x00\x00\
        !\xf9\x04\x04\x0a\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\
        \x02\x02\x44\x01\x00;";
    let limits = AnimLimits {
        image: (1, 1),
        min_delay_ms: 100,
        max_frames: 1,
        max_frame_pixels_total: 1,
        max_bytes: 128,
    };
    let id = asset_id(gif);
    let bytes = gif.len() as u64;
    let mut store = AssetStore::new(128, 128, Some(limits.clone()), None);
    let xfer = store
        .put(&id, bytes, AssetFormat::Gif)
        .unwrap()
        .xfer
        .unwrap();
    send(&mut store, xfer, gif);
    assert_eq!(
        store.end(xfer),
        Ok(AssetCommitted {
            id: id.clone(),
            bytes
        })
    );

    let mut store = AssetStore::new(
        128,
        128,
        Some(AnimLimits {
            min_delay_ms: 200,
            ..limits
        }),
        None,
    );
    let xfer = store
        .put(&id, bytes, AssetFormat::Gif)
        .unwrap()
        .xfer
        .unwrap();
    send(&mut store, xfer, gif);
    assert_eq!(store.end(xfer), Err(AssetReason::Format));
    assert!(store.list(None).unwrap().items.is_empty());
}
