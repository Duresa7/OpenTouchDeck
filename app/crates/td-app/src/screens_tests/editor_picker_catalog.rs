//! The picker's catalog against the real plugins: every old Preset tile round-trips through
//! the merged entries byte for byte, and search finds old names. Mounted inside the picker
//! module, so it reaches its private helpers.
use super::*;
use slint::Model;
use std::sync::Arc;
use td_core::{
    Layout,
    editing::{Document, Edit},
    layout::{Action, Tile},
    tile_catalog::{self, Draw, Selection},
};
use td_host::integrations::{Environment, Registry, secrets::MemorySecrets};

/// Every built-in plugin's summary, all turned on.
fn summaries() -> Vec<IntegrationSummary> {
    let registry = Registry::new(Environment {
        media_provider: Some(Arc::new(
            td_host::integrations::media::fake::FakeMedia::default(),
        )),
        volume: Some(td_host::integrations::volume::fake::FakeVolume::default().factory()),
        secrets: Arc::new(MemorySecrets::default()),
        config_file: None,
        fetch: Arc::new(|| Box::new(td_host::sources::HttpFetch::new())),
        spotify: td_host::integrations::spotify::source::SpotifyTransport::offline(),
    })
    .unwrap();
    let mut all = registry.list();
    for summary in &mut all {
        summary.enabled = true;
    }
    all
}

fn one_tile(tile: Tile) -> Document {
    let layout: Layout = serde_json::from_value(serde_json::json!({
        "schema": 1, "name": "Round trip", "orientation": "landscape", "fullScreen": false,
        "pages": [{"kind": "grid", "id": "p", "title": "P", "rows": 1, "cols": 1, "tiles": []}]
    }))
    .unwrap();
    Document::admit(layout)
        .unwrap()
        .apply(&Edit::Place {
            page: "p".into(),
            tile,
        })
        .unwrap()
        .document
}

fn plain(action: Action) -> Tile {
    serde_json::from_value(serde_json::json!({
        "id": "t", "label": "Old label", "row": 0, "col": 0, "rowSpan": 1, "colSpan": 1,
        "icon": null, "action": action,
    }))
    .unwrap()
}

fn the_tile(doc: &Document) -> Tile {
    match &doc.layout().pages[0] {
        td_core::layout::Page::Grid { tiles, .. } => tiles[0].clone(),
        _ => unreachable!(),
    }
}

/// Every Preset tile an old Layout can hold, placed as the picker placed it before the merge,
/// reads back as a merged entry and writes back the identical Tile and Device payload.
#[test]
fn every_old_preset_round_trips_byte_for_byte() {
    let summaries = summaries();
    let mut checked = 0;
    let mut entries = std::collections::BTreeSet::new();
    for summary in &summaries {
        for preset in &summary.presets {
            for draws_graphs in [true, false] {
                let action: Action = serde_json::from_value(preset.action.clone()).unwrap();
                let mut before = one_tile(plain(action.clone()));
                if let Some(appearance) = td_companion::editor::placed_appearance(
                    preset,
                    &summary.id,
                    &summary.streams,
                    draws_graphs,
                ) {
                    before = before
                        .apply(&Edit::Renderer {
                            tile: "t".into(),
                            appearance,
                        })
                        .unwrap()
                        .document;
                }
                let stored = the_tile(&before);
                let selection = tile_catalog::classify(&stored)
                    .unwrap_or_else(|| panic!("{} {} has no entry", summary.id, preset.id));
                entries.insert(selection.entry.clone());
                let edit = renderer_edit(&summaries, &stored, &selection, draws_graphs)
                    .unwrap_or_else(|| panic!("{} {} has no edit", summary.id, preset.id));
                let after = before.apply(&edit).unwrap().document;
                assert_eq!(the_tile(&after), stored, "{} {}", summary.id, preset.id);
                assert_eq!(
                    after.layout().to_canonical_json(),
                    before.layout().to_canonical_json(),
                    "the Device payload for {} {}",
                    summary.id,
                    preset.id
                );
                // The selection alone, applied to a fresh Tile, stores the same action and look.
                let fresh = one_tile(plain(Action::None));
                let edit =
                    renderer_edit(&summaries, &the_tile(&fresh), &selection, draws_graphs).unwrap();
                let made = the_tile(&fresh.apply(&edit).unwrap().document);
                assert_eq!(
                    (
                        &made.action,
                        made.render,
                        &made.streams,
                        &made.style,
                        made.input
                    ),
                    (
                        &stored.action,
                        stored.render,
                        &stored.streams,
                        &stored.style,
                        stored.input
                    ),
                    "{} {}",
                    summary.id,
                    preset.id
                );
                checked += 1;
            }
        }
    }
    // PC's ten, CLIProxyAPI's nine, Media's and Volume's one each, both ways of drawing.
    assert!(checked >= 42, "checked {checked}");
    for merged in [
        "this_pc:memory",
        "this_pc:disk",
        "cliproxyapi:requests",
        "cliproxyapi:status",
    ] {
        assert!(entries.contains(merged), "{merged} not covered");
    }
}

