use super::*;
use crate::{IconPacks, Integrations};
use serde_json::json;
use slint::Model;
use std::io::{BufRead, BufReader, Read, Write};

const KEY: &str = "fixture-private-value";

fn page(rig: &Rig) -> crate::IntegrationPage {
    rig.app.ui.global::<Integrations>().get_page()
}

fn page_id(rig: &Rig) -> String {
    rig.app.ui.global::<Integrations>().get_page_id().into()
}

fn enabled(rig: &Rig, id: &str) -> bool {
    rig.handle().integrations().enabled(id)
}

fn secret_set(rig: &Rig, id: &str, field: &str) -> bool {
    rig.handle().integrations().view(id).unwrap().secrets[field].set
}

/// Types into a field without committing it, as a person typing does.
fn type_in(rig: &Rig, label: &str, text: &str) {
    rig.one(label, AccessibleRole::TextInput)
        .set_accessible_value(text);
}

/// Flips a switch once it takes input. While a flip is saving, the switch is disabled, and
/// the Companion can report the new state a moment before the switch frees up.
fn flip(rig: &Rig, name: &str) {
    rig.until("the switch to be enabled", |r| switch_enabled(r, name));
    rig.one(name, AccessibleRole::Switch)
        .invoke_accessible_default_action();
}

fn switch_enabled(rig: &Rig, name: &str) -> bool {
    rig.one(name, AccessibleRole::Switch).accessible_enabled() == Some(true)
}

fn wait_for_switch(rig: &Rig, id: &str, name: &str, on: bool) {
    let state = if on { "on" } else { "off" };
    rig.until(&format!("{name} to turn {state}"), |r| {
        enabled(r, id) == on && checked(r, name) == on && switch_enabled(r, name)
    });
}

fn checked(rig: &Rig, name: &str) -> bool {
    rig.one(name, AccessibleRole::Switch)
        .accessible_checked()
        .unwrap()
}

/// The tiles of the Plugins grid named `name`: buttons labelled with the name and then the state
/// in words ("Media, On", "Mono, Not installed").
pub(super) fn tiles(rig: &Rig, name: &str) -> Vec<ElementHandle> {
    let prefix = format!("{name}, ");
    rig.app
        .ui
        .root_element()
        .query_descendants()
        .match_accessible_role(AccessibleRole::Button)
        .find_all()
        .into_iter()
        .filter(|e| {
            e.accessible_label().is_some_and(|label| {
                label
                    .strip_prefix(prefix.as_str())
                    .is_some_and(|state| !state.contains(", "))
            })
        })
        .collect()
}

pub(super) fn has_tile(rig: &Rig, name: &str) -> bool {
    !tiles(rig, name).is_empty()
}

/// The one tile named `name`.
pub(super) fn tile(rig: &Rig, name: &str) -> ElementHandle {
    let found = tiles(rig, name);
    assert_eq!(found.len(), 1, "tiles named {name:?}");
    found.into_iter().next().unwrap()
}

/// What the tile says of its state: "On", "Problem: needs attention", "Installed".
pub(super) fn tile_state(rig: &Rig, name: &str) -> String {
    let label = tile(rig, name).accessible_label().unwrap();
    label[name.len() + 2..].to_owned()
}

/// Opens the tile's page, as Enter or a click does.
pub(super) fn press_tile(rig: &Rig, name: &str) {
    tile(rig, name).invoke_accessible_default_action();
}

/// The Plugins list, with its tiles read.
fn open_list(rig: &Rig) {
    rig.go(Page::Plugins, "");
    rig.until("the Plugins list", |r| {
        has_tile(r, "CLIProxyAPI") && has_tile(r, "Custom")
    });
}

/// A plugin's page, opened from its tile in the list.
fn open_plugin(rig: &Rig, name: &str, id: &str) {
    press_tile(rig, name);
    rig.until(&format!("{name}'s page"), |r| {
        page_id(r) == id && r.has(&format!("{name} on"))
    });
}

/// The tile's state, as a screen reader hears it in its name: "CLIProxyAPI, Off".
fn row_says(rig: &Rig, name: &str, word: &str) -> bool {
    has_tile(rig, name) && tile_state(rig, name) == word
}

/// A row's ⓘ: what it says, as a screen reader reads its description.
fn info(rig: &Rig, about: &str) -> String {
    let label = format!("About {about}");
    if !rig.has(&label) {
        let tips: Vec<String> = rig
            .app
            .ui
            .root_element()
            .query_descendants()
            .match_predicate(|e| {
                e.accessible_label()
                    .is_some_and(|l| l.starts_with("About "))
            })
            .find_all()
            .into_iter()
            .filter_map(|e| e.accessible_label().map(String::from))
            .collect();
        panic!("no {label:?}; the page has {tips:?}");
    }
    rig.one(&label, AccessibleRole::Button)
        .accessible_description()
        .unwrap_or_default()
        .into()
}

