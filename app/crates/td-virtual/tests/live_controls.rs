use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::TryRecvError,
    },
    time::{Duration, Instant},
};

use serde_json::Value;
use td_core::{
    Layout, Request,
    layout::{Action, Page},
    live::{LiveValue, ScreenSize, now_playing_layout_for},
};
use td_link::{
    Incoming, IncomingReceiver, Session, SessionConfig,
    live::{LiveSet, layout_ref, set_live},
    xfer,
};
use td_virtual::Deck;

const WAIT: Duration = Duration::from_secs(2);
const SCREEN: ScreenSize = ScreenSize { w: 1024, h: 600 };
const MEDIA: &[u8] = include_bytes!("../../../../schema/examples/media.json");

struct Link {
    deck: Deck,
    session: Session,
    incoming: IncomingReceiver,
    elapsed: Arc<AtomicU64>,
    reference: String,
}

impl Link {
    fn open() -> Self {
        Self::open_layout(&Layout::parse(MEDIA).unwrap())
    }

    fn with_top_bar() -> Self {
        let mut layout = Layout::parse(MEDIA).unwrap();
        layout.full_screen = true;
        let Page::Grid { rows, .. } = &mut layout.pages[0] else {
            panic!("expected the Media grid");
        };
        *rows = 7;
        let link = Self::open_layout(&layout);
        link.feed_volume(1, 1_000, 0.4);
        link
    }

    fn open_layout(layout: &Layout) -> Self {
        let elapsed = Arc::new(AtomicU64::new(0));
        let clock = elapsed.clone();
        let start = Instant::now();
        let (deck, carrier) = Deck::open_with_clock(
            "020000000001".into(),
            "Desk".into(),
            SCREEN,
            None,
            move || start + Duration::from_millis(clock.load(Ordering::Relaxed)),
        )
        .unwrap();
        let (session, incoming) = Session::over(carrier, SessionConfig::default()).unwrap();
        session.identity(WAIT).unwrap();
        xfer::put_layout(&session, layout.orientation, layout).unwrap();
        let link = Self {
            deck,
            session,
            incoming,
            elapsed,
            reference: layout_ref(&layout.to_canonical_json()),
        };
        assert_eq!(link.event()["m"], "v2.page");
        assert_eq!(link.event()["page"], "media");
        link
    }

    fn feed_controls(&self) {
        for (tile, stream, value) in [("volume", "value", 0.4), ("playing", "state", 2.0)] {
            set_live(
                &self.session,
                &LiveSet {
                    layout: &self.reference,
                    page: "media",
                    tile,
                    stream,
                    n: 1,
                    ttl_ms: 1_000,
                    value: &LiveValue::Number(value),
                },
            )
            .unwrap();
        }
    }

    fn feed_volume(&self, n: u32, ttl_ms: u32, level: f64) {
        set_live(
            &self.session,
            &LiveSet {
                layout: &self.reference,
                page: "media",
                tile: "volume",
                stream: "value",
                n,
                ttl_ms,
                value: &LiveValue::Number(level),
            },
        )
        .unwrap();
    }

    fn event(&self) -> Value {
        match self.incoming.recv_timeout(WAIT) {
            Ok(Incoming::Event(event)) => event,
            other => panic!("expected a Device event, got {other:?}"),
        }
    }

    fn assert_quiet(&self) {
        // Reading the first reply can flush the input mailbox. The next reply follows
        // any events that flush emitted through the same FIFO.
        for n in [1, 2] {
            self.session
                .request(&Request::Ping { n: Some(n) }, WAIT)
                .unwrap();
        }
        assert_eq!(self.incoming.try_recv(), Err(TryRecvError::Empty));
    }

    fn tap(&self, index: usize, x: i32, y: i32) {
        let rect = self.deck.view().tiles[index].rect;
        self.deck.pointer_down(rect.x + x, rect.y + y);
        self.deck.pointer_up(rect.x + x, rect.y + y);
    }

    fn volume_point(&self, x: i32) -> (i32, i32) {
        let rect = self.deck.view().tiles[0].rect;
        (rect.x + x, rect.y + i32::from(rect.h) - 34)
    }

    fn drag_volume_to(&self, x: i32) -> (i32, i32) {
        let (down, y) = self.volume_point(80);
        let (x, _) = self.volume_point(x);
        self.deck.pointer_down(down, y);
        self.deck.pointer_move(x, y);
        let event = self.event();
        assert_eq!(event["m"], "v2.input");
        assert_eq!(event["phase"], "move");
        assert_eq!(self.deck.view().tiles[0].pressed_part(), Some("value"));
        (x, y)
    }

