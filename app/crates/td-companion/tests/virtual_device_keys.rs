mod virtual_support;

use serde_json::json;
use std::{sync::Arc, time::Duration};
use td_companion::{
    actions::{Answer, ScriptAnswer},
    companion::{Change, Companion, Config},
    devices::{DeviceId, DeviceKeyMirror},
    jobs::JobState,
};
use td_core::{ModState, Orientation, settings::VirtualDisplay};
use td_host::{
    KeyEvent::{Down, Up},
    keymap::Code::Keyboard,
};
use td_virtual::Deck;
use tokio::sync::broadcast;

const WAIT: Duration = Duration::from_secs(5);

fn tap(deck: &Deck, index: usize) {
    let rect = deck.view().tiles[index].rect;
    deck.pointer_down(rect.x + 1, rect.y + 1);
    deck.pointer_up(rect.x + 1, rect.y + 1);
}

async fn next_mirror_report(
    changes: &mut broadcast::Receiver<Change>,
    id: &DeviceId,
) -> DeviceKeyMirror {
    loop {
        if let Change::DeviceKeyMirror(report) = changes.recv().await.unwrap()
            && report.device == *id
        {
            return report;
        }
    }
}

async fn expect_mirror_reports(
    changes: &mut broadcast::Receiver<Change>,
    id: &DeviceId,
    seq: u32,
    outcome: &str,
    gap: Option<[u32; 2]>,
) {
    tokio::time::timeout(WAIT, async {
        for (seq, gap) in [(seq, gap), (seq + 1, None)] {
            let report = next_mirror_report(changes, id).await;
            assert_eq!(report.seq, seq);
            assert_eq!(report.outcome, outcome);
            assert_eq!(report.gap, gap);
            assert!(report.errors.is_empty());
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn virtual_key_tile_types_except_during_approval_and_restarts_on_reconnect() {
    let data = tempfile::tempdir().unwrap();
    let mut config = Config::mock(data.path().into());
    config.monitors = Arc::new(virtual_support::primary(1280, 720));
    let sink = config.devices.mock.as_ref().unwrap().1.clone();
    let companion = Companion::start(config).await.unwrap();
    let handle = companion.handle();
    let service = handle.virtual_devices();
    let config = service.add("Desk", VirtualDisplay::Primary).unwrap();
    let id = DeviceId::parse(&config.id).unwrap();
    let display = virtual_support::target(service).await;
    let deck = service.display_ready(&display).unwrap();
    assert!(handle.devices().get(&id).unwrap().key_mirror.enabled);

    let layout = json!({
        "schema":2,"orientation":"landscape","name":"Desk",
        "pages":[{"id":"desk","title":"Desk","kind":"grid","rows":1,"cols":3,"tiles":[
            {"id":"chord","label":"Ctrl+Shift+T","row":0,"col":0,"rowSpan":1,"colSpan":1,"icon":null,
             "action":{"type":"key","usage":23,"mods":["ctrl","shift"]}},
            {"id":"launch","label":"Launch","row":0,"col":1,"rowSpan":1,"colSpan":1,"icon":null,
             "action":{"type":"launch","path":"fixture.exe","args":[],"cwd":""}},
            {"id":"shift","label":"Shift","row":0,"col":2,"rowSpan":1,"colSpan":1,"icon":null,
             "action":{"type":"mod","mod":"shift"}}
        ]}]
    });
    let mut changes = handle.observe();
    let job = handle
        .layout_operations()
        .push(
            config.id.clone(),
            Orientation::Landscape,
            serde_json::to_vec(&layout).unwrap(),
            None,
        )
        .await
        .unwrap();
    tokio::time::timeout(WAIT, async {
        loop {
            if let Change::JobUpdated(update) = changes.recv().await.unwrap()
                && update.0.id == job.id
                && update.0.state.finished()
            {
                assert_eq!(update.0.state, JobState::Succeeded, "{:?}", update.0);
                break;
            }
        }
    })
    .await
    .unwrap();

    let chord = [
        Down(Keyboard(0xE0)),
        Down(Keyboard(0xE1)),
        Down(Keyboard(0x17)),
        Up(Keyboard(0x17)),
        Up(Keyboard(0xE1)),
        Up(Keyboard(0xE0)),
    ];
    tap(&deck, 0);
    expect_mirror_reports(&mut changes, &id, 1, "typed", None).await;
    assert_eq!(sink.take(), chord);

    tap(&deck, 1);
    let approval = tokio::time::timeout(WAIT, async {
        loop {
            if let Change::ApprovalRequested(approval) = changes.recv().await.unwrap()
                && approval.device == id
            {
                assert_eq!(approval.tile, "launch");
                break approval.id;
            }
        }
    })
    .await
    .unwrap();
    let (next, missing, partial) = tokio::time::timeout(WAIT, async {
        loop {
            tap(&deck, 0);
            let down = next_mirror_report(&mut changes, &id).await;
            let up = next_mirror_report(&mut changes, &id).await;
            assert_eq!(up.seq, down.seq + 1);
            assert_eq!(down.gap, None);
            assert!(down.errors.is_empty() && up.errors.is_empty());
            if down.outcome == "suppressed" {
                assert_eq!(up.outcome, "suppressed");
                break (up.seq + 1, [down.seq, up.seq], false);
            }
            if up.outcome == "suppressed" {
                break (up.seq + 1, [up.seq, up.seq], true);
            }
            assert_eq!(down.outcome, "typed");
            assert_eq!(up.outcome, "typed");
            assert_eq!(sink.take(), chord);
        }
    })
    .await
    .unwrap();
    assert_eq!(sink.take().is_empty(), !partial);

    assert!(handle.actions().script(vec![ScriptAnswer::Deny]));
    tokio::time::timeout(WAIT, async {
        loop {
            if let Change::ApprovalResolved(resolved) = changes.recv().await.unwrap()
                && resolved.id == approval
            {
                assert_eq!(resolved.answer, Answer::Deny);
                break;
            }
        }
    })
    .await
    .unwrap();
    tap(&deck, 0);
    expect_mirror_reports(&mut changes, &id, next, "typed", Some(missing)).await;
    let typed = sink.take();
    if partial {
        assert!(typed.ends_with(&chord[..]), "{typed:?}");
    } else {
        assert_eq!(typed, chord);
    }

    tap(&deck, 2);
    assert_eq!(deck.view().modifiers[1], ModState::OneShot);
    service.display_lost(&display).unwrap();
    let deck = service.display_ready(&display).unwrap();
    assert_eq!(deck.view().modifiers, [ModState::Off; 4]);
    tap(&deck, 0);
    expect_mirror_reports(&mut changes, &id, 1, "typed", None).await;
    assert_eq!(sink.take(), chord);
    companion.shutdown().await;
    assert!(sink.take().is_empty());
}
