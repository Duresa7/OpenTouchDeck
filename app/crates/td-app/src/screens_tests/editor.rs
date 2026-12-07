use super::*;
use crate::screens::{MAX_PAGES, drop_target, failure_text, map, problem_text};
use std::sync::Arc;
use td_companion::{
    checkpoints::Checkpoint,
    editor::{
        Command, CommandKind, ConflictView, EditorError, EditorView, Failure, LayoutView, Notice,
        OpenState, Outcome, PageView, Rejected, SaveState, SessionError, TileView,
    },
    layouts::PushProgress,
};
use td_core::{
    Orientation,
    editing::{Edit, EditError, Problem},
    layout::{Action, ActionSink, Modifier, Tile},
    live::{ScreenSize, cell_rect},
};

const SCREEN: ScreenSize = ScreenSize { w: 1024, h: 600 };

fn tile(id: &str, label: &str, row: u8, col: u8, row_span: u8, col_span: u8) -> TileView {
    TileView {
        tile: Tile {
            id: id.into(),
            label: label.into(),
            row,
            col,
            row_span,
            col_span,
            icon: None,
            asset: None,
            render: None,
            streams: None,
            unit: None,
            warn: None,
            style: None,
            input: false,
            action: Action::None,
        },
        problems: Vec::new(),
        gif: None,
        gif_fit: Default::default(),
    }
}

fn grid(id: &str, title: &str, tiles: Vec<TileView>) -> PageView {
    PageView {
        id: id.into(),
        title: title.into(),
        usage: false,
        rows: 3,
        cols: 4,
        tiles,
    }
}

fn view(pages: Vec<PageView>) -> EditorView {
    EditorView {
        open: OpenState::Ready,
        device: "mock0001".into(),
        device_name: "Desk".into(),
        orientation: Orientation::Landscape,
        save_state: SaveState::Unsent,
        page: pages.first().map(|p| p.id.clone()),
        layout: Some(LayoutView {
            name: "Mine".into(),
            full_screen: false,
            pages,
        }),
        tile: None,
        conflict: None,
        add_target: None,
        push_progress: None,
        offers_gif: false,
        control_layout: Default::default(),
        outcome: None,
    }
}

fn failed(command: CommandKind, error: SessionError, copy: &str) -> Outcome {
    Outcome {
        number: 1,
        command,
        result: Err(Failure {
            notice: Notice {
                text: copy.into(),
                detail: String::new(),
            },
            error: Arc::new(error),
        }),
    }
}

fn too_long(tile: &str) -> Rejected {
    Rejected {
        edit: Edit::Label {
            tile: tile.into(),
            label: "Seventeen letters".into(),
        },
        reason: EditError::Invalid(vec![Problem {
            rule: "label.too-long".into(),
            path: "/pages/0/tiles/0/label".into(),
            message: "label is longer than 16 characters".into(),
        }]),
    }
}

#[test]
fn a_view_maps_to_the_filmstrip_canvas_and_header() {
    let mut spotify = tile("spotify", "Spotify", 0, 1, 1, 2);
    spotify.problems.push(too_long("spotify"));
    let mut usage = grid("usage", "Usage", Vec::new());
    usage.usage = true;
    let mut shown = view(vec![
        grid("main", "Main", vec![tile("mute", "Mute", 0, 0, 1, 1)]),
        grid("media", "Media", vec![spotify]),
        usage,
    ]);
    shown.page = Some("media".into());
    shown.tile = Some("spotify".into());
    shown.save_state = SaveState::Sending;
    shown.push_progress = Some(PushProgress {
        assets_sent: 1,
        assets_total: 2,
        bytes_sent: 250,
        bytes_total: 1000,
    });

    let mapped = map(&shown, SCREEN, "Desk", false);
    let state = &mapped.state;
    assert_eq!(state.state, "ready");
    assert_eq!(state.device_name, "Desk");
    assert!((state.aspect - 1024.0 / 600.0).abs() < 1e-6);
    assert_eq!(state.save_state, "Sending…");
    assert!(state.sending);
    assert_eq!((state.progress, state.progress_text.as_str()), (25, "25%"));
    assert_eq!((state.page_index, state.page_count), (1, 3));
    assert_eq!(state.page_title, "Media");
    assert!(state.tile_selected);
    assert_eq!((state.selected_row, state.selected_col), (0, 1));
    assert_eq!(state.canvas_description, "Media, 3 rows by 4 columns");
    assert!(state.can_add_page && state.can_remove_page);
    assert_eq!(state.notice, "");
    // The title band and pager, as the Firmware draws them.
    assert!((state.title_h - 56.0 / 600.0).abs() < 1e-6);
    assert!((state.pager_y - (1.0 - 36.0 / 600.0)).abs() < 1e-6);

    let labels: Vec<_> = mapped.pages.iter().map(|p| p.label.to_string()).collect();
    assert_eq!(
        labels,
        [
            "Page 1 of 3, Main",
            "Page 2 of 3, Media, needs a fix, current",
            "Page 3 of 3, Usage, Usage",
        ]
    );
    assert!(mapped.pages[2].usage);
    assert!(mapped.pages[1].problem && mapped.pages[1].current);

    // Thumbnails draw every Page's Tiles; the canvas only the current Page's.
    assert_eq!(mapped.thumbs.len(), 2);
    assert_eq!(mapped.thumbs[1].page, 1);
    assert!(mapped.thumbs[1].problem);
    assert_eq!(mapped.tiles.len(), 1);
    let canvas = &mapped.tiles[0];
    assert_eq!(canvas.name, "Spotify, row 1, column 2, 1 by 2");
    assert_eq!(canvas.problem, "Tile labels can be up to 16 characters.");
    assert!(canvas.selected);
    let rect = cell_rect(SCREEN, false, [3, 4], [0, 1, 1, 2]).unwrap();
    assert!((canvas.x - rect.x as f32 / 1024.0).abs() < 1e-6);
    assert!((canvas.w - f32::from(rect.w) / 1024.0).abs() < 1e-6);
    assert!((canvas.y - rect.y as f32 / 600.0).abs() < 1e-6);

    // Twelve cells; the two under the Tile aren't empty.
    assert_eq!(mapped.cells.len(), 12);
    let empty: Vec<_> = mapped
        .cells
        .iter()
        .filter(|c| !c.empty)
        .map(|c| (c.row, c.col))
        .collect();
    assert_eq!(empty, [(0, 1), (0, 2)]);
    assert_eq!(mapped.cells[0].name, "Add Tile, row 1, column 1");
}

#[test]
fn save_states_conflicts_and_failures_read_as_words() {
    let mut shown = view(vec![grid("main", "Main", Vec::new())]);
    // Each state has its own mark for when the bar is short of room: a check only once Sent.
    for (save, text, caution, mark) in [
        (SaveState::None, "", false, ""),
        (SaveState::Saved, "Sent", false, "check"),
        (SaveState::Unsent, "", false, ""),
        (SaveState::Sending, "Sending…", false, "ring"),
        (SaveState::Unconfirmed, "Couldn't confirm", true, ""),
    ] {
        shown.save_state = save;
        let state = map(&shown, SCREEN, "Desk", false).state;
        assert_eq!(state.save_state, text);
        assert_eq!(state.save_caution, caution);
        assert_eq!(state.save_mark, mark, "{text}");
        assert_eq!(state.progress, -1);
    }

    shown.conflict = Some(ConflictView {
        name: "Elsewhere".into(),
    });
    let state = map(&shown, SCREEN, "desk", false).state;
    assert!(state.conflict);
    assert_eq!(state.conflict_title, "Desk has \u{201c}Elsewhere\u{201d}");

    // People never see the error enum's own text.
    shown.conflict = None;
    shown.outcome = Some(failed(
        CommandKind::Send,
        SessionError::Editor(EditorError::Rejected),
        "unresolved rejected fields",
    ));
    let state = map(&shown, SCREEN, "Desk", false).state;
    assert_eq!(
        state.notice,
        "Fix the Tiles marked with a caution sign, then send again."
    );
    assert_eq!(state.notice_detail, "unresolved rejected fields");

    shown.outcome = Some(failed(
        CommandKind::Edit,
        SessionError::Editor(EditorError::Edit(EditError::NoSpace)),
        "NoSpace",
    ));
    assert_eq!(
        map(&shown, SCREEN, "Desk", false).state.notice,
        "There's no room for that on this Page. Nothing changed."
    );
    // A transfer that failed keeps the Session's Device copy.
    let transfer = failed(
        CommandKind::Send,
        SessionError::Send("Companion stopped".into()),
        "Couldn't send to Desk. Check that it's plugged in, then retry.",
    );
    let failure = transfer.result.clone().unwrap_err();
    assert_eq!(
        failure_text(&failure, CommandKind::Send, "Desk"),
        "Couldn't send to Desk. Check that it's plugged in, then retry."
    );
    assert_eq!(
        problem_text(&too_long("t")),
        "Tile labels can be up to 16 characters."
    );
}

#[test]
fn a_view_without_a_layout_says_why() {
    let mut shown = view(Vec::new());
    shown.layout = None;
    shown.page = None;
    assert_eq!(map(&shown, SCREEN, "desk", true).state.state, "reading");
    shown.outcome = Some(failed(
        CommandKind::Load,
        SessionError::Layout(td_companion::layouts::LayoutError::NotFound),
        "",
    ));
    let state = map(&shown, SCREEN, "desk", false).state;
    assert_eq!(state.state, "empty");
    assert_eq!(state.message, "Desk has no Layout yet.");
    shown.outcome = Some(failed(
        CommandKind::Load,
        SessionError::Send("Companion stopped".into()),
        "",
    ));
    let state = map(&shown, SCREEN, "desk", false).state;
    assert_eq!(state.state, "unreadable");
    assert_eq!(state.message, "Couldn't read the Layout from desk.");
    // The raw error stays under Details, out of the body text.
    assert!(
        !state.detail.contains("Companion stopped"),
        "{}",
        state.detail
    );
    assert!(state.notice_detail.contains("Companion stopped"));
    shown.open = OpenState::Opening;
    assert_eq!(map(&shown, SCREEN, "desk", false).state.state, "opening");
}

