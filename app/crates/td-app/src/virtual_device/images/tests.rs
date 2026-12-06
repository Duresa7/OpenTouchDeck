use super::*;
use i_slint_backend_testing::ElementHandle;
use serde_json::json;
use slint::ComponentHandle;
use std::borrow::Cow;
use td_core::{Orientation, live::ScreenSize};
use td_link::{Session, SessionConfig, asset, xfer};

const WAIT: Duration = Duration::from_secs(2);

fn load_tile(runtime: &tokio::runtime::Runtime, deck: &Deck, state: &mut State) {
    let mut jobs = DecodeJobs::default();
    let deck = deck.clone();
    jobs.queue(runtime.handle(), &mut state.pending(), &move |source| {
        source.load(&deck)
    });
    if let Some((source, image)) = runtime.block_on(jobs.next()) {
        state.cache(source, image);
    }
}

fn gif(side: u16, delays: [u16; 2]) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder =
            gif::Encoder::new(&mut bytes, side, side, &[255, 0, 0, 0, 0, 255]).unwrap();
        encoder.set_repeat(gif::Repeat::Infinite).unwrap();
        for (color, delay) in [0, 1].into_iter().zip(delays) {
            encoder
                .write_frame(&gif::Frame {
                    width: side,
                    height: side,
                    delay,
                    buffer: Cow::Owned(vec![color; usize::from(side).pow(2)]),
                    ..Default::default()
                })
                .unwrap();
        }
    }
    bytes
}

#[test]
fn small_gif_decodes_while_large_gif_is_pending() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (deck, carrier) = Deck::open(
        "020000000001".into(),
        "Desk".into(),
        ScreenSize { w: 800, h: 480 },
        None,
    )
    .unwrap();
    let (session, _incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
    session.identity(WAIT).unwrap();
    let [large, small] = [512, 1].map(|side| {
        let sent =
            asset::put_asset(&session, &gif(side, [10, 25]), asset::AssetFormat::Gif).unwrap();
        Source {
            reference: format!("sha256:{}", sent.id),
            gif: true,
        }
    });
    let mut pending = [large.clone(), small.clone()].into();
    let mut jobs = DecodeJobs::default();
    // Hold the large job until the small result arrives, regardless of worker scheduling.
    let (gate, release) = std::sync::mpsc::sync_channel::<()>(0);
    jobs.queue(runtime.handle(), &mut pending, &move |source| {
        if source == &large {
            let _ = gate.send(());
        }
        source.load(&deck)
    });
    let (first, image) = runtime
        .block_on(async { tokio::time::timeout(WAIT, jobs.next()).await })
        .unwrap()
        .unwrap();
    assert_eq!(first, small);
    assert!(matches!(image, Some(Decoded::Gif { frames, .. }) if frames.len() == 2));
    drop(release);
    assert!(matches!(
        runtime.block_on(jobs.next()),
        Some((_, Some(Decoded::Gif { .. })))
    ));
}

#[test]
fn only_three_decode_jobs_run_at_once() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut jobs = DecodeJobs::default();
    let mut pending = ["a", "b", "c", "d"]
        .map(|reference| Source {
            reference: reference.into(),
            gif: true,
        })
        .into();
    jobs.queue(runtime.handle(), &mut pending, &|_| Loaded::Missing);
    assert_eq!(jobs.tasks.len(), 3);
    assert_eq!(pending.len(), 1);
    assert!(runtime.block_on(jobs.next()).is_none());
    jobs.queue(runtime.handle(), &mut pending, &|_| Loaded::Missing);
    assert_eq!(jobs.tasks.len(), 3);
    assert!(pending.is_empty());
}

