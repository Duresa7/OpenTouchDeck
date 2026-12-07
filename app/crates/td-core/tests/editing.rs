use std::collections::BTreeMap;
use td_core::{
    Layout,
    editing::{Appearance, Capabilities, Compatibility, Document, Edit, EditError},
    layout::{Action, ActionSink, Page, StreamType, Tile, TileRender},
};

fn document() -> Document {
    Document::parse(br#"{"schema":1,"name":"Editing","orientation":"landscape","pages":[{"kind":"grid","id":"main","title":"Main","rows":2,"cols":4,"tiles":[]}]}"#).unwrap()
}
fn tile(id: &str, row: u8, col: u8) -> Tile {
    Tile {
        id: id.into(),
        label: "Tile".into(),
        row,
        col,
        row_span: 1,
        col_span: 1,
        icon: None,
        asset: None,
        render: None,
        streams: None,
        unit: None,
        warn: None,
        style: None,
        input: false,
        action: Action::None,
    }
}
fn place(doc: &Document, tile: Tile) -> Document {
    doc.apply(&Edit::Place {
        page: "main".into(),
        tile,
    })
    .unwrap()
    .document
}
fn tiles(doc: &Document) -> &[Tile] {
    let Page::Grid { tiles, .. } = &doc.layout().pages[0] else {
        panic!()
    };
    tiles
}
fn apply(doc: &Document, edit: Edit) -> Document {
    doc.apply(&edit).unwrap().document
}
fn has_rule(result: Result<td_core::editing::Change, EditError>, rule: &str) {
    assert!(
        matches!(result, Err(EditError::Invalid(errors)) if errors.iter().any(|error| error.rule == rule))
    );
}

#[test]
fn admission_and_geometry_refusals_are_atomic_even_for_hostile_typed_edits() {
    let doc = place(&document(), tile("t", 0, 0));
    let original = doc.clone();
    has_rule(
        doc.apply(&Edit::Place {
            page: "main".into(),
            tile: tile("overlap", 0, 0),
        }),
        "tile.overlap",
    );
    has_rule(
        doc.apply(&Edit::Move {
            tile: "t".into(),
            row: 1,
            col: 4,
        }),
        "tile.bounds",
    );
    has_rule(
        doc.apply(&Edit::Move {
            tile: "t".into(),
            row: 255,
            col: 255,
        }),
        "tile.position",
    );
    has_rule(
        doc.apply(&Edit::Resize {
            tile: "t".into(),
            row_span: 255,
            col_span: 255,
        }),
        "tile.span",
    );
    has_rule(
        doc.apply(&Edit::Place {
            page: "main".into(),
            tile: tile("main", 0, 1),
        }),
        "id.duplicate",
    );
    assert_eq!(doc, original);
    let moved = apply(
        &doc,
        Edit::Move {
            tile: "t".into(),
            row: 1,
            col: 2,
        },
    );
    let resized = apply(
        &moved,
        Edit::Resize {
            tile: "t".into(),
            row_span: 1,
            col_span: 2,
        },
    );
    assert_eq!(
        (tiles(&resized)[0].row, tiles(&resized)[0].col_span),
        (1, 2)
    );
    let mut malformed = doc.layout().clone();
    malformed.pages.clear();
    assert!(Document::admit(malformed).is_err());
    assert_eq!(
        Layout::parse(&resized.layout().to_canonical_json()).unwrap(),
        *resized.layout()
    );
}
#[test]
fn duplication_searches_after_source_then_wraps_and_respects_spans_and_global_ids() {
    let mut source = tile("t", 1, 2);
    source.col_span = 2;
    let doc = place(&document(), source);
    let doc = apply(
        &doc,
        Edit::AddPage {
            page: Page::Dashboard {
                id: "tile1".into(),
                title: "Other".into(),
                source: "source".into(),
            },
        },
    );
    let doc = place(&doc, tile("block", 0, 0));
    let duplicated = doc.apply(&Edit::Duplicate { tile: "t".into() }).unwrap();
    assert_eq!(duplicated.created_tile.as_deref(), Some("tile2"));
    let copy = tiles(&duplicated.document).last().unwrap();
    assert_eq!((copy.row, copy.col, copy.col_span), (0, 1, 2));
    let mut source = tile("wide", 0, 0);
    source.row_span = 2;
    source.col_span = 4;
    let full = place(&document(), source);
    assert_eq!(
        full.apply(&Edit::Duplicate {
            tile: "wide".into()
        }),
        Err(EditError::NoSpace)
    );
}
#[test]
fn page_removal_repairs_navigation_and_cannot_remove_the_last_page() {
    let doc = apply(
        &document(),
        Edit::AddPage {
            page: Page::Grid {
                id: "other".into(),
                title: "Other".into(),
                rows: 1,
                cols: 1,
                tiles: vec![],
            },
        },
    );
    let mut nav = tile("nav", 0, 0);
    nav.action = Action::Page {
        page: "other".into(),
    };
    let doc = place(&doc, nav);
    let doc = apply(
        &doc,
        Edit::RemovePage {
            page: "other".into(),
        },
    );
    assert_eq!(tiles(&doc)[0].action, Action::None);
    has_rule(
        doc.apply(&Edit::RemovePage {
            page: "main".into(),
        }),
        "layout.page-count",
    );
    let doc = apply(&doc, Edit::RemoveTile { tile: "nav".into() });
    assert!(tiles(&doc).is_empty());
}
#[test]
fn renderer_transitions_drop_incompatible_fields_and_choose_the_schema() {
    let doc = place(&document(), tile("t", 0, 0));
    let action = Action::Widget {
        source: "this-pc".into(),
        field: "volume".into(),
        account: "".into(),
    };
    let bar = apply(
        &doc,
        Edit::Renderer {
            tile: "t".into(),
            appearance: Appearance::Live {
                render: TileRender::Bar,
                streams: BTreeMap::from([("value".into(), StreamType::Number)]),
                unit: None,
                warn: None,
                style: None,
                input: true,
                action: action.clone(),
            },
        },
    );
    assert!(tiles(&bar)[0].input);
    let asset = format!("sha256:{}", "a".repeat(64));
    let gif = apply(
        &bar,
        Edit::Renderer {
            tile: "t".into(),
            appearance: Appearance::Gif {
                asset: asset.clone(),
            },
        },
    );
    let t = &tiles(&gif)[0];
    assert!(!t.input);
    assert!(t.streams.is_none());
    assert_eq!(t.asset.as_ref(), Some(&asset));
    assert_eq!(gif.layout().schema, 2);
    let plain = apply(
        &gif,
        Edit::Renderer {
            tile: "t".into(),
            appearance: Appearance::Plain {
                action: None,
                icon: None,
                asset: None,
            },
        },
    );
    assert_eq!(plain.layout().schema, 1);
    let t = &tiles(&plain)[0];
    assert!(t.render.is_none() && t.asset.is_none() && t.streams.is_none() && !t.input);
    has_rule(
        bar.apply(&Edit::Renderer {
            tile: "t".into(),
            appearance: Appearance::Live {
                render: TileRender::Graph,
                streams: BTreeMap::new(),
                unit: None,
                warn: None,
                style: None,
                input: false,
                action,
            },
        }),
        "tile.streams",
    );
}
#[test]
fn action_and_label_validation_and_asset_replacement_cross_the_document_interface() {
    let doc = place(&document(), tile("t", 0, 0));
    has_rule(
        doc.apply(&Edit::Label {
            tile: "t".into(),
            label: "".into(),
        }),
        "label.blank",
    );
    has_rule(
        doc.apply(&Edit::Action {
            tile: "t".into(),
            action: Action::Page {
                page: "missing".into(),
            },
        }),
        "action.page-missing",
    );
    assert_eq!(
        doc.apply(&Edit::Sink {
            tile: "t".into(),
            sink: ActionSink::Bluetooth
        }),
        Err(EditError::SinkNotApplicable)
    );
    let old = format!("sha256:{}", "a".repeat(64));
    let new = format!("sha256:{}", "b".repeat(64));
    let doc = apply(
        &doc,
        Edit::Renderer {
            tile: "t".into(),
            appearance: Appearance::Plain {
                action: None,
                icon: None,
                asset: Some(old.clone()),
            },
        },
    );
    let replaced = apply(
        &doc,
        Edit::ReplaceAssets {
            replacements: BTreeMap::from([(old, new.clone())]),
        },
    );
    assert_eq!(tiles(&replaced)[0].asset.as_deref(), Some(new.as_str()));
    has_rule(
        replaced.apply(&Edit::ReplaceAssets {
            replacements: BTreeMap::from([(new, "bad".into())]),
        }),
        "icon.format",
    );
}

#[derive(serde::Deserialize)]
struct Case {
    name: String,
    sinks: Option<Vec<String>>,
    action: Action,
    compatibility: String,
}
#[test]
fn compatibility_matches_shared_unknown_offline_and_older_firmware_cases() {
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("../../../../schema/editor-compatibility.json")).unwrap();
    for case in cases {
        let doc = place(&document(), tile("t", 0, 0));
        let doc = apply(
            &doc,
            Edit::Action {
                tile: "t".into(),
                action: case.action,
            },
        );
        let got = match doc.compatibility(Capabilities {
            sinks: case.sinks.as_deref(),
        }) {
            Compatibility::Supported => "supported",
            Compatibility::Unknown => "unknown",
            Compatibility::Unsupported(_) => "unsupported",
        };
        assert_eq!(got, case.compatibility, "{}", case.name);
        let doc = apply(
            &doc,
            Edit::Sink {
                tile: "t".into(),
                sink: ActionSink::Link,
            },
        );
        assert!(
            !String::from_utf8(doc.layout().to_canonical_json())
                .unwrap()
                .contains("\"sink\"")
        );
        assert_eq!(
            doc.compatibility(Capabilities { sinks: Some(&[]) }),
            Compatibility::Supported
        );
    }
}

