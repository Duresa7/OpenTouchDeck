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
    if render == TileRender::Graph
        && (!draws_graphs
            || !streams
                .iter()
                .any(|s| s.id == *field && s.kind == "numeric"))
    {
        return None;
    }
    if render == TileRender::Graph {
        declared.insert("value".into(), StreamType::Number);
    }
    Some(Appearance::Live {
        render,
        streams: declared,
        input: preset.input,
        action,
    })
}

/// Why a Tile cannot run on the edited Device, or `None` when it is eligible.
/// Fails closed when the Device summary is absent.
pub fn tile_unavailable(
    tile: &td_core::layout::Tile,
    device: Option<&crate::devices::DeviceSummary>,
) -> Option<td_host::integrations::spotify::model::UnavailableReason> {
    let surface = if device.is_some_and(|d| d.carrier == Some(crate::devices::Carrier::Virtual)) {
        td_host::integrations::spotify::source::Surface::VirtualDevice
    } else {
        td_host::integrations::spotify::source::Surface::PhysicalDevice
    };
    td_host::integrations::spotify::source::tile_eligibility(tile, surface).err()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::{
        Carrier, ControlLayout, DeviceId, DeviceSummary, KeyMirrorState, LinkState, SetupState,
    };
    use td_host::integrations::spotify::model::UnavailableReason;

    fn summary(carrier: Option<Carrier>) -> DeviceSummary {
        DeviceSummary {
            id: DeviceId::parse("dev0001").unwrap(),
            rev: 1,
            name: None,
            setup: SetupState::Ready,
            link: LinkState::Offline,
            carrier,
            firmware: None,
            diagnostics: None,
            capabilities: None,
            orientation: None,
            layout: None,
            control_layout: ControlLayout::default(),
            key_mirror: KeyMirrorState {
                enabled: false,
                reason: None,
            },
            stable_id: true,
        }
    }

    fn widget_tile(source: &str, field: &str) -> td_core::layout::Tile {
        serde_json::from_value(serde_json::json!({
            "id": "t", "label": "Tile", "row": 0, "col": 0, "rowSpan": 1, "colSpan": 1, "icon": null,
            "action": {"type": "widget", "source": source, "account": "", "field": field}
        }))
        .unwrap()
    }

    #[test]
    fn tile_unavailable_blocks_spotify_on_physical_and_unknown_devices() {
        let spotify = widget_tile("spotify", "title");
        let media = widget_tile("media", "title");
        assert_eq!(
            tile_unavailable(&spotify, Some(&summary(Some(Carrier::Usb)))),
            Some(UnavailableReason::PhysicalDevice)
        );
        assert_eq!(
            tile_unavailable(&spotify, Some(&summary(Some(Carrier::Wifi)))),
            Some(UnavailableReason::PhysicalDevice)
        );
        assert_eq!(
            tile_unavailable(&spotify, None),
            Some(UnavailableReason::PhysicalDevice)
        );
        assert_eq!(
            tile_unavailable(&spotify, Some(&summary(Some(Carrier::Virtual)))),
            None
        );
        assert_eq!(
            tile_unavailable(&media, Some(&summary(Some(Carrier::Usb)))),
            None
        );
    }
}
