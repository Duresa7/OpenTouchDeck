//! The looks the Tile panel offers a selected Tile, and the edit that applies one.
use super::{EditorError, Session};
use td_core::{
    editing::{Edit, EditError, GRAPH_LOOK},
    layout::{Action, Tile, TileRender},
};

/// One look: the stored style id (or `graph`) and its name in the picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    pub id: &'static str,
    pub name: &'static str,
}
const fn look(id: &'static str, name: &'static str) -> Look {
    Look { id, name }
}
const LIMITS: &[Look] = &[
    look("ring", "Ring"),
    look("bar", "Bar"),
    look("hero", "Number"),
    look("blocks", "Blocks"),
];
const PC: &[Look] = &[
    look("arc", "Arc"),
    look("level", "Level"),
    look("split", "Split"),
    look("matrix", "Dots"),
    look(GRAPH_LOOK, "Graph"),
];
const BAR: &[Look] = &[
    look("pill", "Pill"),
    look("rail", "Rail"),
    look("fader", "Fader"),
    look("steps", "Steps"),
];
const NOW_PLAYING: &[Look] = &[
    look("split", "Classic"),
    look("poster", "Poster"),
    look("pads", "Pads"),
    look("text", "Text"),
];
/// This PC streams whose Tile can be a meter or a graph.
const PC_PERCENT: &[&str] = &["cpu_pct", "ram_pct"];

/// The looks a Tile's family offers, in picker order; empty when it has none. See
/// [`family_looks`].
pub fn tile_looks(tile: &Tile) -> Vec<Look> {
    let (source, field) = match &tile.action {
        Action::Widget { source, field, .. } => (source.as_str(), field.as_str()),
        _ => ("", ""),
    };
    family_looks(
        tile.render,
        tile.style.as_deref(),
        source,
        field,
        (tile.row_span, tile.col_span),
    )
}

/// The looks for a renderer bound to `source`/`field`, at `size` (row span, column span). The
/// family comes from the renderer, and for a graph or meter from its bound stream:
/// - a graph or meter on This PC CPU or Memory use: the PC looks plus Graph;
/// - any other meter (CLIProxyAPI 5-hour and 7-day): the limits looks, unless it already
///   wears a PC style;
/// - a bar: the bar looks; now-playing, from any source: the now-playing looks.
pub fn family_looks(
    render: Option<TileRender>,
    style: Option<&str>,
    source: &str,
    field: &str,
    size: (u8, u8),
) -> Vec<Look> {
    let pc_stream = source == "this_pc" && PC_PERCENT.contains(&field);
    let family = match render {
        Some(TileRender::Graph) if pc_stream => PC,
        Some(TileRender::Meter)
            if pc_stream || style.is_some_and(|style| TileRender::PC_STYLES.contains(&style)) =>
        {
            PC
        }
        Some(TileRender::Meter) => LIMITS,
        Some(TileRender::Bar) => BAR,
        Some(TileRender::NowPlaying) => NOW_PLAYING,
        Some(TileRender::Graph | TileRender::Gif) | None => &[],
    };
    family
        .iter()
        .copied()
        .filter(|look| shows(look, source, size))
        .collect()
}

/// Whether `look` can show on a Tile of `size` bound to `source`. Every look can today. A
/// variant that needs a larger Tile or one source's data (a source's own Now playing look, for
/// example) filters the list here.
fn shows(_look: &Look, _source: &str, _size: (u8, u8)) -> bool {
    true
}

/// The Tile's current look id: its style, its renderer's default when it has none, or `graph`
/// for a graph. `None` for a Tile without looks.
pub fn current_look(tile: &Tile) -> Option<&str> {
    if tile_looks(tile).is_empty() {
        return None;
    }
    let render = tile.render?;
    if render == TileRender::Graph {
        return Some(GRAPH_LOOK);
    }
    tile.style.as_deref().or(render.default_style())
}