#[test]
fn all_live_renderers_replace_the_previous_bindings_and_input_policy() {
    let doc = place(&document(), tile("t", 0, 0));
    let action = Action::Widget {
        source: "this-pc".into(),
        field: "volume".into(),
        account: "".into(),
    };
    let bar = apply(
        &doc,
        Edit::Renderer {
            tile: "t".into(),
            appearance: Appearance::Live {
                render: TileRender::Bar,
                streams: BTreeMap::from([("value".into(), StreamType::Number)]),
                unit: None,
                warn: None,
                style: None,
                input: true,
                action: action.clone(),
            },
        },
    );
    let graph = apply(
        &bar,
        Edit::Renderer {
            tile: "t".into(),
            appearance: Appearance::Live {
                render: TileRender::Graph,
                streams: BTreeMap::from([("value".into(), StreamType::Series)]),
                unit: None,
                warn: None,
                style: None,
                input: false,
                action: action.clone(),
            },
        },
    );
    assert!(!tiles(&graph)[0].input);
    let streams = BTreeMap::from([
        ("title".into(), StreamType::Text),
        ("artist".into(), StreamType::Text),
        ("cover".into(), StreamType::Image),
        ("state".into(), StreamType::Number),
    ]);
    let playing = apply(
        &graph,
        Edit::Renderer {
            tile: "t".into(),
            appearance: Appearance::Live {
                render: TileRender::NowPlaying,
                streams: streams.clone(),
                unit: None,
                warn: None,
                style: None,
                input: false,
                action,
            },
        },
    );
    assert_eq!(tiles(&playing)[0].streams.as_ref(), Some(&streams));
    assert!(
        !tiles(&playing)[0]
            .streams
            .as_ref()
            .unwrap()
            .contains_key("value")
    );
    let plain = apply(
        &playing,
        Edit::Renderer {
            tile: "t".into(),
            appearance: Appearance::Plain {
                action: None,
                icon: Some("lv:play_pause".into()),
                asset: None,
            },
        },
    );
    assert!(tiles(&plain)[0].render.is_none() && tiles(&plain)[0].streams.is_none());
    assert_eq!(tiles(&plain)[0].icon.as_deref(), Some("lv:play_pause"));
}