#[test]
fn a_drag_lands_on_free_cells_inside_the_grid() {
    let mut shown = view(vec![grid(
        "main",
        "Main",
        vec![tile("a", "A", 0, 0, 1, 1), tile("b", "B", 0, 2, 1, 1)],
    )]);
    shown.tile = Some("a".into());
    let centre = |row: u8, col: u8| {
        let r = cell_rect(SCREEN, false, [3, 4], [row, col, 1, 1]).unwrap();
        (
            (r.x as f32 + f32::from(r.w) / 2.0) / 1024.0,
            (r.y as f32 + f32::from(r.h) / 2.0) / 600.0,
        )
    };
    let free = drop_target(&shown, SCREEN, "a", centre(0, 0), centre(2, 1), false);
    assert!(free.ok);
    assert_eq!(
        (free.row, free.col, free.row_span, free.col_span),
        (2, 1, 1, 1)
    );
    let taken = drop_target(&shown, SCREEN, "a", centre(0, 0), centre(0, 2), false);
    assert!(!taken.ok, "B is there");
    // The corner handle reaches B's column, so that span doesn't fit; one short of it does.
    assert!(!drop_target(&shown, SCREEN, "a", centre(0, 0), centre(1, 2), true).ok);
    let wide = drop_target(&shown, SCREEN, "a", centre(0, 0), centre(1, 1), true);
    assert!(wide.ok);
    assert_eq!((wide.row_span, wide.col_span), (2, 2));
    // Off the screen's grid.
    assert!(!drop_target(&shown, SCREEN, "a", centre(0, 0), (0.99, 0.99), false).ok);
}

/// Opens the editor on the first mock Device and waits until it settles.
fn open_editor(rig: &Rig) {
    rig.go(Page::Layout, "");
    rig.app.ui.invoke_editor_shown();
    rig.until("the editor to read the Device", |r| {
        let state = r.app.ui.get_editor().state;
        state == "empty" || state == "ready"
    });
}

/// A blank Layout: one 3 × 4 Page.
fn start_blank(rig: &Rig) {
    open_editor(rig);
    rig.press("Start blank");
    rig.until("the blank Layout", |r| {
        r.app.ui.get_editor().state == "ready"
    });
}

fn worker(rig: &Rig) -> td_companion::editor::Worker {
    rig.screens.editor_workers().pop().expect("an editor")
}

fn tiles(rig: &Rig) -> Vec<crate::CanvasTile> {
    use slint::Model;
    rig.app.ui.get_editor_tiles().iter().collect()
}

#[test]
fn the_editor_opens_on_the_last_device_edited() {
    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    rig.plug("mock0002", BoardKind::Device);
    open_editor(&rig);
    assert_eq!(rig.app.ui.get_editor().device_id, "mock0001");

    rig.one("Device", AccessibleRole::Button)
        .invoke_accessible_default_action();
    rig.until("the Device menu", |r| r.has("Mock Device mock0002"));
    rig.one("Mock Device mock0002", AccessibleRole::Button)
        .invoke_accessible_default_action();
    rig.until("the second Device", |r| {
        let state = r.app.ui.get_editor();
        state.device_id == "mock0002" && state.state == "empty"
    });
    let path = rig.dir.path().join("data");
    rig.until("the choice to be saved", |_| {
        Prefs::load(&path).value.editor_device.as_deref() == Some("mock0002")
    });
}

#[test]
fn add_page_is_disabled_at_eight_pages() {
    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    for pages in 2..=MAX_PAGES {
        rig.press("Add Page");
        rig.until("the new Page", |r| {
            r.app.ui.get_editor().page_count == pages as i32
        });
    }
    let add = rig.one("Add Page", AccessibleRole::Button);
    assert_eq!(add.accessible_enabled(), Some(false));
    assert_eq!(
        add.accessible_description().unwrap(),
        "A Layout holds up to 8 Pages."
    );
    // Adding selects the new Page, so the eighth is current.
    assert_eq!(rig.app.ui.get_editor().page_index, 7);
    add.invoke_accessible_default_action();
    settle(&rig.app);
    std::thread::sleep(Duration::from_millis(100));
    rig.until("no ninth Page", |r| r.app.ui.get_editor().page_count == 8);

    // Remove Page frees a slot.
    rig.one("More for Page 8", AccessibleRole::Button)
        .invoke_accessible_default_action();
    rig.until("the entry menu", |r| r.has("Remove Page"));
    rig.press("Remove Page");
    rig.until("seven Pages", |r| r.app.ui.get_editor().page_count == 7);
    assert_eq!(
        rig.one("Add Page", AccessibleRole::Button)
            .accessible_enabled(),
        Some(true)
    );
}

#[test]
fn the_fold_preference_is_kept_across_restarts() {
    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    rig.one("Pages", AccessibleRole::List);
    rig.press("Hide Pages");
    rig.until("the filmstrip to fold", |r| !r.has("Pages"));
    let data = rig.dir.path().join("data");
    rig.until("the choice to be saved", |_| {
        Prefs::load(&data).value.filmstrip_folded
    });

    // A new window over the same data folder opens folded.
    let again = App::new(Options {
        data_dir: data.clone(),
        config: td_core::app_dirs::Dirs {
            config: rig.dir.path().join("config"),
        },
        close_to_tray: false,
    })
    .unwrap();
    assert!(again.state.filmstrip_folded());

    rig.press("Show Pages");
    rig.until("the filmstrip", |r| r.has("Pages"));
    rig.until("the choice to be saved", |_| {
        !Prefs::load(&data).value.filmstrip_folded
    });
}

#[test]
fn tiles_select_move_resize_and_go_with_the_keyboard() {
    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    rig.one("Add Tile, row 1, column 1", AccessibleRole::Button)
        .invoke_accessible_default_action();
    rig.until("the picker", |r| r.has("Add Tile picker"));
    rig.press("Press a key");
    rig.until("the new Tile, selected", |r| {
        r.app.ui.get_editor().tile_selected
    });
    // Its page opened in the picker; Done closes it and leaves the Tile selected.
    rig.until("the key's page", |r| r.has("Done"));
    rig.press("Done");
    let name = "Tile, row 1, column 1, 1 by 1";
    // A click selects it and puts the keyboard on the canvas.
    rig.one(name, AccessibleRole::Button)
        .mock_single_click(slint::platform::PointerEventButton::Left);
    let key = |key: Key, shift: bool| {
        let window = rig.app.ui.window();
        if shift {
            window.dispatch_event(WindowEvent::KeyPressed {
                text: Key::Shift.into(),
            });
        }
        window.dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        window.dispatch_event(WindowEvent::KeyReleased { text: key.into() });
        if shift {
            window.dispatch_event(WindowEvent::KeyReleased {
                text: Key::Shift.into(),
            });
        }
    };
    key(Key::RightArrow, false);
    rig.until("the move", |r| r.has("Tile, row 1, column 2, 1 by 1"));
    key(Key::DownArrow, true);
    rig.until("the resize", |r| r.has("Tile, row 1, column 2, 2 by 1"));
    // At the grid's edge an arrow does nothing.
    key(Key::UpArrow, false);
    settle(&rig.app);
    rig.until("still in row 1", |r| r.has("Tile, row 1, column 2, 2 by 1"));
    key(Key::Escape, false);
    rig.until("Page mode", |r| !r.app.ui.get_editor().tile_selected);
    rig.one("Tile, row 1, column 2, 2 by 1", AccessibleRole::Button)
        .mock_single_click(slint::platform::PointerEventButton::Left);
    rig.until("Tile mode", |r| r.app.ui.get_editor().tile_selected);
    key(Key::UpArrow, true);
    rig.until("the shrink", |r| r.has("Tile, row 1, column 2, 1 by 1"));

    // A drag moves it to the free cell it's dropped on.
    let tile = rig.one("Tile, row 1, column 2, 1 by 1", AccessibleRole::Button);
    let target = rig.one("Add Tile, row 3, column 4", AccessibleRole::Button);
    let corner = target.absolute_position();
    let size = target.size();
    tile.mock_drag(
        slint::LogicalPosition::new(corner.x + size.width / 2.0, corner.y + size.height / 2.0),
        slint::platform::PointerEventButton::Left,
    );
    rig.until("the drop", |r| r.has("Tile, row 3, column 4, 1 by 1"));

    // Delete removes the selected Tile.
    let tile = rig.one(&tiles(&rig)[0].name, AccessibleRole::Button);
    tile.mock_single_click(slint::platform::PointerEventButton::Left);
    rig.until("Tile mode", |r| r.app.ui.get_editor().tile_selected);
    key(Key::Delete, false);
    rig.until("no Tiles", |r| tiles(r).is_empty());
}

#[test]
fn send_shows_the_save_state_and_a_refused_label_blocks_it() {
    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    // Changes not yet sent say nothing.
    assert_eq!(rig.app.ui.get_editor().save_state, "");
    assert!(!rig.has("Unsent changes"));
    rig.press("Send to Device");
    rig.until("Sent", |r| r.app.ui.get_editor().save_state == "Sent");
    // The button says Sent for a moment, then Send again.
    let send_says = |r: &Rig, words: &str| {
        r.one("Send to Device", AccessibleRole::Button)
            .accessible_description()
            .as_deref()
            == Some(words)
    };
    // The label swaps after a short fade; mock time drives the button's timers.
    rig.until("the button to say Sent", |r| {
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(100));
        send_says(r, "Sent to Mock Device mock0001")
    });
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(1700));
    rig.until("the button to say Send again", |r| {
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(100));
        !send_says(r, "Sent to Mock Device mock0001")
    });
    assert!(
        rig.deck("mock0001")
            .layout(Orientation::Landscape)
            .is_some()
    );

    rig.one("Add Tile, row 2, column 2", AccessibleRole::Button)
        .invoke_accessible_default_action();
    rig.until("the picker", |r| r.has("Add Tile picker"));
    rig.press("Press a key");
    rig.until("the Tile", |r| tiles(r).len() == 1);
    let id = tiles(&rig)[0].id.to_string();
    // The Label field arrives with the toolbar; the Worker takes the same command.
    worker(&rig).dispatch(Command::Edit(Edit::Label {
        tile: id,
        label: "Seventeen letters".into(),
    }));
    rig.until("the caution mark", |r| {
        tiles(r)[0].problem == "Tile labels can be up to 16 characters."
    });
    rig.app.ui.invoke_editor_clear_selection();
    rig.until("Page mode", |r| !r.app.ui.get_editor().tile_selected);
    rig.press("Send to Device");
    rig.until("the refusal", |r| !r.app.ui.get_editor().notice.is_empty());
    let state = rig.app.ui.get_editor();
    assert_eq!(
        state.notice,
        "Fix the Tiles marked with a caution sign, then send again."
    );
    assert!(state.tile_selected, "Send selects the first problem Tile");
    assert_eq!(state.save_state, "");
    let tile = rig.one(
        "Seventeen letters, row 2, column 2, 1 by 1",
        AccessibleRole::Button,
    );
    assert_eq!(
        tile.accessible_description().unwrap(),
        "Tile labels can be up to 16 characters."
    );
    rig.one(
        "Page 1 of 1, Page 1, needs a fix, current",
        AccessibleRole::ListItem,
    );
}

