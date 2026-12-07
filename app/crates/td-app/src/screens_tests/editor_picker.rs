//! The docked Tile action picker in the window: Add Tile, search by old names, the action's
//! page, and Shows and Draw as editing the stored Tile.
use super::*;
use slint::Model;
use td_core::layout::{Action, Tile, TileRender};

fn worker(rig: &Rig) -> td_companion::editor::Worker {
    rig.screens.editor_workers().pop().expect("an editor")
}

fn selected(rig: &Rig) -> Option<Tile> {
    let view = worker(rig).view();
    let id = view.tile?;
    view.layout?
        .pages
        .into_iter()
        .flat_map(|p| p.tiles)
        .find(|t| t.tile.id == id)
        .map(|t| t.tile)
}

fn start(rig: &Rig) {
    rig.plug("mock0001", BoardKind::Device);
    rig.app.ui.set_page(Page::Layout);
    rig.app.ui.invoke_editor_shown();
    rig.until("Start blank", |r| r.has("Start blank"));
    rig.press("Start blank");
    rig.until("the blank Layout", |r| {
        r.app.ui.get_editor().state == "ready"
    });
}

#[test]
fn add_tile_searches_old_names_and_opens_the_new_tiles_page() {
    let rig = Rig::start(1200.0);
    start(&rig);
    rig.app.ui.invoke_editor_add_tile(0, 0);
    rig.until("the picker", |r| r.has("Add Tile picker"));
    let tools = rig.app.ui.global::<EditorTools>();
    assert_eq!(tools.get_picker(), "add");
    assert!(rig.has("Sticky modifier"));
    tools.set_picker_query("launch".into());
    tools.invoke_picker_filter();
    rig.until("the old name beside the row", |r| r.has("Launch program"));
    rig.press("Open an app");
    rig.until("the new Tile's page", |r| {
        let tools = r.app.ui.global::<EditorTools>();
        tools.get_picker() == "action"
            && tools.get_picker_detail()
            && tools.get_picker_page().name == "Open an app"
    });
    assert!(matches!(
        selected(&rig).unwrap().action,
        Action::Launch { .. }
    ));
    rig.press("Actions");
    rig.until("the list", |r| {
        !r.app.ui.global::<EditorTools>().get_picker_detail()
    });
    let tools = rig.app.ui.global::<EditorTools>();
    let current: Vec<_> = tools
        .get_picker_rows()
        .iter()
        .filter(|r| r.current)
        .map(|r| r.name.to_string())
        .collect();
    assert_eq!(current, ["Open an app"]);
    tools.set_picker_query("zzz".into());
    tools.invoke_picker_filter();
    rig.until("No match", |r| r.has("No match"));
    rig.press("Close");
    rig.until("the picker closed", |r| {
        r.app.ui.global::<EditorTools>().get_picker().is_empty()
    });
}

#[test]
fn shows_and_draw_as_change_the_stored_field_and_the_canvas_tile() {
    let rig = Rig::start(1200.0);
    start(&rig);
    rig.app.ui.invoke_editor_add_tile(0, 0);
    rig.until("the picker", |r| r.has("Add Tile picker"));
    rig.app
        .ui
        .global::<EditorTools>()
        .invoke_picker_choose("this_pc:memory".into());
    rig.until("the Memory use page", |r| {
        let tools = r.app.ui.global::<EditorTools>();
        tools.get_picker_detail() && tools.get_picker_page().name == "Memory use"
    });
    let page = rig.app.ui.global::<EditorTools>().get_picker_page();
    let shows: Vec<String> = page.shows.iter().map(|s| s.to_string()).collect();
    assert_eq!(shows, ["Percent", "Used", "Total"]);
    let field = |rig: &Rig| match selected(rig).map(|t| t.action) {
        Some(Action::Widget { field, .. }) => field,
        _ => String::new(),
    };
    assert_eq!(field(&rig), "ram_pct");
    rig.app.ui.global::<EditorTools>().invoke_picker_shows(1);
    rig.until("Used", |r| field(r) == "ram_used_bytes");
    rig.until("the label follows", |r| {
        selected(r).is_some_and(|t| t.label == "Memory used")
            && r.app
                .ui
                .get_editor_tiles()
                .iter()
                .any(|t| t.label == "Memory used")
            && r.app
                .ui
                .global::<EditorTools>()
                .get_picker_page()
                .shows_index
                == 1
    });
    let draw: Vec<String> = rig
        .app
        .ui
        .global::<EditorTools>()
        .get_picker_page()
        .draw
        .iter()
        .map(|s| s.to_string())
        .collect();
    if draw.len() == 2 {
        let graph = selected(&rig).unwrap().render == Some(TileRender::Graph);
        rig.app
            .ui
            .global::<EditorTools>()
            .invoke_picker_draw(if graph { 0 } else { 1 });
        rig.until("Draw as", |r| {
            selected(r).is_some_and(|t| (t.render == Some(TileRender::Graph)) != graph)
        });
    }
    rig.press("Done");
    rig.until("the picker closed", |r| {
        r.app.ui.global::<EditorTools>().get_picker().is_empty()
    });
}

