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

/// The clock's colour: any RGB colour, saved as `#rrggbb`. The five presets of 2.0's first
/// builds were saved by key ("blue"), and those keys still read as their colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub struct ClockColour(u32);

impl ClockColour {
    pub const BLUE: Self = Self(0x58a8ff);
    pub const GREEN: Self = Self(0x40d890);
    pub const AMBER: Self = Self(0xffb020);
    pub const PINK: Self = Self(0xff7a90);
    pub const WHITE: Self = Self(0xf2f4f7);
    /// The presets in display order, with the keys older settings saved.
    pub const PRESETS: [(&'static str, Self); 5] = [
        ("blue", Self::BLUE),
        ("green", Self::GREEN),
        ("amber", Self::AMBER),
        ("pink", Self::PINK),
        ("white", Self::WHITE),
    ];

    pub const fn from_rgb(rgb: u32) -> Self {
        Self(rgb & 0x00ff_ffff)
    }

    /// `0xRRGGBB`.
    pub fn rgb(self) -> u32 {
        self.0
    }

    pub fn red(self) -> u8 {
        (self.0 >> 16) as u8
    }

    pub fn green(self) -> u8 {
        (self.0 >> 8) as u8
    }

    pub fn blue(self) -> u8 {
        self.0 as u8
    }

    /// Reads a preset key, `#rrggbb`, `rrggbb`, `#rgb` or `rgb`, in any case, with spaces
    /// around it ignored. Anything else is `None`.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if let Some((_, colour)) = Self::PRESETS
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(text))
        {
            return Some(*colour);
        }
        let digits = text.strip_prefix('#').unwrap_or(text);
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let rgb = u32::from_str_radix(digits, 16).ok()?;
        match digits.len() {
            6 => Some(Self(rgb)),
            3 => {
                let (r, g, b) = ((rgb >> 8) & 0xf, (rgb >> 4) & 0xf, rgb & 0xf);
                Some(Self(((r * 0x11) << 16) | ((g * 0x11) << 8) | (b * 0x11)))
            }
            _ => None,
        }
    }

    /// `#rrggbb`, as settings save it.
    pub fn hex(self) -> String {
        format!("#{:06x}", self.0)
    }

    /// `#RRGGBB`, as the Screen tab shows it.
    pub fn hex_upper(self) -> String {
        format!("#{:06X}", self.0)
    }

    pub fn is_preset(self) -> bool {
        Self::PRESETS.iter().any(|(_, colour)| *colour == self)
    }
}

impl Default for ClockColour {
    fn default() -> Self {
        Self::BLUE
    }
}

impl From<String> for ClockColour {
    fn from(text: String) -> Self {
        Self::parse(&text).unwrap_or_default()
    }
}

impl From<ClockColour> for String {
    fn from(value: ClockColour) -> Self {
        value.hex()
    }
}

/// Up to [`RecentColours::MAX`] custom colours, newest first. Presets are never kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "Vec<String>", into = "Vec<String>")]
pub struct RecentColours {
    colours: [ClockColour; RecentColours::MAX],
    len: u8,
}

impl RecentColours {
    pub const MAX: usize = 3;

    pub fn as_slice(&self) -> &[ClockColour] {
        &self.colours[..usize::from(self.len)]
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Puts `colour` first, unless it is a preset. A colour already listed moves to the front,
    /// and the oldest drops off past [`Self::MAX`].
    pub fn keep(&mut self, colour: ClockColour) {
        if colour.is_preset() {
            return;
        }
        let mut next = vec![colour];
        next.extend(self.as_slice().iter().copied().filter(|c| *c != colour));
        *self = next.into_iter().collect();
    }
}

impl FromIterator<ClockColour> for RecentColours {
    fn from_iter<I: IntoIterator<Item = ClockColour>>(colours: I) -> Self {
        let mut recent = Self::default();
        for colour in colours {
            if usize::from(recent.len) == Self::MAX {
                break;
            }
            if colour.is_preset() || recent.as_slice().contains(&colour) {
                continue;
            }
            recent.colours[usize::from(recent.len)] = colour;
            recent.len += 1;
        }
        recent
    }
}

impl From<Vec<String>> for RecentColours {
    fn from(list: Vec<String>) -> Self {
        list.iter()
            .filter_map(|text| ClockColour::parse(text))
            .collect()
    }
}

impl From<RecentColours> for Vec<String> {
    fn from(value: RecentColours) -> Self {
        value.as_slice().iter().map(|c| c.hex()).collect()
    }
}

keyed_enum!(
    /// A bundled SIL OFL font, in the order the Font list shows them. Every face offers all
    /// of them. The first five keys are the ones 2.0's first builds saved.
    ClockFont {
        Archivo => "archivo",
        Inter => "inter",
        Outfit => "outfit",
        Oswald => "oswald",
        Bebas => "bebas",
        BigShoulders => "big-shoulders",
        DmSerif => "dm-serif",
        Fraunces => "fraunces",
        SpaceMono => "space-mono",
        JetBrainsMono => "jetbrains-mono",
        Orbitron => "orbitron",
        Dseg7 => "dseg7",
    }
);

impl ClockFont {
    /// The name the Font list shows.
    pub fn label(self) -> &'static str {
        match self {
            Self::Archivo => "Archivo",
            Self::Inter => "Inter",
            Self::Outfit => "Outfit",
            Self::Oswald => "Oswald",
            Self::Bebas => "Bebas Neue",
            Self::BigShoulders => "Big Shoulders",
            Self::DmSerif => "DM Serif Display",
            Self::Fraunces => "Fraunces",
            Self::SpaceMono => "Space Mono",
            Self::JetBrainsMono => "JetBrains Mono",
            Self::Orbitron => "Orbitron",
            Self::Dseg7 => "DSEG7 Classic",
        }
    }