fn key(rig: &Rig, key: Key, control: bool) {
    let window = rig.app.ui.window();
    if control {
        window.dispatch_event(WindowEvent::KeyPressed {
            text: Key::Control.into(),
        });
    }
    window.dispatch_event(WindowEvent::KeyPressed { text: key.into() });
    window.dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    if control {
        window.dispatch_event(WindowEvent::KeyReleased {
            text: Key::Control.into(),
        });
    }
}

/// Types into a many-line field and commits it with Ctrl+Enter, as its description says.
fn type_and_commit(rig: &Rig, label: &str, text: &str) {
    rig.focus_and_type(label, text);
    key(rig, Key::Return, true);
}

#[test]
fn mock_startup_opens_the_requested_integrations_page() {
    for (requested, id, label) in [
        ("integrations", "", "CLIProxyAPI, Off"),
        ("plugins", "", "CLIProxyAPI, Off"),
        ("integration:cliproxyapi", "cliproxyapi", "Management key"),
        ("plugin:cliproxy", "cliproxyapi", "Management key"),
        ("plugin:pc", "this_pc", "PC on"),
        ("icon-packs", "", "Import an Icon pack file"),
        ("brandfetch", "brandfetch", "Brandfetch on"),
        ("integration:brandfetch", "brandfetch", "Brandfetch on"),
    ] {
        let rig = Rig::start_at(960.0, Some(requested), |_| {});
        assert_eq!(rig.app.ui.get_page(), Page::Plugins, "{requested}");
        rig.until(requested, |r| page_id(r) == id && r.has(label));
    }
}

/// Presses a secret's own Save once it has something to save.
fn save(rig: &Rig, label: &str) {
    rig.until(&format!("{label:?} to be enabled"), |r| {
        r.one(label, AccessibleRole::Button).accessible_enabled() == Some(true)
    });
    rig.press(label);
}

fn back(rig: &Rig) {
    rig.press("Back to Plugins");
    rig.until("the list", |r| {
        page_id(r).is_empty() && has_tile(r, "CLIProxyAPI")
    });
}

fn list_count(rig: &Rig, title: &str) -> Option<usize> {
    rig.one(title, AccessibleRole::List).accessible_item_count()
}

/// The count a category's tab gives: "Icons, 8".
fn tab_count(rig: &Rig, name: &str) -> usize {
    let prefix = format!("{name}, ");
    rig.app
        .ui
        .root_element()
        .query_descendants()
        .match_accessible_role(AccessibleRole::Tab)
        .find_all()
        .into_iter()
        .find_map(|tab| {
            tab.accessible_label()
                .and_then(|label| label.strip_prefix(prefix.as_str())?.parse().ok())
        })
        .unwrap_or_else(|| panic!("no {name} tab"))
}

/// Opens a category's tab ("Icons"), as a click does. The All tab shows one row of each.
pub(super) fn pick_tab(rig: &Rig, name: &str) {
    let prefix = format!("{name}, ");
    let tab = rig
        .app
        .ui
        .root_element()
        .query_descendants()
        .match_accessible_role(AccessibleRole::Tab)
        .find_all()
        .into_iter()
        .find(|tab| {
            tab.accessible_label()
                .is_some_and(|label| label.starts_with(prefix.as_str()))
        })
        .unwrap_or_else(|| panic!("no {name} tab"));
    tab.invoke_accessible_default_action();
    rig.until(&format!("the {name} tab"), |_| {
        tab.accessible_item_selected() == Some(true)
    });
}

#[test]
fn show_all_opens_the_category_that_holds_more_than_one_row() {
    // Four columns fit, and the Icons hold Brandfetch and every curated pack.
    let rig = Rig::start(600.0);
    open_list(&rig);
    rig.until("the packs", |r| tab_count(r, "Icons") > 4);
    let icons = tab_count(&rig, "Icons");
    let shown = list_count(&rig, "Icons").unwrap();
    assert!(shown < icons, "the All tab shows one row of {icons} Icons");
    // The plugins' sections fit in a row, so they offer no Show all.
    assert!(!rig.has("Show all Audio, 3"));

    rig.press(&format!("Show all Icons, {icons}"));
    rig.until("the Icons tab", |r| {
        r.one(&format!("Icons, {icons}"), AccessibleRole::Tab)
            .accessible_item_selected()
            == Some(true)
    });
    assert_eq!(list_count(&rig, "Icons"), Some(icons));
    assert!(!has_tile(&rig, "Media"));
    // A pack's tile opens its page.
    let tile_of_pack = rig
        .app
        .ui
        .root_element()
        .query_descendants()
        .match_accessible_role(AccessibleRole::Button)
        .find_all()
        .into_iter()
        .find(|e| {
            e.accessible_label()
                .is_some_and(|l| l.ends_with(", Not installed") || l.ends_with(", Installed"))
        })
        .expect("a pack's tile");
    tile_of_pack.invoke_accessible_default_action();
    rig.until("a pack's page", |r| r.app.ui.get_sub().starts_with("pack:"));
}

