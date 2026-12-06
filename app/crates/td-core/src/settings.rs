use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub use crate::deck_idle::clock::ClockSettings;
pub use crate::shortcut::{Shortcut, ShortcutError};
use crate::{deck_idle::DeckIdleSettings, layout::Orientation};

/// Preferences for the app on this PC, separate from a Device's [`Settings`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub automatic_update_checks: bool,
    pub icon_packs_enabled: bool,
    /// Whether the native editor offers Brandfetch search. Credentials stay saved when off.
    pub brandfetch_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub virtual_device: Option<VirtualDeviceSettings>,
}

/// A persistent platform monitor identifier, stored verbatim.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MonitorId(String);

impl MonitorId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for MonitorId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Windows device paths can contain hardware identifiers.
        f.write_str("MonitorId(..)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VirtualDisplay {
    /// Legacy settings and the mock launcher resolve this to a monitor before use.
    Primary,
    Monitor(MonitorId),
    Floating,
}

/// Floating window bounds in physical desktop pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FloatingBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualDeviceSettings {
    pub id: String,
    pub name: String,
    pub display: VirtualDisplay,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_name: Option<String>,
    /// The monitor the Virtual Device last left for a floating window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_monitor: Option<MonitorId>,
    /// Whether the Virtual Device should stay hidden until shown again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Global shortcut for showing or hiding the Virtual Device.
    #[serde(default, skip_serializing_if = "Shortcut::is_default")]
    pub shortcut: Shortcut,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub floating_bounds: BTreeMap<String, FloatingBounds>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_floating_setup: Option<String>,
    #[serde(flatten)]
    pub idle: DeckIdleSettings,
    /// The screensaver clock's face, font and colour. Only the Virtual Device draws it.
    #[serde(default, skip_serializing_if = "ClockSettings::is_default")]
    pub clock: ClockSettings,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            automatic_update_checks: true,
            icon_packs_enabled: true,
            brandfetch_enabled: false,
            virtual_device: None,
        }
    }
}

impl AppSettings {
    /// Only a missing file uses defaults. An unreadable or corrupt preference must
    /// not silently re-enable network requests. Callers should surface the error.
    pub fn load(dirs: &crate::app_dirs::Dirs) -> std::io::Result<Self> {
        match std::fs::read(dirs.app_settings()) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn save(&self, dirs: &crate::app_dirs::Dirs) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        crate::app_dirs::write_atomic(&dirs.app_settings(), &bytes)
    }

    /// Turns automatic update checks on or off, as the Settings switch does. Fields this version
    /// doesn't know stay in the file. A damaged file is an error and stays as it is, so the
    /// switch can never silently rewrite someone's preferences.
    pub fn set_automatic_update_checks(
        dirs: &crate::app_dirs::Dirs,
        on: bool,
    ) -> std::io::Result<Self> {
        Self::set_switch(dirs, "automatic_update_checks", on)
    }

    /// Controls whether pickers offer installed packs. Does not download or remove packs.
    pub fn set_icon_packs_enabled(dirs: &crate::app_dirs::Dirs, on: bool) -> std::io::Result<Self> {
        Self::set_switch(dirs, "icon_packs_enabled", on)
    }

    /// Changes only the Brandfetch switch, preserving other and unknown preferences.
    pub fn set_brandfetch_enabled(dirs: &crate::app_dirs::Dirs, on: bool) -> std::io::Result<Self> {
        Self::set_switch(dirs, "brandfetch_enabled", on)
    }

    fn set_switch(dirs: &crate::app_dirs::Dirs, field: &str, on: bool) -> std::io::Result<Self> {
        Self::edit(dirs, |fields| {
            fields.insert(field.into(), Value::Bool(on));
            Ok(())
        })
    }