#[test]
fn placing_and_adding_pages_omit_an_explicit_companion_sink() {
    let mut t = tile("t", 0, 0);
    t.action = Action::Key {
        sink: Some(ActionSink::Link),
        usage: 4,
        mods: vec![],
    };
    let placed = place(&document(), t.clone());
    assert!(
        !String::from_utf8(placed.layout().to_canonical_json())
            .unwrap()
            .contains("\"sink\"")
    );
    let added = apply(
        &document(),
        Edit::AddPage {
            page: Page::Grid {
                id: "other".into(),
                title: "Other".into(),
                rows: 1,
                cols: 1,
                tiles: vec![t],
            },
        },
    );
    assert!(
        !String::from_utf8(added.layout().to_canonical_json())
            .unwrap()
            .contains("\"sink\"")
    );
    assert_eq!(
        added.compatibility(Capabilities { sinks: Some(&[]) }),
        Compatibility::Supported
    );
}

#[test]
fn an_admitted_layout_drops_an_explicit_companion_sink() {
    let text =
        std::str::from_utf8(include_bytes!("../../../../schema/examples/bluetooth.json")).unwrap();
    let explicit = text.replacen("\"sink\": \"bluetooth\"", "\"sink\": \"link\"", 1);
    assert!(
        Layout::parse(explicit.as_bytes()).is_ok(),
        "the parser accepts an explicit link sink"
    );
    let doc = Document::parse(explicit.as_bytes()).unwrap();
    let sinks: Vec<Option<ActionSink>> = doc
        .layout()
        .pages
        .iter()
        .flat_map(|page| match page {
            Page::Grid { tiles, .. } => tiles.as_slice(),
            _ => &[],
        })
        .filter_map(|tile| match &tile.action {
            Action::Key { sink, .. } | Action::Consumer { sink, .. } => Some(sink.clone()),
            _ => None,
        })
        .collect();
    assert!(!sinks.contains(&Some(ActionSink::Link)), "{sinks:?}");
    assert!(
        sinks.contains(&Some(ActionSink::Bluetooth)),
        "the other sink is kept: {sinks:?}"
    );
    let wire = String::from_utf8(doc.layout().to_canonical_json()).unwrap();
    assert!(!wire.contains("\"sink\":\"link\""), "{wire}");
}