#[test]
fn the_arrow_keys_move_between_tiles_across_sections() {
    let rig = Rig::start(960.0);
    open_list(&rig);
    // Tab from the search reaches the first tile, Media; the arrows go from there, and Enter
    // opens the tile they reach.
    let from_media = |keys: &[Key], sub: &str| {
        rig.one("Search plugins", AccessibleRole::TextInput)
            .mock_single_click(slint::platform::PointerEventButton::Left);
        key(&rig, Key::Tab, false);
        for &k in keys {
            key(&rig, k, false);
        }
        key(&rig, Key::Return, false);
        let plugin = sub.strip_prefix("plugin:").unwrap();
        let id = crate::nav::integration_id(plugin);
        // Back closes the session. Wait for it to open as well as for the route to change.
        rig.until(sub, |r| r.app.ui.get_sub() == sub && page_id(r) == id);
        back(&rig);
    };
    from_media(&[], "plugin:media");
    from_media(&[Key::RightArrow], "plugin:spotify");
    from_media(&[Key::RightArrow, Key::RightArrow], "plugin:volume");
    // Left at the first tile stays there.
    from_media(&[Key::LeftArrow], "plugin:media");
    // Down goes to the next section, in the same column or its last tile.
    from_media(&[Key::DownArrow], "plugin:pc");
    from_media(&[Key::RightArrow, Key::DownArrow], "plugin:pc");
    from_media(
        &[Key::DownArrow, Key::DownArrow, Key::RightArrow],
        "plugin:custom",
    );
    // Right past a section's last tile goes on to the next section's first.
    from_media(
        &[Key::RightArrow, Key::RightArrow, Key::RightArrow],
        "plugin:pc",
    );
    // Up comes back.
    from_media(&[Key::DownArrow, Key::DownArrow, Key::UpArrow], "plugin:pc");
}

/// The tiles a section's grid draws now, left to right, top to bottom.
fn section_tiles(rig: &Rig, title: &str) -> Vec<ElementHandle> {
    let mut found: Vec<ElementHandle> = rig
        .one(title, AccessibleRole::List)
        .query_descendants()
        .match_accessible_role(AccessibleRole::Button)
        .find_all();
    found.sort_by(|a, b| {
        let (a, b) = (a.absolute_position(), b.absolute_position());
        (a.y, a.x).partial_cmp(&(b.y, b.x)).unwrap()
    });
    found
}

#[test]
fn the_all_tab_shows_one_full_row_per_section_and_the_arrows_stop_there() {
    // 520 px holds three columns: the All tab showed a fourth Icons tile on a row of its own.
    let rig = Rig::start(520.0);
    open_list(&rig);
    rig.until("the packs", |r| tab_count(r, "Icons") > 4);
    let icons = tab_count(&rig, "Icons");
    let tiles = section_tiles(&rig, "Icons");
    let shown = list_count(&rig, "Icons").unwrap();
    assert_eq!(tiles.len(), shown, "the list counts the tiles it draws");
    // One row: every tile on the first tile's line, and the row full: one more tile, with the
    // same gap, would end past the grid's right edge.
    let first = tiles[0].absolute_position();
    assert!(tiles.iter().all(|t| t.absolute_position().y == first.y));
    let width = tiles[0].size().width;
    let pitch = tiles[1].absolute_position().x - first.x;
    let grid = rig.one("Icons", AccessibleRole::List);
    let grid_right = grid.absolute_position().x + grid.size().width;
    let next_right = first.x + pitch * shown as f32 + width;
    assert!(
        next_right > grid_right + 0.5,
        "{shown} Icons tiles leave room for another in the row"
    );
    // Show all offers the rest.
    assert!(shown < icons);
    assert!(rig.has(&format!("Show all Icons, {icons}")));

    // Right from the last tile shown stays on it, rather than reaching a tile the All tab hides.
    // At 960 px the search sits beside the tabs, so Tab from it reaches the first tile.
    rig.app
        .ui
        .window()
        .set_size(LogicalSize::new(960.0, 2000.0));
    rig.until("a wider row", |r| list_count(r, "Icons") > Some(shown));
    let shown = list_count(&rig, "Icons").unwrap();
    assert!(shown < icons, "the wider row still hides some Icons");
    assert_eq!(section_tiles(&rig, "Icons").len(), shown);
    let others: usize = ["Audio", "System", "Developer"]
        .iter()
        .map(|t| list_count(&rig, t).unwrap())
        .sum();
    let open_after = |rights: usize| {
        rig.one("Search plugins", AccessibleRole::TextInput)
            .mock_single_click(slint::platform::PointerEventButton::Left);
        key(&rig, Key::Tab, false);
        for _ in 0..rights {
            key(&rig, Key::RightArrow, false);
        }
        key(&rig, Key::Return, false);
        rig.until("a pack's page", |r| r.app.ui.get_sub().starts_with("pack:"));
        let sub = rig.app.ui.get_sub().to_string();
        back(&rig);
        sub
    };
    let last = open_after(others + shown - 1);
    assert_eq!(open_after(others + shown), last);
    assert_eq!(open_after(others + shown + 2), last);
}

