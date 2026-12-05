use super::*;
use crate::{EditorApprovals, screens::approval_text};
use td_companion::actions::ScriptAnswer;
use td_core::{
    Orientation,
    layout::{Action, Page as LayoutPage, Tile},
};

fn command_layout() -> Vec<u8> {
    td_core::Layout {
        schema: 1,
        name: "Approvals".into(),
        orientation: Orientation::Landscape,
        full_screen: false,
        pages: vec![LayoutPage::Grid {
            id: "main".into(),
            title: "Main".into(),
            rows: 1,
            cols: 1,
            tiles: vec![Tile {
                id: "tile1".into(),
                label: "Run".into(),
                row: 0,
                col: 0,
                row_span: 1,
                col_span: 1,
                icon: None,
                asset: None,
                render: None,
                streams: None,
                input: false,
                action: Action::Command {
                    program: "example-command".into(),
                    args: vec![],
                    cwd: String::new(),
                    shell: false,
                },
            }],
        }],
    }
    .to_canonical_json()
}

fn seed_command_layout(rig: &Rig, device: &str) {
    rig.deck(device)
        .seed_layout(Orientation::Landscape, Some(command_layout()));
}

/// Opens the editor on the first mock Device and waits until it settles.
fn open_editor(rig: &Rig) {
    rig.app.ui.set_page(Page::Layout);
    rig.app.ui.invoke_editor_shown();
    rig.until("the editor to read the Device", |r| {
        let state = r.app.ui.get_editor().state;
        state == "empty" || state == "ready"
    });
}

fn approvals(rig: &Rig) -> crate::EditorApprovals<'_> {
    rig.app.ui.global::<EditorApprovals>()
}

fn notice_text(rig: &Rig) -> String {
    approvals(rig).get_text().into()
}

fn waiting_text(device: &str) -> String {
    format!("A Tile action on {device} is waiting for approval on this PC.")
}

#[test]
fn approval_text_counts_in_words() {
    assert_eq!(
        approval_text(1, "Desk"),
        "A Tile action on Desk is waiting for approval on this PC."
    );
    assert_eq!(
        approval_text(3, "Desk"),
        "3 Tile actions on Desk are waiting for approval on this PC."
    );
}

#[test]
fn a_waiting_action_shows_the_notice_and_show_again_reopens_it() {
    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    seed_command_layout(&rig, "mock0001");
    open_editor(&rig);
    assert_eq!(rig.app.ui.get_editor().device_id, "mock0001");

    rig.deck("mock0001").emit_press("main", "tile1", "command");
    let expected = waiting_text("Mock Device mock0001");
    rig.until("the approval notice", |r| notice_text(r) == expected);
    assert!(rig.has(&expected));
    let pending = rig.handle().actions().pending();
    assert_eq!(pending.len(), 1);
    let id = pending[0].id.clone();

    rig.press("Show the approval again");
    rig.until("the approval to show again", |r| {
        r.handle().actions().shown() == vec![id.clone()]
    });

    assert!(rig.handle().actions().script(vec![ScriptAnswer::Deny]));
    rig.until("the answered approval", |r| {
        r.handle().actions().pending().is_empty()
    });
    rig.until("the notice to go", |r| notice_text(r).is_empty());
}

#[test]
fn another_devices_approval_is_not_counted() {
    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    rig.plug("mock0002", BoardKind::Device);
    seed_command_layout(&rig, "mock0001");
    seed_command_layout(&rig, "mock0002");
    open_editor(&rig);
    assert_eq!(rig.app.ui.get_editor().device_id, "mock0001");

    rig.deck("mock0002").emit_press("main", "tile1", "command");
    rig.until("the other Device's approval", |r| {
        r.handle()
            .actions()
            .pending()
            .iter()
            .any(|request| request.device.as_str() == "mock0002")
    });
    assert_eq!(notice_text(&rig), "");

    rig.deck("mock0001").emit_press("main", "tile1", "command");
    let expected = waiting_text("Mock Device mock0001");
    rig.until("only this Device's approval in the notice", |r| {
        notice_text(r) == expected
    });
    assert!(!notice_text(&rig).starts_with("2 Tile actions"));

    assert!(
        rig.handle()
            .actions()
            .script(vec![ScriptAnswer::Deny, ScriptAnswer::Deny])
    );
    rig.until("the answered approvals", |r| {
        r.handle().actions().pending().is_empty()
    });
}
