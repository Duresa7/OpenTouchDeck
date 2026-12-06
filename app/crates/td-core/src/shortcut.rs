use serde::{Deserialize, Serialize};
use std::fmt;

/// A validated global shortcut for showing or hiding the Virtual Device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "StoredShortcut", into = "StoredShortcut")]
pub struct Shortcut {
    key: char,
    ctrl: bool,
    alt: bool,
    shift: bool,
    meta: bool,
}

/// Why a recorded shortcut was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ShortcutError {
    #[error("Add Ctrl, Alt or Win")]
    MissingModifier,
    #[error("Choose a supported key")]
    UnsupportedKey,
}

// Slint represents named keys as a single character in KeyEvent.text. The key names in
// settings are readable strings. Win32 uses contiguous virtual keys for F1 through F24.
const SLINT_F1: u32 = 0xf704;
const SLINT_F13: u32 = SLINT_F1 + 12;
const SLINT_F24: u32 = SLINT_F1 + 23;
const VK_F1: u32 = 0x70;
const NAMED_KEYS: &[(char, &str, u8)] = &[
    ('\u{8}', "Backspace", 0x08),
    ('\t', "Tab", 0x09),
    ('\n', "Enter", 0x0d),
    (' ', "Space", 0x20),
    ('\u{f72c}', "Page Up", 0x21),
    ('\u{f72d}', "Page Down", 0x22),
    ('\u{f72b}', "End", 0x23),
    ('\u{f729}', "Home", 0x24),
    ('\u{f702}', "Left", 0x25),
    ('\u{f700}', "Up", 0x26),
    ('\u{f703}', "Right", 0x27),
    ('\u{f701}', "Down", 0x28),
    ('\u{f727}', "Insert", 0x2d),
    ('\u{7f}', "Delete", 0x2e),
];

impl Default for Shortcut {
    fn default() -> Self {
        Self {
            key: 'D',
            ctrl: true,
            alt: true,
            shift: true,
            meta: false,
        }
    }
}

impl Shortcut {
    /// Parses the text and modifiers from a Slint key event. Esc is reserved for cancelling.
    pub fn from_key_event(
        text: &str,
        ctrl: bool,
        alt: bool,
        shift: bool,
        meta: bool,
    ) -> Result<Self, ShortcutError> {
        Self::from_key_event_with_layout(text, ctrl, alt, shift, meta, |key| {
            key.is_ascii_alphanumeric()
                .then(|| key.to_ascii_uppercase())
                .and_then(|key| u8::try_from(key).ok())
        })
    }

    /// Resolves printable key text through the active keyboard layout.
    /// The lookup returns the Windows virtual key for a supported letter or number.
    ///
    /// # Errors
    /// Refuses unsupported keys and combinations without the required global modifier.
    pub fn from_key_event_with_layout(
        text: &str,
        ctrl: bool,
        alt: bool,
        shift: bool,
        meta: bool,
        virtual_key: impl FnOnce(char) -> Option<u8>,
    ) -> Result<Self, ShortcutError> {
        let mut chars = text.chars();
        let key = chars.next().ok_or(ShortcutError::UnsupportedKey)?;
        if chars.next().is_some() {
            return Err(ShortcutError::UnsupportedKey);
        }
        let code = u32::from(key);
        let key = if (SLINT_F1..=SLINT_F24).contains(&code)
            || NAMED_KEYS.iter().any(|entry| entry.0 == key)
        {
            key
        } else {
            virtual_key(key)
                .map(char::from)
                .filter(|key| key.is_ascii_uppercase() || key.is_ascii_digit())
                .ok_or(ShortcutError::UnsupportedKey)?
        };
        if !(ctrl || alt || meta || (SLINT_F13..=SLINT_F24).contains(&code)) {
            return Err(ShortcutError::MissingModifier);
        }
        Ok(Self {
            key,
            ctrl,
            alt,
            shift,
            meta,
        })
    }

    /// Returns the Windows virtual key and modifier flags, including MOD_NOREPEAT.
    pub fn win32_parts(self) -> (u32, u32) {
        const MOD_ALT: u32 = 0x0001;
        const MOD_CONTROL: u32 = 0x0002;
        const MOD_SHIFT: u32 = 0x0004;
        const MOD_WIN: u32 = 0x0008;
        const MOD_NOREPEAT: u32 = 0x4000;
        let modifiers = MOD_NOREPEAT
            | (u32::from(self.alt) * MOD_ALT)
            | (u32::from(self.ctrl) * MOD_CONTROL)
            | (u32::from(self.shift) * MOD_SHIFT)
            | (u32::from(self.meta) * MOD_WIN);
        let code = u32::from(self.key);
        let vk = if (SLINT_F1..=SLINT_F24).contains(&code) {
            VK_F1 + (code - SLINT_F1)
        } else {
            NAMED_KEYS
                .iter()
                .find(|entry| entry.0 == self.key)
                .map_or(code, |entry| u32::from(entry.2))
        };
        (vk, modifiers)
    }

    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    fn key_name(self) -> String {
        let code = u32::from(self.key);
        if (SLINT_F1..=SLINT_F24).contains(&code) {
            format!("F{}", code - SLINT_F1 + 1)
        } else {
            NAMED_KEYS
                .iter()
                .find(|entry| entry.0 == self.key)
                .map_or_else(|| self.key.to_string(), |entry| entry.1.into())
        }
    }
}

impl fmt::Display for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (enabled, label) in [
            (self.ctrl, "Ctrl+"),
            (self.alt, "Alt+"),
            (self.shift, "Shift+"),
            (self.meta, "Win+"),
        ] {
            if enabled {
                f.write_str(label)?;
            }
        }
        f.write_str(&self.key_name())
    }
}

#[derive(Serialize, Deserialize)]
struct StoredShortcut {
    key: String,
    #[serde(default)]
    ctrl: bool,
    #[serde(default)]
    alt: bool,
    #[serde(default)]
    shift: bool,
    #[serde(default)]
    meta: bool,
}

impl TryFrom<StoredShortcut> for Shortcut {
    type Error = ShortcutError;

    fn try_from(saved: StoredShortcut) -> Result<Self, Self::Error> {
        let function = saved
            .key
            .strip_prefix('F')
            .and_then(|number| number.parse::<u32>().ok())
            .filter(|number| (1..=24).contains(number))
            .and_then(|number| char::from_u32(SLINT_F1 + number - 1));
        let named = NAMED_KEYS
            .iter()
            .find(|entry| entry.1 == saved.key)
            .map(|entry| entry.0);
        let mut buffer = [0; 4];
        let text = function
            .or(named)
            .map_or(saved.key.as_str(), |key| key.encode_utf8(&mut buffer));
        Self::from_key_event(text, saved.ctrl, saved.alt, saved.shift, saved.meta)
    }
}

impl From<Shortcut> for StoredShortcut {
    fn from(shortcut: Shortcut) -> Self {
        Self {
            key: shortcut.key_name(),
            ctrl: shortcut.ctrl,
            alt: shortcut.alt,
            shift: shortcut.shift,
            meta: shortcut.meta,
        }
    }
}
