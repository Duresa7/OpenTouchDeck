use serde_json::{Value, json};
use td_core::layout::{Action, ActionSink, Modifier};
use td_core::{KeyEngine, KeyReport, ModState};

fn key(usage: u8, mods: Vec<Modifier>) -> Action {
    Action::Key {
        sink: Some(ActionSink::Link),
        usage,
        mods,
    }
}

fn modifier(modifier: Modifier) -> Action {
    Action::Mod { modifier }
}

fn wire(reports: Vec<KeyReport>) -> Vec<Value> {
    reports.into_iter().map(|r| json!(r)).collect()
}

fn keyboard(seq: u32, t: u32, mods: u8, keys: &[u8]) -> Value {
    json!({"m": "key.report", "seq": seq, "t": t, "type": "kbd", "mods": mods, "keys": keys})
}

fn consumer(seq: u32, t: u32, usage: u16) -> Value {
    json!({"m": "key.report", "seq": seq, "t": t, "type": "con", "usage": usage})
}

#[test]
fn ctrl_shift_t_presses_the_chord_then_releases_everything() {
    // ui_tile_keys.c: click_key; key_engine.c: key_engine_step (KEY_EV_CHORD).
    let mut engine = KeyEngine::new();
    let reports = engine.press(&key(0x17, vec![Modifier::Ctrl, Modifier::Shift]), 100);
    assert_eq!(
        wire(reports),
        [keyboard(1, 100, 3, &[0x17]), keyboard(2, 100, 0, &[])]
    );
    assert_eq!(engine.mod_state(Modifier::Ctrl), ModState::Off);
    assert_eq!(engine.mod_state(Modifier::Shift), ModState::Off);
}

#[test]
fn one_shot_shift_combines_with_a_chord_and_is_released_after_one_key() {
    // key_engine.c: tap_mod and key_engine_step (KEY_EV_CHORD and KEY_EV_KEY_TAP).
    let mut engine = KeyEngine::new();
    assert!(engine.press(&modifier(Modifier::Shift), 100).is_empty());
    assert_eq!(engine.mod_state(Modifier::Shift), ModState::OneShot);
    assert_eq!(
        wire(engine.press(&key(0x04, vec![Modifier::Alt]), 500)),
        [keyboard(1, 500, 6, &[0x04]), keyboard(2, 500, 0, &[])]
    );
    assert_eq!(engine.mod_state(Modifier::Shift), ModState::Off);
    assert_eq!(
        wire(engine.press(&key(0x05, vec![]), 600)),
        [keyboard(3, 600, 0, &[0x05]), keyboard(4, 600, 0, &[])]
    );
}

#[test]
fn locked_ctrl_applies_to_two_taps_and_a_third_modifier_tap_unlocks_it() {
    // key_engine.c: tap_mod locks at the 300 ms boundary and unlocks on the next tap.
    // key_engine.c: key_engine_step releases the keyboard after each tap.
    let mut engine = KeyEngine::new();
    let ctrl = modifier(Modifier::Ctrl);
    assert!(engine.press(&ctrl, 100).is_empty());
    assert!(engine.press(&ctrl, 400).is_empty());
    assert_eq!(engine.mod_state(Modifier::Ctrl), ModState::Locked);
    assert_eq!(
        wire(engine.press(&key(0x04, vec![]), 700)),
        [keyboard(1, 700, 1, &[0x04]), keyboard(2, 700, 0, &[])]
    );
    assert_eq!(
        wire(engine.press(&key(0x05, vec![]), 800)),
        [keyboard(3, 800, 1, &[0x05]), keyboard(4, 800, 0, &[])]
    );
    assert_eq!(engine.mod_state(Modifier::Ctrl), ModState::Locked);
    assert!(engine.press(&ctrl, 900).is_empty());
    assert_eq!(engine.mod_state(Modifier::Ctrl), ModState::Off);
    assert_eq!(
        wire(engine.press(&key(0x06, vec![]), 1000)),
        [keyboard(5, 1000, 0, &[0x06]), keyboard(6, 1000, 0, &[])]
    );
}