    /// Adds or removes the configured Virtual Device without overwriting another identity.
    pub fn set_virtual_device(
        dirs: &crate::app_dirs::Dirs,
        expected_id: Option<&str>,
        device: Option<&VirtualDeviceSettings>,
    ) -> std::io::Result<Self> {
        Self::edit(dirs, |fields| {
            let current = fields
                .get("virtual_device")
                .and_then(|device| device["id"].as_str());
            if current != expected_id {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "The Virtual Device settings changed.",
                ));
            }
            if let Some(device) = device {
                fields.insert("virtual_device".into(), serde_json::to_value(device)?);
            } else {
                fields.remove("virtual_device");
            }
            Ok(())
        })
    }

    /// Write only the settings owned by the Virtual Device link.
    pub fn set_virtual_device_idle(
        dirs: &crate::app_dirs::Dirs,
        id: &str,
        idle: DeckIdleSettings,
    ) -> std::io::Result<()> {
        let Value::Object(mut updates) = serde_json::to_value(idle)? else {
            unreachable!("idle settings are an object");
        };
        // The Companion owns this field. A link write must keep its most recent saved value.
        updates.remove("sleep_after_s");
        Self::edit_virtual_device_idle(dirs, id, |device| device.append(&mut updates))
    }

    pub fn set_virtual_device_sleep_after(
        dirs: &crate::app_dirs::Dirs,
        id: &str,
        seconds: u32,
    ) -> std::io::Result<()> {
        Self::edit_virtual_device_idle(dirs, id, |device| {
            device.insert("sleep_after_s".into(), Value::from(seconds));
        })
    }

    /// Saves the screensaver clock without replacing the Virtual Device's other settings.
    pub fn set_virtual_device_clock(
        dirs: &crate::app_dirs::Dirs,
        id: &str,
        clock: ClockSettings,
    ) -> std::io::Result<VirtualDeviceSettings> {
        Self::edit_virtual_device(dirs, id, |device| {
            if clock.is_default() {
                device.remove("clock");
            } else {
                device.insert("clock".into(), serde_json::to_value(clock)?);
            }
            Ok(())
        })
    }

    /// Saves a new name without replacing the Virtual Device's other settings. The caller checks
    /// the name first.
    pub fn set_virtual_device_name(
        dirs: &crate::app_dirs::Dirs,
        id: &str,
        name: &str,
    ) -> std::io::Result<VirtualDeviceSettings> {
        Self::edit_virtual_device(dirs, id, |device| {
            device.insert("name".into(), Value::String(name.into()));
            Ok(())
        })
    }

    /// Saves visibility without replacing the Virtual Device's other settings.
    pub fn set_virtual_device_hidden(
        dirs: &crate::app_dirs::Dirs,
        id: &str,
        hidden: bool,
    ) -> std::io::Result<VirtualDeviceSettings> {
        Self::edit_virtual_device(dirs, id, |device| {
            if hidden {
                device.insert("hidden".into(), Value::Bool(true));
            } else {
                device.remove("hidden");
            }
            Ok(())
        })
    }

    /// Saves the shortcut without replacing the Virtual Device's other settings.
    pub fn set_virtual_device_shortcut(
        dirs: &crate::app_dirs::Dirs,
        id: &str,
        shortcut: Shortcut,
    ) -> std::io::Result<VirtualDeviceSettings> {
        Self::edit_virtual_device(dirs, id, |device| {
            if shortcut.is_default() {
                device.remove("shortcut");
            } else {
                device.insert("shortcut".into(), serde_json::to_value(shortcut)?);
            }
            Ok(())
        })
    }

    fn edit_virtual_device_idle(
        dirs: &crate::app_dirs::Dirs,
        id: &str,
        edit: impl FnOnce(&mut serde_json::Map<String, Value>),
    ) -> std::io::Result<()> {
        Self::edit(dirs, |fields| {
            let device = fields
                .get_mut("virtual_device")
                .and_then(Value::as_object_mut)
                .filter(|device| device.get("id").and_then(Value::as_str) == Some(id))
                .ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "The Virtual Device is no longer configured.",
                    )
                })?;
            edit(device);
            Ok(())
        })?;
        Ok(())
    }

    /// Migrates only the display fields of the same legacy Virtual Device.
    pub fn migrate_virtual_display(
        dirs: &crate::app_dirs::Dirs,
        id: &str,
        monitor: &MonitorId,
        name: &str,
    ) -> std::io::Result<Self> {
        Self::edit(dirs, |fields| {
            let device = fields
                .get_mut("virtual_device")
                .and_then(Value::as_object_mut)
                .filter(|device| {
                    device.get("id").and_then(Value::as_str) == Some(id)
                        && device.get("display").and_then(Value::as_str) == Some("primary")
                })
                .ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        "The Virtual Device settings changed.",
                    )
                })?;
            device.insert(
                "display".into(),
                serde_json::to_value(VirtualDisplay::Monitor(monitor.clone()))?,
            );
            device.insert("monitor_name".into(), Value::String(name.into()));
            Ok(())
        })
    }

    /// Saves the selected display and any monitor it left in one settings write.
    pub fn set_virtual_display(
        dirs: &crate::app_dirs::Dirs,
        id: &str,
        display: &VirtualDisplay,
        name: Option<&str>,
        last_monitor: Option<&MonitorId>,
    ) -> std::io::Result<VirtualDeviceSettings> {
        Self::edit_virtual_device(dirs, id, |device| {
            device.insert("display".into(), serde_json::to_value(display)?);
            if let Some(name) = name {
                device.insert("monitor_name".into(), Value::String(name.into()));
            } else {
                device.remove("monitor_name");
            }
            if let Some(monitor) = last_monitor {
                device.insert("last_monitor".into(), serde_json::to_value(monitor)?);
            }
            Ok(())
        })
    }

    pub fn save_floating_bounds(
        dirs: &crate::app_dirs::Dirs,
        id: &str,
        setup: &str,
        bounds: FloatingBounds,
    ) -> std::io::Result<VirtualDeviceSettings> {
        Self::edit_virtual_device(dirs, id, |device| {
            let value = device
                .entry("floating_bounds")
                .or_insert_with(|| Value::Object(Default::default()));
            let map = value.as_object_mut().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "The Virtual Device's floating bounds must be an object.",
                )
            })?;
            map.insert(setup.into(), serde_json::to_value(bounds)?);
            device.insert("last_floating_setup".into(), Value::String(setup.into()));
            Ok(())
        })
    }

    fn edit_virtual_device(
        dirs: &crate::app_dirs::Dirs,
        id: &str,
        change: impl FnOnce(&mut serde_json::Map<String, Value>) -> std::io::Result<()>,
    ) -> std::io::Result<VirtualDeviceSettings> {
        let settings = Self::edit(dirs, |fields| {
            let device = fields
                .get_mut("virtual_device")
                .and_then(Value::as_object_mut)
                .filter(|device| device.get("id").and_then(Value::as_str) == Some(id))
                .ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "The Virtual Device is no longer configured.",
                    )
                })?;
            change(device)
        })?;
        Ok(settings.virtual_device.expect("the Device was updated"))
    }

    fn edit(
        dirs: &crate::app_dirs::Dirs,
        change: impl FnOnce(&mut serde_json::Map<String, Value>) -> std::io::Result<()>,
    ) -> std::io::Result<Self> {
        // All app settings owners share the read-modify-write gate.
        static WRITES: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _write = WRITES.lock().unwrap_or_else(|e| e.into_inner());
        let path = dirs.app_settings();
        let mut fields = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(Value::Object(fields)) => {
                    // The file must read as settings before anything in it changes.
                    serde_json::from_value::<Self>(Value::Object(fields.clone()))
                        .map_err(std::io::Error::other)?;
                    fields
                }
                Ok(_) => {
                    return Err(std::io::Error::other(
                        "app-settings.json doesn't hold an object",
                    ));
                }
                Err(error) => return Err(std::io::Error::other(error)),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Default::default(),
            Err(error) => return Err(error),
        };
        change(&mut fields)?;
        let value = Value::Object(fields);
        let settings: Self =
            serde_json::from_value(value.clone()).map_err(std::io::Error::other)?;
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let bytes = serde_json::to_vec_pretty(&value).map_err(std::io::Error::other)?;
        crate::app_dirs::write_atomic(&path, &bytes)?;
        Ok(settings)
    }
}