#[test]
fn the_plugins_tab_lists_every_plugin_by_category_and_opens_their_pages() {
    let rig = Rig::start(960.0);
    let tabs: Vec<String> = rig
        .app
        .ui
        .root_element()
        .query_descendants()
        .match_accessible_role(AccessibleRole::Tab)
        .find_all()
        .into_iter()
        .map(|tab| tab.accessible_label().unwrap().into())
        .collect();
    assert_eq!(tabs, ["Devices", "Layout", "Plugins", "Settings"]);
    rig.one("Plugins", AccessibleRole::Tab)
        .invoke_accessible_default_action();
    assert_eq!(rig.app.ui.get_page(), Page::Plugins);
    rig.until("the plugin list and the curated icon packs", |r| {
        has_tile(r, "CLIProxyAPI")
            && tab_count(r, "Audio") == 3
            && slint::Model::row_count(&r.app.ui.global::<crate::IconPacks>().get_curated()) > 0
    });

    // The six plugins by category, then the icon sources. Check each category on its own tab so
    // the test does not depend on how many tiles fit in one All-tab row.
    assert!(rig.has("Audio, 3"));
    assert!(rig.has("System, 1"));
    assert!(rig.has("Developer, 2"));
    let icons = tab_count(&rig, "Icons");
    assert!(icons >= 1, "Brandfetch leads the Icons");

    for (category, names) in [
        ("Audio", &["Media", "Spotify", "Volume"][..]),
        ("System", &["PC"][..]),
        ("Developer", &["CLIProxyAPI", "Custom"][..]),
        ("Icons", &["Brandfetch"][..]),
    ] {
        pick_tab(&rig, category);
        rig.until(&format!("{category} tiles"), |r| {
            names.iter().all(|name| has_tile(r, name))
        });
        for name in names {
            let state = tile_state(&rig, name);
            assert!(
                [
                    "On",
                    "Off",
                    "Connected",
                    "Waiting",
                    "Not set up",
                    "Problem: needs attention"
                ]
                .contains(&state.as_str()),
                "{name} says {state:?}"
            );
        }
        if category == "Developer" {
            assert_eq!(
                tile(&rig, "CLIProxyAPI").accessible_label().unwrap(),
                "CLIProxyAPI, Off"
            );
            assert!(!has_tile(&rig, "Media"));
            assert!(rig.labelled("Audio").is_empty());
        }
    }

    // Switching back to All brings every category back, and its tab counts all six plugins plus
    // the icon sources.
    rig.one(&format!("All, {}", 6 + icons), AccessibleRole::Tab)
        .invoke_accessible_default_action();
    rig.until("every category", |r| {
        has_tile(r, "Media") && has_tile(r, "CLIProxyAPI")
    });

    // The search hides the tiles it doesn't name.
    rig.one("Search plugins", AccessibleRole::TextInput)
        .set_accessible_value("VOL");
    rig.until("the search", |r| {
        has_tile(r, "Volume") && !has_tile(r, "Media")
    });
    assert!(!has_tile(&rig, "CLIProxyAPI"));
    rig.one("Search plugins", AccessibleRole::TextInput)
        .set_accessible_value("");
    rig.until("every tile", |r| {
        has_tile(r, "Media") && has_tile(r, "CLIProxyAPI")
    });

    // Their pages are places of their own, and the way back leads to the list.
    open_plugin(&rig, "CLIProxyAPI", "cliproxyapi");
    assert_eq!(rig.app.ui.get_sub(), "plugin:cliproxy");
    // The Tiles it adds to the picker.
    assert_eq!(list_count(&rig, "Tiles"), Some(4));
    back(&rig);
    press_tile(&rig, "Brandfetch");
    rig.until("the Brandfetch page", |r| page_id(r) == "brandfetch");
    assert_eq!(rig.app.ui.get_sub(), "plugin:brandfetch");
    back(&rig);
    assert_eq!(rig.app.ui.get_sub(), "");
}