#[test]
fn five_hour_limit_switches_between_meter_graph_number_and_meter() {
    use std::collections::BTreeMap;
    use td_core::layout::{StreamType, TileRender};

    let summaries = summaries();
    let apply_draw = |doc: &Document, entry: &str, draw: Draw, draws_graphs: bool| {
        let tile = the_tile(doc);
        let selection = Selection {
            entry: entry.into(),
            shows: 0,
            draw,
        };
        let edit = renderer_edit(&summaries, &tile, &selection, draws_graphs).unwrap();
        doc.apply(&edit).unwrap().document
    };

    let fresh = one_tile(plain(Action::None));
    let meter = apply_draw(&fresh, "cliproxyapi:limit5", Draw::Meter, true);
    let tile = the_tile(&meter);
    assert_eq!(meter.layout().schema, 4);
    assert_eq!(tile.render, Some(TileRender::Meter));
    assert_eq!(tile.style.as_deref(), Some("bar"));
    assert_eq!(
        tile.streams,
        Some(BTreeMap::from([
            ("value".into(), StreamType::Number),
            ("caption".into(), StreamType::Number),
        ]))
    );
    assert_eq!(tile.unit, None);
    assert_eq!(tile.warn, None);

    let graph = apply_draw(&meter, "cliproxyapi:limit5", Draw::Graph, true);
    let tile = the_tile(&graph);
    assert_eq!(graph.layout().schema, 3);
    assert_eq!(tile.render, Some(TileRender::Graph));
    assert_eq!(tile.style, None);
    assert_eq!(
        tile.streams,
        Some(BTreeMap::from([("value".into(), StreamType::Number)]))
    );
    assert_eq!(tile.unit.as_deref(), Some("%"));
    assert_eq!(tile.warn, None);

    let number = apply_draw(&meter, "cliproxyapi:limit5", Draw::Number, true);
    let tile = the_tile(&number);
    assert_eq!(number.layout().schema, 1);
    assert_eq!(tile.render, None);
    assert_eq!(tile.style, None);
    assert_eq!(tile.streams, None);
    assert_eq!(tile.unit, None);
    assert_eq!(tile.warn, None);

    // Switching back from Graph to Meter restores the preset's meter byte-for-byte.
    let back = apply_draw(&graph, "cliproxyapi:limit5", Draw::Meter, true);
    assert_eq!(the_tile(&back), the_tile(&meter));
    assert_eq!(
        back.layout().to_canonical_json(),
        meter.layout().to_canonical_json()
    );

    // Without graph support, Graph falls back to a plain Tile.
    let no_graph = apply_draw(&meter, "cliproxyapi:limit5", Draw::Graph, false);
    assert_eq!(the_tile(&no_graph).render, None);
    assert_eq!(the_tile(&no_graph).style, None);
    assert_eq!(the_tile(&no_graph).streams, None);

    // PC percent meters switch cleanly to Graph and back to their split Meter.
    let cpu_meter = apply_draw(&fresh, "this_pc:cpu", Draw::Meter, true);
    assert_eq!(the_tile(&cpu_meter).render, Some(TileRender::Meter));
    assert_eq!(the_tile(&cpu_meter).style.as_deref(), Some("split"));
    let cpu_graph = apply_draw(&cpu_meter, "this_pc:cpu", Draw::Graph, true);
    assert_eq!(the_tile(&cpu_graph).render, Some(TileRender::Graph));
    assert_eq!(the_tile(&cpu_graph).style, None);
    assert_eq!(the_tile(&cpu_graph).unit.as_deref(), Some("%"));
    let cpu_back = apply_draw(&cpu_graph, "this_pc:cpu", Draw::Meter, true);
    assert_eq!(the_tile(&cpu_back), the_tile(&cpu_meter));
}

