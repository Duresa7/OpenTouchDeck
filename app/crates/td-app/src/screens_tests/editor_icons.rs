use super::*;
use crate::{EditorTools, IconPicker};
use slint::Model;
use td_companion::{
    editor::{AddTarget, Command, CommandKind, Worker},
    features::brandfetch::{ApiKey, BrandfetchSession},
    jobs::Jobs,
};
use td_core::{
    app_dirs::Dirs,
    layout::{Tile, TileRender},
};
use td_host::{
    catalog::{Error, Fetcher},
    testing::{listed, tarball},
};

const PACK_HIT: &str = "star, Mono";
const BRAND_HIT: &str = "Example Music, music.example";

struct PackRegistry(Vec<u8>);

impl Fetcher for PackRegistry {
    fn fetch(&self, _: &str) -> Result<Vec<u8>, Error> {
        Ok(self.0.clone())
    }
}

fn with_pack(width: f32) -> Rig {
    let icons = br#"{"prefix":"mono","icons":{"star":{"body":"<path d=\"M0 0h16v16z\"/>"}}}"#;
    let archive = tarball(&[("package/icons.json", icons)]);
    let rig = Rig::start_with_packs(
        width,
        vec![listed("mono", &archive)],
        Box::new(PackRegistry(archive)),
    );
    rig.runtime.block_on(async {
        let packs = rig.handle().icon_packs();
        packs.set_enabled(true).await.unwrap();
        packs.install("mono").await.unwrap();
    });
    rig
}

fn enable_brandfetch(rig: &Rig, with_credentials: bool) {
    let session = BrandfetchSession::new(
        rig.handle(),
        Dirs {
            config: rig.dir.path().join("config"),
        },
    );
    // The mock Companion uses an in-memory keyring and FixtureHttp.
    rig.runtime.block_on(async {
        if with_credentials {
            session
                .save_client_id("fixture-client-id".into())
                .await
                .unwrap();
            session
                .save_key(ApiKey::from("fixture-brandfetch-private-value"))
                .await
                .unwrap();
        }
        session.set_enabled(true).await.unwrap();
    });
}

fn worker(rig: &Rig) -> Worker {
    rig.screens.editor_workers().pop().expect("an editor")
}

fn selected_tile(rig: &Rig) -> Option<Tile> {
    let view = worker(rig).view();
    let selected = view.tile?;
    view.layout?
        .pages
        .into_iter()
        .flat_map(|page| page.tiles)
        .find(|row| row.tile.id == selected)
        .map(|row| row.tile)
}

fn start_editor(rig: &Rig) {
    rig.plug("mock0001", BoardKind::Device);
    rig.app.ui.set_page(Page::Layout);
    rig.app.ui.invoke_editor_shown();
    rig.until("Start blank", |r| r.has("Start blank"));
    rig.press("Start blank");
    rig.until("the blank Layout", |r| {
        r.app.ui.get_editor().state == "ready"
    });
    rig.app.ui.invoke_editor_add_tile(0, 0);
    rig.press("Press a key");
    rig.until("the selected key Tile", |r| {
        r.app.ui.get_editor().tile_selected
    });
    // Its page opened in the picker; Done closes it.
    rig.until("the key's page", |r| r.has("Done"));
    rig.press("Done");
}

fn open_look(rig: &Rig) {
    if !rig.has("Style") {
        rig.press("More");
    }
    rig.press("Style");
    rig.until("Tile style", |r| r.has("Tile style"));
}

fn open_icon_picker(rig: &Rig) {
    open_look(rig);
    rig.press("Choose icon");
    rig.until("the icon picker", |r| r.has("Search icons"));
}

fn choose_pack_hit(rig: &Rig) {
    rig.press("Icon packs");
    rig.until("the installed pack", |r| r.has(PACK_HIT));
    rig.one("Search icons", AccessibleRole::TextInput)
        .set_accessible_value("star");
    rig.until("the search for star", |r| {
        r.app.ui.global::<IconPicker>().get_query() == "star" && r.has(PACK_HIT)
    });
    rig.press(PACK_HIT);
}

