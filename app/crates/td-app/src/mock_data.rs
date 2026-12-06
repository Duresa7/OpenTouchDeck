//! `--mock-data worst|empty|one|many`: dev-only data sets for stress-testing the window. They
//! enter where real data does (the mock Device's hello and stored Layout, the Icon pack list, a
//! pack import and the Virtual Device's settings), so every screen reads them as it would read
//! a real Device. Only builds with the `mock` feature have them.
//!
//! - `worst`: six Devices whose names are each at a different edge (the 48-byte limit, emoji
//!   first, Arabic, Thai, Vietnamese, two letters), a Layout whose name, Page titles and Tile
//!   labels sit at their limits, packs with 7,447, 1 and 0 icons and no optional fields, an
//!   imported pack whose name is at its 80-character limit, and a hidden Virtual Device with
//!   a long name and a custom-colour DSEG7 date clock.
//! - `empty`: no Devices and no Icon packs.
//! - `one`: one Device and one pack with one icon.
//! - `many`: twelve Devices and 44 Icon packs.
use td_core::deck_idle::clock::{ClockColour, ClockFaceKind, ClockFont, ClockSettings};
use td_host::packs::{Curated, PackAuthor, PackLicense};

/// Which data set `--mock-data` asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MockData {
    Worst,
    Empty,
    One,
    Many,
}

impl std::str::FromStr for MockData {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        match text {
            "worst" => Ok(Self::Worst),
            "empty" => Ok(Self::Empty),
            "one" => Ok(Self::One),
            "many" => Ok(Self::Many),
            _ => Err(format!(
                "unknown mock data {text:?}; use worst, empty, one or many"
            )),
        }
    }
}

/// Each real limit at its edge: Device names are at most 48 UTF-8 bytes (`devices::name`).
const WORST_NAMES: [&str; 6] = [
    "Aleksandra Wiśniewska-Kowalczyk's studio (left)",
    "🎛️ Stream deck",
    "لوحة الاستوديو",
    "แผงควบคุมสตูดิโอ",
    "Bàn điều khiển phòng thu",
    "Jo",
];

/// A Virtual Device name, also at most 48 bytes.
pub const WORST_VIRTUAL_NAME: &str = "Konstantin Oberhauser-Wettstein's Virtual Deck";

impl MockData {
    /// The mock kinds to plug in when `--mock` doesn't name them.
    pub fn kinds(self) -> Vec<String> {
        let count = match self {
            Self::Empty => 0,
            Self::One => 1,
            Self::Many => 12,
            Self::Worst => WORST_NAMES.len(),
        };
        vec!["device".into(); count]
    }

    /// The name the `n`th Device (0-based) reports, if this set renames it.
    pub fn device_name(self, n: usize) -> Option<String> {
        match self {
            Self::Worst => Some(WORST_NAMES[n % WORST_NAMES.len()].into()),
            Self::Many => Some(format!("Studio deck {}", n + 1)),
            Self::Empty | Self::One => None,
        }
    }

    /// The landscape Layout the Devices store, if this set gives them one.
    pub fn layout(self) -> Option<Vec<u8>> {
        (self == Self::Worst).then(worst_layout)
    }

    /// The curated Icon pack list, in place of the bundled one.
    pub fn curated(self) -> Vec<Curated> {
        match self {
            Self::Empty => Vec::new(),
            Self::One => vec![pack("flag", "Flag Icons", 1, true)],
            Self::Many => MANY_PACKS
                .iter()
                .enumerate()
                .map(|(n, (prefix, name))| pack(prefix, name, 120 + 97 * n as u32, n % 3 != 0))
                .collect(),
            Self::Worst => vec![
                // The largest real Iconify set, with no licence or author link.
                pack("mdi", "Material Design Icons", 7447, false),
                pack("flag", "Flag Icons", 1, true),
                pack("ph", "Phosphor", 0, true),
            ],
        }
    }

    /// Iconify JSON files to import, as someone importing their own packs would.
    pub fn imports(self) -> Vec<Vec<u8>> {
        match self {
            Self::Worst => vec![
                iconify("studio-kit", WORST_PACK_NAME, ""),
                iconify("studio-ar", "أيقونات الاستوديو", "نور الهدى عبد الرحمن"),
            ],
            _ => Vec::new(),
        }
    }