/// A Sticky modifier Tile is a basic action: the picker reads it, shows its own key, and never
/// rewrites it, so its stored Tile and the Device payload stay as they were.
#[test]
fn a_sticky_modifier_tile_keeps_its_payload_and_shows_its_key() {
    let summaries = summaries();
    let stored = plain(Action::Mod {
        modifier: td_core::layout::Modifier::Shift,
    });
    let doc = one_tile(stored.clone());
    let selection = tile_catalog::classify(&stored).unwrap();
    assert_eq!(selection.entry, "mod");
    assert!(selection.target().is_none());
    assert!(renderer_edit(&summaries, &stored, &selection, true).is_none());
    assert_eq!(the_tile(&doc), stored);
    let items = items(&summaries);
    let item = items.iter().find(|i| i.id == "mod").unwrap();
    assert_eq!(item.name, "Sticky modifier");
    let page = page(item, &selection, Some(&stored), true);
    assert_eq!(page.key_index, 1);
    assert_eq!(
        page.info,
        "Tap once for the next key. Double-tap to lock it."
    );
    assert_eq!(page.shows.row_count(), 0);
}

#[test]
fn old_ram_used_reads_as_memory_use_showing_used() {
    let tile = plain(Action::Widget {
        source: "this_pc".into(),
        field: "ram_used_bytes".into(),
        account: String::new(),
    });
    assert_eq!(
        tile_catalog::classify(&tile),
        Some(Selection {
            entry: "this_pc:memory".into(),
            shows: 1,
            draw: Draw::Number
        })
    );
}

#[test]
fn search_shows_the_matched_old_name_on_the_same_row() {
    let items = items(&summaries());
    let gif = crate::GifSupport::default();
    let found = |query: &str| {
        rows(&items, "all", query, None, &gif, &|_| None)
            .into_iter()
            .filter(|r| !r.header)
            .map(|r| (r.name.to_string(), r.old.to_string()))
            .collect::<Vec<_>>()
    };
    assert_eq!(found("ram"), [("Memory use".into(), "RAM usage".into())]);
    assert_eq!(
        found("disk write"),
        [("Disk activity".into(), "Disk write".into())]
    );
    assert_eq!(
        found("launch"),
        [("Open an app".into(), "Launch program".into())]
    );
    assert_eq!(
        found("requests failed"),
        [("Requests".into(), "Requests failed".into())]
    );
    assert_eq!(
        found("no action"),
        [("Label or icon only".into(), "No action".into())]
    );
    assert_eq!(
        found("ctrl"),
        [("Sticky modifier".into(), "Modifier".into())]
    );
    assert_eq!(found("cpu"), [("CPU use".into(), String::new())]);
    assert!(rows(&items, "all", "zzz", None, &gif, &|_| None).is_empty());
    // A source shows only its own rows, without a header; All and a search name each source.
    let pc = rows(&items, "this_pc", "", None, &gif, &|_| None);
    assert!(pc.iter().all(|r| !r.header && r.source == "this_pc"));
    assert_eq!(pc[0].name, "CPU use");
    let all = rows(&items, "all", "", Some("mod"), &gif, &|_| None);
    assert_eq!(all[0].name, "Basics");
    assert!(all[0].header);
    assert!(all.iter().any(|r| r.name == "Sticky modifier" && r.current));
    assert!(all.iter().any(|r| r.name == "Show a GIF" && !r.enabled));
    let rail: Vec<String> = sources(&items).iter().map(|s| s.name.to_string()).collect();
    assert_eq!(rail[..2], ["All".to_string(), "Basics".to_string()]);
    assert!(rail.contains(&"PC".to_string()));
    // No hint lines or tags: every row is a name and, while searching, an old name.
    for row in found("") {
        assert!(!row.0.contains("Built in") && row.1.is_empty());
    }
}

#[test]
fn every_catalog_action_and_source_has_its_icon() {
    // The picker draws each row's icon from ui/action-glyphs.slint by the action's id, and each
    // heading's by its source: a catalog entry added without one would show an empty column.
    let glyphs = include_str!("../../ui/action-glyphs.slint");
    for entry in tile_catalog::ENTRIES {
        assert!(
            glyphs.contains(&format!("id == \"{}\"", entry.id)),
            "{} has no icon in ui/action-glyphs.slint",
            entry.id
        );
    }
    for (source, _) in tile_catalog::SOURCES {
        assert!(
            glyphs.contains(&format!("source == \"{source}\"")),
            "the {source} source has no icon in ui/action-glyphs.slint"
        );
    }
}
