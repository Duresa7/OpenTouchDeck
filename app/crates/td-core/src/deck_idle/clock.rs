//! The Virtual Device's screensaver clock: its saved choices and the text each face shows.
//!
//! Only the Virtual Device draws these faces. The Device Firmware's clock and its payload
//! are unchanged. Unknown or damaged values read as defaults, so an older or newer
//! settings file still loads.

use serde::{Deserialize, Serialize};

use super::ClockTime;

macro_rules! keyed_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident => $key:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
        #[serde(from = "String", into = "&'static str")]
        pub enum $name {
            #[default]
            $($(#[$vmeta])* $variant),+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The stable key stored in settings and passed to the UI.
            pub fn key(self) -> &'static str {
                match self {
                    $(Self::$variant => $key),+
                }
            }

            /// The value with this key, if any.
            pub fn from_key(key: &str) -> Option<Self> {
                match key {
                    $($key => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }

        impl From<String> for $name {
            fn from(key: String) -> Self {
                Self::from_key(&key).unwrap_or_default()
            }
        }

        impl From<$name> for &'static str {
            fn from(value: $name) -> Self {
                value.key()
            }
        }
    };
}

keyed_enum!(
    /// One of the four clock faces. The first is the default.
    ClockFaceKind {
        Big => "big",
        Date => "date",
        Analogue => "analogue",
        Corner => "corner",
    }
);

keyed_enum!(
    /// The accent colour of the clock.
    ClockColour {
        Blue => "blue",
        Green => "green",
        Amber => "amber",
        Pink => "pink",
        White => "white",
    }
);

keyed_enum!(
    /// A bundled SIL OFL font. Each face offers three of them.
    ClockFont {
        Archivo => "archivo",
        Bebas => "bebas",
        Dseg7 => "dseg7",
        DmSerif => "dm-serif",
        SpaceMono => "space-mono",
    }
);

impl ClockFaceKind {
    /// The fonts this face offers. The first is its default.
    pub fn fonts(self) -> [ClockFont; 3] {
        use ClockFont::*;
        match self {
            Self::Big => [Archivo, Bebas, Dseg7],
            Self::Date | Self::Analogue => [Archivo, DmSerif, SpaceMono],
            Self::Corner => [Archivo, Bebas, SpaceMono],
        }
    }

    /// Whether the face draws digits, so the 12 or 24-hour choice applies.
    pub fn shows_digits(self) -> bool {
        self != Self::Analogue
    }
}

/// The font remembered for each face, so switching faces never lands on an invalid font.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FaceFonts {
    pub big: ClockFont,
    pub date: ClockFont,
    pub analogue: ClockFont,
    pub corner: ClockFont,
}

impl FaceFonts {
    fn slot(&mut self, face: ClockFaceKind) -> &mut ClockFont {
        match face {
            ClockFaceKind::Big => &mut self.big,
            ClockFaceKind::Date => &mut self.date,
            ClockFaceKind::Analogue => &mut self.analogue,
            ClockFaceKind::Corner => &mut self.corner,
        }
    }

    fn get(&self, face: ClockFaceKind) -> ClockFont {
        match face {
            ClockFaceKind::Big => self.big,
            ClockFaceKind::Date => self.date,
            ClockFaceKind::Analogue => self.analogue,
            ClockFaceKind::Corner => self.corner,
        }
    }
}

/// The Virtual Device's saved clock choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClockSettings {
    pub face: ClockFaceKind,
    /// `None` follows the system locale until someone picks 12 or 24-hour.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hour24: Option<bool>,
    pub show_date: bool,
    pub show_seconds: bool,
    pub colour: ClockColour,
    pub fonts: FaceFonts,
}

impl Default for ClockSettings {
    fn default() -> Self {
        Self {
            face: ClockFaceKind::Big,
            hour24: None,
            show_date: true,
            show_seconds: false,
            colour: ClockColour::Blue,
            fonts: FaceFonts::default(),
        }
    }
}

/// What the Screen tab sends back: keys as the UI holds them, with the shown font of the shown face.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClockChoice {
    pub face: String,
    pub hour24: bool,
    pub show_date: bool,
    pub show_seconds: bool,
    pub colour: String,
    pub font: String,
}