#[test]
fn removing_last_schema_two_tile_or_page_downgrades_schema() {
    let mut animated = tile("gif", 0, 0);
    animated.asset = Some(format!("sha256:{}", "a".repeat(64)));
    animated.render = Some(TileRender::Gif);
    let doc = place(&document(), animated);
    assert_eq!(doc.layout().schema, 2);
    assert_eq!(
        apply(&doc, Edit::RemoveTile { tile: "gif".into() })
            .layout()
            .schema,
        1
    );
    let doc = apply(
        &doc,
        Edit::AddPage {
            page: Page::Grid {
                id: "other".into(),
                title: "Other".into(),
                rows: 1,
                cols: 1,
                tiles: vec![],
            },
        },
    );
    assert_eq!(
        apply(
            &doc,
            Edit::RemovePage {
                page: "main".into()
            }
        )
        .layout()
        .schema,
        1
    );
}

#[test]
fn input_requires_bar_and_plain_can_replace_widget_binding() {
    let doc = place(&document(), tile("t", 0, 0));
    assert!(
        doc.apply(&Edit::Input {
            tile: "t".into(),
            on: false
        })
        .is_err()
    );
    let action = Action::Widget {
        source: "volume".into(),
        field: "level".into(),
        account: "".into(),
    };
    let doc = apply(
        &doc,
        Edit::Renderer {
            tile: "t".into(),
            appearance: Appearance::Live {
                render: TileRender::Bar,
                streams: BTreeMap::from([("value".into(), StreamType::Number)]),
                unit: None,
                warn: None,
                style: None,
                input: true,
                action,
            },
        },
    );
    let doc = apply(
        &doc,
        Edit::Input {
            tile: "t".into(),
            on: false,
        },
    );
    assert!(!tiles(&doc)[0].input);
    let doc = apply(
        &doc,
        Edit::Input {
            tile: "t".into(),
            on: true,
        },
    );
    assert!(tiles(&doc)[0].input);
    let action = Action::Widget {
        source: "this_pc".into(),
        field: "cpu_pct".into(),
        account: "".into(),
    };
    let doc = apply(
        &doc,
        Edit::Renderer {
            tile: "t".into(),
            appearance: Appearance::Plain {
                icon: None,
                asset: None,
                action: Some(action.clone()),
            },
        },
    );
    assert_eq!(tiles(&doc)[0].action, action);
    assert!(!tiles(&doc)[0].input);
    assert!(tiles(&doc)[0].streams.is_none());
    assert_eq!(doc.layout().schema, 1);
}

