//! The Tile panel's looks, applied through the native Session with a mock Device.
use std::collections::BTreeMap;
use td_companion::{
    editor::{AddTarget, Session, current_look, tile_looks},
    testing::TestCompanion,
};
use td_core::{
    Layout, Orientation,
    editing::{Appearance, Edit},
    layout::{Action, Page, StreamType, Tile, TileRender},
};

async fn session() -> (TestCompanion, Session) {
    let td = TestCompanion::start().await;
    let device = td.plug_device("mock0001").await;
    let mut session = td.handle().open_editor(&device).unwrap();
    session
        .start(Layout {
            schema: 1,
            name: "Looks".into(),
            orientation: Orientation::Landscape,
            full_screen: false,
            pages: vec![Page::Grid {
                id: "page1".into(),
                title: "Page 1".into(),
                rows: 2,
                cols: 3,
                tiles: vec![],
            }],
        })
        .unwrap();
    (td, session)
}
fn tile(session: &Session, id: &str) -> Tile {
    session.draft().unwrap().effective_tile(id).unwrap()
}
/// Places a live Tile bound to `source`/`field` and returns its id.
fn place(
    session: &mut Session,
    render: TileRender,
    streams: &[(&str, StreamType)],
    unit: Option<&str>,
    source: &str,
    field: &str,
) -> String {
    let id = session
        .add(
            td_companion::editor::AddKind::None,
            AddTarget::Cell { row: 0, col: 0 },
        )
        .unwrap();
    session
        .edit(Edit::Renderer {
            tile: id.clone(),
            appearance: Appearance::Live {
                render,
                streams: streams
                    .iter()
                    .map(|(key, kind)| ((*key).to_owned(), *kind))
                    .collect::<BTreeMap<_, _>>(),
                unit: unit.map(str::to_owned),
                warn: None,
                style: None,
                input: false,
                action: Action::Widget {
                    source: source.into(),
                    field: field.into(),
                    account: String::new(),
                },
            },
        })
        .unwrap();
    id
}

#[tokio::test]
async fn a_volume_look_applies_through_the_session_and_the_old_look_undoes_it() {
    let (_td, mut s) = session().await;
    let id = place(
        &mut s,
        TileRender::Bar,
        &[("value", StreamType::Number)],
        None,
        "media",
        "volume",
    );
    let before = s.draft().unwrap().layout().clone();
    assert_eq!(before.schema, 2);
    assert_eq!(current_look(&tile(&s, &id)), Some("pill"));

    s.set_look(&id, "fader").unwrap();
    assert_eq!(tile(&s, &id).style.as_deref(), Some("fader"));
    assert_eq!(current_look(&tile(&s, &id)), Some("fader"));
    assert_eq!(s.draft().unwrap().layout().schema, 4);
    // The saved text says schema 4 too.
    assert!(s.export().unwrap().contains("\"schema\":4"));

    s.set_look(&id, "pill").unwrap();
    assert_eq!(s.draft().unwrap().layout(), &before);

    // A look the bar doesn't offer changes nothing.
    assert!(s.set_look(&id, "graph").is_err());
    assert_eq!(s.draft().unwrap().layout(), &before);
}

#[tokio::test]
async fn a_cpu_graph_becomes_a_meter_and_returns_with_its_unit() {
    let (_td, mut s) = session().await;
    let id = place(
        &mut s,
        TileRender::Graph,
        &[("value", StreamType::Number)],
        Some("%"),
        "this_pc",
        "cpu_pct",
    );
    let graph = s.draft().unwrap().layout().clone();
    let looks: Vec<_> = tile_looks(&tile(&s, &id)).iter().map(|l| l.id).collect();
    assert_eq!(looks, ["arc", "level", "split", "matrix", "graph"]);
    assert_eq!(current_look(&tile(&s, &id)), Some("graph"));

    s.set_look(&id, "split").unwrap();
    let meter = tile(&s, &id);
    assert_eq!(meter.render, Some(TileRender::Meter));
    assert_eq!(meter.style.as_deref(), Some("split"));
    assert_eq!(meter.unit, None);
    assert_eq!(s.draft().unwrap().layout().schema, 4);

    s.set_look(&id, "graph").unwrap();
    assert_eq!(s.draft().unwrap().layout(), &graph);
}