impl ClockSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The font remembered for `face`, or the face's first font when the saved one doesn't fit it.
    pub fn font_for(&self, face: ClockFaceKind) -> ClockFont {
        let font = self.fonts.get(face);
        if face.fonts().contains(&font) {
            font
        } else {
            face.fonts()[0]
        }
    }

    /// The font of the selected face.
    pub fn font(&self) -> ClockFont {
        self.font_for(self.face)
    }

    pub fn hour24(&self, locale: ClockLocale) -> bool {
        self.hour24.unwrap_or(locale.hour24)
    }

    /// The choices to show in the Screen tab, with the locale's default filled in.
    pub fn choice(&self, locale: ClockLocale) -> ClockChoice {
        ClockChoice {
            face: self.face.key().into(),
            hour24: self.hour24(locale),
            show_date: self.show_date,
            show_seconds: self.show_seconds,
            colour: self.colour.key().into(),
            font: self.font().key().into(),
        }
    }

    /// Applies a change from the Screen tab. A face change keeps each face's remembered font,
    /// so the font sent with it is ignored. An unknown key or a font the face doesn't offer
    /// keeps the saved value. The hour setting stays on the locale until it differs from it.
    pub fn apply(&mut self, choice: &ClockChoice, locale: ClockLocale) {
        let face = ClockFaceKind::from_key(&choice.face).unwrap_or(self.face);
        if face == self.face
            && let Some(font) = ClockFont::from_key(&choice.font)
            && face.fonts().contains(&font)
        {
            *self.fonts.slot(face) = font;
        }
        self.face = face;
        if self.hour24.is_some() || choice.hour24 != locale.hour24 {
            self.hour24 = Some(choice.hour24);
        }
        self.show_date = choice.show_date;
        self.show_seconds = choice.show_seconds;
        if let Some(colour) = ClockColour::from_key(&choice.colour) {
            self.colour = colour;
        }
    }

    /// The text the selected face shows at `time`. Before the first clock sync the time
    /// reads `--:--` and the date is empty.
    pub fn text(&self, time: Option<ClockTime>, locale: ClockLocale) -> ClockText {
        let Some(time) = time else {
            return ClockText {
                time: "--:--".into(),
                ..ClockText::default()
            };
        };
        let hour24 = self.hour24(locale);
        let (hour, meridiem) = if hour24 {
            (format!("{:02}", time.hour), "")
        } else {
            let hour = match time.hour % 12 {
                0 => 12,
                hour => hour,
            };
            (hour.to_string(), if time.hour < 12 { "AM" } else { "PM" })
        };
        let weekday = WEEKDAYS[usize::from(time.weekday % 7)];
        let month = MONTHS[usize::from(time.month.clamp(1, 12) - 1)];
        let (date, date_year) = if locale.month_first {
            (
                format!("{month} {}", time.day),
                format!("{month} {}, {}", time.day, time.year),
            )
        } else {
            (
                format!("{} {month}", time.day),
                format!("{} {month} {}", time.day, time.year),
            )
        };
        ClockText {
            set: true,
            time: format!("{hour}:{:02}", time.minute),
            seconds: format!("{:02}", time.second),
            meridiem: meridiem.into(),
            weekday: weekday.into(),
            weekday_short: weekday[..3].into(),
            day: time.day.to_string(),
            date,
            date_year,
            hour: time.hour,
            minute: time.minute,
            second: time.second,
        }
    }
}

const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Everything a face draws, already formatted for the locale and the 12 or 24-hour choice.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClockText {
    /// False until the first clock sync.
    pub set: bool,
    /// "13:05" or "1:05", without seconds or meridiem.
    pub time: String,
    /// "07".
    pub seconds: String,
    /// "AM", "PM" or empty in 24-hour time.
    pub meridiem: String,
    /// "Sunday".
    pub weekday: String,
    /// "Sun".
    pub weekday_short: String,
    /// Day of the month, "6".
    pub day: String,
    /// "6 December", or "December 6" where the month comes first.
    pub date: String,
    /// "6 December 2026", or "December 6, 2026".
    pub date_year: String,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// The clock conventions of the system locale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockLocale {
    /// Whether the locale writes the time in 24-hour form by default.
    pub hour24: bool,
    /// Whether the locale writes the month before the day ("December 6").
    pub month_first: bool,
}

impl Default for ClockLocale {
    fn default() -> Self {
        Self {
            hour24: true,
            month_first: false,
        }
    }
}

/// Regions whose everyday clock is 12-hour.
const TWELVE_HOUR_REGIONS: &[&str] = &[
    "US", "CA", "AU", "NZ", "IN", "PH", "PK", "BD", "EG", "SA", "JO", "PR", "GU", "AS", "VI", "MP",
    "UM",
];
/// Regions that write the month before the day.
const MONTH_FIRST_REGIONS: &[&str] = &["US", "PH", "PR", "GU", "AS", "VI", "MP", "UM", "FM", "MH"];

impl ClockLocale {
    /// Reads a BCP 47 or POSIX locale name such as `en-US`, `en_GB.UTF-8` or `de`.
    /// A locale without a known region uses 24-hour time and day-first dates.
    pub fn from_tag(tag: &str) -> Self {
        let tag = tag.split(['.', '@']).next().unwrap_or_default();
        let region = tag
            .split(['-', '_'])
            .skip(1)
            .find(|part| part.len() == 2 && part.chars().all(|c| c.is_ascii_alphabetic()))
            .map(|part| part.to_ascii_uppercase());
        let Some(region) = region else {
            return Self::default();
        };
        Self {
            hour24: !TWELVE_HOUR_REGIONS.contains(&region.as_str()),
            month_first: MONTH_FIRST_REGIONS.contains(&region.as_str()),
        }
    }
}

/// Splits seconds since 1970 in local time into a civil date and time.
pub(super) fn local_time(local_s: i64) -> ClockTime {
    let days = local_s.div_euclid(86_400);
    let second_of_day = local_s.rem_euclid(86_400);
    // Howard Hinnant's days_from_civil, inverted.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    ClockTime {
        hour: (second_of_day / 3_600) as u8,
        minute: (second_of_day / 60 % 60) as u8,
        second: (second_of_day % 60) as u8,
        // 1970-01-01 was a Thursday.
        weekday: (days + 4).rem_euclid(7) as u8,
        day: day as u8,
        month: month as u8,
        year: i32::try_from(year).unwrap_or(i32::MAX),
    }
}

#[cfg(test)]
mod tests;
