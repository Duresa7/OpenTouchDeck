use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::RecvTimeoutError,
    },
    time::{Duration, Instant},
};

use serde_json::Value;
use td_core::{
    Layout,
    live::{LiveValue, ScreenSize},
};
use td_link::{
    Incoming, IncomingReceiver, Session, SessionConfig,
    live::{LiveSet, layout_ref, set_live},
    xfer,
};
use td_virtual::Deck;

const WAIT: Duration = Duration::from_secs(2);
const QUIET: Duration = Duration::from_millis(60);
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
        let layout = Layout::parse(MEDIA).unwrap();
        xfer::put_layout(&session, layout.orientation, &layout).unwrap();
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

    fn event(&self) -> Value {
        match self.incoming.recv_timeout(WAIT) {
            Ok(Incoming::Event(event)) => event,
            other => panic!("expected a Device event, got {other:?}"),
        }
    }

    fn assert_quiet(&self) {
        assert_eq!(
            self.incoming.recv_timeout(QUIET),
            Err(RecvTimeoutError::Timeout)
        );
    }

    fn tap(&self, index: usize, x: i32, y: i32) {
        let rect = self.deck.view().tiles[index].rect;
        self.deck.pointer_down(rect.x + x, rect.y + y);
        self.deck.pointer_up(rect.x + x, rect.y + y);
    }
}

#[test]
fn a_bar_drag_maps_the_track_and_clamps_like_the_firmware() {
    let link = Link::open();
    link.feed_controls();
    let rect = link.deck.view().tiles[0].rect;
    let y = rect.y + i32::from(rect.h) - 34;
    link.deck.pointer_down(rect.x + 80, y);
    // A contact inside slop has no effect. The track starts at 20 and spans 436 px.
    link.deck.pointer_move(rect.x + 70, y);
    link.assert_quiet();
    for (ms, x, value, seq) in [
        (0, 20, 0.0, 1),
        (50, 238, 0.5, 3),
        (100, 456, 1.0, 4),
        (150, 500, 1.0, 5),
        (200, -10, 0.0, 6),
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
    }

    link.deck.pointer_up(rect.x + 238, y);
    let end = link.event();
    assert_eq!(end["m"], "v2.input");
    assert_eq!(end["phase"], "end");
    assert_eq!(end["seq"], 7);
    assert_eq!(end["value"], 0.0);
    link.assert_quiet();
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
