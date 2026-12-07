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

fn page(assets: &[&str]) -> View {
    use td_core::{ModState, live::PixelRect};
    use td_virtual::{IdleView, ModifierLook, Overlay, PageView, TileIcon, TileView};
    View {
        name: "Desk".into(),
        screen: ScreenSize { w: 800, h: 480 },
        online: true,
        page: PageView {
            index: 0,
            count: 3,
            layout_generation: 0,
            title: "Icons".into(),
            full_screen: false,
            bounce: 0,
        },
        controls: 0,
        tiles: assets
            .iter()
            .map(|asset| TileView {
                rect: PixelRect {
                    x: 0,
                    y: 0,
                    w: 100,
                    h: 100,
                },
                label: (*asset).into(),
                render: None,
                unit: None,
                warn: None,
                style: None,
                variant: None,
                live: Vec::new(),
                asset: Some((*asset).into()),
                gif: false,
                name: (*asset).into(),
                icon: TileIcon::None,
                pressed: false,
                modifier: ModifierLook::Off,
                dim_when_offline: false,
                widget: None,
            })
            .collect(),
        modifiers: [ModState::Off; 4],
        overlay: Overlay {
            idle: IdleView::Active,
            dim_percent: 0,
            clock: Default::default(),
        },
    }
}

/// Shows `assets` as the current Page and decodes each into a still of `side` pixels square.
fn show_decoded(state: &mut State, assets: &[&str], side: u32) {
    state.set_rows(&page(assets));
    for source in state.pending() {
        state.cache(source, Some(Decoded::Still(Pixels::new(side, side))));
    }
}

fn cached(state: &State, assets: &[&str]) -> usize {
    assets
        .iter()
        .filter(|asset| {
            state.cache.contains_key(&Source {
                reference: (**asset).into(),
                gif: false,
            })
        })
        .count()
}

#[test]
fn swiping_back_reuses_the_previous_pages_decoded_icons() {
    let mut state = State::default();
    show_decoded(&mut state, &["file:a", "file:b"], 64);
    show_decoded(&mut state, &["file:c"], 64);
    // A press re-renders the same Page; it must not forget the previous one.
    state.set_rows(&page(&["file:c"]));
    state.set_rows(&page(&["file:a", "file:b"]));
    assert!(
        state.pending().is_empty(),
        "the previous Page decodes again"
    );

    // Two Pages back is beyond the cache.
    show_decoded(&mut state, &["file:d"], 64);
    show_decoded(&mut state, &["file:e"], 64);
    assert_eq!(cached(&state, &["file:a", "file:b", "file:c"]), 0);
    assert_eq!(cached(&state, &["file:d", "file:e"]), 2);
}

#[test]
fn the_previous_page_keeps_only_what_fits_the_byte_cap() {
    // Each icon decodes to 16 MiB; the cap holds two.
    let side = 2048;
    let mut state = State::default();
    show_decoded(&mut state, &["file:a", "file:b"], side);
    show_decoded(&mut state, &["file:c"], side);
    assert_eq!(cached(&state, &["file:c"]), 1);
    assert_eq!(cached(&state, &["file:a", "file:b"]), 1);
    assert!(state.cached_bytes() <= CACHE_BYTES);

    // The current Page stays whole even when it alone passes the cap.
    show_decoded(&mut state, &["file:d", "file:e", "file:f"], side);
    assert_eq!(cached(&state, &["file:d", "file:e", "file:f"]), 3);
    assert_eq!(cached(&state, &["file:a", "file:b", "file:c"]), 0);
}