#[test]
fn sent_gif_supplies_frames_at_their_delays_and_a_damaged_asset_shows_the_placeholder() {
    crate::ui_tests::init();
    let ui = VirtualWindow::new().unwrap();
    ui.show().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let open = || {
        Deck::open(
            "020000000001".into(),
            "Desk".into(),
            ScreenSize { w: 800, h: 480 },
            Some(directory.path().into()),
        )
        .unwrap()
    };
    let (deck, carrier) = open();
    let (session, _incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
    session.identity(WAIT).unwrap();
    let sent = asset::put_asset(&session, &gif(1, [10, 25]), asset::AssetFormat::Gif).unwrap();
    let reference = format!("sha256:{}", sent.id);
    // The Firmware refuses GIF frame delays under 100 ms.
    assert_eq!(
        asset::put_asset(&session, &gif(1, [5, 25]), asset::AssetFormat::Gif)
            .unwrap_err()
            .reason(),
        Some(&td_link::AssetReason::Format)
    );
    let layout = |reference: &str| {
        serde_json::to_vec(&json!({
            "schema": 2, "name": "GIF test", "orientation": "landscape",
            "pages": [{"id": "page", "title": "GIF test", "kind": "grid", "rows": 1, "cols": 2, "tiles": [
                {"id": "loop", "label": "Animation", "row": 0, "col": 0, "rowSpan": 1, "colSpan": 1,
                 "icon": null, "asset": reference, "render": "gif", "action": {"type": "none"}}
            ]}]
        }))
        .unwrap()
    };
    let absent = format!("sha256:{}", "0".repeat(64));
    let icon = td_host::icon_pack::pack(&Rgba8Image::new(64, 64));
    let still = asset::put_asset(&session, &icon, asset::AssetFormat::Tdi1).unwrap();
    for incompatible in [absent, format!("sha256:{}", still.id)] {
        let bytes = layout(&incompatible);
        let transfer = session.transfer().unwrap();
        let opened = session
            .call(
                &json!({
                    "m": "layout.put", "orientation": "landscape", "bytes": bytes.len(),
                    "crc32": xfer::crc32(&bytes)
                }),
                WAIT,
            )
            .unwrap();
        assert!(opened.ok);
        let id = u8::try_from(opened.fields["xfer"].as_u64().unwrap()).unwrap();
        transfer.send_chunk(id, 0, &bytes).unwrap();
        let reply = session
            .call(&json!({"m": "xfer.end", "xfer": id}), WAIT)
            .unwrap();
        assert!(!reply.ok);
        assert_eq!(
            reply.fields["error"],
            "Layout references an absent or incompatible Asset"
        );
        assert!(!reply.fields.contains_key("reason"));
    }
    xfer::put_bytes(&session, Orientation::Landscape, &layout(&reference)).unwrap();
    assert_eq!(
        asset::delete_asset(&session, &sent.id)
            .unwrap_err()
            .reason(),
        Some(&td_link::AssetReason::InUse)
    );
    session.close();
    deck.disconnect();

    // The disk-backed Device recovers the Layout and GIF on a new display connection.
    let (deck, _carrier) = open();
    let mut state = State::default();
    ui.set_tile_images(state.model.clone().into());
    let view = deck.view();
    super::super::render(&ui, &view);
    state.set_rows(&view);
    let placeholder = || ElementHandle::find_by_element_id(&ui, "DeckGif::gif-placeholder").count();
    assert_eq!(placeholder(), 1);
    load_tile(&runtime, &deck, &mut state);
    let source = state.rows[0].as_ref().unwrap();
    let Cached::Gif {
        frames, started, ..
    } = state.cache[source].as_ref().unwrap()
    else {
        panic!("expected decoded GIF")
    };
    let start = *started;
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].to_rgba8().unwrap().as_bytes(), &[255, 0, 0, 255]);
    assert_eq!(frames[1].to_rgba8().unwrap().as_bytes(), &[0, 0, 255, 255]);
    for (time, index, next) in [
        (0, 0, 100),
        (99, 0, 1),
        (100, 1, 250),
        (349, 1, 1),
        (350, 0, 100),
    ] {
        assert_eq!(
            state.paint(start + Duration::from_millis(time)),
            Some(Duration::from_millis(next))
        );
        assert_eq!(state.model.row_data(0).as_ref(), Some(&frames[index]));
        assert_eq!(placeholder(), 0);
    }

    let bad = b"GIF89a";
    assert!(decode(source, bad).is_none());
    std::fs::write(directory.path().join("assets").join(sent.id), bad).unwrap();
    let (deck, _carrier) = open();
    state.cache.clear();
    state.set_rows(&deck.view());
    load_tile(&runtime, &deck, &mut state);
    assert_eq!(state.paint(Instant::now()), None);
    assert_eq!(placeholder(), 1);
}