#[test]
fn cliproxyapi_sets_up_switches_and_is_removed() {
    let rig = Rig::start(960.0);
    open_list(&rig);
    open_plugin(&rig, "CLIProxyAPI", "cliproxyapi");
    assert!(!checked(&rig, "CLIProxyAPI on"));

    // On before setup waits for it, with the switch on.
    flip(&rig, "CLIProxyAPI on");
    rig.until("Finish setup", |r| page(r).header == "Finish setup");
    assert!(checked(&rig, "CLIProxyAPI on"));
    assert!(!enabled(&rig, "cliproxyapi"));
    rig.until("the settings", |r| {
        r.has("Hub address") && r.has("About Management key")
    });
    assert!(info(&rig, "Management key").starts_with("Stored in "));

    // An http:// address off this PC warns before the key would travel.
    type_in(&rig, "Hub address", "http://hub.example");
    rig.until("the warning", |r| {
        r.text_containing("isn't on your network")
    });

    // The address without its key: it applies on Enter, the save names the key, and it stays
    // off.
    type_in(&rig, "Check every", "120");
    rig.type_and_enter("Hub address", "https://hub.example");
    rig.until("the missing key", |r| r.has("Enter the management key."));
    assert!(!enabled(&rig, "cliproxyapi"));

    // One Save with the key finishes setup and turns it on. The key never reaches the
    // accessibility tree.
    type_in(&rig, "Management key", KEY);
    let field = rig.one("Management key", AccessibleRole::TextInput);
    assert_eq!(field.accessible_value().unwrap(), "");
    assert!(!rig.text_containing(KEY));
    save(&rig, "Save the management key");
    rig.until("connected with the saved key", |r| {
        let page = page(r);
        page.tone == "ok"
            && page.header.starts_with("0 accounts · checked ")
            && r.has("Management key: Saved")
            && switch_enabled(r, "CLIProxyAPI on")
    });
    assert!(enabled(&rig, "cliproxyapi"));
    assert!(secret_set(&rig, "cliproxyapi", "management_key"));
    assert!(!rig.text_containing(KEY));
    let view = rig.handle().integrations().view("cliproxyapi").unwrap();
    assert_eq!(view.config["url"], json!("https://hub.example"));

    // Replace shows the field again; keeping the saved one puts "Saved" back.
    rig.press("Replace the management key");
    rig.until("the key field", |r| {
        !r.labelled("Management key").is_empty() && !r.has("Management key: Saved")
    });
    rig.press("Keep the saved one");
    rig.until("Saved", |r| r.has("Management key: Saved"));

    // The list says it is connected. Off and on again keep the address and the key.
    back(&rig);
    rig.until("Connected", |r| row_says(r, "CLIProxyAPI", "Connected"));
    open_plugin(&rig, "CLIProxyAPI", "cliproxyapi");
    flip(&rig, "CLIProxyAPI on");
    wait_for_switch(&rig, "cliproxyapi", "CLIProxyAPI on", false);
    back(&rig);
    rig.until("Off", |r| row_says(r, "CLIProxyAPI", "Off"));
    open_plugin(&rig, "CLIProxyAPI", "cliproxyapi");
    flip(&rig, "CLIProxyAPI on");
    wait_for_switch(&rig, "cliproxyapi", "CLIProxyAPI on", true);

    // Removed: the key forgotten, after a question, and the switch off.
    rig.until("the page", |r| r.has("Management key: Saved"));
    rig.press("Forget the management key");
    rig.until("the question", |r| r.has("Forget the management key?"));
    rig.press("Cancel");
    rig.until("the question to go", |r| {
        !r.has("Forget the management key?")
    });
    assert!(secret_set(&rig, "cliproxyapi", "management_key"));
    rig.press("Forget the management key");
    rig.until("the question", |r| r.has("Forget the management key?"));
    rig.press("Forget");
    rig.until("the key to go", |r| {
        !secret_set(r, "cliproxyapi", "management_key") && !r.has("Management key: Saved")
    });
    rig.until("Finish setup", |r| page(r).header == "Finish setup");
    flip(&rig, "CLIProxyAPI on");
    wait_for_switch(&rig, "cliproxyapi", "CLIProxyAPI on", false);
    back(&rig);
    let view = rig.handle().integrations().view("cliproxyapi").unwrap();
    assert!(!view.summary.enabled);
    assert!(!view.secrets["management_key"].set);
    rig.until("the row", |r| row_says(r, "CLIProxyAPI", "Off"));
}