#[test]
fn opening_action_on_a_shift_tile_selects_shift() {
    let rig = Rig::start(1200.0);
    start(&rig);
    rig.app.ui.invoke_editor_add_tile(0, 0);
    rig.until("the picker", |r| r.has("Add Tile picker"));
    rig.press("Sticky modifier");
    rig.until("its page", |r| {
        let tools = r.app.ui.global::<EditorTools>();
        tools.get_picker_detail() && tools.get_picker_page().name == "Sticky modifier"
    });
    // No Bluetooth setting: Action::Mod has no sink.
    assert!(!rig.has("Type over Bluetooth"));
    rig.app.ui.global::<EditorTools>().invoke_picker_key(1);
    rig.until("Shift stored", |r| {
        selected(r).is_some_and(|t| {
            t.action
                == Action::Mod {
                    modifier: td_core::layout::Modifier::Shift,
                }
        })
    });
    rig.press("Done");
    rig.until("closed", |r| {
        r.app.ui.global::<EditorTools>().get_picker().is_empty()
    });
    rig.app.ui.global::<EditorTools>().invoke_open_action();
    rig.until("the page on Shift", |r| {
        let tools = r.app.ui.global::<EditorTools>();
        tools.get_picker_detail() && tools.get_picker_page().key_index == 1
    });
}

/// One click on a source in the Add Tile rail picks it: the first click isn't spent on focus.
#[test]
fn one_click_on_a_rail_source_picks_it() {
    let rig = Rig::start(1200.0);
    start(&rig);
    rig.app.ui.invoke_editor_add_tile(0, 0);
    rig.until("the picker", |r| r.has("Add Tile picker"));
    let tools = rig.app.ui.global::<EditorTools>();
    let sources: Vec<_> = tools.get_picker_sources().iter().collect();
    assert!(sources.len() > 2, "the rail lists its sources");
    for source in sources.iter().skip(1).chain(sources.iter().take(1)) {
        let name = source.name.to_string();
        rig.one(&name, AccessibleRole::Tab)
            .mock_single_click(slint::platform::PointerEventButton::Left);
        settle(&rig.app);
        assert_eq!(
            rig.app.ui.global::<EditorTools>().get_picker_source(),
            source.id,
            "one click on {name} picks it"
        );
    }
    // One click on an action row adds the Tile and opens its page.
    let first = rig
        .app
        .ui
        .global::<EditorTools>()
        .get_picker_rows()
        .iter()
        .find(|r| !r.header && r.enabled)
        .expect("an action row");
    rig.labelled(&first.name)
        .into_iter()
        .next()
        .expect("the row")
        .mock_single_click(slint::platform::PointerEventButton::Left);
    // The Tile is added through the editor's worker, so its page opens a moment later.
    rig.until(
        &format!("one click on {} opening its page", first.name),
        |r| r.app.ui.global::<EditorTools>().get_picker_detail(),
    );
}

#[test]
fn spotify_actions_are_refused_on_a_physical_device_with_the_reason() {
    use td_companion::editor::{AddTarget, Command};
    use td_host::integrations::spotify::{
        model::{SpotifyPageIntent, UnavailableReason},
        source::SpotifySource,
    };
    let rig = Rig::start(1200.0);
    let spotify = rig
        .handle()
        .integrations()
        .spotify()
        .expect("the Companion's Spotify source");
    spotify
        .dispatch(SpotifyPageIntent::SetEnabled(true))
        .unwrap();
    start(&rig);
    let reason = UnavailableReason::PhysicalDevice.message();

    // The picker lists Spotify's actions, disabled, with the reason, on the physical Device.
    rig.app.ui.invoke_editor_add_tile(0, 0);
    rig.until("the picker", |r| r.has("Add Tile picker"));
    let spotify_rows = |r: &Rig| {
        r.app
            .ui
            .global::<EditorTools>()
            .get_picker_rows()
            .iter()
            .filter(|row| row.source == "spotify" && !row.header)
            .collect::<Vec<_>>()
    };
    rig.until("Spotify's rows", |r| {
        r.app.ui.global::<EditorTools>().invoke_picker_filter();
        spotify_rows(r).len() == 2
    });
    for row in spotify_rows(&rig) {
        assert!(!row.enabled, "{}", row.name);
        assert_eq!(row.reason, reason, "{}", row.name);
    }

    // A choice that still arrives places nothing.
    let tiles = |r: &Rig| {
        worker(r)
            .view()
            .layout
            .map_or(0, |l| l.pages.iter().map(|p| p.tiles.len()).sum::<usize>())
    };
    let before = tiles(&rig);
    rig.app
        .ui
        .global::<EditorTools>()
        .invoke_picker_choose("spotify:now-playing".into());
    settle(&rig.app);
    assert_eq!(tiles(&rig), before);
    rig.press("Close");

    // A Spotify Tile already in the Layout says why in the Tile panel.
    let summary = rig
        .handle()
        .integrations()
        .summaries()
        .into_iter()
        .find(|s| s.id == "spotify")
        .unwrap();
    let preset = summary.presets[0].clone();
    worker(&rig).dispatch(Command::PlacePreset {
        preset,
        integration: "spotify".into(),
        streams: summary.streams.clone(),
        draws_graphs: false,
        target: AddTarget::Cell { row: 0, col: 0 },
    });
    rig.until("the Spotify Tile", |r| tiles(r) == before + 1);
    let view = worker(&rig).view();
    let (page, tile) = view
        .layout
        .unwrap()
        .pages
        .into_iter()
        .find_map(|p| {
            p.tiles
                .iter()
                .find(|t| matches!(&t.tile.action, Action::Widget { source, .. } if source == "spotify"))
                .map(|t| (p.id.clone(), t.tile.id.clone()))
        })
        .unwrap();
    worker(&rig).dispatch(Command::Select {
        page,
        tile: Some(tile),
    });
    rig.until("the Tile panel's reason", |r| {
        r.app.ui.global::<EditorTools>().get_state().unavailable == reason
    });
    assert!(rig.text_containing(reason));
}
