//! What the window remembers between runs: where it was and whether the close notice has shown.
//! It lives in `window.json` in the app data folder, beside the Companion's own files.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The file name inside the app data folder.
pub const FILE: &str = "window.json";
/// The window's minimum size in effective pixels. `ui/app.slint` sets the same values.
pub const MIN_WIDTH: f32 = 500.0;
pub const MIN_HEIGHT: f32 = 360.0;
/// Larger saved sizes are treated as damaged.
const MAX_SIDE: f32 = 32_768.0;

/// The window's last normal (not maximised or minimised) place, and whether it was maximised.
/// The position is in physical pixels, as the platform reports it; the size is in effective
/// pixels, so it survives a change of display scale.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}
impl Placement {
    /// Keeps a usable size: at least the window's minimum, and finite.
    fn sanitized(self) -> Option<Self> {
        let valid = |side: f32| side.is_finite() && side > 0.0 && side <= MAX_SIDE;
        (valid(self.width) && valid(self.height)).then(|| Self {
            width: self.width.max(MIN_WIDTH),
            height: self.height.max(MIN_HEIGHT),
            ..self
        })
    }
}

/// Light or dark, as Settings > Appearance chooses it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    Light,
    Dark,
    /// Follow the system's light or dark setting. Also what an unknown value reads as.
    #[default]
    #[serde(other)]
    System,
}
impl Appearance {
    pub fn name(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "system" => Some(Self::System),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }
}

// Keep the IDs used by Serde and Slint in one place. Only deserialization falls back
// to the default, for any value that isn't a known ID: an unknown string, null, a number or an
// object. A Settings callback must name a known option.
macro_rules! looks {
    ($name:ident {
        default $default:ident => $default_id:literal;
        $($look:ident => $id:literal),+ $(,)?
    }) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
        pub enum $name {
            $(
                #[serde(rename = $id)]
                $look,
            )*
            #[default]
            #[serde(rename = $default_id)]
            $default,
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = serde_json::Value::deserialize(deserializer)?;
                Ok(value.as_str().and_then(Self::parse).unwrap_or_default())
            }
        }

        impl $name {
            pub(crate) fn id(self) -> &'static str {
                match self {
                    $(Self::$look => $id,)*
                    Self::$default => $default_id,
                }
            }

            fn parse(id: &str) -> Option<Self> {
                match id {
                    $($id => Some(Self::$look),)*
                    $default_id => Some(Self::$default),
                    _ => None,
                }
            }
        }
    };
}

looks!(SwitchLook {
    default Detent => "detent";
    Standard => "standard", Square => "square", Check => "check",
});
looks!(ButtonLook {
    default Bevel => "bevel";
    Standard => "standard", Sheen => "sheen", Keycap => "keycap",
});
looks!(SendLook {
    default Lights => "lights";
    Ring => "ring", Sweep => "sweep", Ticks => "ticks", Plane => "plane",
});
looks!(TabLook {
    default Tray => "tray";
    Underline => "underline", Rail => "rail", Sheet => "sheet", Capsule => "capsule",
});
looks!(EmptyLook {
    default Device => "device";
    Plain => "plain", Halo => "halo", Brackets => "brackets", Quiet => "quiet",
});
looks!(CardLook {
    default Sheen => "sheen";
    Flat => "flat", Bay => "bay", Layered => "layered",
});

/// Reads `flavor` so that a value of the wrong shape, such as null or a list, gives the default
/// looks instead of failing the whole window file.
fn lenient_flavor<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<FlavorPrefs, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// The six independent looks chosen in Settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FlavorPrefs {
    pub switches: SwitchLook,
    pub buttons: ButtonLook,
    pub send: SendLook,
    pub tabs: TabLook,
    pub empty: EmptyLook,
    pub cards: CardLook,
}

impl FlavorPrefs {
    pub(crate) fn is_default(self) -> bool {
        self == Self::default()
    }