impl Session {
    /// Applies one look as one edit. Turning a meter back into a graph gives it its stream's
    /// unit, as placing the graph did.
    pub fn set_look(&mut self, tile: &str, look: &str) -> Result<(), EditorError> {
        let current = self
            .draft()
            .ok_or(EditorError::NoDraft)?
            .effective_tile(tile)
            .ok_or_else(|| EditError::MissingTile(tile.into()))?;
        let unit = match (&current.action, look == GRAPH_LOOK) {
            (Action::Widget { source, field, .. }, true) => self
                .handle
                .integrations()
                .summaries()
                .iter()
                .find(|integration| integration.id == *source)
                .and_then(|integration| integration.streams.iter().find(|s| s.id == *field))
                .and_then(|stream| stream.unit.clone()),
            _ => None,
        };
        self.edit(Edit::Look {
            tile: tile.into(),
            look: look.into(),
            unit,
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(render: Option<TileRender>, source: &str, field: &str, style: Option<&str>) -> Tile {
        Tile {
            id: "t".into(),
            label: "Tile".into(),
            row: 0,
            col: 0,
            row_span: 1,
            col_span: 1,
            icon: None,
            asset: None,
            render,
            streams: None,
            unit: None,
            warn: None,
            style: style.map(str::to_owned),
            input: false,
            action: Action::Widget {
                source: source.into(),
                field: field.into(),
                account: String::new(),
            },
        }
    }
    fn ids(tile: &Tile) -> Vec<&'static str> {
        tile_looks(tile).iter().map(|look| look.id).collect()
    }

    #[test]
    fn each_family_offers_its_own_looks() {
        let meter = Some(TileRender::Meter);
        let limits = tile(meter, "cliproxyapi", "five_hour_pct", None);
        assert_eq!(ids(&limits), ["ring", "bar", "hero", "blocks"]);
        assert_eq!(current_look(&limits), Some("bar"));

        let cpu = tile(meter, "this_pc", "cpu_pct", Some("split"));
        assert_eq!(ids(&cpu), ["arc", "level", "split", "matrix", "graph"]);
        assert_eq!(current_look(&cpu), Some("split"));
        let ram_graph = tile(Some(TileRender::Graph), "this_pc", "ram_pct", None);
        assert_eq!(ids(&ram_graph), ids(&cpu));
        assert_eq!(current_look(&ram_graph), Some("graph"));

        let volume = tile(Some(TileRender::Bar), "media", "volume", None);
        assert_eq!(ids(&volume), ["pill", "rail", "fader", "steps"]);
        assert_eq!(current_look(&volume), Some("pill"));

        let names: Vec<_> = tile_looks(&tile(Some(TileRender::NowPlaying), "media", "x", None))
            .iter()
            .map(|look| look.name)
            .collect();
        assert_eq!(names, ["Classic", "Poster", "Pads", "Text"]);
    }

    #[test]
    fn now_playing_from_any_source_and_pc_styled_meters_keep_their_family() {
        let spotify = tile(
            Some(TileRender::NowPlaying),
            "spotify",
            "now",
            Some("poster"),
        );
        assert_eq!(ids(&spotify), ["split", "poster", "pads", "text"]);
        assert_eq!(current_look(&spotify), Some("poster"));
        let moved = tile(Some(TileRender::Meter), "other", "load", Some("arc"));
        assert_eq!(tile_looks(&moved), PC);
        // Size and source are inputs, so a variant can drop a look there.
        assert_eq!(
            family_looks(Some(TileRender::Bar), None, "media", "volume", (2, 2)),
            BAR
        );
    }

    #[test]
    fn other_tiles_have_no_looks() {
        for other in [
            tile(Some(TileRender::Graph), "this_pc", "gpu_pct", None),
            tile(Some(TileRender::Gif), "this_pc", "cpu_pct", None),
            tile(None, "this_pc", "cpu_pct", None),
        ] {
            assert!(tile_looks(&other).is_empty());
            assert_eq!(current_look(&other), None);
        }
    }
}