    fn assert_volume_drag_reset(&self) {
        let view = self.deck.view();
        assert_eq!(view.tiles[0].pressed_part(), None);
        assert_eq!(view.tiles[0].drag_level(), None);
        let (x, y) = self.volume_point(238);
        self.deck.pointer_move(x, y);
        self.deck.pointer_up(x, y);
        self.assert_quiet();

        let (down, _) = self.volume_point(80);
        self.deck.pointer_down(down, y);
        self.deck.pointer_move(down + 10, y);
        assert_eq!(self.deck.view().tiles[0].pressed_part(), None);
        self.assert_quiet();
        self.deck.pointer_move(x, y);
        let event = self.event();
        assert_eq!(event["m"], "v2.input");
        assert_eq!(event["phase"], "move");
        assert_eq!(event["seq"], 2);
        assert_eq!(event["value"], 0.5);
        self.deck.pointer_up(x, y);
        assert_eq!(self.event()["phase"], "end");
    }
}

#[test]
fn a_bar_outside_the_first_twelve_pixels_of_the_band_keeps_the_press() {
    let link = Link::with_top_bar();
    link.deck.set_edge_swipe_offset(20);
    link.deck.pointer_down(80, 32);
    link.deck.pointer_move(100, 152);
    assert_eq!(link.event()["phase"], "move");
    assert_eq!(link.deck.view().controls, 0);
    link.deck.pointer_up(100, 152);
    assert_eq!(link.event()["phase"], "end");
}

#[test]
fn the_first_twelve_pixels_of_the_band_take_priority_over_a_bar() {
    let link = Link::with_top_bar();
    // Move the band over the track, whose capture starts 20 px from the Tile edge.
    link.deck.set_edge_swipe_offset(20);
    link.deck.pointer_down(80, 31);
    link.deck.pointer_move(100, 151);
    assert_eq!(link.deck.view().controls, 1);
    link.deck.pointer_up(100, 151);
    link.assert_quiet();
}

#[test]
fn a_stale_bar_never_hands_its_press_to_the_swipe_detector() {
    let link = Link::with_top_bar();
    link.deck.pointer_down(80, 32);
    link.deck.pointer_move(100, 62);
    assert_eq!(link.event()["phase"], "move");

    link.elapsed.store(1_000, Ordering::Relaxed);
    link.deck.pointer_move(100, 152);
    assert_eq!(link.deck.view().tiles[0].drag_level(), None);
    assert_eq!(link.deck.view().controls, 0);
    link.deck.pointer_up(100, 152);
    link.assert_quiet();
}

#[test]
fn a_bar_drag_maps_the_track_and_clamps_like_the_firmware() {
    let link = Link::open();
    link.feed_controls();
    let rect = link.deck.view().tiles[0].rect;
    let y = rect.y + i32::from(rect.h) - 34;
    link.deck.pointer_down(rect.x + 80, y);
    assert_eq!(link.deck.view().tiles[0].pressed_part(), None);
    // A contact inside slop has no effect. The track starts at 20 and spans 436 px.
    link.deck.pointer_move(rect.x + 70, y);
    assert_eq!(link.deck.view().tiles[0].pressed_part(), None);
    link.assert_quiet();
    for (ms, x, value, seq) in [
        (0, 20, 0.0, 1),
        (50, 238, 0.5, 3),
        (100, 456, 1.0, 4),
        (150, 500, 1.0, 5),
        (200, 21, 0.0023, 6),
        (250, -10, 0.0, 7),
    ] {
        if ms == 50 {
            // The pending move is replaced by the midpoint and flushed when the interval opens.
            link.deck.pointer_move(rect.x + 200, y);
            link.deck.pointer_move(rect.x + x, y);
            link.assert_quiet();
            link.elapsed.store(ms, Ordering::Relaxed);
        } else {
            link.elapsed.store(ms, Ordering::Relaxed);
            link.deck.pointer_move(rect.x + x, y);
        }
        let event = link.event();
        assert_eq!(event["m"], "v2.input");
        assert_eq!(event["page"], "media");
        assert_eq!(event["tile"], "volume");
        assert_eq!(event["stream"], "value");
        assert_eq!(event["phase"], "move");
        assert_eq!(event["seq"], seq);
        assert_eq!(event["value"], value);
        assert_eq!(link.deck.view().tiles[0].pressed_part(), Some("value"));
    }

    link.deck.pointer_up(rect.x + 238, y);
    let end = link.event();
    assert_eq!(end["m"], "v2.input");
    assert_eq!(end["phase"], "end");
    assert_eq!(end["seq"], 8);
    assert_eq!(end["value"], 0.0);
    link.assert_quiet();
}