fn elsewhere() -> Vec<u8> {
    td_core::Layout {
        schema: 1,
        name: "Elsewhere".into(),
        orientation: Orientation::Landscape,
        full_screen: false,
        pages: vec![td_core::layout::Page::Grid {
            id: "page1".into(),
            title: "Other".into(),
            rows: 2,
            cols: 2,
            tiles: vec![],
        }],
    }
    .to_canonical_json()
}

#[test]
fn keep_mine_after_a_refused_send_sends_again_and_replace_takes_the_device_layout() {
    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    rig.press("Send to Device");
    rig.until("Sent", |r| r.app.ui.get_editor().save_state == "Sent");

    // Someone else writes the Device; the next send is refused and asks which stays.
    rig.deck("mock0001")
        .seed_layout(Orientation::Landscape, Some(elsewhere()));
    rig.one("Add Tile, row 1, column 1", AccessibleRole::Button)
        .invoke_accessible_default_action();
    rig.until("the picker", |r| r.has("Add Tile picker"));
    rig.press("Press a key");
    rig.until("the Tile", |r| tiles(r).len() == 1);
    rig.press("Send to Device");
    let title = "Mock Device mock0001 has \u{201c}Elsewhere\u{201d}";
    rig.until("the conflict dialog", |r| r.has(title));
    rig.one(title, AccessibleRole::Groupbox);
    rig.press("Keep mine");
    rig.until("the second send", |r| {
        let state = r.app.ui.get_editor();
        !state.conflict && state.save_state == "Sent"
    });
    let stored = rig.deck("mock0001").layout(Orientation::Landscape).unwrap();
    assert!(
        String::from_utf8(stored).unwrap().contains("New Layout"),
        "mine reached the Device"
    );

    // Read from Device after another outside write; Replace takes the Device's Layout.
    rig.deck("mock0001")
        .seed_layout(Orientation::Landscape, Some(elsewhere()));
    rig.one("Layout", AccessibleRole::Button)
        .invoke_accessible_default_action();
    rig.until("the Layout menu", |r| r.has("Read from Device"));
    rig.press("Read from Device");
    rig.until("the conflict dialog", |r| r.has(title));
    rig.press("Replace");
    rig.until("the Device's Layout", |r| {
        let state = r.app.ui.get_editor();
        !state.conflict && state.page_title == "Other"
    });
    assert_eq!(rig.app.ui.get_editor().rows, 2);
}

#[test]
fn quitting_saves_an_edit_queued_behind_a_device_read() {
    let mut rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    rig.press("Send to Device");
    rig.until("Sent", |r| r.app.ui.get_editor().save_state == "Sent");

    // A slow read holds the Worker's queue; a new Tile waits behind it.
    let checkpoints = rig.handle().checkpoints().clone();
    let hold = checkpoints.hold(Checkpoint::BeforeEditorLoad);
    rig.app.ui.invoke_editor_read();
    rig.until("the held read", |_| {
        checkpoints.waiting(Checkpoint::BeforeEditorLoad)
    });
    rig.one("Add Tile, row 1, column 1", AccessibleRole::Button)
        .invoke_accessible_default_action();
    rig.until("the picker", |r| r.has("Add Tile picker"));
    rig.press("Press a key");
    let view = worker(&rig).subscribe();
    // The event loop has ended; the read comes back while the window closes its editors.
    drop(hold);
    crate::close_editors(&rig.screens, rig.runtime.handle(), Duration::from_secs(10));
    // Before the Companion stops: the Session has dropped and its last save is on disk.
    assert!(view.has_changed().is_err(), "the editor has closed");
    let data = rig.dir.path().join("data");
    let saved = td_companion::editor::Editor::open(data, "mock0001").unwrap();
    let draft = saved.draft(Orientation::Landscape).unwrap();
    let td_core::layout::Page::Grid { tiles, .. } = &draft.layout().pages[0] else {
        panic!("a grid Page");
    };
    assert_eq!(tiles.len(), 1, "the queued Tile was saved");
    let companion = rig.companion.take().unwrap();
    rig.runtime.block_on(companion.shutdown());
}

#[test]
fn quitting_waits_for_an_editor_no_longer_than_its_limit() {
    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    let checkpoints = rig.handle().checkpoints().clone();
    let hold = checkpoints.hold(Checkpoint::BeforeEditorLoad);
    rig.app.ui.invoke_editor_read();
    rig.until("the held read", |_| {
        checkpoints.waiting(Checkpoint::BeforeEditorLoad)
    });
    // The read never returns while the window quits.
    let started = Instant::now();
    crate::close_editors(
        &rig.screens,
        rig.runtime.handle(),
        Duration::from_millis(300),
    );
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_millis(300) && waited < Duration::from_secs(3),
        "waited {waited:?}"
    );
    drop(hold);
}

#[test]
fn at_the_largest_text_size_the_editor_fits_the_narrowest_window() {
    let rig = Rig::start(500.0);
    rig.app.ui.window().set_size(LogicalSize::new(500.0, 900.0));
    look::apply(
        &rig.app.ui,
        &look::Look {
            text_scale: 2.25,
            ..Default::default()
        },
    );
    rig.plug("mock0001", BoardKind::Device);
    rig.plug("mock0002", BoardKind::Device);
    open_editor(&rig);
    assert_fits(&rig, 500.0, "the empty editor");
    rig.press("Start a Layout");
    rig.until("the starter Layout", |r| {
        r.app.ui.get_editor().state == "ready"
    });
    // Below 720 px the filmstrip folds by itself.
    assert!(!rig.has("Pages"));
    assert_fits(&rig, 500.0, "the editor, folded");
    rig.press("Show Pages");
    // The testing backend's clock only moves when told to; let the 200 ms unfold finish.
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(250));
    rig.until("the filmstrip", |r| r.has("Pages"));
    assert_fits(&rig, 500.0, "the editor with its filmstrip");
    rig.one("Device", AccessibleRole::Button)
        .invoke_accessible_default_action();
    rig.until("the Device menu", |r| r.has("Mock Device mock0002"));
    assert_fits(&rig, 500.0, "the Device menu");
}

#[test]
fn at_large_text_the_layout_bar_keeps_one_line_and_drops_words_only_for_room() {
    let rig = Rig::start(2560.0);
    rig.app
        .ui
        .window()
        .set_size(LogicalSize::new(2560.0, 1440.0));
    look::apply(
        &rig.app.ui,
        &look::Look {
            text_scale: 2.25,
            ..Default::default()
        },
    );
    rig.plug("mock0001", BoardKind::Device);
    rig.plug("mock0002", BoardKind::Device);
    start_blank(&rig);
    // Changes not yet sent say nothing; once sent, the bar says Sent.
    rig.press("Send to Device");
    rig.until("Sent", |r| r.app.ui.get_editor().save_state == "Sent");
    let line = |rig: &Rig| {
        let layout = rig.one("Layout", AccessibleRole::Button);
        let send = rig.one("Send to Device", AccessibleRole::Button);
        let mid = |e: &ElementHandle| e.absolute_position().y + e.size().height / 2.0;
        (mid(&layout) - mid(&send)).abs() < 1.0
    };
    // The save state in words, as opposed to its mark alone (which carries them aloud).
    let save_words = |rig: &Rig| {
        let state = rig.app.ui.get_editor().save_state.to_string();
        rig.labelled(&state)
            .into_iter()
            .any(|e| e.accessible_role() == Some(AccessibleRole::Text) && e.size().width > 40.0)
    };
    // The picker says the whole name and the connection, even when the name is cut short.
    settle(&rig.app);
    let picker = rig.one("Device", AccessibleRole::Button);
    let said = picker
        .accessible_description()
        .unwrap_or_default()
        .to_string();
    let name = rig.app.ui.get_editor().device_name.to_string();
    assert!(
        said.starts_with(&name) && said.ends_with("Connected"),
        "the picker says {said:?}"
    );
    // A 2560 px window has room for the save state's words beside a centred picker, though
    // not for Pages and Preview's as well.
    assert!(line(&rig), "one line at 2560");
    assert!(save_words(&rig), "the save state in words at 2560");
    // At 1280 the words give way, and the bar still holds one line.
    rig.app
        .ui
        .window()
        .set_size(LogicalSize::new(1280.0, 800.0));
    settle(&rig.app);
    assert!(line(&rig), "one line at 1280");
    assert!(!save_words(&rig), "the save state's mark at 1280");
}

#[test]
fn a_caution_that_wont_fit_beside_the_device_gets_its_own_line() {
    let rig = Rig::start(520.0);
    rig.app.ui.window().set_size(LogicalSize::new(520.0, 800.0));
    look::apply(
        &rig.app.ui,
        &look::Look {
            text_scale: 2.25,
            ..Default::default()
        },
    );
    rig.plug("mock0001", BoardKind::Device);
    rig.plug("mock0002", BoardKind::Device);
    start_blank(&rig);
    let mut editor = rig.app.ui.get_editor();
    editor.save_state = "Couldn't confirm".into();
    editor.save_caution = true;
    editor.save_mark = "".into();
    rig.app.ui.set_editor(editor);
    settle(&rig.app);
    let caution: Vec<_> = rig
        .labelled("Couldn't confirm")
        .into_iter()
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Text))
        .collect();
    assert_eq!(caution.len(), 1, "the caution, once");
    let send = rig.one("Send to Device", AccessibleRole::Button);
    let (at, size) = (caution[0].absolute_position(), caution[0].size());
    // Below the actions, in the window, and as wide as the bar, so it wraps instead of eliding.
    assert!(
        at.y >= send.absolute_position().y + send.size().height,
        "the caution sits under Send"
    );
    assert!(
        at.x >= 0.0 && at.x + size.width <= 520.0,
        "inside the window"
    );
    assert!(size.width > 400.0, "the caution has the bar's width");
}

