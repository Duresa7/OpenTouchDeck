use std::collections::BTreeMap;
use td_core::{
    editing::Appearance,
    layout::{Action, StreamType, TileRender},
};
use td_host::integrations::{DataStream, PresetTile};

/// Renderer policy shared by placement and previews. Unsupported graphs fall back to their
/// plain value; bars and now-playing keep their renderer and can show a Firmware requirement.
pub fn placed_appearance(
    preset: &PresetTile,
    integration: &str,
    streams: &[DataStream],
    draws_graphs: bool,
) -> Option<Appearance> {
    let action: Action = serde_json::from_value(preset.action.clone()).ok()?;
    let Action::Widget { source, field, .. } = &action else {
        return None;
    };
    if source != integration {
        return None;
    }
    let render = preset.render?;
    if render == TileRender::Gif || (preset.input && render != TileRender::Bar) {
        return None;
    }
    let mut declared = preset
        .streams
        .clone()
        .unwrap_or_else(|| BTreeMap::from([("value".into(), StreamType::Number)]));
    let required: &[(&str, StreamType)] = match render {
        TileRender::Graph | TileRender::Bar => &[("value", StreamType::Number)],
        TileRender::NowPlaying => &[
            ("title", StreamType::Text),
            ("artist", StreamType::Text),
            ("cover", StreamType::Image),
            ("state", StreamType::Number),
        ],
        TileRender::Gif => return None,
    };
    if required.iter().any(|(key, kind)| {
        declared.get(*key) != Some(kind)
            && !(render == TileRender::Graph
                && *key == "value"
                && declared.get(*key) == Some(&StreamType::Series))
    }) || declared.iter().any(|(key, kind)| {
        !required.iter().any(|(k, t)| {
            key == k && (kind == t || (render == TileRender::Graph && *kind == StreamType::Series))
        }) && !(render == TileRender::Bar && key == "muted" && *kind == StreamType::Number)
    }) {
        return None;
    }
    let (unit, warn) = if render == TileRender::Graph {
        let stream = streams
            .iter()
            .find(|s| s.id == *field && s.kind == "numeric")?;
        if !draws_graphs {
            return None;
        }
        declared.insert("value".into(), StreamType::Number);
        (stream.unit.clone(), preset.warn)
    } else {
        (None, None)
    };
    Some(Appearance::Live {
        render,
        streams: declared,
        unit,
        warn,
        input: preset.input,
        action,
    })
}