#[test]
fn page_toolbar_edits_validate_names_grid_and_full_screen_atomically() {
    let doc = place(&document(), tile("edge", 1, 3));
    for edit in [
        Edit::Name { name: "".into() },
        Edit::PageTitle {
            page: "main".into(),
            title: "".into(),
        },
        Edit::GridSize {
            page: "main".into(),
            rows: 1,
            cols: 1,
        },
    ] {
        assert!(doc.apply(&edit).is_err());
    }
    let doc = apply(
        &doc,
        Edit::Name {
            name: "Renamed".into(),
        },
    );
    let doc = apply(
        &doc,
        Edit::PageTitle {
            page: "main".into(),
            title: "Page title".into(),
        },
    );
    let doc = apply(&doc, Edit::FullScreen { on: true });
    assert_eq!(doc.layout().name, "Renamed");
    assert!(doc.layout().full_screen);
    assert!(matches!(&doc.layout().pages[0], Page::Grid { title, .. } if title == "Page title"));
}
fn live(
    doc: &Document,
    render: TileRender,
    streams: &[(&str, StreamType)],
    unit: Option<&str>,
) -> Document {
    apply(
        doc,
        Edit::Renderer {
            tile: "t".into(),
            appearance: Appearance::Live {
                render,
                streams: streams.iter().map(|(k, t)| ((*k).to_owned(), *t)).collect(),
                unit: unit.map(str::to_owned),
                warn: None,
                style: None,
                input: false,
                action: Action::Widget {
                    source: "this_pc".into(),
                    field: "cpu_pct".into(),
                    account: "".into(),
                },
            },
        },
    )
}
fn look(doc: &Document, look: &str) -> Result<td_core::editing::Change, EditError> {
    doc.apply(&Edit::Look {
        tile: "t".into(),
        look: look.into(),
        unit: None,
    })
}
#[test]
fn a_look_sets_the_style_and_picking_the_old_one_undoes_it_exactly() {
    let bar = live(
        &place(&document(), tile("t", 0, 0)),
        TileRender::Bar,
        &[("value", StreamType::Number)],
        None,
    );
    assert_eq!(bar.layout().schema, 2);
    let fader = look(&bar, "fader").unwrap().document;
    assert_eq!(tiles(&fader)[0].style.as_deref(), Some("fader"));
    assert_eq!(tiles(&fader)[0].render, Some(TileRender::Bar));
    assert_eq!(fader.layout().schema, 4);
    // Undo: the default look is stored as no style, so the Layout is back to schema 2.
    let undone = look(&fader, "pill").unwrap().document;
    assert_eq!(undone, bar);
    // Redo gives the same Tile again.
    assert_eq!(look(&undone, "fader").unwrap().document, fader);
}
#[test]
fn a_pc_tile_moves_between_graph_and_meter_on_the_same_stream() {
    let graph = live(
        &place(&document(), tile("t", 0, 0)),
        TileRender::Graph,
        &[("value", StreamType::Series)],
        Some("%"),
    );
    assert_eq!(graph.layout().schema, 3);
    let split = look(&graph, "split").unwrap().document;
    let t = &tiles(&split)[0];
    assert_eq!(t.render, Some(TileRender::Meter));
    assert_eq!(t.style.as_deref(), Some("split"));
    assert_eq!(
        t.streams,
        Some(BTreeMap::from([("value".into(), StreamType::Number)]))
    );
    // A meter can't carry the graph's unit, so it goes.
    assert_eq!(t.unit, None);
    assert!(matches!(&t.action, Action::Widget { field, .. } if field == "cpu_pct"));
    assert_eq!(split.layout().schema, 4);

    let back = split
        .apply(&Edit::Look {
            tile: "t".into(),
            look: "graph".into(),
            unit: Some("%".into()),
        })
        .unwrap()
        .document;
    let t = &tiles(&back)[0];
    assert_eq!(t.render, Some(TileRender::Graph));
    assert_eq!(t.style, None);
    assert_eq!(t.unit.as_deref(), Some("%"));
    assert_eq!(back.layout().schema, 3);
    // Redo lands on the same meter.
    assert_eq!(look(&back, "split").unwrap().document, split);
    // Graph on a graph changes nothing.
    assert_eq!(look(&back, "graph").unwrap().document, back);
}
#[test]
fn a_meter_keeps_its_caption_between_styles_and_drops_it_for_graph() {
    let meter = live(
        &place(&document(), tile("t", 0, 0)),
        TileRender::Meter,
        &[
            ("value", StreamType::Number),
            ("caption", StreamType::Number),
        ],
        None,
    );
    let ring = look(&meter, "ring").unwrap().document;
    assert!(
        tiles(&ring)[0]
            .streams
            .as_ref()
            .unwrap()
            .contains_key("caption")
    );
    assert_eq!(look(&ring, "bar").unwrap().document, meter);
    let graph = look(&ring, "graph").unwrap().document;
    assert!(
        !tiles(&graph)[0]
            .streams
            .as_ref()
            .unwrap()
            .contains_key("caption")
    );
}
#[test]
fn a_look_the_renderer_does_not_offer_is_refused_and_changes_nothing() {
    let doc = place(&document(), tile("t", 0, 0));
    let bar = live(
        &doc,
        TileRender::Bar,
        &[("value", StreamType::Number)],
        None,
    );
    for (doc, id) in [
        (&bar, "nope"),
        (&bar, "graph"),
        (&bar, "split"),
        (&doc, "pill"),
        (&doc, "graph"),
    ] {
        assert_eq!(look(doc, id), Err(EditError::LookNotApplicable(id.into())));
    }
    assert!(matches!(
        bar.apply(&Edit::Look {
            tile: "missing".into(),
            look: "pill".into(),
            unit: None,
        }),
        Err(EditError::MissingTile(_))
    ));
}