#[test]
fn the_corner_handle_follows_the_pointer_one_to_one() {
    use slint::{LogicalPosition, platform::PointerEventButton};
    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    rig.one("Add Tile, row 1, column 1", AccessibleRole::Button)
        .invoke_accessible_default_action();
    rig.until("the picker", |r| r.has("Add Tile picker"));
    rig.press("Press a key");
    rig.until("the new Tile, selected", |r| {
        r.app.ui.get_editor().tile_selected
    });
    // Its page opened in the picker; Done closes it and leaves the Tile selected.
    rig.until("the key's page", |r| r.has("Done"));
    rig.press("Done");
    let tile = rig.one("Tile, row 1, column 1, 1 by 1", AccessibleRole::Button);
    let (at, size) = (tile.absolute_position(), tile.size());
    // The handle's centre sits 2 px inside the Tile's bottom-right corner.
    let start = LogicalPosition::new(at.x + size.width - 2.0, at.y + size.height - 2.0);
    // One cell to the right: the distance between two neighbouring cells.
    let next = rig
        .one("Add Tile, row 1, column 2", AccessibleRole::Button)
        .absolute_position();
    let pitch = next.x - at.x;
    let window = rig.app.ui.window();
    window.dispatch_event(WindowEvent::PointerPressed {
        position: start,
        button: PointerEventButton::Left,
    });
    for step in 1..=10 {
        window.dispatch_event(WindowEvent::PointerMoved {
            position: LogicalPosition::new(start.x + pitch * step as f32 / 10.0, start.y),
        });
    }
    window.dispatch_event(WindowEvent::PointerReleased {
        position: LogicalPosition::new(start.x + pitch, start.y),
        button: PointerEventButton::Left,
    });
    rig.until("the resize", |r| {
        tiles(r).first().is_some_and(|t| t.w > 0.3)
            || r.has("Tile, row 1, column 1, 1 by 2")
            || r.has("Tile, row 1, column 1, 1 by 3")
    });
    assert!(
        rig.has("Tile, row 1, column 1, 1 by 2"),
        "one cell of pointer travel is one more column: {:?}",
        tiles(&rig)
            .iter()
            .map(|t| t.name.to_string())
            .collect::<Vec<_>>()
    );
}
use crate::EditorTools;

fn tools(rig: &Rig) -> crate::ToolbarState {
    rig.app.ui.global::<EditorTools>().get_state()
}
fn escape(rig: &Rig) {
    rig.app.ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Escape.into(),
    });
    rig.app
        .ui
        .window()
        .dispatch_event(WindowEvent::KeyReleased {
            text: Key::Escape.into(),
        });
    settle(&rig.app);
}
fn add_at(rig: &Rig, row: u8, col: u8, action: &str) {
    rig.app.ui.invoke_editor_add_tile(row.into(), col.into());
    rig.until("the picker", |r| r.has("Add Tile picker"));
    rig.press(action);
    rig.until("Tile mode", |r| r.app.ui.get_editor().tile_selected);
}