    /// The Virtual Device to add hidden, with its name and clock.
    pub fn virtual_device(self) -> Option<(&'static str, ClockSettings)> {
        (self == Self::Worst).then(|| {
            let mut clock = ClockSettings {
                face: ClockFaceKind::Date,
                show_date: true,
                show_seconds: true,
                colour: ClockColour::from_rgb(0x7b2ff7),
                font: ClockFont::Dseg7,
                ..ClockSettings::default()
            };
            for rgb in [0x00c2a8, 0xe4572e, 0x7b2ff7] {
                clock.recent.keep(ClockColour::from_rgb(rgb));
            }
            (WORST_VIRTUAL_NAME, clock)
        })
    }
}

/// An imported pack's name is cut at 80 characters (`td_host::packs`); this one is 80.
const WORST_PACK_NAME: &str =
    "Wiśniewska-Kowalczyk Studio Broadcast Kit: mixers, cameras, lighting, stage cues";

fn pack(prefix: &str, name: &str, icons: u32, links: bool) -> Curated {
    let link = |url: &str| links.then(|| format!("https://example.com/{prefix}/{url}"));
    Curated {
        prefix: prefix.into(),
        name: name.into(),
        package: format!("@iconify-json/{prefix}"),
        version: "1.2.0".into(),
        tarball: format!("https://registry.npmjs.org/@iconify-json/{prefix}/-/{prefix}-1.2.0.tgz"),
        integrity: "sha512-mock".into(),
        unpacked_size: 2_400 * u64::from(icons) + 18_000,
        icons,
        license: PackLicense {
            title: if links { "MIT" } else { "Apache 2.0" }.into(),
            spdx: links.then(|| "MIT".into()),
            url: link("LICENSE"),
        },
        author: PackAuthor {
            name: if links {
                "Christopher Alexander Montgomery III".into()
            } else {
                "Pictogrammers".into()
            },
            url: link(""),
        },
        attribution: !links,
        brands: false,
        palette: false,
        samples: vec!["home".into(), "account".into(), "cog".into()],
    }
}

fn iconify(prefix: &str, name: &str, author: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "prefix": prefix,
        "info": { "name": name, "author": { "name": author } },
        "width": 24,
        "height": 24,
        "icons": { "mic": { "body": "<path fill=\"currentColor\" d=\"M12 2a3 3 0 0 1 3 3v6a3 3 0 0 1-6 0V5a3 3 0 0 1 3-3z\"/>" } },
    }))
    .expect("an Iconify JSON value")
}

/// Layout names and Page titles allow 24 characters, Tile labels 16 (`td_core::layout`).
const WORST_LAYOUT_NAME: &str = "Aleksandra's stream desk";
const WORST_TITLES: [&str; 3] = [
    "Wiśniewska-Kowalczyk mix",
    "إعدادات البث المباشر",
    "หน้าควบคุมการสตรีมสด",
];
const WORST_LABELS: [&str; 6] = [
    "Benachrichtigung",
    "🎛️ Mixer scene 2",
    "مستوى الصوت",
    "ปิดเสียงไมค์",
    "Tắt tiếng micrô",
    "J",
];

fn worst_layout() -> Vec<u8> {
    let mut layout: serde_json::Value =
        serde_json::from_str(include_str!("../../../../schema/examples/builtin.json"))
            .expect("builtin.json");
    layout["name"] = WORST_LAYOUT_NAME.into();
    let pages = layout["pages"].as_array_mut().expect("pages");
    // A third Page, so the Page list holds every script.
    let mut third = pages[1].clone();
    third["id"] = "live".into();
    for tile in third["tiles"].as_array_mut().expect("tiles") {
        let id = tile["id"].as_str().expect("an id").to_owned();
        tile["id"] = format!("l_{id}").into();
    }
    pages.push(third);
    for (page, title) in pages.iter_mut().zip(WORST_TITLES) {
        page["title"] = title.into();
    }
    let tiles = pages[0]["tiles"].as_array_mut().expect("tiles");
    for (tile, label) in tiles.iter_mut().zip(WORST_LABELS) {
        tile["label"] = label.into();
    }
    serde_json::to_vec(&layout).expect("a Layout")
}

