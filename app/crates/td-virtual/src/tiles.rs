//! What a Tile shows besides its place: its icon, its modifier look and its accessible name.

use std::sync::Arc;
use td_core::layout::{Action, Modifier, Tile};

/// The LVGL symbols of the six `lv:` icons (`firmware/components/ui/ui_icon.c`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Symbol {
    Prev,
    PlayPause,
    Next,
    Mute,
    VolumeMid,
    VolumeMax,
}

impl Symbol {
    pub fn from_icon(name: &str) -> Option<Self> {
        Some(match name {
            "lv:prev" => Self::Prev,
            "lv:play_pause" => Self::PlayPause,
            "lv:next" => Self::Next,
            "lv:mute" => Self::Mute,
            "lv:volume_mid" => Self::VolumeMid,
            "lv:volume_max" => Self::VolumeMax,
            _ => return None,
        })
    }

    /// The glyphs at LVGL's codepoints, which are Font Awesome 5's (`lv_symbol_def.h`).
    pub fn glyphs(self) -> &'static str {
        match self {
            Self::Prev => "\u{F048}",
            Self::PlayPause => "\u{F04B}\u{F04C}",
            Self::Next => "\u{F051}",
            Self::Mute => "\u{F026}",
            Self::VolumeMid => "\u{F027}",
            Self::VolumeMax => "\u{F028}",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TileIcon {
    None,
    Symbol(Symbol),
    /// A `file:` icon. `tdi1` holds the stored TDI1 bytes, or `None` while the engine has no
    /// such Asset; the renderer then draws what the Firmware draws for a missing icon.
    File {
        id: String,
        tdi1: Option<Arc<[u8]>>,
    },
}

impl TileIcon {
    /// The icon a Tile names. The engine stores no Assets yet, so every `file:` icon is missing.
    pub(crate) fn of(tile: &Tile) -> Self {
        match tile.icon.as_deref() {
            None => Self::None,
            Some(name) => match (Symbol::from_icon(name), name.strip_prefix("file:")) {
                (Some(symbol), _) => Self::Symbol(symbol),
                (None, Some(id)) => Self::File {
                    id: id.into(),
                    tdi1: None,
                },
                (None, None) => Self::None,
            },
        }
    }
}

/// A modifier Tile's look (`firmware/components/ui/ui_tile_keys.c`): a one-shot modifier has an
/// accent ring, a locked one an ink ring and a lock glyph.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ModifierLook {
    #[default]
    Off,
    OneShot,
    Locked,
}

/// The name a screen reader announces: the label, or what the Tile does when it has none.
pub(crate) fn accessible_name(tile: &Tile) -> String {
    let label = tile.label.trim();
    if !label.is_empty() {
        return label.into();
    }
    let modifier = |modifier: &Modifier| match modifier {
        Modifier::Ctrl => "Ctrl",
        Modifier::Shift => "Shift",
        Modifier::Alt => "Alt",
        Modifier::Win => "Win",
    };
    match &tile.action {
        Action::Key { .. } => "Key".into(),
        Action::Mod { modifier: m } => modifier(m).into(),
        Action::Consumer { .. } => "Media key".into(),
        Action::Page { page } => format!("Go to Page {page}"),
        Action::None => "Tile".into(),
        Action::Launch { .. } => "Launch".into(),
        Action::Open { .. } => "Open".into(),
        Action::Command { .. } => "Command".into(),
        Action::Widget { .. } => "Widget".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(label: &str, icon: Option<&str>, action: Action) -> Tile {
        Tile {
            id: "t".into(),
            label: label.into(),
            row: 0,
            col: 0,
            row_span: 1,
            col_span: 1,
            icon: icon.map(str::to_owned),
            asset: None,
            render: None,
            streams: None,
            input: false,
            action,
        }
    }

    #[test]
    fn icons_map_lv_names_to_symbols_and_file_names_to_assets() {
        let icon = |name| TileIcon::of(&tile("A", name, Action::None));
        assert_eq!(icon(None), TileIcon::None);
        assert_eq!(
            icon(Some("lv:play_pause")),
            TileIcon::Symbol(Symbol::PlayPause)
        );
        assert_eq!(Symbol::PlayPause.glyphs().chars().count(), 2);
        assert_eq!(
            icon(Some("file:0123456789abcdef")),
            TileIcon::File {
                id: "0123456789abcdef".into(),
                tdi1: None
            }
        );
    }

    #[test]
    fn the_accessible_name_is_the_label_or_the_action() {
        assert_eq!(accessible_name(&tile(" F1 ", None, Action::None)), "F1");
        let page = Action::Page {
            page: "media".into(),
        };
        assert_eq!(accessible_name(&tile(" ", None, page)), "Go to Page media");
        let shift = Action::Mod {
            modifier: Modifier::Shift,
        };
        assert_eq!(accessible_name(&tile("", None, shift)), "Shift");
    }
}