#[test]
fn page_toolbar_edits_the_page_grid_layout_and_orientation() {
    let rig = Rig::start(800.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    rig.one("Page: Page 1", AccessibleRole::Groupbox);
    rig.type_and_enter("Page name", "Media");
    rig.until("the Page name", |r| {
        r.app.ui.get_editor().page_title == "Media"
    });
    rig.press("Rows and columns");
    rig.type_and_enter("Rows", "4");
    rig.until("four rows", |r| r.app.ui.get_editor().rows == 4);
    rig.type_and_enter("Columns", "5");
    rig.until("five columns", |r| r.app.ui.get_editor().cols == 5);
    rig.press("Close");
    rig.press("More");
    rig.type_and_enter("Layout name", "Desk");
    rig.until("the Layout name", |r| tools(r).layout == "Desk");
    rig.one("Full screen", AccessibleRole::Switch)
        .invoke_accessible_default_action();
    rig.until("full screen", |r| {
        tools(r).full_screen && r.app.ui.get_editor().title_h == 0.0
    });
    rig.press("Preview");
    settle(&rig.app);
    assert!(rig.app.ui.global::<EditorTools>().get_preview());
    // Escape leaves Preview before clearing selection.
    rig.one("Device canvas", AccessibleRole::Groupbox)
        .mock_single_click(slint::platform::PointerEventButton::Left);
    escape(&rig);
    assert!(!rig.app.ui.global::<EditorTools>().get_preview());
    // At 800 px the toolbar has room for Orientation itself, so More doesn't repeat it.
    rig.press("Orientation");
    rig.until("the portrait orientation", |r| {
        worker(r).view().orientation == Orientation::Portrait
    });
    assert!(matches!(
        worker(&rig).view().orientation,
        Orientation::Portrait
    ));
}

#[test]
fn a_toolbar_edit_composes_with_a_newer_worker_action() {
    let rig = Rig::start(800.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    add_at(&rig, 0, 0, "Press a key");
    let worker = worker(&rig);
    let tools = rig.app.ui.global::<EditorTools>();
    let tile = tools.get_state().tile;
    let mut view = worker.subscribe();
    tools.invoke_edit("usage".into(), "4".into());
    // Wait for the worker without refreshing Slint, so the next edit sees the old view.
    rig.runtime.block_on(async {
        tokio::time::timeout(
            TEST_TIMEOUT,
            view.wait_for(|view| {
                matches!(
                    view.layout.as_ref().unwrap().pages[0].tiles[0].tile.action,
                    Action::Key { usage: 4, .. }
                )
            }),
        )
        .await
        .unwrap()
        .unwrap();
    });
    tools.invoke_edit("mods".into(), "ctrl, shift".into());
    rig.until("the modifiers", |_| {
        worker.view().layout.is_some_and(|layout| {
            matches!(
                &layout.pages[0].tiles[0].tile.action, Action::Key { mods, .. } if mods.len() == 2
            )
        })
    });
    let view = worker.view();
    let tile_view = &view.layout.as_ref().unwrap().pages[0].tiles[0].tile;
    assert_eq!(tile_view.id, tile.as_str());
    assert!(
        matches!(tile_view.action, Action::Key { usage: 4, .. }),
        "{:?}",
        tile_view.action
    );
}

#[test]
fn tile_toolbar_edits_label_action_sink_geometry_duplicate_and_remove() {
    use slint::Model;

    let rig = Rig::start(800.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    add_at(&rig, 0, 0, "Press a key");
    rig.one("Tile: Tile", AccessibleRole::Groupbox);
    rig.type_and_enter("Label", "Mute");
    rig.until("the Label", |r| tools(r).label == "Mute");
    // Adding a Press a key Tile opened its page in the picker.
    rig.type_and_enter("Key usage", "4");
    rig.until("the rendered key usage", |r| {
        r.app
            .ui
            .global::<EditorTools>()
            .get_fields()
            .iter()
            .any(|field| field.key == "usage" && field.value == "4")
    });
    rig.type_and_enter("Modifiers", "ctrl, shift");
    rig.until("the rendered modifiers", |r| {
        r.app
            .ui
            .global::<EditorTools>()
            .get_fields()
            .iter()
            .any(|field| field.key == "mods" && field.value == "ctrl, shift")
    });
    rig.one("Type over Bluetooth", AccessibleRole::Switch)
        .invoke_accessible_default_action();
    rig.until("the Bluetooth sink", |r| tools(r).bluetooth);
    assert_eq!(
        worker(&rig).view().layout.unwrap().pages[0].tiles[0]
            .tile
            .action,
        Action::Key {
            usage: 4,
            mods: vec![Modifier::Ctrl, Modifier::Shift],
            sink: Some(ActionSink::Bluetooth),
        }
    );
    rig.press("Close");
    rig.press("More");
    // Closing the picker moves the toolbar under the bezel; the popover follows the toolbar's
    // reported place on the next pass, as it would before a person's next click.
    settle(&rig.app);
    rig.type_and_enter("Column", "2");
    rig.until("column two", |r| tools(r).col == 2);
    rig.type_and_enter("Row", "2");
    rig.until("row two", |r| tools(r).row == 2);
    rig.type_and_enter("Row span", "2");
    rig.until("two rows tall", |r| tools(r).row_span == 2);
    rig.type_and_enter("Column span", "2");
    rig.until("two columns wide", |r| tools(r).col_span == 2);
    // Return to 1 by 1 so the default grid has room for a duplicate.
    rig.type_and_enter("Row span", "1");
    rig.until("one row tall", |r| tools(r).row_span == 1);
    rig.type_and_enter("Column span", "1");
    rig.until("one column wide", |r| tools(r).col_span == 1);
    rig.press("Close");
    rig.press("More");
    rig.press("Duplicate");
    rig.until("a duplicate", |r| tiles(r).len() == 2);
    rig.press("More");
    rig.press("Remove Tile");
    rig.until("the removal", |r| tiles(r).len() == 1);
    // The Session decides selection after removal. Select the remaining Tile to use Done.
    let id = tiles(&rig)[0].id.clone();
    rig.app.ui.invoke_editor_select_tile(id);
    rig.until("Tile mode", |r| tools(r).selected);
    rig.press("Done");
    rig.until("Page mode", |r| !tools(r).selected);
}

#[test]
fn picker_uses_the_clicked_cell_then_add_target_and_creates_a_page_when_full() {
    let rig = Rig::start(800.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    add_at(&rig, 1, 2, "Press a media key");
    assert_eq!((tiles(&rig)[0].row, tiles(&rig)[0].col), (1, 2));
    // The first Done closes the picker, the second leaves Tile mode.
    rig.press("Done");
    rig.press("Done");
    rig.until("Page mode", |r| !tools(r).selected);
    rig.press("Add Tile");
    rig.press("Go to a Page");
    rig.until("auto placement", |r| tiles(r).len() == 2);
    assert_eq!((tools(&rig).row, tools(&rig).col), (1, 1));
    rig.press("Done");
    rig.press("Done");
    rig.until("Page mode", |r| !tools(r).selected);
    // A full 1 by 1 Page asks for a new Page.
    worker(&rig).dispatch(Command::NewLayout(td_companion::editor::NewLayout::Blank));
    rig.until("a blank Page", |r| tiles(r).is_empty());
    rig.app
        .ui
        .global::<EditorTools>()
        .invoke_edit("rows".into(), "1".into());
    rig.until("one row", |r| r.app.ui.get_editor().rows == 1);
    rig.app
        .ui
        .global::<EditorTools>()
        .invoke_edit("cols".into(), "1".into());
    rig.until("one column", |r| r.app.ui.get_editor().cols == 1);
    // Label or icon only has nothing to set, so the picker closes once it is added.
    add_at(&rig, 0, 0, "Label or icon only");
    rig.press("Done");
    rig.until("Page mode", |r| !tools(r).selected);
    rig.press("Add Tile");
    assert_eq!(tools(&rig).destination, "Add on a new Page");
    rig.press("Sticky modifier");
    rig.until("a second Page", |r| r.app.ui.get_editor().page_count == 2);
    assert_eq!(tools(&rig).action, "Sticky modifier");
}

#[test]
fn escape_closes_a_popover_before_clearing_the_tile_and_toolbar_fits_at_800() {
    let rig = Rig::start(800.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    assert_fits(&rig, 800.0, "Page toolbar");
    // The toolbar runs under the canvas and the picker, inside the window.
    let bar = rig.one("Page: Page 1", AccessibleRole::Groupbox);
    assert!(bar.absolute_position().x >= 0.0 && bar.size().width <= 800.0);
    add_at(&rig, 0, 0, "Press a key");
    // The new Tile's page opened in the picker; Done closes it.
    rig.press("Done");
    assert_fits(&rig, 800.0, "Tile toolbar");
    let bar = rig.one("Tile: Tile", AccessibleRole::Groupbox);
    assert!(bar.absolute_position().x >= 0.0 && bar.size().width <= 800.0);
    rig.press("More");
    assert_fits(&rig, 800.0, "Position and size popover");
    let row = rig.one("Row", AccessibleRole::TextInput);
    row.mock_single_click(slint::platform::PointerEventButton::Left);
    escape(&rig);
    assert_eq!(rig.app.ui.global::<EditorTools>().get_popup(), "");
    assert!(
        tools(&rig).selected,
        "the first Escape keeps the Tile selected"
    );
    escape(&rig);
    rig.until("the second Escape clears selection", |r| !tools(r).selected);
    // The toolbar keeps a control while its own width has room for it, whatever the window's.
    rig.one("Orientation", AccessibleRole::Button);
    rig.app
        .ui
        .window()
        .set_size(LogicalSize::new(480.0, 2000.0));
    settle(&rig.app);
    assert!(!rig.has("Orientation"));
    // Preview stays in the top bar; Orientation moves into More, and only it.
    rig.one("Preview", AccessibleRole::Button);
    rig.press("More");
    rig.one("Orientation", AccessibleRole::Button);
    rig.one("Rows and columns", AccessibleRole::Button);
}

#[test]
fn picker_actions_expose_all_supported_action_fields_and_keep_rejections() {
    let rig = Rig::start(800.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    for (kind, fields) in [
        (
            "Open an app",
            vec![
                ("Program path", "example-program"),
                ("Arguments", "[\"--help\"]"),
                ("Working folder", ""),
            ],
        ),
        (
            "Open a website or file",
            vec![("URL or file", "https://example.invalid")],
        ),
        (
            "Run a command",
            vec![
                ("Program", "example-command"),
                ("Arguments", "[\"--version\"]"),
                ("Working folder", ""),
                ("Use shell", "false"),
            ],
        ),
        ("Go to a Page", vec![("Target Page ID", "page1")]),
        ("Press a media key", vec![("Media usage", "205")]),
        ("Label or icon only", vec![]),
    ] {
        add_at(&rig, 0, 0, kind);
        assert_fits(&rig, 800.0, kind);
        // Adding a Tile with settings opens its page in the picker.
        for (label, value) in fields {
            rig.type_and_enter(label, value);
            rig.until("the action edit", |r| {
                r.app.ui.global::<EditorTools>().get_error().is_empty()
            });
            // Each publication must land before another full Action is edited.
            rig.until("the field value", |r| {
                use slint::Model;
                r.app
                    .ui
                    .global::<EditorTools>()
                    .get_fields()
                    .iter()
                    .any(|f| f.label == label && f.value == value)
            });
        }
        // Long action forms scroll; Escape closes without finding a scrolled footer.
        if !rig.app.ui.global::<EditorTools>().get_picker().is_empty() {
            escape(&rig);
        }
        rig.press("More");
        rig.press("Remove Tile");
        rig.until("the Tile removed", |r| tiles(r).is_empty());
    }
    add_at(&rig, 0, 0, "Press a key");
    rig.type_and_enter("Label", "Seventeen letters");
    rig.until("the rejected Label remains visible", |r| {
        tools(r).label == "Seventeen letters" && !tools(r).problem.is_empty()
    });
    // The new Tile's page is still open in the picker.
    rig.press("Discard rejected edits");
    rig.until("the rejection discarded", |r| {
        tools(r).problem.is_empty() && tools(r).label == "Tile"
    });
    let id = tools(&rig).tile;
    rig.press("Actions");
    rig.press("Label or icon only");
    rig.until("the action kind changed", |r| {
        tools(r).action == "Label or icon only"
    });
    assert_eq!(tools(&rig).tile, id);
}

#[test]
fn a_preset_uses_the_same_picker_destination() {
    let rig = Rig::start(800.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    use slint::Model;
    let presets: Vec<_> = rig
        .app
        .ui
        .global::<EditorTools>()
        .get_presets()
        .iter()
        .collect();
    assert!(!presets.is_empty(), "mock Integrations offer presets");
    rig.app.ui.invoke_editor_add_tile(1, 2);
    rig.until("the picker", |r| r.has("Add Tile picker"));
    // The first plugin action in the picker places that plugin's Preset tile.
    let row = rig
        .app
        .ui
        .global::<EditorTools>()
        .get_picker_rows()
        .iter()
        .find(|r| !r.header && r.source != "basics")
        .expect("a plugin action");
    rig.press(&row.name);
    rig.until("the preset Tile", |r| tiles(r).len() == 1);
    assert_eq!((tiles(&rig)[0].row, tiles(&rig)[0].col), (1, 2));
    assert_eq!(
        worker(&rig).view().outcome.unwrap().command,
        CommandKind::PlacePreset
    );
}

#[test]
fn gif_states_are_per_tile_and_controls_notices_cover_every_variant() {
    use td_companion::{
        devices::{ControlLayout as C, ControlLayoutUnavailable as U},
        editor::{GifProblem, GifWork},
    };
    let mut shown = view(vec![grid(
        "main",
        "Main",
        vec![tile("a", "A", 0, 0, 1, 1), tile("b", "B", 0, 1, 1, 1)],
    )]);
    shown.tile = Some("a".into());
    let a = &mut shown.layout.as_mut().unwrap().pages[0].tiles[0];
    a.gif = Some(GifWork::Queued {
        file: "animation.gif".into(),
    });
    assert_eq!(
        map(&shown, SCREEN, "Desk", false).tiles[0].gif_status,
        "Queued: animation.gif"
    );
    shown.layout.as_mut().unwrap().pages[0].tiles[0].gif = Some(GifWork::Preparing {
        file: "animation.gif".into(),
    });
    assert_eq!(
        map(&shown, SCREEN, "Desk", false).tiles[0].gif_status,
        "Preparing: animation.gif"
    );
    shown.layout.as_mut().unwrap().pages[0].tiles[0].gif = Some(GifWork::Failed {
        file: "animation.gif".into(),
        problem: GifProblem {
            text: "Choose another GIF.".into(),
            detail: String::new(),
        },
        retry: true,
    });
    let mapped = map(&shown, SCREEN, "Desk", false);
    assert!(mapped.tiles[0].gif_status.starts_with("GIF failed:"));
    assert_eq!(mapped.tiles[1].gif_status, "");
    for (state, text) in [
        (
            C::Unavailable {
                reason: U::Checking,
            },
            "Checking Controls…",
        ),
        (
            C::Unavailable { reason: U::Offline },
            "Controls are paused while the Device is offline.",
        ),
        (
            C::Unavailable {
                reason: U::Unsupported,
            },
            "This Firmware doesn't support Controls.",
        ),
        (
            C::Unavailable {
                reason: U::ReadFailed,
            },
            "Couldn't check Controls. Reconnect the Device to retry.",
        ),
        (
            C::Matches {
                orientation: Orientation::Landscape,
                has_controls: true,
            },
            "",
        ),
        (
            C::NoPushedCopy {
                orientation: Orientation::Landscape,
                has_controls: true,
            },
            "Controls are paused. Send this Layout to create a Pushed copy.",
        ),
        (
            C::Differs {
                orientation: Orientation::Landscape,
                has_controls: true,
            },
            "Controls are paused. The Device's Layout differs from its Pushed copy. Send this Layout again.",
        ),
        (
            C::NoPushedCopy {
                orientation: Orientation::Landscape,
                has_controls: false,
            },
            "",
        ),
        (
            C::Differs {
                orientation: Orientation::Landscape,
                has_controls: false,
            },
            "",
        ),
    ] {
        shown.control_layout = state;
        assert_eq!(
            map(&shown, SCREEN, "Desk", false).state.controls_notice,
            text
        );
    }
}

#[test]
fn preview_shortcut_and_arrows_follow_the_filmstrip_from_the_toolbar() {
    let rig = Rig::start(800.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    rig.press("Add Page");
    rig.until("Page two", |r| r.app.ui.get_editor().page_index == 1);
    rig.press("More");
    rig.press("Preview");
    rig.until("Preview focuses the canvas", |r| {
        r.app.ui.global::<crate::EditorFocus>().get_area() == "canvas"
    });
    assert!(rig.app.ui.global::<EditorTools>().get_preview());
    let key = |text: SharedString| {
        rig.app
            .ui
            .window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        rig.app
            .ui
            .window()
            .dispatch_event(WindowEvent::KeyReleased { text });
    };
    key(Key::LeftArrow.into());
    rig.until("Preview Page one", |r| {
        r.app.ui.get_editor().page_index == 0
    });
    key(Key::RightArrow.into());
    rig.until("Preview Page two", |r| {
        r.app.ui.get_editor().page_index == 1
    });
    key("p".into());
    assert!(!rig.app.ui.global::<EditorTools>().get_preview());
}

#[test]
fn the_editor_disables_gif_actions_with_a_reason_when_the_device_lacks_gif_support() {
    const REASON: &str = "This Device's Firmware doesn't support GIFs yet.";
    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);

    rig.press("Add Tile");
    rig.until("the picker", |r| r.has("Add Tile picker"));
    assert_eq!(
        tools(&rig).gif_support,
        crate::GifSupport {
            enabled: false,
            reason: REASON.into(),
        }
    );
    let add_gif = rig.one("Show a GIF", AccessibleRole::Button);
    assert_eq!(add_gif.accessible_enabled(), Some(false));
    assert_eq!(add_gif.accessible_description().as_deref(), Some(REASON));

    rig.press("Press a key");
    rig.until("the selected key Tile", |r| {
        r.app.ui.get_editor().tile_selected
    });
    // With the picker docked, the toolbar under the bezel is short of room: Style is in More.
    if !rig.has("Style") {
        rig.press("More");
    }
    rig.press("Style");
    rig.until("Tile style", |r| r.has("Tile style"));
    let choose_gif = rig.one("Choose GIF", AccessibleRole::Button);
    assert_eq!(choose_gif.accessible_enabled(), Some(false));
    assert_eq!(choose_gif.accessible_description().as_deref(), Some(REASON));
    rig.one(REASON, AccessibleRole::Text);
}

#[test]
fn an_offline_device_asks_to_be_connected_before_gifs() {
    use td_companion::devices::{ControlLayout as C, ControlLayoutUnavailable as U};
    let mut shown = view(vec![]);
    shown.control_layout = C::Unavailable { reason: U::Offline };
    assert_eq!(
        crate::screens::gif_support(&shown).reason,
        "Connect this Device to add GIFs."
    );
    shown.control_layout = C::Unavailable {
        reason: U::Unsupported,
    };
    assert_eq!(
        crate::screens::gif_support(&shown).reason,
        "This Device's Firmware doesn't support GIFs yet."
    );
    shown.offers_gif = true;
    assert!(crate::screens::gif_support(&shown).enabled);
}

#[test]
fn the_editor_enables_gif_actions_on_a_gif_capable_device() {
    const REASON: &str = "This Device's Firmware doesn't support GIFs yet.";
    let rig = Rig::start(960.0);
    rig.ports
        .board("mock0001", BoardKind::Device)
        .set_gif_capabilities(true);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);

    rig.press("Add Tile");
    rig.until("the picker", |r| r.has("Add Tile picker"));
    assert_eq!(
        tools(&rig).gif_support,
        crate::GifSupport {
            enabled: true,
            reason: SharedString::new(),
        }
    );
    let add_gif = rig.one("Show a GIF", AccessibleRole::Button);
    assert_eq!(add_gif.accessible_enabled(), Some(true));
    assert_eq!(
        add_gif.accessible_description().as_deref().unwrap_or(""),
        ""
    );
    assert!(!rig.has(REASON));

    rig.press("Press a key");
    rig.until("the selected key Tile", |r| {
        r.app.ui.get_editor().tile_selected
    });
    // With the picker docked, the toolbar under the bezel is short of room: Style is in More.
    if !rig.has("Style") {
        rig.press("More");
    }
    rig.press("Style");
    rig.until("Tile style", |r| r.has("Tile style"));
    let choose_gif = rig.one("Choose GIF", AccessibleRole::Button);
    assert_eq!(choose_gif.accessible_enabled(), Some(true));
    assert_eq!(
        choose_gif.accessible_description().as_deref().unwrap_or(""),
        ""
    );
    assert!(!rig.has(REASON));
}

/// A two-frame red then blue GIF, 200 ms a frame.
fn two_frame_gif() -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = gif::Encoder::new(&mut bytes, 16, 16, &[255, 0, 0, 0, 0, 255]).unwrap();
        encoder.set_repeat(gif::Repeat::Infinite).unwrap();
        for index in [0u8, 1] {
            encoder
                .write_frame(&gif::Frame {
                    width: 16,
                    height: 16,
                    delay: 20,
                    buffer: std::borrow::Cow::Owned(vec![index; 256]),
                    ..gif::Frame::default()
                })
                .unwrap();
        }
    }
    bytes
}

#[test]
fn a_gif_tile_plays_its_prepared_gif_on_the_canvas() {
    let rig = Rig::start(960.0);
    rig.ports
        .board("mock0001", BoardKind::Device)
        .set_gif_capabilities(true);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);

    worker(&rig).dispatch(Command::AddGif {
        file: "dot.gif".into(),
        bytes: two_frame_gif(),
        target: td_companion::editor::AddTarget::Cell { row: 0, col: 0 },
    });
    rig.until("the GIF preview on the canvas", |r| {
        tiles(r)
            .first()
            .is_some_and(|tile| tile.has_icon && tile.icon.size().width > 0)
    });
    let first = tiles(&rig)[0].clone();
    // The preview replaces "GIF ready"; the Tile's name still says what it is.
    assert_eq!(first.gif_status, "");
    // The preview's own timer moves the frame: no refresh runs while waiting.
    assert!(rig.screens.gif_previews_playing());
    let deadline = Instant::now() + Duration::from_secs(30);
    while tiles(&rig)[0].icon == first.icon {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the next GIF frame"
        );
        // The frame follows the wall clock and the timer the testing backend's clock.
        std::thread::sleep(Duration::from_millis(20));
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(20));
    }

    // Nobody sees the canvas from Settings, so its GIF stops waking the app and its frames go.
    // The page change alone pauses it: no refresh runs before the check.
    rig.go(Page::Settings, "");
    settle(&rig.app);
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(20));
    assert!(!rig.screens.gif_previews_playing());
    assert_eq!(rig.screens.gif_previews_cached(), 0);
    // While paused the Tile shows no frame at all, however much time passes.
    rig.screens.refresh();
    assert!(!tiles(&rig)[0].has_icon);
    std::thread::sleep(Duration::from_millis(250));
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(500));
    rig.screens.refresh();
    assert!(!rig.screens.gif_previews_playing());
    assert_eq!(rig.screens.gif_previews_cached(), 0);
    assert!(!tiles(&rig)[0].has_icon);

    // The page change alone asks for the frames again: no test refresh runs until the decode
    // has started.
    rig.go(Page::Layout, "");
    let deadline = Instant::now() + Duration::from_secs(30);
    while rig.screens.gif_previews_cached() == 0 {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the page change to resume the GIF preview"
        );
        settle(&rig.app);
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(20));
        std::thread::sleep(Duration::from_millis(20));
    }
    rig.until("the GIF preview to play again", |r| {
        r.screens.gif_previews_playing()
    });
}