pub const IDLE_TIMEOUT_MIN_S: u32 = 1;
pub const IDLE_TIMEOUT_MAX_S: u32 = 86400;

/// The deck settings stored in `/storage/settings.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub idle_timeout_s: u32,
    pub orientation: Orientation,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            idle_timeout_s: 600,
            orientation: Orientation::Landscape,
        }
    }
}

impl Settings {
    /// Reads settings the way the firmware does: an unknown field is ignored, and a
    /// missing or out-of-range field takes its default.
    pub fn from_value(value: &Value) -> Settings {
        let defaults = Settings::default();
        let idle_timeout_s = value
            .get("idle_timeout_s")
            .and_then(Value::as_u64)
            .and_then(|timeout| u32::try_from(timeout).ok())
            .filter(|timeout| (IDLE_TIMEOUT_MIN_S..=IDLE_TIMEOUT_MAX_S).contains(timeout))
            .unwrap_or(defaults.idle_timeout_s);
        let orientation = match value.get("orientation").and_then(Value::as_str) {
            Some("portrait") => Orientation::Portrait,
            _ => Orientation::Landscape,
        };
        Settings {
            idle_timeout_s,
            orientation,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn dirs(folder: &std::path::Path) -> crate::app_dirs::Dirs {
        crate::app_dirs::Dirs {
            config: folder.join("config"),
        }
    }

    #[test]
    fn icon_pack_switch_preserves_other_preferences_and_refuses_damage() {
        let folder = tempfile::tempdir().unwrap();
        let dirs = dirs(folder.path());
        assert!(AppSettings::load(&dirs).unwrap().icon_packs_enabled);
        AppSettings::set_automatic_update_checks(&dirs, false).unwrap();
        assert!(
            !AppSettings::set_icon_packs_enabled(&dirs, false)
                .unwrap()
                .icon_packs_enabled
        );
        assert!(!AppSettings::load(&dirs).unwrap().automatic_update_checks);
        std::fs::write(
            dirs.app_settings(),
            br#"{"later":42,"icon_packs_enabled":false}"#,
        )
        .unwrap();
        AppSettings::set_icon_packs_enabled(&dirs, true).unwrap();
        let saved: Value =
            serde_json::from_slice(&std::fs::read(dirs.app_settings()).unwrap()).unwrap();
        assert_eq!(saved["later"], 42);
        for damaged in [b"broken".as_slice(), br#"{"icon_packs_enabled":"yes"}"#] {
            std::fs::write(dirs.app_settings(), damaged).unwrap();
            assert!(AppSettings::set_icon_packs_enabled(&dirs, true).is_err());
            assert_eq!(std::fs::read(dirs.app_settings()).unwrap(), damaged);
        }
    }

    #[test]
    fn the_brandfetch_switch_defaults_off_and_preserves_other_preferences() {
        let folder = tempfile::tempdir().unwrap();
        let dirs = dirs(folder.path());
        assert!(!AppSettings::load(&dirs).unwrap().brandfetch_enabled);
        std::fs::create_dir_all(&dirs.config).unwrap();
        std::fs::write(
            dirs.app_settings(),
            br#"{"automatic_update_checks":false,"future":[1,2]}"#,
        )
        .unwrap();
        assert!(
            AppSettings::set_brandfetch_enabled(&dirs, true)
                .unwrap()
                .brandfetch_enabled
        );
        AppSettings::set_automatic_update_checks(&dirs, true).unwrap();
        assert!(AppSettings::load(&dirs).unwrap().brandfetch_enabled);
        assert!(
            !AppSettings::set_brandfetch_enabled(&dirs, false)
                .unwrap()
                .brandfetch_enabled
        );
        let written: Value =
            serde_json::from_slice(&std::fs::read(dirs.app_settings()).unwrap()).unwrap();
        assert_eq!(
            written,
            json!({"automatic_update_checks":true,"brandfetch_enabled":false,"future":[1,2]})
        );
        for damaged in ["{bad", "[]", r#"{"brandfetch_enabled":"yes"}"#] {
            std::fs::write(dirs.app_settings(), damaged).unwrap();
            assert!(AppSettings::set_brandfetch_enabled(&dirs, true).is_err());
            assert_eq!(
                std::fs::read_to_string(dirs.app_settings()).unwrap(),
                damaged
            );
        }
    }

    #[test]
    fn the_update_switch_writes_its_field_and_keeps_the_others() {
        let folder = tempfile::tempdir().unwrap();
        let dirs = dirs(folder.path());
        assert!(AppSettings::load(&dirs).unwrap().automatic_update_checks);

        let off = AppSettings::set_automatic_update_checks(&dirs, false).unwrap();
        assert!(!off.automatic_update_checks);
        assert!(!AppSettings::load(&dirs).unwrap().automatic_update_checks);

        std::fs::write(
            dirs.app_settings(),
            br#"{"automatic_update_checks": false, "later_field": [1, 2]}"#,
        )
        .unwrap();
        AppSettings::set_automatic_update_checks(&dirs, true).unwrap();
        let written: Value =
            serde_json::from_slice(&std::fs::read(dirs.app_settings()).unwrap()).unwrap();
        assert_eq!(
            written,
            json!({"automatic_update_checks": true, "later_field": [1, 2]})
        );
    }

    #[test]
    fn the_update_switch_leaves_a_damaged_file_alone() {
        let folder = tempfile::tempdir().unwrap();
        let dirs = dirs(folder.path());
        std::fs::create_dir_all(&dirs.config).unwrap();
        for damaged in [
            &b"{not json"[..],
            b"[true]",
            br#"{"automatic_update_checks": "yes"}"#,
        ] {
            std::fs::write(dirs.app_settings(), damaged).unwrap();
            assert!(AppSettings::set_automatic_update_checks(&dirs, true).is_err());
            assert_eq!(std::fs::read(dirs.app_settings()).unwrap(), damaged);
        }
    }

    #[test]
    fn firmware_parsing_rules() {
        assert_eq!(Settings::from_value(&json!({})), Settings::default());
        assert_eq!(
            Settings::from_value(
                &json!({"idle_timeout_s": 120, "orientation": "portrait", "extra": 1})
            ),
            Settings {
                idle_timeout_s: 120,
                orientation: Orientation::Portrait
            }
        );
        assert_eq!(
            Settings::from_value(&json!({"idle_timeout_s": 0})).idle_timeout_s,
            600
        );
        assert_eq!(
            Settings::from_value(&json!({"idle_timeout_s": 86401})).idle_timeout_s,
            600
        );
        assert_eq!(
            Settings::from_value(&json!({"orientation": "sideways"})).orientation,
            Orientation::Landscape
        );
    }

    #[test]
    fn a_virtual_device_saved_before_clock_settings_loads_with_the_default_clock() {
        let folder = tempfile::tempdir().unwrap();
        let dirs = dirs(folder.path());
        std::fs::create_dir_all(dirs.app_settings().parent().unwrap()).unwrap();
        std::fs::write(
            dirs.app_settings(),
            br#"{"virtual_device": {"id": "a1", "name": "Desk", "display": "floating",
                "idle_timeout_s": 120, "brightness": 50}}"#,
        )
        .unwrap();
        let device = AppSettings::load(&dirs).unwrap().virtual_device.unwrap();
        assert_eq!(device.clock, ClockSettings::default());
        assert_eq!(device.idle.idle_timeout_s, 120);
        let written = serde_json::to_value(&device).unwrap();
        assert!(written.get("clock").is_none());
    }