#[test]
fn late_second_tap_turns_off_and_double_tap_works_across_timer_wrap() {
    // key_engine.c: tap_mod compares elapsed uint32_t milliseconds.
    let mut engine = KeyEngine::new();
    let win = modifier(Modifier::Win);
    engine.press(&win, 0);
    engine.press(&win, 301);
    assert_eq!(engine.mod_state(Modifier::Win), ModState::Off);
    engine.press(&win, u32::MAX - 249);
    engine.press(&win, 50);
    assert_eq!(engine.mod_state(Modifier::Win), ModState::Locked);
}

#[test]
fn play_pause_emits_a_consumer_release_and_preserves_one_shot() {
    // ui_tile_keys.c: click_consumer; key_engine.c: key_engine_step (KEY_EV_CONSUMER_TAP).
    let mut engine = KeyEngine::new();
    engine.press(&modifier(Modifier::Shift), 100);
    let play_pause = Action::Consumer {
        sink: None,
        usage: 0xCD,
    };
    assert_eq!(
        wire(engine.press(&play_pause, 120)),
        [consumer(1, 120, 0xCD), consumer(2, 120, 0)]
    );
    assert_eq!(engine.mod_state(Modifier::Shift), ModState::OneShot);
}

#[test]
fn other_sinks_and_zero_usages_leave_link_modifier_state_and_sequence_alone() {
    // ui_pages.c: ui_tile_click dispatches Bluetooth separately.
    // key_engine.c: key_engine_step ignores zero usages.
    let mut engine = KeyEngine::new();
    engine.press(&modifier(Modifier::Shift), 100);
    for ignored in [
        Action::Key {
            sink: Some(ActionSink::Bluetooth),
            usage: 0x04,
            mods: vec![Modifier::Ctrl],
        },
        Action::Consumer {
            sink: Some(ActionSink::Bluetooth),
            usage: 0xCD,
        },
        key(0, vec![]),
        Action::Consumer {
            sink: Some(ActionSink::Link),
            usage: 0,
        },
        Action::None,
    ] {
        assert!(engine.press(&ignored, 110).is_empty());
        assert_eq!(engine.mod_state(Modifier::Shift), ModState::OneShot);
    }
    let default_sink_key = Action::Key {
        sink: None,
        usage: 0x04,
        mods: vec![],
    };
    assert_eq!(
        wire(engine.press(&default_sink_key, 120)),
        [keyboard(1, 120, 2, &[0x04]), keyboard(2, 120, 0, &[])]
    );
}

#[test]
fn releases_preserve_modifiers_page_changes_clear_one_shots_and_idle_clears_all() {
    // key_engine.c: key_engine_step (KEY_EV_RELEASE_ALL). ui_tile_keys.c:
    // ui_tile_keys_page_changed clears one-shots. power.c: run clears every modifier.
    let mut engine = KeyEngine::new();
    let ctrl = modifier(Modifier::Ctrl);
    engine.press(&ctrl, 100);
    engine.press(&ctrl, 200);
    engine.press(&modifier(Modifier::Shift), 300);
    assert_eq!(
        wire(engine.release_all(400)),
        [keyboard(1, 400, 0, &[]), consumer(2, 400, 0)]
    );
    assert_eq!(engine.mod_state(Modifier::Shift), ModState::OneShot);
    assert_eq!(engine.mod_state(Modifier::Ctrl), ModState::Locked);
    engine.clear_one_shot();
    assert_eq!(engine.mod_state(Modifier::Shift), ModState::Off);
    assert_eq!(engine.mod_state(Modifier::Ctrl), ModState::Locked);
    engine.clear_modifiers();
    assert_eq!(engine.mod_state(Modifier::Ctrl), ModState::Off);
}
