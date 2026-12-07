use super::*;
use serde_json::json;

const GB: ClockLocale = ClockLocale {
    hour24: true,
    month_first: false,
};
const US: ClockLocale = ClockLocale {
    hour24: false,
    month_first: true,
};

fn choice(settings: &ClockSettings) -> ClockChoice {
    settings.choice(GB)
}

#[test]
fn defaults_follow_the_locale_and_round_trip_as_an_empty_object_of_defaults() {
    let settings = ClockSettings::default();
    assert_eq!(settings.face, ClockFaceKind::Big);
    assert!(settings.show_date && !settings.show_seconds);
    assert_eq!(settings.colour, ClockColour::BLUE);
    assert_eq!(settings.font(), ClockFont::Archivo);
    assert!(settings.recent.is_empty());
    assert!(settings.hour24(GB));
    assert!(!settings.hour24(US));

    let value = serde_json::to_value(settings).unwrap();
    assert!(
        value.get("hour24").is_none(),
        "the locale default isn't saved"
    );
    assert!(value.get("recent").is_none(), "no recent colours yet");
    assert_eq!(
        serde_json::from_value::<ClockSettings>(value).unwrap(),
        settings
    );
    assert_eq!(
        serde_json::from_value::<ClockSettings>(json!({})).unwrap(),
        settings
    );
}

#[test]
fn saved_choices_round_trip() {
    let mut settings = ClockSettings {
        face: ClockFaceKind::Corner,
        hour24: Some(false),
        show_date: false,
        show_seconds: true,
        colour: ClockColour::from_rgb(0xb388ff),
        font: ClockFont::Orbitron,
        recent: RecentColours::default(),
    };
    settings.recent.keep(ClockColour::from_rgb(0x123456));
    settings.recent.keep(ClockColour::from_rgb(0xb388ff));
    let value = serde_json::to_value(settings).unwrap();
    assert_eq!(
        value,
        json!({
            "face": "corner", "hour24": false, "show_date": false, "show_seconds": true,
            "colour": "#b388ff", "font": "orbitron", "recent": ["#b388ff", "#123456"],
        })
    );
    assert_eq!(
        serde_json::from_value::<ClockSettings>(value).unwrap(),
        settings
    );
}

#[test]
fn settings_from_the_first_builds_still_load() {
    // Preset colour keys and per-face fonts: the shown face's font becomes the font.
    let settings: ClockSettings = serde_json::from_value(json!({
        "face": "corner", "colour": "pink",
        "fonts": { "big": "dseg7", "date": "dm-serif", "analogue": "space-mono", "corner": "bebas" },
    }))
    .unwrap();
    assert_eq!(settings.colour, ClockColour::PINK);
    assert_eq!(settings.font(), ClockFont::Bebas);
    for (key, colour) in ClockColour::PRESETS {
        let loaded: ClockSettings = serde_json::from_value(json!({ "colour": key })).unwrap();
        assert_eq!(loaded.colour, colour, "{key}");
    }
    for key in ["archivo", "bebas", "dseg7", "dm-serif", "space-mono"] {
        let loaded: ClockSettings = serde_json::from_value(json!({ "font": key })).unwrap();
        assert_eq!(loaded.font().key(), key);
    }
    // A saved `font` wins over the old per-face list.
    let settings: ClockSettings = serde_json::from_value(json!({
        "font": "inter", "fonts": { "big": "dseg7" },
    }))
    .unwrap();
    assert_eq!(settings.font(), ClockFont::Inter);
}

#[test]
fn every_font_key_round_trips() {
    assert_eq!(ClockFont::ALL.len(), 12);
    for &font in ClockFont::ALL {
        assert_eq!(ClockFont::from_key(font.key()), Some(font));
        let value = serde_json::to_value(font).unwrap();
        assert_eq!(serde_json::from_value::<ClockFont>(value).unwrap(), font);
        let mut settings = ClockSettings::default();
        let mut pick = choice(&settings);
        pick.font = font.key().into();
        settings.apply(&pick, GB);
        assert_eq!(settings.font(), font);
        assert_eq!(choice(&settings).font, font.key());
    }
}