    #[test]
    fn a_new_name_replaces_only_the_name() {
        let folder = tempfile::tempdir().unwrap();
        let dirs = dirs(folder.path());
        std::fs::create_dir_all(dirs.app_settings().parent().unwrap()).unwrap();
        std::fs::write(
            dirs.app_settings(),
            br#"{"virtual_device": {"id": "a1", "name": "Desk", "display": "floating",
                "sleep_after_s": 300, "later_field": true}}"#,
        )
        .unwrap();
        let device = AppSettings::set_virtual_device_name(&dirs, "a1", "Kitchen").unwrap();
        assert_eq!(device.name, "Kitchen");
        assert_eq!(device.idle.sleep_after_s, 300);
        let loaded = AppSettings::load(&dirs).unwrap().virtual_device.unwrap();
        assert_eq!(loaded.name, "Kitchen");
        let written: Value =
            serde_json::from_slice(&std::fs::read(dirs.app_settings()).unwrap()).unwrap();
        assert_eq!(written["virtual_device"]["later_field"], json!(true));
        assert!(AppSettings::set_virtual_device_name(&dirs, "other", "Desk").is_err());
    }

    #[test]
    fn the_clock_writes_its_field_and_keeps_the_others() {
        use crate::deck_idle::clock::{ClockColour, ClockFaceKind, ClockFont};
        let folder = tempfile::tempdir().unwrap();
        let dirs = dirs(folder.path());
        std::fs::create_dir_all(dirs.app_settings().parent().unwrap()).unwrap();
        std::fs::write(
            dirs.app_settings(),
            br#"{"virtual_device": {"id": "a1", "name": "Desk", "display": "floating",
                "sleep_after_s": 300, "later_field": true}}"#,
        )
        .unwrap();
        let mut clock = ClockSettings {
            face: ClockFaceKind::Analogue,
            colour: ClockColour::Green,
            ..ClockSettings::default()
        };
        clock.fonts.analogue = ClockFont::DmSerif;
        let device = AppSettings::set_virtual_device_clock(&dirs, "a1", clock).unwrap();
        assert_eq!(device.clock, clock);
        assert_eq!(device.idle.sleep_after_s, 300);
        let loaded = AppSettings::load(&dirs).unwrap().virtual_device.unwrap();
        assert_eq!(loaded.clock, clock);
        let written: Value =
            serde_json::from_slice(&std::fs::read(dirs.app_settings()).unwrap()).unwrap();
        assert_eq!(written["virtual_device"]["later_field"], json!(true));
        assert_eq!(
            written["virtual_device"]["clock"]["face"],
            json!("analogue")
        );

        // The link's idle write leaves the clock alone.
        AppSettings::set_virtual_device_idle(&dirs, "a1", DeckIdleSettings::default()).unwrap();
        let loaded = AppSettings::load(&dirs).unwrap().virtual_device.unwrap();
        assert_eq!(loaded.clock, clock);

        AppSettings::set_virtual_device_clock(&dirs, "a1", ClockSettings::default()).unwrap();
        let written: Value =
            serde_json::from_slice(&std::fs::read(dirs.app_settings()).unwrap()).unwrap();
        assert!(written["virtual_device"].get("clock").is_none());
        assert!(AppSettings::set_virtual_device_clock(&dirs, "other", clock).is_err());
    }
}