fn http_source() -> String {
    json!([{
        "id": "temperature",
        "name": "Temperature",
        "kind": "number",
        "interval_s": 60,
        "input": {
            "type": "http",
            "url": "https://example.invalid/metrics",
            "value_path": "$.value",
            "headers": {"Authorization": "auth"}
        }
    }])
    .to_string()
}

#[test]
fn custom_sets_up_switches_and_is_removed() {
    let rig = Rig::start(960.0);
    open_list(&rig);
    open_plugin(&rig, "Custom", "custom");
    flip(&rig, "Custom on");
    rig.until("the setup page", |r| r.has("Custom sources (JSON)"));
    let sources = rig.one("Custom sources (JSON)", AccessibleRole::TextInput);
    assert_eq!(sources.accessible_value().unwrap(), "[]");
    // The rule about commands sits beside the one field the schema has.
    assert_eq!(
        info(&rig, "commands"),
        "A command runs only after you approve it on this PC."
    );

    // JSON that doesn't parse is refused under the field when Ctrl+Enter commits it.
    type_and_commit(&rig, "Custom sources (JSON)", "[{");
    rig.until("the error", |r| r.text_containing("Enter valid JSON."));
    assert!(!enabled(&rig, "custom"));

    // The sources and the header's secret save together and turn it on.
    type_in(&rig, "Custom sources (JSON)", &http_source());
    rig.until("the header's secret", |r| !r.labelled("Auth").is_empty());
    type_in(&rig, "Auth", KEY);
    save(&rig, "Save the auth");
    rig.until("saved", |r| {
        r.has("Auth: Saved") && enabled(r, "custom") && switch_enabled(r, "Custom on")
    });
    assert!(secret_set(&rig, "custom", "auth"));
    assert!(!rig.text_containing(KEY));
    // The saved sources come back pretty-printed, over several lines of the multi-line field.
    assert!(
        rig.one("Custom sources (JSON)", AccessibleRole::TextInput)
            .accessible_value()
            .unwrap()
            .contains('\n')
    );

    back(&rig);
    // The fixture's unreachable HTTP source can change the badge while Custom stays enabled.
    rig.until("the Custom row to show it is enabled", |r| {
        r.app
            .ui
            .global::<Integrations>()
            .get_rows()
            .iter()
            .any(|row| row.id == "custom" && row.checked && !row.locked)
    });
    open_plugin(&rig, "Custom", "custom");
    flip(&rig, "Custom on");
    wait_for_switch(&rig, "custom", "Custom on", false);
    flip(&rig, "Custom on");
    wait_for_switch(&rig, "custom", "Custom on", true);

    rig.until("the page", |r| r.has("Auth: Saved"));
    rig.press("Forget the auth");
    rig.until("the question", |r| r.has("Forget the auth?"));
    rig.press("Forget");
    rig.until("the secret to go", |r| {
        !secret_set(r, "custom", "auth") && !r.has("Auth: Saved")
    });
    flip(&rig, "Custom on");
    wait_for_switch(&rig, "custom", "Custom on", false);
    back(&rig);
    rig.until("Off", |r| row_says(r, "Custom", "Off"));
}

/// The session follows the Companion inside the runtime. Started outside it, a change made
/// elsewhere would never reach the open page.
#[test]
fn the_open_page_follows_a_change_made_elsewhere() {
    let rig = Rig::start(960.0);
    let integrations = rig.handle().integrations().clone();
    integrations
        .configure(
            "cliproxyapi",
            json!({"url": "https://hub.example", "interval_s": 120}),
        )
        .unwrap();
    integrations
        .secret_put("cliproxyapi", "management_key", KEY)
        .unwrap();
    open_list(&rig);
    open_plugin(&rig, "CLIProxyAPI", "cliproxyapi");
    rig.until("the address", |r| {
        r.has("Hub address")
            && r.one("Hub address", AccessibleRole::TextInput)
                .accessible_value()
                .unwrap()
                == "https://hub.example"
    });

    // Another window moves the hub: the page reads it again, and the key it forgot.
    integrations
        .configure(
            "cliproxyapi",
            json!({"url": "https://other.example", "interval_s": 120}),
        )
        .unwrap();
    rig.until("the new address", |r| {
        r.one("Hub address", AccessibleRole::TextInput)
            .accessible_value()
            .unwrap()
            == "https://other.example"
    });
}