fn file_icon(rig: &Rig) -> bool {
    let icon = selected_tile(rig).and_then(|tile| tile.icon);
    icon.as_deref()
        .and_then(|icon| icon.strip_prefix("file:"))
        .is_some_and(|id| {
            id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
}

#[test]
fn look_offers_choose_icon_only_for_plain_tiles() {
    let rig = Rig::start(960.0);
    rig.ports
        .board("mock0001", BoardKind::Device)
        .set_gif_capabilities(true);
    start_editor(&rig);
    open_look(&rig);
    assert!(rig.has("Choose icon"));
    rig.press("Close");

    worker(&rig).dispatch(Command::AddGif {
        file: "sample.gif".into(),
        bytes: include_bytes!("../../../../../firmware/tools/fixtures/gif/normalizer-24.gif")
            .to_vec(),
        target: AddTarget::Cell { row: 0, col: 1 },
    });
    rig.until("the GIF Tile", |r| {
        selected_tile(r).is_some_and(|tile| tile.render == Some(TileRender::Gif))
            && r.app.ui.global::<EditorTools>().get_state().label == "GIF"
    });
    open_look(&rig);
    assert!(!rig.has("Choose icon"));
    rig.press("Close");

    let preset = rig
        .app
        .ui
        .global::<EditorTools>()
        .get_presets()
        .iter()
        .find(|preset| preset.integration == "this_pc" && preset.id == "cpu_pct")
        .expect("the CPU usage Preset");
    rig.app.ui.invoke_editor_add_tile(0, 2);
    // The Preset list's buttons aren't reliably in the headless tree after the GIF popover, so
    // choose the Preset the way its button does.
    rig.app
        .ui
        .global::<EditorTools>()
        .invoke_preset(preset.integration.clone(), preset.id.clone());
    rig.until("the selected CPU usage Live tile", |r| {
        selected_tile(r).is_some_and(|tile| {
            tile.render == Some(TileRender::Graph)
                && r.app.ui.global::<EditorTools>().get_state().tile == tile.id.as_str()
        })
    });
    open_look(&rig);
    assert!(!rig.has("Choose icon"));
}

#[test]
fn picking_a_pack_icon_sets_a_file_icon_and_draws_it() {
    let rig = with_pack(960.0);
    start_editor(&rig);
    open_icon_picker(&rig);
    choose_pack_hit(&rig);
    rig.until("the file icon in the draft and canvas", |r| {
        file_icon(r)
            && r.app
                .ui
                .get_editor_tiles()
                .row_data(0)
                .is_some_and(|tile| tile.has_icon)
    });
    assert_eq!(rig.app.ui.global::<EditorTools>().get_popup(), "look");
}

#[test]
fn escape_during_a_pick_returns_to_look_without_applying_the_icon() {
    struct ReleaseJobs<'a>(&'a Jobs);
    impl Drop for ReleaseJobs<'_> {
        fn drop(&mut self) {
            self.0.release();
        }
    }

    let rig = with_pack(960.0);
    start_editor(&rig);
    open_icon_picker(&rig);
    let handle = rig.handle();
    let jobs = handle.jobs();
    jobs.hold();
    let gate = ReleaseJobs(jobs);
    choose_pack_hit(&rig);
    rig.until("the icon to start preparing", |r| {
        r.has("Preparing the icon…")
    });

    let window = rig.app.ui.window();
    window.dispatch_event(WindowEvent::KeyPressed {
        text: Key::Escape.into(),
    });
    window.dispatch_event(WindowEvent::KeyReleased {
        text: Key::Escape.into(),
    });
    rig.until("Tile look", |r| r.has("Choose icon"));
    assert_eq!(rig.app.ui.global::<EditorTools>().get_popup(), "look");
    drop(gate);
    rig.until("the pick to settle", |r| {
        jobs.list().iter().all(|job| job.state.finished())
            && !r.app.ui.global::<IconPicker>().get_busy()
    });

    // Queue a selection after any edit from the pick so the draft includes all prior edits.
    let worker = worker(&rig);
    let view = worker.view();
    let number = view.outcome.as_ref().map_or(0, |outcome| outcome.number);
    worker.dispatch(Command::Select {
        page: view.page.expect("the blank Layout's Page"),
        tile: view.tile,
    });
    rig.until("the selection to finish", |_| {
        worker.view().outcome.is_some_and(|outcome| {
            outcome.number > number && outcome.command == CommandKind::Select
        })
    });
    assert!(selected_tile(&rig).is_some_and(|tile| tile.icon.is_none()));
}

