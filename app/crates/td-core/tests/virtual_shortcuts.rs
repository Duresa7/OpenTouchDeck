use td_core::settings::{Shortcut, ShortcutError};

#[test]
fn the_default_and_recorded_shortcuts_format_and_map_to_win32() {
    for (key, ctrl, alt, shift, meta, label, vk, flags) in [
        (
            "d",
            true,
            true,
            true,
            false,
            "Ctrl+Alt+Shift+D",
            0x44,
            0x4007,
        ),
        ("7", false, false, false, true, "Win+7", 0x37, 0x4008),
        (" ", true, false, false, false, "Ctrl+Space", 0x20, 0x4002),
        (
            "\u{f701}", false, true, false, false, "Alt+Down", 0x28, 0x4001,
        ),
        (
            "\u{f70f}", true, false, false, false, "Ctrl+F12", 0x7b, 0x4002,
        ),
        ("\u{f710}", false, false, false, false, "F13", 0x7c, 0x4000),
        (
            "\u{f71b}",
            false,
            false,
            true,
            false,
            "Shift+F24",
            0x87,
            0x4004,
        ),
    ] {
        let shortcut = Shortcut::from_key_event(key, ctrl, alt, shift, meta).unwrap();
        assert_eq!(shortcut.to_string(), label);
        assert_eq!(shortcut.win32_parts(), (vk, flags));
        let encoded = serde_json::to_string(&shortcut).unwrap();
        assert_eq!(
            serde_json::from_str::<Shortcut>(&encoded).unwrap(),
            shortcut
        );
    }
    assert_eq!(Shortcut::default().to_string(), "Ctrl+Alt+Shift+D");
}

#[test]
fn shifted_text_records_the_key_selected_by_the_keyboard_layout() {
    for (text, vk, label) in [("!", b'1', "Ctrl+Shift+1"), ("&", b'7', "Ctrl+Shift+7")] {
        let shortcut =
            Shortcut::from_key_event_with_layout(text, true, false, true, false, |key| {
                assert_eq!(Some(key), text.chars().next());
                Some(vk)
            })
            .unwrap();
        assert_eq!(shortcut.to_string(), label);
        assert_eq!(shortcut.win32_parts(), (u32::from(vk), 0x4006));
        let stored = serde_json::to_string(&shortcut).unwrap();
        assert_eq!(serde_json::from_str::<Shortcut>(&stored).unwrap(), shortcut);
    }
}

#[test]
fn ordinary_keys_need_a_global_modifier_and_modifier_presses_are_refused() {
    for (key, shift) in [("A", false), ("A", true), ("\u{f70f}", true)] {
        let error = Shortcut::from_key_event(key, false, false, shift, false).unwrap_err();
        assert_eq!(error, ShortcutError::MissingModifier);
        assert_eq!(error.to_string(), "Add Ctrl, Alt or Win");
    }
    for key in ["", "ab", "\u{11}", "\u{1b}", "é", "\u{f71c}"] {
        assert_eq!(
            Shortcut::from_key_event(key, true, false, false, false),
            Err(ShortcutError::UnsupportedKey)
        );
    }
    assert!(serde_json::from_str::<Shortcut>(r#"{"key":"A","shift":true}"#).is_err());
}