// The Tile action picker, kept beside the editor tests.
#[path = "editor_picker.rs"]
mod picker;

#[test]
fn the_editor_header_says_whether_the_device_is_connected() {
    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    open_editor(&rig);
    // No dot or word on screen: the Device's name says it to a screen reader.
    let says = |r: &Rig, word: &str| {
        r.labelled("Mock Device mock0001").iter().any(|e| {
            e.accessible_role() == Some(AccessibleRole::Text)
                && e.accessible_description().as_deref() == Some(word)
        })
    };
    rig.until("the name to say it is connected", |r| {
        r.app.ui.get_editor().connected && says(r, "Connected")
    });
    assert!(!rig.has("Connected"), "no status word on screen");

    rig.ports.unplug("mock0001");
    rig.until("the name to say the Device is gone", |r| {
        !r.app.ui.get_editor().connected && says(r, "Not connected")
    });
}

/// A sideways scroll over the canvas turns the Page, one Page a gesture; up and down don't.
#[test]
fn a_sideways_scroll_on_the_canvas_turns_one_page_a_gesture() {
    let rig = Rig::start(1280.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    for pages in [2, 3] {
        rig.press("Add Page");
        rig.until("another Page", |r| {
            r.app.ui.get_editor().page_count == pages
        });
    }
    let index = |r: &Rig| r.app.ui.get_editor().page_index;
    let canvas = rig.one("Device canvas", AccessibleRole::Groupbox);
    let (at, size) = (canvas.absolute_position(), canvas.size());
    // Over the canvas's edge, outside the Tiles and cells.
    let position = slint::LogicalPosition::new(at.x + 4.0, at.y + size.height / 2.0);
    let scroll = |dx: f32, dy: f32| {
        rig.app
            .ui
            .window()
            .dispatch_event(WindowEvent::PointerScrolled {
                position,
                delta_x: dx,
                delta_y: dy,
            });
    };
    let end_gesture = || {
        // The gesture ends once the scrolling stops for a moment.
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
        settle(&rig.app);
    };
    let start = index(&rig);
    assert!(start > 0, "the last added Page is open");
    // Fingers to the right show the previous Page: many small steps make one turn.
    for _ in 0..20 {
        scroll(12.0, 1.0);
    }
    rig.until("the previous Page", |r| index(r) == start - 1);
    end_gesture();
    assert_eq!(index(&rig), start - 1, "one gesture turns one Page");
    // Up and down scrolling passes through.
    for _ in 0..20 {
        scroll(0.0, -12.0);
    }
    end_gesture();
    assert_eq!(index(&rig), start - 1);
    // Fingers to the left show the next Page.
    for _ in 0..20 {
        scroll(-12.0, 0.0);
    }
    rig.until("the next Page", |r| index(r) == start);
    end_gesture();
    // A long gesture, with a touchpad's inertia running on past the quiet time, still turns
    // only one Page: each scroll restarts the wait for the gesture's end.
    for _ in 0..12 {
        scroll(12.0, 0.0);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(100));
    }
    settle(&rig.app);
    rig.until("the previous Page", |r| index(r) == start - 1);
    // Past the quiet time, and long enough for a second turn to reach the editor if one came.
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
    std::thread::sleep(std::time::Duration::from_millis(200));
    settle(&rig.app);
    assert_eq!(index(&rig), start - 1, "a 1.2 s gesture turns one Page");
}