#[test]
fn brandfetch_without_keys_links_to_its_page() {
    let rig = Rig::start(960.0);
    enable_brandfetch(&rig, false);
    start_editor(&rig);
    open_icon_picker(&rig);
    rig.press("Brandfetch");
    rig.until("the Brandfetch setup link", |r| {
        r.text_containing("Add your Brandfetch client ID and API key")
            && r.has("Open Brandfetch logos")
    });
    rig.press("Open Brandfetch logos");
    rig.until("the Brandfetch logos page", |r| {
        r.app.ui.get_page() == Page::Plugins && r.app.ui.get_sub() == "plugin:brandfetch"
    });
}

#[test]
fn brandfetch_with_keys_picks_a_fixture_logo() {
    let rig = Rig::start(960.0);
    enable_brandfetch(&rig, true);
    start_editor(&rig);
    open_icon_picker(&rig);
    rig.press("Brandfetch");
    rig.until("the brand search field", |r| r.has("Search brands"));
    assert!(rig.has(
        "Logos come from Brandfetch through your own API key, so your Brandfetch terms apply."
    ));
    rig.type_and_enter("Search brands", "example");
    rig.until("the fixture brand", |r| r.has(BRAND_HIT));
    rig.press(BRAND_HIT);
    rig.until("the logo on the Tile", file_icon);
}

#[test]
fn remove_icon_clears_it() {
    let rig = with_pack(960.0);
    start_editor(&rig);
    open_icon_picker(&rig);
    choose_pack_hit(&rig);
    rig.until("Remove icon", |r| r.has("Remove icon"));
    rig.press("Remove icon");
    rig.until("the Tile without its icon", |r| {
        selected_tile(r).is_some_and(|tile| tile.icon.is_none())
            && r.app
                .ui
                .get_editor_tiles()
                .row_data(0)
                .is_some_and(|tile| !tile.has_icon)
            && !r.has("Remove icon")
    });
}

#[test]
fn at_the_largest_text_size_the_picker_fits_the_narrowest_window() {
    let rig = with_pack(500.0);
    enable_brandfetch(&rig, true);
    start_editor(&rig);
    look::apply(
        &rig.app.ui,
        &look::Look {
            text_scale: 2.25,
            ..Default::default()
        },
    );
    open_icon_picker(&rig);
    rig.until("the built-in hits", |r| {
        r.app.ui.global::<IconPicker>().get_hits().row_count() > 0
    });
    assert_fits(&rig, 500.0, "Built-in icon picker");

    rig.press("Icon packs");
    rig.until("the pack hit", |r| r.has(PACK_HIT));
    assert_fits(&rig, 500.0, "Icon packs picker");

    rig.press("Brandfetch");
    rig.until("the brand search field", |r| r.has("Search brands"));
    rig.type_and_enter("Search brands", "example");
    // At this size the brand row can sit below the picker's visible area, so wait on the model.
    rig.until("the fixture brand", |r| {
        r.app
            .ui
            .global::<IconPicker>()
            .get_hits()
            .iter()
            .any(|hit| format!("{}, {}", hit.name, hit.detail) == BRAND_HIT)
    });
    assert_fits(&rig, 500.0, "Brandfetch picker");
}