#[test]
fn only_dseg7_hands_its_words_to_archivo() {
    for &font in ClockFont::ALL {
        let expected = if font == ClockFont::Dseg7 {
            ClockFont::Archivo
        } else {
            font
        };
        assert_eq!(font.text_font(), expected, "{}", font.label());
    }
}

#[test]
fn unknown_or_damaged_values_read_as_defaults() {
    let settings: ClockSettings = serde_json::from_value(json!({
        "face": "sundial", "colour": "ultraviolet", "font": "comic-sans",
        "recent": ["#12345", "nope", "#58a8ff"], "future": 1,
    }))
    .unwrap();
    assert_eq!(settings, ClockSettings::default());
}

#[test]
fn hex_colours_parse_in_every_written_form() {
    let teal = ClockColour::from_rgb(0x11aacc);
    for text in ["#11aacc", "11AACC", " #11AaCc ", "#1ac", "1AC"] {
        assert_eq!(ClockColour::parse(text), Some(teal), "{text:?}");
    }
    for text in [
        "", "#", "#12", "#12345", "#1234567", "#ggg000", "+1aacc", "blue!",
    ] {
        assert_eq!(ClockColour::parse(text), None, "{text:?}");
    }
    assert_eq!(ClockColour::parse("Amber"), Some(ClockColour::AMBER));
    assert_eq!(teal.hex(), "#11aacc");
    assert_eq!(teal.hex_upper(), "#11AACC");
    assert_eq!((teal.red(), teal.green(), teal.blue()), (0x11, 0xaa, 0xcc));
}

#[test]
fn a_typed_hex_commits_and_a_bad_one_reverts() {
    let mut settings = ClockSettings::default();
    let mut pick = choice(&settings);
    pick.colour = "b38".into();
    settings.apply(&pick, GB);
    assert_eq!(settings.colour, ClockColour::from_rgb(0xbb3388));
    assert_eq!(choice(&settings).colour, "#BB3388");

    let mut pick = choice(&settings);
    pick.colour = "#zz0000".into();
    settings.apply(&pick, GB);
    assert_eq!(settings.colour, ClockColour::from_rgb(0xbb3388));
}

#[test]
fn recent_colours_keep_the_last_three_custom_ones() {
    let mut settings = ClockSettings::default();
    let pick_and_close = |settings: &mut ClockSettings, colour: &str| {
        let mut pick = choice(settings);
        pick.colour = colour.into();
        settings.apply(&pick, GB);
        pick.keep_recent = true;
        settings.apply(&pick, GB);
    };
    pick_and_close(&mut settings, "#111111");
    // Picking without closing the picker keeps nothing.
    let mut pick = choice(&settings);
    pick.colour = "#999999".into();
    settings.apply(&pick, GB);
    pick_and_close(&mut settings, "#222222");
    pick_and_close(&mut settings, "#58A8FF");
    pick_and_close(&mut settings, "#333333");
    pick_and_close(&mut settings, "#111111");
    pick_and_close(&mut settings, "#444444");
    let hex: Vec<_> = settings.recent.as_slice().iter().map(|c| c.hex()).collect();
    assert_eq!(hex, ["#444444", "#111111", "#333333"]);
}

#[test]
fn the_hour_setting_follows_the_locale_until_it_is_changed() {
    let mut settings = ClockSettings::default();
    let mut pick = settings.choice(US);
    pick.show_seconds = true;
    settings.apply(&pick, US);
    assert_eq!(settings.hour24, None);

    let mut pick = settings.choice(US);
    pick.hour24 = true;
    settings.apply(&pick, US);
    assert_eq!(settings.hour24, Some(true));
    let pick = settings.choice(US);
    settings.apply(&pick, US);
    assert_eq!(settings.hour24, Some(true));
}

#[test]
fn unknown_keys_from_the_ui_keep_the_saved_value() {
    let mut settings = ClockSettings {
        colour: ClockColour::AMBER,
        font: ClockFont::Oswald,
        ..ClockSettings::default()
    };
    let mut pick = choice(&settings);
    pick.face = "nope".into();
    pick.colour = "nope".into();
    pick.font = "nope".into();
    settings.apply(&pick, GB);
    assert_eq!(settings.face, ClockFaceKind::Big);
    assert_eq!(settings.colour, ClockColour::AMBER);
    assert_eq!(settings.font(), ClockFont::Oswald);
}