#[test]
fn a_cached_gif_animates_again_after_swiping_back() {
    crate::ui_tests::init();
    let source = Source {
        reference: "file:loop".into(),
        gif: true,
    };
    let mut animated = page(&["file:loop"]);
    animated.tiles[0].gif = true;
    let state = Rc::new(RefCell::new(State::default()));
    state.borrow_mut().set_rows(&animated);
    let decoded = decode(&source, &gif(1, [10, 25]));
    state.borrow_mut().cache(source.clone(), decoded);
    paint_and_schedule(&state);
    assert!(state.borrow().timer.running());

    show_decoded(&mut state.borrow_mut(), &["file:c"], 64);
    paint_and_schedule(&state);
    assert!(
        !state.borrow().timer.running(),
        "a still Page needs no timer"
    );

    state.borrow_mut().set_rows(&animated);
    assert!(state.borrow().pending().is_empty(), "the GIF decodes again");
    paint_and_schedule(&state);
    assert!(state.borrow().timer.running(), "the frame timer restarts");
    let inner = state.borrow();
    let Some(Some(Cached::Gif {
        frames, started, ..
    })) = inner.cache.get(&source)
    else {
        panic!("expected the cached GIF")
    };
    assert_eq!(
        inner.paint(*started + Duration::from_millis(100)),
        Some(Duration::from_millis(250))
    );
    assert_eq!(inner.model.row_data(0).as_ref(), Some(&frames[1]));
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

/// A Virtual Device showing a Spotify and a Media Now playing Tile, both playing.
struct NowPlaying {
    deck: Deck,
    session: Session,
    _incoming: td_link::IncomingReceiver,
    reference: String,
}

impl NowPlaying {
    fn open() -> Self {
        let (deck, carrier) = Deck::open(
            "020000000001".into(),
            "Desk".into(),
            ScreenSize { w: 1024, h: 600 },
            None,
        )
        .unwrap();
        let (session, incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
        session.identity(WAIT).unwrap();
        let tile = |id: &str, col: u8, source: &str| {
            json!({"id": id, "label": id, "row": 0, "col": col, "rowSpan": 1, "colSpan": 1,
                "icon": null, "render": "now-playing", "style": "poster",
                "streams": {"title": "text", "artist": "text", "cover": "image", "state": "number"},
                "action": {"type": "widget", "source": source, "field": "title", "account": ""}})
        };
        let layout = td_core::Layout::parse(
            &serde_json::to_vec(&json!({
                "schema": 4, "name": "Now playing", "orientation": "landscape",
                "pages": [{"id": "page", "title": "Now playing", "kind": "grid", "rows": 1, "cols": 2,
                    "tiles": [tile("spotify", 0, "spotify"), tile("media", 1, "media")]}]
            }))
            .unwrap(),
        )
        .unwrap();
        xfer::put_layout(&session, layout.orientation, &layout).unwrap();
        let link = Self {
            deck,
            session,
            _incoming: incoming,
            reference: td_link::live::layout_ref(&layout.to_canonical_json()),
        };
        for tile in ["spotify", "media"] {
            link.set(tile, "state", &td_core::live::LiveValue::Number(2.0));
        }
        link
    }

    fn set(&self, tile: &str, stream: &str, value: &td_core::live::LiveValue) {
        td_link::live::set_live(
            &self.session,
            &td_link::live::LiveSet {
                layout: &self.reference,
                page: "page",
                tile,
                stream,
                n: 1,
                ttl_ms: 5_000,
                value,
            },
        )
        .unwrap();
    }
}

#[test]
fn only_a_spotify_now_playing_tile_renders_the_spotify_variant() {
    let deck = NowPlaying::open();
    let view = deck.deck.view();
    let [spotify, media] = [&view.tiles[0], &view.tiles[1]];
    assert_eq!(spotify.variant.as_deref(), Some("spotify"));
    assert_eq!(media.variant, None);
    let render = |tile| super::super::live::render(tile, view.screen);
    assert_eq!(render(spotify).variant, "spotify");
    assert_eq!(render(media).variant, "");
}

#[test]
fn a_cover_sent_to_the_virtual_device_reaches_the_spotify_look() {
    crate::ui_tests::init();
    let deck = NowPlaying::open();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
        .encode_image(&image::RgbImage::from_pixel(
            64,
            64,
            image::Rgb([200, 60, 40]),
        ))
        .unwrap();
    let sent = asset::put_asset(&deck.session, &jpeg, asset::AssetFormat::Jpeg).unwrap();
    let reference = format!("sha256:{}", sent.id);
    deck.set(
        "spotify",
        "cover",
        &td_core::live::LiveValue::Image(Some(reference.clone())),
    );
    let view = deck.deck.view();
    assert_eq!(view.tiles[0].cover(), Some(reference.as_str()));

    let mut state = State::default();
    state.set_rows(&view);
    assert_eq!(
        state.pending(),
        HashSet::from([Source {
            reference,
            gif: false,
        }]),
        "the loader asks for the cover, and nothing for the Media Tile"
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    load_tile(&runtime, &deck.deck, &mut state);
    state.paint(Instant::now());
    assert_eq!(
        state.model.row_data(0).map(|image| image.size().width),
        Some(64)
    );

    let ui = VirtualWindow::new().unwrap();
    ui.show().unwrap();
    ui.set_tile_images(state.model.clone().into());
    super::super::tiles::render(&ui, &view);
    assert_eq!(
        ElementHandle::find_by_element_id(&ui, "SpotifyArt::spotify-cover").count(),
        1,
        "the Spotify look draws the decoded cover"
    );
}
