use td_core::KeyEngine;
use td_core::layout::{Action, Modifier};
use td_host::input::{FakeSink, KeyEvent::*, Mirror, Mirrored, Outcome};
use td_host::keymap::Code;

#[test]
fn firmware_wire_reports_round_trip_through_the_companion_key_mirror() {
    // key_sink_link.c: key_sink_link_next serializes the reports emitted by
    // key_engine.c: key_engine_step (CHORD, CONSUMER_TAP, and RELEASE_ALL).
    let mut engine = KeyEngine::new();
    let reports = engine
        .press(
            &Action::Key {
                sink: None,
                usage: 0x17,
                mods: vec![Modifier::Ctrl, Modifier::Shift],
            },
            100,
        )
        .into_iter()
        .chain(engine.press(
            &Action::Consumer {
                sink: None,
                usage: 0xCD,
            },
            200,
        ))
        .chain(engine.release_all(300));

    let sink = FakeSink::default();
    let mut mirror = Mirror::new(Box::new(sink.clone()));
    let mut descriptions = Vec::new();
    for (report, seq) in reports.zip(1_u32..) {
        let event = serde_json::to_value(report).unwrap();
        let parsed = Mirrored::parse(&event).expect("the key mirror accepts the event");
        assert_eq!(parsed.seq(), seq);
        descriptions.push(parsed.describe());
        assert_eq!(mirror.apply(&parsed), Outcome::Typed { gap: None });
    }

    assert_eq!(
        descriptions,
        [
            "kbd 3 [23]",
            "kbd 0 []",
            "con 205",
            "con 0",
            "kbd 0 []",
            "con 0"
        ]
    );
    let ctrl = Code::Keyboard(0xE0);
    let shift = Code::Keyboard(0xE1);
    let t = Code::Keyboard(0x17);
    let play_pause = Code::Consumer(0xCD);
    assert_eq!(
        sink.take(),
        [
            Down(ctrl),
            Down(shift),
            Down(t),
            Up(t),
            Up(shift),
            Up(ctrl),
            Down(play_pause),
            Up(play_pause),
        ]
    );
    assert_eq!(mirror.held(), (0, &[][..]));
}