fn hub() -> String {
    // The limits reset in 3 hours and 2 days.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    hub_with_usage(json!({
        "plan_type": "pro",
        "rate_limit": {
            "primary_window": {"used_percent": 42, "reset_at": now + 3 * 3600},
            "secondary_window": {"used_percent": 10, "reset_at": now + 2 * 86400}
        }
    }))
}

/// A CLIProxyAPI hub on this PC with one Codex account and a fixed usage reply.
fn hub_with_usage(usage: serde_json::Value) -> String {
    hub_with(
        json!({
            "provider": "codex",
            "label": "Work account with a long name",
            "status": "active",
            "auth_index": "fixture-index",
            "success": 1284567,
            "failed": 2,
            "recent_requests": [{"success": 5, "failed": 1}],
            "id_token": {"chatgpt_account_id": "fixture-account"}
        }),
        usage,
    )
}

/// A CLIProxyAPI hub on this PC with one account and a fixed usage reply.
fn hub_with(account: serde_json::Value, usage: serde_json::Value) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() {
                continue;
            }
            let mut length = 0;
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).is_err() || header.trim().is_empty() {
                    break;
                }
                if let Some((name, value)) = header.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0; length];
            let _ = reader.read_exact(&mut body);
            let reply = if line.starts_with("GET /v0/management/auth-files") {
                json!({"files": [account]})
            } else {
                json!({"status_code": 200, "body": usage.to_string()})
            }
            .to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
        }
    });
    url
}

#[test]
fn a_hub_lists_its_accounts_as_stacked_rows() {
    let rig = Rig::start(960.0);
    let integrations = rig.handle().integrations().clone();
    integrations
        .configure("cliproxyapi", json!({"url": hub(), "interval_s": 120}))
        .unwrap();
    integrations
        .secret_put("cliproxyapi", "management_key", KEY)
        .unwrap();
    integrations.set_enabled("cliproxyapi", true).unwrap();
    open_list(&rig);
    open_plugin(&rig, "CLIProxyAPI", "cliproxyapi");
    rig.until("the accounts", |r| {
        r.has("Accounts") && r.has("Work account with a long name")
    });
    let list = rig.one("Accounts", AccessibleRole::List);
    assert_eq!(list.accessible_item_count(), Some(1));
    assert!(rig.has("Service: codex"));
    assert!(rig.has("Plan: pro"));
    assert!(rig.text_containing("5-hour limit: 42%. Resets in "));
    assert!(rig.text_containing("Status: Active. 1,284,567 OK · 2 failed"));
    assert!(page(&rig).header.starts_with("1 account · checked "));
}

#[test]
fn a_hub_without_usage_limits_shows_a_problem_and_keeps_its_accounts() {
    let rig = Rig::start(960.0);
    let integrations = rig.handle().integrations().clone();
    let url = hub_with_usage(json!({"plan_type": "pro", "rate_limit": null}));
    integrations
        .configure("cliproxyapi", json!({"url": url, "interval_s": 120}))
        .unwrap();
    integrations
        .secret_put("cliproxyapi", "management_key", KEY)
        .unwrap();
    integrations.set_enabled("cliproxyapi", true).unwrap();
    open_list(&rig);
    open_plugin(&rig, "CLIProxyAPI", "cliproxyapi");
    rig.until("the checked account", |r| {
        r.has("Accounts") && r.has("Work account with a long name")
    });
    assert_eq!(page(&rig).tone, "bad");
    assert!(rig.has("Couldn't read usage limits. Check your accounts in CLIProxyAPI."));
    assert!(rig.has("Check now"));
}

#[test]
fn a_hub_whose_accounts_have_no_limits_to_read_shows_no_problem() {
    let rig = Rig::start(960.0);
    let integrations = rig.handle().integrations().clone();
    let url = hub_with(
        json!({
            "provider": "gemini-cli",
            "label": "Gemini account",
            "status": "active",
            "auth_index": "fixture-index",
            "success": 12,
            "failed": 0
        }),
        json!({}),
    );
    integrations
        .configure("cliproxyapi", json!({"url": url, "interval_s": 120}))
        .unwrap();
    integrations
        .secret_put("cliproxyapi", "management_key", KEY)
        .unwrap();
    integrations.set_enabled("cliproxyapi", true).unwrap();
    open_list(&rig);
    open_plugin(&rig, "CLIProxyAPI", "cliproxyapi");
    rig.until("the checked account", |r| {
        r.has("Accounts") && r.has("Gemini account")
    });
    let page = page(&rig);
    assert_eq!(page.tone, "ok");
    assert!(page.header.starts_with("1 account · checked "));
    assert!(!rig.has("Couldn't read usage limits. Check your accounts in CLIProxyAPI."));
}