    /// Returns the updated preferences if both the spot and its look ID are valid.
    pub(crate) fn with_look(mut self, spot: &str, id: &str) -> Option<Self> {
        match spot {
            "switches" => self.switches = SwitchLook::parse(id)?,
            "buttons" => self.buttons = ButtonLook::parse(id)?,
            "send" => self.send = SendLook::parse(id)?,
            "tabs" => self.tabs = TabLook::parse(id)?,
            "empty" => self.empty = EmptyLook::parse(id)?,
            "cards" => self.cards = CardLook::parse(id)?,
            _ => return None,
        }
        Some(self)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowPrefs {
    pub placement: Option<Placement>,
    /// The one-time notice that closing keeps the app in the tray has been shown.
    pub close_notice_shown: bool,
    pub appearance: Appearance,
    #[serde(deserialize_with = "lenient_flavor")]
    pub flavor: FlavorPrefs,
    /// The person folded the editor's Page filmstrip in a wide window.
    pub filmstrip_folded: bool,
    /// The Device the editor showed last, so it opens there next time.
    pub editor_device: Option<String>,
}

/// The preferences and the file they came from.
#[derive(Clone, Debug)]
pub struct Prefs {
    path: PathBuf,
    pub value: WindowPrefs,
}
impl Prefs {
    /// Reads `window.json` from `dir`. A missing or unreadable file gives the defaults: the
    /// window then opens at its preferred size and shows the notice again, which is harmless.
    pub fn load(dir: &Path) -> Self {
        let path = dir.join(FILE);
        let value = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<WindowPrefs>(&bytes).unwrap_or_else(|error| {
                eprintln!("Open TouchDeck: ignoring {}: {error}", path.display());
                WindowPrefs::default()
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => WindowPrefs::default(),
            Err(error) => {
                eprintln!("Open TouchDeck: could not read {}: {error}", path.display());
                WindowPrefs::default()
            }
        };
        let value = WindowPrefs {
            placement: value.placement.and_then(Placement::sanitized),
            ..value
        };
        Self { path, value }
    }

    /// Writes through a temporary file, so a crash mid-write never leaves half a file.
    pub fn save(&self) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(&self.value).map_err(std::io::Error::other)?;
        td_core::app_dirs::write_atomic(&self.path, &bytes)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placement() -> Placement {
        Placement {
            x: -1200,
            y: 80,
            width: 1024.0,
            height: 700.5,
            maximized: true,
        }
    }

    #[test]
    fn a_missing_file_gives_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let prefs = Prefs::load(dir.path());
        assert_eq!(prefs.value, WindowPrefs::default());
        assert_eq!(prefs.path(), dir.path().join(FILE));
        assert!(!dir.path().join(FILE).exists(), "loading never writes");
    }

    #[test]
    fn placement_and_the_notice_flag_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let mut prefs = Prefs::load(dir.path());
        prefs.value.placement = Some(placement());
        prefs.value.close_notice_shown = true;
        prefs.save().unwrap();

        let again = Prefs::load(dir.path());
        assert_eq!(again.value.placement, Some(placement()));
        assert!(again.value.close_notice_shown);
    }

    #[test]
    fn looks_round_trip_as_ids_in_window_json() {
        let dir = tempfile::tempdir().unwrap();
        let mut prefs = Prefs::load(dir.path());
        let flavor = FlavorPrefs {
            switches: SwitchLook::Square,
            buttons: ButtonLook::Sheen,
            send: SendLook::Plane,
            tabs: TabLook::Capsule,
            empty: EmptyLook::Quiet,
            cards: CardLook::Layered,
        };
        prefs.value.flavor = flavor;
        prefs.save().unwrap();

        let file: serde_json::Value =
            serde_json::from_slice(&std::fs::read(prefs.path()).unwrap()).unwrap();
        assert_eq!(
            file["flavor"],
            serde_json::json!({
                "switches": "square",
                "buttons": "sheen",
                "send": "plane",
                "tabs": "capsule",
                "empty": "quiet",
                "cards": "layered",
            })
        );
        assert_eq!(Prefs::load(dir.path()).value.flavor, flavor);
    }

    #[test]
    fn an_old_window_file_uses_default_looks() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FILE),
            br#"{"appearance":"dark","close_notice_shown":true}"#,
        )
        .unwrap();

        let prefs = Prefs::load(dir.path()).value;
        assert!(prefs.flavor.is_default());
        assert_eq!(prefs.appearance, Appearance::Dark);
        assert!(prefs.close_notice_shown);
    }

    #[test]
    fn unknown_and_missing_look_ids_fall_back_independently() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FILE),
            br#"{"appearance":"light","flavor":{"switches":"future","send":"ring"}}"#,
        )
        .unwrap();

        let prefs = Prefs::load(dir.path()).value;
        assert_eq!(
            prefs.flavor,
            FlavorPrefs {
                send: SendLook::Ring,
                ..FlavorPrefs::default()
            }
        );
        assert_eq!(prefs.appearance, Appearance::Light);
    }

    #[test]
    fn a_look_value_of_the_wrong_type_falls_back_and_keeps_the_rest_of_the_file() {
        for flavor in [
            r#"{"switches":null,"buttons":3,"send":{"id":"ring"},"tabs":["rail"],"cards":"bay"}"#,
            "null",
            "[]",
            "7",
        ] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(
                dir.path().join(FILE),
                format!(r#"{{"appearance":"light","close_notice_shown":true,"flavor":{flavor}}}"#),
            )
            .unwrap();
            let prefs = Prefs::load(dir.path()).value;
            assert_eq!(prefs.appearance, Appearance::Light, "{flavor}");
            assert!(prefs.close_notice_shown, "{flavor}");
            let expected = if flavor.starts_with('{') {
                FlavorPrefs {
                    cards: CardLook::Bay,
                    ..FlavorPrefs::default()
                }
            } else {
                FlavorPrefs::default()
            };
            assert_eq!(prefs.flavor, expected, "{flavor}");
        }
    }

    #[test]
    fn saving_creates_the_data_folder_and_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("io.github.duresa7.touchdeck");
        let mut prefs = Prefs::load(&data);
        prefs.value.close_notice_shown = true;
        prefs.save().unwrap();
        let names: Vec<_> = std::fs::read_dir(&data)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, [FILE]);
    }

    #[test]
    fn a_damaged_file_gives_the_defaults_and_the_next_save_repairs_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), b"{\"placement\": {\"x\": ").unwrap();
        let mut prefs = Prefs::load(dir.path());
        assert_eq!(prefs.value, WindowPrefs::default());

        prefs.value.close_notice_shown = true;
        prefs.save().unwrap();
        assert!(Prefs::load(dir.path()).value.close_notice_shown);
    }

    #[test]
    fn unknown_and_missing_fields_are_tolerated() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FILE),
            br#"{"close_notice_shown": true, "added_later": [1, 2]}"#,
        )
        .unwrap();
        let prefs = Prefs::load(dir.path());
        assert!(prefs.value.close_notice_shown);
        assert_eq!(prefs.value.placement, None);
    }

    #[test]
    fn the_editor_choices_survive_a_restart_and_older_files_lack_them() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), br#"{"close_notice_shown": true}"#).unwrap();
        let mut prefs = Prefs::load(dir.path());
        assert!(!prefs.value.filmstrip_folded);
        assert_eq!(prefs.value.editor_device, None);

        prefs.value.filmstrip_folded = true;
        prefs.value.editor_device = Some("mock0002".into());
        prefs.save().unwrap();
        let again = Prefs::load(dir.path()).value;
        assert!(again.filmstrip_folded);
        assert_eq!(again.editor_device.as_deref(), Some("mock0002"));
        assert!(again.close_notice_shown);
    }

    #[test]
    fn a_saved_size_below_the_minimum_grows_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut prefs = Prefs::load(dir.path());
        prefs.value.placement = Some(Placement {
            width: 120.0,
            height: 90.0,
            ..placement()
        });
        prefs.save().unwrap();
        let placement = Prefs::load(dir.path()).value.placement.unwrap();
        assert_eq!((placement.width, placement.height), (MIN_WIDTH, MIN_HEIGHT));
        assert_eq!(
            (placement.x, placement.y),
            (-1200, 80),
            "the position stays"
        );
    }

    #[test]
    fn a_nonsensical_size_drops_the_placement() {
        for (width, height) in [(0.0, 700.0), (800.0, -1.0), (1e9, 700.0)] {
            let dir = tempfile::tempdir().unwrap();
            let mut prefs = Prefs::load(dir.path());
            prefs.value.placement = Some(Placement {
                width,
                height,
                ..placement()
            });
            prefs.value.close_notice_shown = true;
            prefs.save().unwrap();
            let again = Prefs::load(dir.path());
            assert_eq!(again.value.placement, None, "{width}x{height}");
            assert!(again.value.close_notice_shown, "the flag is kept");
        }
    }
}