/// After typing, a click on a Page is pointer use again, so the Pages list's keyboard outline
/// (the "white bar") stays off.
#[test]
fn a_click_on_a_page_after_typing_draws_no_keyboard_outline() {
    let rig = Rig::start(1280.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    rig.type_and_enter("Page name", "Media");
    rig.until("the Page name", |r| {
        r.app.ui.get_editor().page_title == "Media"
    });
    let theme = rig.app.ui.global::<Theme>();
    assert!(theme.get_via_keyboard(), "typing counts as the keyboard");
    let page = rig
        .app
        .ui
        .root_element()
        .query_descendants()
        .match_accessible_role(AccessibleRole::ListItem)
        .find_all()
        .into_iter()
        .find(|e| e.accessible_label().unwrap_or_default().contains("Media"))
        .expect("the Page in the Pages list");
    page.mock_single_click(slint::platform::PointerEventButton::Left);
    settle(&rig.app);
    assert!(
        !rig.app.ui.global::<Theme>().get_via_keyboard(),
        "a click on a Page is pointer use, so no keyboard outline shows"
    );
}

#[test]
fn a_volume_tile_offers_its_four_looks_and_set_look_restyles_it() {
    use slint::Model;
    use td_core::{
        editing::Appearance,
        layout::{StreamType, TileRender},
    };

    let rig = Rig::start(800.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    add_at(&rig, 0, 0, "Press a key");
    let tools = rig.app.ui.global::<EditorTools>();
    assert_eq!(tools.get_looks().row_count(), 0);
    let tile = tools.get_state().tile.to_string();
    worker(&rig).dispatch(Command::Edit(Edit::Renderer {
        tile: tile.clone(),
        appearance: Appearance::Live {
            render: TileRender::Bar,
            streams: [("value".to_owned(), StreamType::Number)].into(),
            unit: None,
            warn: None,
            style: None,
            input: false,
            action: Action::Widget {
                source: "media".into(),
                field: "volume".into(),
                account: String::new(),
            },
        },
    }));
    rig.until("the Volume looks", |r| {
        r.app.ui.global::<EditorTools>().get_looks().row_count() == 4
    });
    let looks: Vec<_> = tools
        .get_looks()
        .iter()
        .map(|look| (look.id.to_string(), look.name.to_string()))
        .collect();
    assert_eq!(
        looks,
        [
            ("pill".to_owned(), "Pill".to_owned()),
            ("rail".to_owned(), "Rail".to_owned()),
            ("fader".to_owned(), "Fader".to_owned()),
            ("steps".to_owned(), "Steps".to_owned()),
        ]
    );
    assert_eq!(tools.get_look(), "pill");

    tools.invoke_set_look("fader".into());
    rig.until("the Fader look", |r| {
        r.app.ui.global::<EditorTools>().get_look() == "fader"
    });
    let view = worker(&rig).view();
    let styled = &view.layout.as_ref().unwrap().pages[0].tiles[0].tile;
    assert_eq!(styled.id, tile);
    assert_eq!(styled.style.as_deref(), Some("fader"));
    assert_eq!(styled.render, Some(TileRender::Bar));
}

fn rect_of(element: &ElementHandle) -> [f32; 4] {
    let at = element.absolute_position();
    let size = element.size();
    [at.x, at.y, size.width, size.height]
}

fn assert_same_rect(a: [f32; 4], b: [f32; 4], label: &str) {
    assert!(
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.05),
        "{label}: {a:?} != {b:?}"
    );
}

#[test]
fn canvas_maps_tile_look_fields_for_each_renderer() {
    use td_core::layout::TileRender;

    let mut limits = tile("limits", "5-hour", 0, 0, 1, 1);
    limits.tile.render = Some(TileRender::Meter);
    limits.tile.style = Some("ring".into());

    let mut default_meter = tile("default_meter", "7-day", 0, 1, 1, 1);
    default_meter.tile.render = Some(TileRender::Meter);

    let mut graph = tile("cpu", "CPU", 0, 2, 1, 1);
    graph.tile.render = Some(TileRender::Graph);
    graph.tile.unit = Some("%".into());

    let mut volume = tile("vol", "Volume", 0, 3, 1, 1);
    volume.tile.render = Some(TileRender::Bar);
    volume.tile.style = Some("steps".into());

    let mut playing = tile("np", "Now playing", 1, 0, 1, 1);
    playing.tile.render = Some(TileRender::NowPlaying);

    let plain = tile("plain", "Mute", 1, 1, 1, 1);

    let mut gif_tile = tile("gif", "Cat", 1, 2, 1, 1);
    gif_tile.tile.render = Some(TileRender::Gif);

    let shown = view(vec![grid(
        "main",
        "Main",
        vec![
            limits,
            default_meter,
            graph,
            volume,
            playing,
            plain,
            gif_tile,
        ],
    )]);
    let mapped = map(&shown, SCREEN, "Desk", false);
    let by_id = |id: &str| {
        mapped
            .tiles
            .iter()
            .find(|t| t.id == id)
            .expect("mapped tile")
    };

    let c = by_id("limits");
    assert_eq!(
        (
            c.render.as_str(),
            c.style.as_str(),
            c.unit.as_str(),
            c.now_playing
        ),
        ("meter", "ring", "", false)
    );
    let c = by_id("default_meter");
    assert_eq!(
        (c.render.as_str(), c.style.as_str(), c.now_playing),
        ("meter", "bar", false)
    );
    let c = by_id("cpu");
    assert_eq!(
        (
            c.render.as_str(),
            c.style.as_str(),
            c.unit.as_str(),
            c.now_playing
        ),
        ("graph", "graph", "%", false)
    );
    let c = by_id("vol");
    assert_eq!(
        (c.render.as_str(), c.style.as_str(), c.now_playing),
        ("bar", "steps", false)
    );
    let c = by_id("np");
    assert_eq!(
        (c.render.as_str(), c.style.as_str(), c.now_playing),
        ("now-playing", "split", true)
    );
    let c = by_id("plain");
    assert_eq!(
        (
            c.render.as_str(),
            c.style.as_str(),
            c.unit.as_str(),
            c.now_playing
        ),
        ("", "", "", false)
    );
    let c = by_id("gif");
    assert_eq!(
        (c.render.as_str(), c.style.as_str(), c.now_playing),
        ("gif", "", false)
    );
}

#[test]
fn canvas_draws_styled_tiles_with_their_deck_components_and_stays_decorative() {
    use td_core::{
        editing::Appearance,
        layout::{StreamType, TileRender},
    };

    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    let count = |r: &Rig, ty: &str| ElementHandle::find_by_element_type_name(&r.app.ui, ty).count();

    // Place a limits Meter Tile styled "ring" and close the picker so only the canvas draws it.
    add_at(&rig, 0, 0, "Press a key");
    let meter_id = tools(&rig).tile.to_string();
    worker(&rig).dispatch(Command::Edit(Edit::Label {
        tile: meter_id.clone(),
        label: "5-hour".into(),
    }));
    worker(&rig).dispatch(Command::Edit(Edit::Renderer {
        tile: meter_id.clone(),
        appearance: Appearance::Live {
            render: TileRender::Meter,
            streams: [
                ("value".to_owned(), StreamType::Number),
                ("caption".to_owned(), StreamType::Number),
            ]
            .into(),
            unit: None,
            warn: None,
            style: Some("ring".into()),
            input: false,
            action: Action::Widget {
                source: "cliproxyapi".into(),
                field: "five_hour_pct".into(),
                account: String::new(),
            },
        },
    }));
    rig.app.ui.invoke_editor_clear_selection();
    rig.until("MeterRing on the canvas", |r| {
        !r.app.ui.get_editor().tile_selected
            && count(r, "MeterTile") == 1
            && count(r, "MeterRing") == 1
    });
    assert_eq!(count(&rig, "MeterBar"), 0);
    let tile_button = rig.one("5-hour, row 1, column 1, 1 by 1", AccessibleRole::Button);
    let meter_el = ElementHandle::find_by_element_type_name(&rig.app.ui, "MeterTile")
        .next()
        .expect("MeterTile on canvas");
    assert_same_rect(rect_of(&meter_el), rect_of(&tile_button), "MeterTile rect");

    // Restyling via SetLook swaps the drawn meter variant in place.
    worker(&rig).dispatch(Command::SetLook {
        tile: meter_id.clone(),
        look: "blocks".into(),
    });
    rig.until("MeterBlocks on the canvas", |r| {
        count(r, "MeterTile") == 1 && count(r, "MeterBlocks") == 1 && count(r, "MeterRing") == 0
    });

    // PC meter look (arc -> split).
    worker(&rig).dispatch(Command::Edit(Edit::Renderer {
        tile: meter_id.clone(),
        appearance: Appearance::Live {
            render: TileRender::Meter,
            streams: [("value".to_owned(), StreamType::Number)].into(),
            unit: None,
            warn: None,
            style: Some("arc".into()),
            input: false,
            action: Action::Widget {
                source: "this_pc".into(),
                field: "cpu_pct".into(),
                account: String::new(),
            },
        },
    }));
    rig.until("MeterArc on the canvas", |r| {
        count(r, "MeterTile") == 1 && count(r, "MeterArc") == 1 && count(r, "MeterBlocks") == 0
    });
    worker(&rig).dispatch(Command::SetLook {
        tile: meter_id,
        look: "split".into(),
    });
    rig.until("MeterSplit on the canvas", |r| {
        count(r, "MeterTile") == 1 && count(r, "MeterSplit") == 1 && count(r, "MeterArc") == 0
    });

    // Add a Volume bar Tile and a Now playing Tile alongside it.
    add_at(&rig, 0, 1, "Press a key");
    let vol_id = tools(&rig).tile.to_string();
    worker(&rig).dispatch(Command::Edit(Edit::Renderer {
        tile: vol_id,
        appearance: Appearance::Live {
            render: TileRender::Bar,
            streams: [
                ("value".to_owned(), StreamType::Number),
                ("muted".to_owned(), StreamType::Number),
            ]
            .into(),
            unit: None,
            warn: None,
            style: Some("rail".into()),
            input: true,
            action: Action::Widget {
                source: "volume".into(),
                field: "level".into(),
                account: String::new(),
            },
        },
    }));
    add_at(&rig, 0, 2, "Press a key");
    let np_id = tools(&rig).tile.to_string();
    worker(&rig).dispatch(Command::Edit(Edit::Renderer {
        tile: np_id,
        appearance: Appearance::Live {
            render: TileRender::NowPlaying,
            streams: [
                ("title".to_owned(), StreamType::Text),
                ("artist".to_owned(), StreamType::Text),
                ("cover".to_owned(), StreamType::Image),
                ("state".to_owned(), StreamType::Number),
            ]
            .into(),
            unit: None,
            warn: None,
            style: Some("poster".into()),
            input: false,
            action: Action::Widget {
                source: "media".into(),
                field: "title".into(),
                account: String::new(),
            },
        },
    }));
    rig.app.ui.invoke_editor_clear_selection();
    rig.until("all three styled families on the canvas", |r| {
        !r.app.ui.get_editor().tile_selected
            && count(r, "MeterTile") == 1
            && count(r, "VolumeTile") == 1
            && count(r, "NowPlayingStyled") == 1
            && count(r, "NowPlayingPoster") == 1
    });

    // The sample decoration stays out of the accessibility tree.
    for sample in ["62%", "3 hr left", "Midnight", "Nova"] {
        let leaked: Vec<_> = rig
            .labelled(sample)
            .into_iter()
            .filter(|e| !matches!(e.accessible_role(), None | Some(AccessibleRole::None)))
            .collect();
        assert!(
            leaked.is_empty(),
            "canvas look leaked {sample:?} into the accessibility tree"
        );
    }
}

#[test]
fn canvas_draws_graph_tiles_as_graphs_and_plain_tiles_with_the_plain_face() {
    use td_core::{
        editing::Appearance,
        layout::{StreamType, TileRender},
    };

    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);
    let count = |r: &Rig, ty: &str| ElementHandle::find_by_element_type_name(&r.app.ui, ty).count();

    // A plain Tile draws today's face with no live deck components.
    add_at(&rig, 0, 0, "Press a key");
    let plain_id = tools(&rig).tile.to_string();
    worker(&rig).dispatch(Command::Edit(Edit::Label {
        tile: plain_id,
        label: "Plain".into(),
    }));
    rig.app.ui.invoke_editor_clear_selection();
    rig.until("the plain Tile on the canvas", |r| {
        !r.app.ui.get_editor().tile_selected && r.has("Plain, row 1, column 1, 1 by 1")
    });
    assert_eq!(count(&rig, "SampleTileLook"), 0);
    assert_eq!(count(&rig, "GraphTile"), 0);
    assert_eq!(count(&rig, "MeterTile"), 0);
    assert_eq!(count(&rig, "VolumeTile"), 0);
    assert_eq!(count(&rig, "NowPlayingStyled"), 0);

    // Add a Graph Tile beside it: only the Graph Tile draws a GraphTile.
    add_at(&rig, 0, 1, "Press a key");
    let graph_id = tools(&rig).tile.to_string();
    worker(&rig).dispatch(Command::Edit(Edit::Label {
        tile: graph_id.clone(),
        label: "CPU".into(),
    }));
    worker(&rig).dispatch(Command::Edit(Edit::Renderer {
        tile: graph_id,
        appearance: Appearance::Live {
            render: TileRender::Graph,
            streams: [("value".to_owned(), StreamType::Number)].into(),
            unit: Some("%".into()),
            warn: None,
            style: None,
            input: false,
            action: Action::Widget {
                source: "this_pc".into(),
                field: "cpu_pct".into(),
                account: String::new(),
            },
        },
    }));
    rig.app.ui.invoke_editor_clear_selection();
    rig.until("the GraphTile on the canvas", |r| {
        !r.app.ui.get_editor().tile_selected
            && count(r, "GraphTile") == 1
            && r.has("CPU, row 1, column 2, 1 by 1")
    });
    assert_eq!(count(&rig, "SampleTileLook"), 1);
    assert_eq!(count(&rig, "MeterTile"), 0);
    let graph_button = rig.one("CPU, row 1, column 2, 1 by 1", AccessibleRole::Button);
    let graph_el = ElementHandle::find_by_element_type_name(&rig.app.ui, "GraphTile")
        .next()
        .expect("GraphTile on canvas");
    assert_same_rect(rect_of(&graph_el), rect_of(&graph_button), "GraphTile rect");
}

