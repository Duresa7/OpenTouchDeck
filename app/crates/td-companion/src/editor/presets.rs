use std::collections::BTreeMap;
use td_core::{
    editing::Appearance,
    layout::{Action, StreamType, TileRender},
};
use td_host::integrations::{DataStream, PresetTile};

/// Renderer policy shared by placement and previews. Unsupported graphs fall back to their
/// plain value; bars, now-playing and meters keep their renderer (older Firmware downgrades
/// schema 4 meters on send or shows a Firmware requirement).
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
    let bindings = TileRender::streams(Some(&render));
    if bindings
        .iter()
        .any(|binding| binding.required && !declared.contains_key(binding.id))
        || declared.iter().any(|(id, kind)| {
            !bindings
                .iter()
                .any(|binding| binding.id == id && binding.kinds.contains(kind))
        })
    {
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
        style: preset
            .style
            .clone()
            .filter(|style| render.supports_style(style)),
        input: preset.input,
        action,
    })
}