    /// Whether the font draws only digits and the colon, as a 7-segment display does.
    pub fn digits_only(self) -> bool {
        self == Self::Dseg7
    }

    /// The font for a face's words (weekday, date, AM or PM): this font, or Archivo when it
    /// draws only digits.
    pub fn text_font(self) -> Self {
        if self.digits_only() {
            Self::Archivo
        } else {
            self
        }
    }
}

impl ClockFaceKind {
    /// Whether the face draws digits, so the 12 or 24-hour choice applies.
    pub fn shows_digits(self) -> bool {
        self != Self::Analogue
    }
}

/// The per-face fonts 2.0's first builds saved. Read once, for the shown face, when a
/// settings file has no `font` yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
struct FaceFonts {
    big: ClockFont,
    date: ClockFont,
    analogue: ClockFont,
    corner: ClockFont,
}

impl FaceFonts {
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
#[serde(from = "StoredClock")]
pub struct ClockSettings {
    pub face: ClockFaceKind,
    /// `None` follows the system locale until someone picks 12 or 24-hour.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hour24: Option<bool>,
    pub show_date: bool,
    pub show_seconds: bool,
    pub colour: ClockColour,
    /// The font of every face.
    pub font: ClockFont,
    /// Custom colours picked lately, newest first.
    #[serde(skip_serializing_if = "RecentColours::is_empty")]
    pub recent: RecentColours,
}

/// What a settings file holds, including the per-face fonts older builds wrote.
#[derive(Deserialize)]
#[serde(default)]
struct StoredClock {
    face: ClockFaceKind,
    hour24: Option<bool>,
    show_date: bool,
    show_seconds: bool,
    colour: ClockColour,
    font: Option<ClockFont>,
    fonts: Option<FaceFonts>,
    recent: RecentColours,
}

impl Default for StoredClock {
    fn default() -> Self {
        let clock = ClockSettings::default();
        Self {
            face: clock.face,
            hour24: clock.hour24,
            show_date: clock.show_date,
            show_seconds: clock.show_seconds,
            colour: clock.colour,
            font: None,
            fonts: None,
            recent: clock.recent,
        }
    }
}

impl From<StoredClock> for ClockSettings {
    fn from(stored: StoredClock) -> Self {
        let legacy = stored.fonts.map(|fonts| fonts.get(stored.face));
        Self {
            face: stored.face,
            hour24: stored.hour24,
            show_date: stored.show_date,
            show_seconds: stored.show_seconds,
            colour: stored.colour,
            font: stored.font.or(legacy).unwrap_or_default(),
            recent: stored.recent,
        }
    }
}

impl Default for ClockSettings {
    fn default() -> Self {
        Self {
            face: ClockFaceKind::Big,
            hour24: None,
            show_date: true,
            show_seconds: false,
            colour: ClockColour::BLUE,
            font: ClockFont::Archivo,
            recent: RecentColours::default(),
        }
    }
}

/// What the Screen tab sends back: keys and text as the UI holds them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClockChoice {
    pub face: String,
    pub hour24: bool,
    pub show_date: bool,
    pub show_seconds: bool,
    /// `#RRGGBB`, a preset key, or what someone typed in the hex field.
    pub colour: String,
    pub font: String,
    /// The colour picker closed: keep its colour among the recent ones.
    pub keep_recent: bool,
}

impl ClockSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The font the shown face draws.
    pub fn font(&self) -> ClockFont {
        self.font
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
            colour: self.colour.hex_upper(),
            font: self.font.key().into(),
            keep_recent: false,
        }
    }

    /// Applies a change from the Screen tab. An unknown key or a colour that isn't one keeps
    /// the saved value, so a mistyped hex reverts. The hour setting stays on the locale until
    /// it differs from it.
    pub fn apply(&mut self, choice: &ClockChoice, locale: ClockLocale) {
        if let Some(face) = ClockFaceKind::from_key(&choice.face) {
            self.face = face;
        }
        if let Some(font) = ClockFont::from_key(&choice.font) {
            self.font = font;
        }
        if self.hour24.is_some() || choice.hour24 != locale.hour24 {
            self.hour24 = Some(choice.hour24);
        }
        self.show_date = choice.show_date;
        self.show_seconds = choice.show_seconds;
        if let Some(colour) = ClockColour::parse(&choice.colour) {
            self.colour = colour;
        }
        if choice.keep_recent {
            self.recent.keep(self.colour);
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