#[test]
fn a_released_bar_holds_its_level_until_confirmation_or_timeout() {
    let link = Link::open();
    link.feed_volume(1, 4_000, 0.4);
    let (x, y) = link.drag_volume_to(238);
    link.deck.pointer_up(x, y);
    assert_eq!(link.event()["phase"], "end");
    assert_eq!(link.deck.view().tiles[0].pressed_part(), None);
    assert_eq!(link.deck.view().tiles[0].drag_level(), Some(0.5));

    link.elapsed.store(50, Ordering::Relaxed);
    link.feed_volume(2, 4_000, 0.3);
    assert_eq!(link.deck.view().tiles[0].drag_level(), Some(0.5));
    link.elapsed.store(1_000, Ordering::Relaxed);
    link.feed_volume(3, 4_000, 0.51);
    assert_eq!(link.deck.view().tiles[0].drag_level(), None);

    let (x, y) = link.drag_volume_to(20);
    link.deck.pointer_up(x, y);
    assert_eq!(link.event()["phase"], "end");
    link.elapsed.store(2_499, Ordering::Relaxed);
    assert_eq!(link.deck.view().tiles[0].drag_level(), Some(0.0));
    link.elapsed.store(2_500, Ordering::Relaxed);
    let view = link.deck.view();
    assert_eq!(view.tiles[0].drag_level(), None);
    assert_eq!(view.tiles[0].live[0].value, LiveValue::Number(0.51));
    assert!(!view.tiles[0].live[0].stale);
}

#[test]
fn canceling_the_pointer_resets_a_volume_drag_without_an_end() {
    let link = Link::open();
    link.feed_volume(1, 1_000, 0.4);
    link.drag_volume_to(238);
    link.deck.pointer_cancel();
    link.assert_volume_drag_reset();
}

#[test]
fn selecting_the_protocol_again_resets_a_volume_drag() {
    let link = Link::open();
    link.feed_volume(1, 1_000, 0.4);
    link.drag_volume_to(238);
    link.session.identity(WAIT).unwrap();
    assert_eq!(link.event()["m"], "v2.page");

    // Restore the value so the reset cannot just hide an active drag.
    link.feed_volume(1, 1_000, 0.4);
    link.assert_volume_drag_reset();
}

#[test]
fn replacing_the_layout_resets_a_volume_drag() {
    let mut link = Link::open();
    link.feed_volume(1, 1_000, 0.4);
    link.drag_volume_to(238);
    let mut layout = Layout::parse(MEDIA).unwrap();
    layout.name = "Replacement".into();
    xfer::put_layout(&link.session, layout.orientation, &layout).unwrap();
    assert_eq!(link.event()["m"], "v2.page");

    link.reference = layout_ref(&layout.to_canonical_json());
    link.feed_volume(1, 1_000, 0.4);
    link.assert_volume_drag_reset();
}

#[test]
fn a_stale_volume_value_resets_the_drag() {
    let link = Link::open();
    link.feed_volume(1, 1_000, 0.4);
    link.drag_volume_to(238);
    link.elapsed.store(1_000, Ordering::Relaxed);
    assert!(link.deck.view().tiles[0].live[0].stale);

    link.feed_volume(2, 1_000, 0.4);
    link.assert_volume_drag_reset();
}

#[test]
fn mute_and_now_playing_send_the_firmware_part_names() {
    let link = Link::open();
    link.feed_controls();
    let row = i32::from(link.deck.view().tiles[2].rect.h) - 48;
    for (step, (index, x, y, tile, part)) in [
        (0, 30, 30, "volume", "mute"),
        (2, 250, row, "playing", "previous"),
        (2, 330, row, "playing", "play_pause"),
        (2, 410, row, "playing", "next"),
    ]
    .into_iter()
    .enumerate()
    {
        let rect = link.deck.view().tiles[index].rect;
        link.deck.pointer_down(rect.x + x, rect.y + y);
        assert_eq!(link.deck.view().tiles[index].pressed_part(), Some(part));
        link.deck.pointer_up(rect.x + x, rect.y + y);
        assert_eq!(link.deck.view().tiles[index].pressed_part(), None);
        let event = link.event();
        assert_eq!(event["m"], "press");
        assert_eq!(event["page"], "media");
        assert_eq!(event["tile"], tile);
        assert_eq!(event["kind"], "widget");
        assert_eq!(event["part"], part);
        assert_eq!(event["seq"], step + 1);
    }
    link.assert_quiet();
}