/// Real Iconify set names, for a list long enough to need "Show all".
const MANY_PACKS: [(&str, &str); 44] = [
    ("mdi", "Material Design Icons"),
    ("material-symbols", "Material Symbols"),
    ("fluent", "Fluent UI System Icons"),
    ("ph", "Phosphor"),
    ("ri", "Remix Icon"),
    ("carbon", "Carbon"),
    ("ion", "IonIcons"),
    ("bi", "Bootstrap Icons"),
    ("heroicons", "HeroIcons"),
    ("feather", "Feather Icon"),
    ("octicon", "Octicons"),
    ("simple-icons", "Simple Icons"),
    ("fa6-solid", "Font Awesome Solid"),
    ("tabler", "Tabler Icons"),
    ("lucide", "Lucide"),
    ("mingcute", "MingCute Icon"),
    ("solar", "Solar"),
    ("iconoir", "Iconoir"),
    ("radix-icons", "Radix Icons"),
    ("eva", "Eva Icons"),
    ("ant-design", "Ant Design Icons"),
    ("bx", "BoxIcons"),
    ("codicon", "Codicons"),
    ("devicon", "Devicon"),
    ("game-icons", "Game Icons"),
    ("healthicons", "Health Icons"),
    ("humbleicons", "Humbleicons"),
    ("icon-park-outline", "IconPark Outline"),
    ("majesticons", "Majesticons"),
    ("akar-icons", "Akar Icons"),
    ("basil", "Basil"),
    ("circum", "Circum Icons"),
    ("clarity", "Clarity"),
    ("cryptocurrency", "Cryptocurrency Icons"),
    ("fluent-emoji", "Fluent Emoji"),
    ("noto", "Noto Emoji"),
    ("openmoji", "OpenMoji"),
    ("twemoji", "Twitter Emoji"),
    ("flag", "Flag Icons"),
    ("wi", "Weather Icons"),
    ("la", "Line Awesome"),
    ("pepicons-pop", "Pepicons Pop!"),
    ("teenyicons", "Teenyicons"),
    ("zondicons", "Zondicons"),
];

/// The Icon pack download for mock data: there is no network, so an install fails as it does
/// offline.
pub struct Offline;

impl td_host::catalog::Fetcher for Offline {
    fn fetch(&self, _url: &str) -> Result<Vec<u8>, td_host::catalog::Error> {
        Err(td_host::catalog::Error::Fetch(
            "mock data has no network".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worst_names_sit_inside_the_real_limits() {
        for name in WORST_NAMES.into_iter().chain([WORST_VIRTUAL_NAME]) {
            assert!(td_link::identity::valid_name(name), "{name}");
        }
        assert_eq!(WORST_NAMES[0].len(), 48);
        assert_eq!(WORST_NAMES[3].len(), 48);
        assert_eq!(WORST_PACK_NAME.chars().count(), 80);
        assert_eq!(WORST_LAYOUT_NAME.chars().count(), 24);
        assert_eq!(WORST_TITLES[0].chars().count(), 24);
        assert_eq!(WORST_LABELS[0].chars().count(), 16);
        assert_eq!(WORST_LABELS[1].chars().count(), 16);
    }

    #[test]
    fn the_worst_layout_is_a_valid_layout() {
        let layout = td_core::layout::Layout::parse(&worst_layout()).unwrap();
        assert_eq!(layout.name, WORST_LAYOUT_NAME);
        assert_eq!(layout.pages.len(), 3);
    }

    #[test]
    fn the_worst_imports_are_valid_iconify_files() {
        for json in MockData::Worst.imports() {
            td_host::iconify::IconSet::parse(&json).unwrap();
        }
    }

    #[test]
    fn each_set_plugs_its_device_count() {
        let count = |set: MockData| set.kinds().len();
        assert_eq!(
            [MockData::Empty, MockData::One, MockData::Many].map(count),
            [0, 1, 12]
        );
        assert_eq!(MockData::Many.curated().len(), 44);
    }
}
