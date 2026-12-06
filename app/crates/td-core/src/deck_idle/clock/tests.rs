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
    assert_eq!(settings.colour, ClockColour::Blue);
    assert_eq!(settings.font(), ClockFont::Archivo);
    assert!(settings.hour24(GB));
    assert!(!settings.hour24(US));

    let value = serde_json::to_value(settings).unwrap();
    assert!(
        value.get("hour24").is_none(),
        "the locale default isn't saved"
    );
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
    let settings = ClockSettings {
        face: ClockFaceKind::Corner,
        hour24: Some(false),
        show_date: false,
        show_seconds: true,
        colour: ClockColour::Pink,
        fonts: FaceFonts {
            big: ClockFont::Dseg7,
            date: ClockFont::DmSerif,
            analogue: ClockFont::SpaceMono,
            corner: ClockFont::Bebas,
        },
    };
    let value = serde_json::to_value(settings).unwrap();
    assert_eq!(
        value,
        json!({
            "face": "corner", "hour24": false, "show_date": false, "show_seconds": true,
            "colour": "pink",
            "fonts": { "big": "dseg7", "date": "dm-serif", "analogue": "space-mono", "corner": "bebas" },
        })
    );
    assert_eq!(
        serde_json::from_value::<ClockSettings>(value).unwrap(),
        settings
    );
}

#[test]
fn unknown_or_damaged_values_read_as_defaults() {
    let settings: ClockSettings = serde_json::from_value(json!({
        "face": "sundial", "colour": "ultraviolet", "fonts": { "big": "comic-sans" }, "future": 1,
    }))
    .unwrap();
    assert_eq!(settings, ClockSettings::default());
}

#[test]
fn a_font_the_face_does_not_offer_falls_back_to_its_first_font() {
    let settings = ClockSettings {
        face: ClockFaceKind::Analogue,
        fonts: FaceFonts {
            analogue: ClockFont::Dseg7,
            corner: ClockFont::DmSerif,
            ..FaceFonts::default()
        },
        ..ClockSettings::default()
    };
    assert_eq!(settings.font(), ClockFont::Archivo);
    assert_eq!(settings.font_for(ClockFaceKind::Corner), ClockFont::Archivo);
    for &face in ClockFaceKind::ALL {
        assert_eq!(face.fonts()[0], ClockFont::Archivo);
    }
}

#[test]
fn each_face_remembers_its_own_font() {
    let mut settings = ClockSettings::default();
    let mut pick = choice(&settings);
    pick.font = "dseg7".into();
    settings.apply(&pick, GB);
    assert_eq!(settings.font(), ClockFont::Dseg7);

    // Switching face keeps Big digits' DSEG7 and shows Analogue's own font.
    let mut pick = choice(&settings);
    pick.face = "analogue".into();
    settings.apply(&pick, GB);
    assert_eq!(settings.face, ClockFaceKind::Analogue);
    assert_eq!(settings.font(), ClockFont::Archivo);
    assert_eq!(settings.fonts.big, ClockFont::Dseg7);

    let mut pick = choice(&settings);
    pick.font = "dm-serif".into();
    settings.apply(&pick, GB);
    // A font Analogue doesn't offer is ignored.
    let mut pick = choice(&settings);
    pick.font = "bebas".into();
    settings.apply(&pick, GB);
    assert_eq!(settings.font(), ClockFont::DmSerif);

    let mut pick = choice(&settings);
    pick.face = "big".into();
    settings.apply(&pick, GB);
    assert_eq!(settings.font(), ClockFont::Dseg7);
    assert_eq!(settings.fonts.analogue, ClockFont::DmSerif);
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
        colour: ClockColour::Amber,
        ..ClockSettings::default()
    };
    let mut pick = choice(&settings);
    pick.face = "nope".into();
    pick.colour = "nope".into();
    pick.font = "nope".into();
    settings.apply(&pick, GB);
    assert_eq!(settings.face, ClockFaceKind::Big);
    assert_eq!(settings.colour, ClockColour::Amber);
    assert_eq!(settings.font(), ClockFont::Archivo);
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