#[test]
fn selecting_moving_and_resizing_a_styled_tile_works_and_matches_a_plain_tiles_rect() {
    use td_core::{
        editing::Appearance,
        layout::{StreamType, TileRender},
    };

    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    start_blank(&rig);

    // A plain reference Tile at row 1, column 4 stays put, so rects compare against it: a
    // live Tile can add a notice above the canvas, which moves the whole Device.
    add_at(&rig, 0, 3, "Press a key");
    let ref_id = tools(&rig).tile.to_string();
    worker(&rig).dispatch(Command::Edit(Edit::Label {
        tile: ref_id,
        label: "Ref".into(),
    }));
    let reference =
        |r: &Rig| rect_of(&r.one("Ref, row 1, column 4, 1 by 1", AccessibleRole::Button));
    let offset = |a: [f32; 4], b: [f32; 4]| [a[0] - b[0], a[1] - b[1], a[2], a[3]];

    // Measure a plain Tile at row 1, column 1 (1x1).
    add_at(&rig, 0, 0, "Press a key");
    let tile_id = tools(&rig).tile.to_string();
    worker(&rig).dispatch(Command::Edit(Edit::Label {
        tile: tile_id.clone(),
        label: "CPU".into(),
    }));
    rig.app.ui.invoke_editor_clear_selection();
    rig.until("plain Tile ready", |r| {
        !r.app.ui.get_editor().tile_selected && r.has("CPU, row 1, column 1, 1 by 1")
    });
    let plain_rect = offset(
        rect_of(&rig.one("CPU, row 1, column 1, 1 by 1", AccessibleRole::Button)),
        reference(&rig),
    );
    let toolbar_before = offset(
        rect_of(&rig.one("Page: Page 1", AccessibleRole::Groupbox)),
        reference(&rig),
    );

    // Restyle that Tile into a styled PC meter ("level") and verify identical rect & toolbar.
    worker(&rig).dispatch(Command::Edit(Edit::Renderer {
        tile: tile_id,
        appearance: Appearance::Live {
            render: TileRender::Meter,
            streams: [("value".to_owned(), StreamType::Number)].into(),
            unit: None,
            warn: None,
            style: Some("level".into()),
            input: false,
            action: Action::Widget {
                source: "this_pc".into(),
                field: "cpu_pct".into(),
                account: String::new(),
            },
        },
    }));
    rig.until("MeterLevel on the canvas", |r| {
        ElementHandle::find_by_element_type_name(&r.app.ui, "MeterLevel").count() == 1
    });
    let styled_rect = offset(
        rect_of(&rig.one("CPU, row 1, column 1, 1 by 1", AccessibleRole::Button)),
        reference(&rig),
    );
    assert_same_rect(styled_rect, plain_rect, "styled vs plain 1x1 rect");
    assert_same_rect(
        offset(
            rect_of(&rig.one("Page: Page 1", AccessibleRole::Groupbox)),
            reference(&rig),
        ),
        toolbar_before,
        "toolbar stayed still",
    );

    // Select, nudge right, grow down, and drag to another cell.
    rig.one("CPU, row 1, column 1, 1 by 1", AccessibleRole::Button)
        .mock_single_click(slint::platform::PointerEventButton::Left);
    rig.until("styled Tile selected", |r| {
        r.app.ui.get_editor().tile_selected
    });
    let key = |key: Key, shift: bool| {
        let window = rig.app.ui.window();
        if shift {
            window.dispatch_event(WindowEvent::KeyPressed {
                text: Key::Shift.into(),
            });
        }
        window.dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        window.dispatch_event(WindowEvent::KeyReleased { text: key.into() });
        if shift {
            window.dispatch_event(WindowEvent::KeyReleased {
                text: Key::Shift.into(),
            });
        }
    };
    key(Key::RightArrow, false);
    rig.until("styled Tile moved right", |r| {
        r.has("CPU, row 1, column 2, 1 by 1")
    });
    key(Key::DownArrow, true);
    rig.until("styled Tile resized 2x1", |r| {
        r.has("CPU, row 1, column 2, 2 by 1")
    });
    let styled_2x1 = rect_of(&rig.one("CPU, row 1, column 2, 2 by 1", AccessibleRole::Button));
    let meter_2x1 = rect_of(
        &ElementHandle::find_by_element_type_name(&rig.app.ui, "MeterTile")
            .next()
            .expect("MeterTile after resize"),
    );
    assert_same_rect(meter_2x1, styled_2x1, "MeterTile matches resized 2x1 rect");

    // Drag to row 2, column 3.
    let tile_el = rig.one("CPU, row 1, column 2, 2 by 1", AccessibleRole::Button);
    let target = rig.one("Add Tile, row 2, column 3", AccessibleRole::Button);
    let corner = target.absolute_position();
    let size = target.size();
    tile_el.mock_drag(
        slint::LogicalPosition::new(corner.x + size.width / 2.0, corner.y + size.height / 2.0),
        slint::platform::PointerEventButton::Left,
    );
    rig.until("styled Tile dragged to row 2, column 3", |r| {
        r.has("CPU, row 2, column 3, 2 by 1")
    });

    // Place a plain Tile at row 1, column 2 resized to 2x1 and verify its rect matches styled_2x1.
    add_at(&rig, 0, 1, "Press a key");
    let plain_id = tools(&rig).tile.to_string();
    worker(&rig).dispatch(Command::Edit(Edit::Resize {
        tile: plain_id,
        row_span: 2,
        col_span: 1,
    }));
    rig.app.ui.invoke_editor_clear_selection();
    rig.until("plain 2x1 at row 1, column 2", |r| {
        !r.app.ui.get_editor().tile_selected && r.has("Tile, row 1, column 2, 2 by 1")
    });
    let plain_2x1 = rect_of(&rig.one("Tile, row 1, column 2, 2 by 1", AccessibleRole::Button));
    assert_same_rect(styled_2x1, plain_2x1, "styled vs plain 2x1 rect");
}