#[test]
fn at_the_largest_text_size_integrations_fit_the_narrowest_window() {
    let rig = Rig::start(500.0);
    rig.app
        .ui
        .window()
        .set_size(LogicalSize::new(500.0, 12000.0));
    look::apply(
        &rig.app.ui,
        &look::Look {
            text_scale: 2.25,
            ..Default::default()
        },
    );
    let integrations = rig.handle().integrations().clone();
    integrations
        .configure("cliproxyapi", json!({"url": hub(), "interval_s": 120}))
        .unwrap();
    integrations
        .secret_put("cliproxyapi", "management_key", KEY)
        .unwrap();
    integrations.set_enabled("cliproxyapi", true).unwrap();
    // One column: the All tab shows each section's first tile.
    rig.go(Page::Plugins, "");
    rig.until("the Plugins list", |r| has_tile(r, "CLIProxyAPI"));
    rig.until("the curated Icon packs", |r| {
        r.app.ui.global::<IconPacks>().get_curated().row_count() > 0
    });
    assert_eq!(list_count(&rig, "Developer"), Some(1));
    fits(&rig, "Plugins");
    pick_tab(&rig, "Icons");
    fits(&rig, "Plugins, Icons");
    pick_tab(&rig, "All");

    // A page with every kind of row: settings, a saved key with its question, checks and an
    // account.
    open_plugin(&rig, "CLIProxyAPI", "cliproxyapi");
    rig.until("the accounts", |r| r.has("Work account with a long name"));
    type_in(&rig, "Hub address", "http://hub.example");
    rig.press("Forget the management key");
    rig.until("the question", |r| r.has("Forget the management key?"));
    fits(&rig, "CLIProxyAPI");
    rig.press("Cancel");
    rig.press("Replace the management key");
    rig.until("the key field", |r| !r.has("Management key: Saved"));
    fits(&rig, "CLIProxyAPI replacing its key");
    back(&rig);

    // Custom's multi-line sources: Custom is the second Developer tile.
    pick_tab(&rig, "Developer");
    open_plugin(&rig, "Custom", "custom");
    rig.until("the sources", |r| r.has("Custom sources (JSON)"));
    type_in(&rig, "Custom sources (JSON)", &http_source());
    rig.until("the header's secret", |r| !r.labelled("Auth").is_empty());
    fits(&rig, "Custom");
    rig.press("Back to Plugins");
    rig.until("the list", |r| {
        page_id(r).is_empty() && has_tile(r, "Custom")
    });
    pick_tab(&rig, "All");

    press_tile(&rig, "Brandfetch");
    rig.until("the Keys and logos cards", |r| {
        page_id(r) == "brandfetch"
            && r.app.ui.global::<crate::Brandfetch>().get_loaded()
            && r.has("Brandfetch on")
            && r.has("Keys")
            && r.has("No Brandfetch logos yet")
    });
    fits(&rig, "Brandfetch");
    back(&rig);
}

/// Every control, list row and text line ends inside the 500 px window.
pub(super) fn fits(rig: &Rig, page: &str) {
    let width = 500.0;
    assert_fits(rig, width, page);
    for role in [
        AccessibleRole::ListItem,
        AccessibleRole::Text,
        AccessibleRole::List,
    ] {
        for element in rig
            .app
            .ui
            .root_element()
            .query_descendants()
            .match_accessible_role(role)
            .find_all()
        {
            let left = element.absolute_position().x;
            let right = left + element.size().width;
            let label = element.accessible_label().unwrap_or_default();
            assert!(
                left >= 0.0 && right <= width + 0.5,
                "{page}: {label:?} spans {left}..{right} in a {width} px window"
            );
        }
    }
}

#[test]
fn the_plugins_list_counts_any_number_of_icon_packs() {
    use slint::{ModelRc, VecModel};
    let rig = Rig::start(960.0);
    let packs: Vec<crate::IconPackItem> = (0..44)
        .map(|i| crate::IconPackItem {
            name: format!("Pack {i}").into(),
            ..Default::default()
        })
        .collect();
    rig.app
        .ui
        .global::<crate::IconPacks>()
        .set_imported(ModelRc::new(VecModel::from(packs)));
    let list = rig.app.ui.global::<Integrations>();
    // No cap: every pack takes its place, and "upto" stops the count where a slot asks.
    assert_eq!(list.invoke_packs_before(false, 100_000, "".into()), 44);
    assert_eq!(list.invoke_packs_before(false, 30, "".into()), 30);
    // The search: "pack 2" finds Pack 2 and Pack 20 to Pack 29.
    assert_eq!(
        list.invoke_packs_before(false, 100_000, "pack 2".into()),
        11
    );
}