#[test]
fn schema_four_styles_keep_volume_and_transport_hit_regions() {
    for (bar, playing) in [
        ("pill", "split"),
        ("rail", "poster"),
        ("fader", "pads"),
        ("steps", "text"),
    ] {
        let mut layout = Layout::parse(MEDIA).unwrap();
        layout.schema = 4;
        let Page::Grid { tiles, .. } = &mut layout.pages[0] else {
            panic!("media grid")
        };
        tiles[0].style = Some(bar.into());
        tiles[2].style = Some(playing.into());
        let link = Link::open_layout(&layout);
        link.feed_controls();
        let (x, y) = link.drag_volume_to(238);
        link.deck.pointer_up(x, y);
        let end = link.event();
        assert_eq!(end["phase"], "end");
        assert_eq!(end["value"], 0.5);

        link.tap(0, 30, 30);
        assert_eq!(link.event()["part"], "mute");
        let row = i32::from(link.deck.view().tiles[2].rect.h) - 48;
        for (x, part) in [(250, "previous"), (330, "play_pause"), (410, "next")] {
            link.tap(2, x, row);
            assert_eq!(link.event()["part"], part);
        }
    }
}

#[test]
fn a_tap_on_each_drawn_spotify_part_returns_that_part() {
    // The Media example's 2x2 Tile, then the same Tile as a 4x1 row on a 4x3 grid.
    for (style, one_row) in ["split", "poster", "pads", "text"]
        .into_iter()
        .flat_map(|style| [(style, false), (style, true)])
    {
        let mut layout = Layout::parse(MEDIA).unwrap();
        layout.schema = 4;
        let Page::Grid { rows, tiles, .. } = &mut layout.pages[0] else {
            panic!("media grid")
        };
        if one_row {
            *rows = 3;
            (
                tiles[2].row,
                tiles[2].col,
                tiles[2].row_span,
                tiles[2].col_span,
            ) = (2, 0, 1, 4);
        }
        tiles[2].style = Some(style.into());
        tiles[2].action = Action::Widget {
            source: "spotify".into(),
            field: "title".into(),
            account: String::new(),
        };
        let link = Link::open_layout(&layout);
        link.feed_controls();
        let tile = link.deck.view().tiles[2].clone();
        assert_eq!(tile.variant.as_deref(), Some("spotify"), "{style}");
        // 1024x600 draws one design pixel per screen pixel.
        let drawn = now_playing_layout_for(tile.rect.w, tile.rect.h, style, "spotify");
        let names: Vec<&str> = drawn.parts.iter().map(|(name, _)| *name).collect();
        // The 2x2 Tile and the 4x1 row both have room for shuffle and repeat. The cover and the
        // title/artist area open what's playing; the header has no pill.
        let mut expected = vec!["shuffle", "previous", "play_pause", "next", "repeat"];
        if drawn.art.is_some() {
            expected.push("open");
        }
        expected.push("open");
        assert_eq!(names, expected, "{style} one row: {one_row}");
        assert!(drawn.shuffle_repeat, "{style} one row: {one_row}");
        for (part, rect) in &drawn.parts {
            link.tap(
                2,
                rect.x + i32::from(rect.w) / 2,
                rect.y + i32::from(rect.h) / 2,
            );
            let event = link.event();
            assert_eq!(
                event["tile"], "playing",
                "{style} {part} one row: {one_row}"
            );
            assert_eq!(event["part"], *part, "{style} {part} one row: {one_row}");
        }
        // The header right of the Spotify mark, where the pill was, sends nothing now.
        let mark = drawn.mark.expect("the Spotify look draws its mark");
        link.tap(
            2,
            mark.x + i32::from(mark.w) + i32::from(mark.h) + 4,
            mark.y + i32::from(mark.h) / 2,
        );
        link.assert_quiet();
    }
}

#[test]
fn a_media_now_playing_tile_keeps_the_plain_geometry_and_no_variant() {
    let link = Link::open();
    assert_eq!(link.deck.view().tiles[2].variant, None);
}

#[test]
fn a_replaced_layout_cannot_use_the_previous_layouts_live_controls() {
    let link = Link::open();
    link.feed_controls();
    let mut layout = Layout::parse(MEDIA).unwrap();
    layout.name = "Replacement".into();
    xfer::put_layout(&link.session, layout.orientation, &layout).unwrap();
    assert_eq!(link.event()["page"], "media");
    let error = set_live(
        &link.session,
        &LiveSet {
            layout: &link.reference,
            page: "media",
            tile: "volume",
            stream: "value",
            n: 2,
            ttl_ms: 1_000,
            value: &LiveValue::Number(0.5),
        },
    )
    .unwrap_err();
    assert_eq!(error.reason().unwrap().name(), "layout");

    let rect = link.deck.view().tiles[0].rect;
    let y = rect.y + i32::from(rect.h) - 34;
    link.deck.pointer_down(rect.x + 80, y);
    link.deck.pointer_move(rect.x + 150, y);
    link.deck.pointer_up(rect.x + 150, y);
    link.tap(0, 30, 30);
    link.tap(2, 330, i32::from(link.deck.view().tiles[2].rect.h) - 48);
    link.assert_quiet();
}