#[test]
fn switching_face_keeps_the_font() {
    let mut settings = ClockSettings::default();
    let mut pick = choice(&settings);
    pick.font = "dseg7".into();
    settings.apply(&pick, GB);
    let mut pick = choice(&settings);
    pick.face = "analogue".into();
    settings.apply(&pick, GB);
    assert_eq!(settings.face, ClockFaceKind::Analogue);
    assert_eq!(settings.font(), ClockFont::Dseg7);
}

fn at(local_s: i64) -> ClockTime {
    local_time(local_s)
}

#[test]
fn civil_dates_cover_the_epoch_leap_days_and_negative_time() {
    assert_eq!(
        at(0),
        ClockTime {
            hour: 0,
            minute: 0,
            second: 0,
            weekday: 4,
            day: 1,
            month: 1,
            year: 1970
        }
    );
    assert_eq!(
        at(-1),
        ClockTime {
            hour: 23,
            minute: 59,
            second: 59,
            weekday: 3,
            day: 31,
            month: 12,
            year: 1969
        }
    );
    // 2024-02-29 12:34:56, a Thursday.
    assert_eq!(
        at(1_709_210_096),
        ClockTime {
            hour: 12,
            minute: 34,
            second: 56,
            weekday: 4,
            day: 29,
            month: 2,
            year: 2024
        }
    );
    // 2026-12-06 13:05:07, a Sunday.
    assert_eq!(
        at(1_796_562_307),
        ClockTime {
            hour: 13,
            minute: 5,
            second: 7,
            weekday: 0,
            day: 6,
            month: 12,
            year: 2026
        }
    );
}

#[test]
fn text_follows_the_hour_choice_and_the_locale_date_order() {
    let time = ClockTime {
        hour: 13,
        minute: 5,
        second: 7,
        weekday: 0,
        day: 6,
        month: 12,
        year: 2026,
    };
    let settings = ClockSettings::default();
    let gb = settings.text(Some(time), GB);
    assert_eq!(
        gb,
        ClockText {
            set: true,
            time: "13:05".into(),
            seconds: "07".into(),
            meridiem: String::new(),
            weekday: "Sunday".into(),
            weekday_short: "Sun".into(),
            day: "6".into(),
            date: "6 December".into(),
            date_year: "6 December 2026".into(),
            hour: 13,
            minute: 5,
            second: 7,
        }
    );
    let us = settings.text(Some(time), US);
    assert_eq!((us.time.as_str(), us.meridiem.as_str()), ("1:05", "PM"));
    assert_eq!(
        (us.date.as_str(), us.date_year.as_str()),
        ("December 6", "December 6, 2026")
    );

    let midnight = ClockTime { hour: 0, ..time };
    assert_eq!(settings.text(Some(midnight), US).time, "12:05");
    assert_eq!(settings.text(Some(midnight), US).meridiem, "AM");
    assert_eq!(settings.text(Some(midnight), GB).time, "00:05");
    let unset = settings.text(None, GB);
    assert_eq!(
        (unset.set, unset.time.as_str(), unset.date.as_str()),
        (false, "--:--", "")
    );
}

#[test]
fn locale_tags_pick_the_hour_and_date_conventions() {
    assert_eq!(ClockLocale::from_tag("en-US"), US);
    assert_eq!(ClockLocale::from_tag("en_US.UTF-8"), US);
    assert_eq!(ClockLocale::from_tag("en-GB"), GB);
    assert_eq!(ClockLocale::from_tag("de"), GB);
    assert_eq!(ClockLocale::from_tag("zh-Hant-TW"), GB);
    assert_eq!(ClockLocale::from_tag("C"), GB);
    assert_eq!(
        ClockLocale::from_tag("en-AU"),
        ClockLocale {
            hour24: false,
            month_first: false
        }
    );
}
