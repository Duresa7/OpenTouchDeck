//! About's facts: the version and the licences of the components the program uses directly.
use crate::{AppWindow, Component};
use slint::{ModelRc, VecModel};
use std::rc::Rc;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The third-party crates that the program's own crates (td-app, td-companion, td-core, td-host
/// and td-link) depend on directly, with the licence crates.io records for each. Slint offers a
/// choice of licences; Open TouchDeck uses it under GPL-3.0-only.
/// `components_match_the_manifests` keeps this list in step with the Cargo manifests.
pub const COMPONENTS: &[(&str, &str)] = &[
    ("aes-gcm", "Apache-2.0 OR MIT"),
    ("axum", "MIT"),
    ("base64", "MIT OR Apache-2.0"),
    ("dirs", "MIT OR Apache-2.0"),
    ("espflash", "MIT OR Apache-2.0"),
    ("flate2", "MIT OR Apache-2.0"),
    ("freedesktop-icons", "MIT"),
    ("futures-util", "MIT OR Apache-2.0"),
    ("getrandom", "MIT OR Apache-2.0"),
    ("gif", "MIT OR Apache-2.0"),
    ("hkdf", "MIT OR Apache-2.0"),
    ("hmac", "MIT OR Apache-2.0"),
    ("httparse", "MIT OR Apache-2.0"),
    ("image", "MIT OR Apache-2.0"),
    ("inventory", "MIT OR Apache-2.0"),
    ("keyring", "MIT OR Apache-2.0"),
    ("keyring-core", "MIT OR Apache-2.0"),
    ("libc", "MIT OR Apache-2.0"),
    ("mdns-sd", "Apache-2.0 OR MIT"),
    ("minisign-verify", "MIT"),
    ("num-bigint", "MIT OR Apache-2.0"),
    ("open", "MIT"),
    ("parking_lot", "MIT OR Apache-2.0"),
    ("reqwest", "MIT OR Apache-2.0"),
    ("resvg", "Apache-2.0 OR MIT"),
    ("roxmltree", "MIT OR Apache-2.0"),
    ("rustls", "Apache-2.0 OR ISC OR MIT"),
    ("rustls-platform-verifier", "MIT OR Apache-2.0"),
    ("semver", "MIT OR Apache-2.0"),
    ("serde", "MIT OR Apache-2.0"),
    ("serde_json", "MIT OR Apache-2.0"),
    ("serde_urlencoded", "MIT/Apache-2.0"),
    ("serialport", "MPL-2.0"),
    ("sha2", "MIT OR Apache-2.0"),
    ("slint", SLINT_LICENSE),
    ("srp", "MIT OR Apache-2.0"),
    ("subtle", "BSD-3-Clause"),
    ("sys-locale", "MIT OR Apache-2.0"),
    ("tempfile", "MIT OR Apache-2.0"),
    ("thiserror", "MIT OR Apache-2.0"),
    ("time", "MIT OR Apache-2.0"),
    ("tokio", "MIT"),
    ("ts-rs", "MIT"),
    ("ttf-parser", "MIT OR Apache-2.0"),
    (
        "unicode-normalization",
        "(MIT OR Apache-2.0) AND Unicode-3.0",
    ),
    ("unicode-segmentation", "MIT OR Apache-2.0"),
    ("ureq", "MIT OR Apache-2.0"),
    ("url", "MIT OR Apache-2.0"),
    ("windows", "MIT OR Apache-2.0"),
    ("windows-core", "MIT OR Apache-2.0"),
    ("windows-future", "MIT OR Apache-2.0"),
    ("windows-native-keyring-store", "MIT OR Apache-2.0"),
    ("windows-sys", "MIT OR Apache-2.0"),
    ("x25519-dalek", "BSD-3-Clause"),
    ("zbus", "MIT"),
    ("zeroize", "Apache-2.0 OR MIT"),
    ("zip", "MIT"),
];
/// The licence Open TouchDeck takes Slint under.
const SLINT_LICENSE: &str = "GPL-3.0-only";

const UNTITLED_UI: &str = "Untitled UI React (free) · MIT\nuntitledui.com/react/components";
const UIVERSE: &str = "Uiverse.io · MIT";
const BEUI: &str = "beUI · MIT · beui.dev";
const KUMO: &str = "Kumo · MIT · kumo-ui.com";
const LIGHTSWIND: &str = "Lightswind · Terms at lightswind.com/license";

/// Sources for the adapted Settings looks, shown alongside the crate licences.
pub(crate) const LOOK_CREDITS: &[(&str, &[&str])] = &[
    ("Switches · Square", &[KUMO]),
    ("Switches · Detent", &[UIVERSE]),
    ("Switches · Check", &[UIVERSE, UNTITLED_UI]),
    ("Buttons · Sheen", &[UNTITLED_UI]),
    ("Buttons · Keycap", &[UIVERSE]),
    ("Buttons · Bevel", &[KUMO]),
    ("Send · Sweep", &[BEUI, UNTITLED_UI]),
    ("Send · Lights", &[UIVERSE]),
    ("Send · Ticks", &[UNTITLED_UI]),
    ("Send · Plane", &[BEUI]),
    ("Tabs · Tray", &[UNTITLED_UI, KUMO]),
    ("Tabs · Rail", &[KUMO]),
    ("Tabs · Sheet", &[BEUI]),
    ("Tabs · Capsule", &[LIGHTSWIND]),
    ("Empty pages · Halo", &[UNTITLED_UI]),
    ("Empty pages · Device", &[UNTITLED_UI]),
    ("Empty pages · Brackets", &[UIVERSE]),
    ("Empty pages · Quiet", &[KUMO]),
    ("Cards · Sheen", &[UNTITLED_UI, UIVERSE]),
    ("Cards · Bay", &[BEUI]),
    ("Cards · Layered", &[KUMO]),
];

/// Licences' Trademarks line. The marks it names are in `ui/marks` (see its README).
pub const TRADEMARKS: &str = "These marks belong to their owners. Windows is a trademark of Microsoft. Apple and macOS are trademarks of Apple. Linux is a trademark of Linus Torvalds. Spotify and the Spotify logo are trademarks of Spotify AB. CLIProxyAPI, Brandfetch and OpenAI belong to their owners, as do the logos in Icon packs. Showing them doesn't mean they endorse Open TouchDeck.";

/// Every bundled mark in `ui/marks` with its source and licence (`ui/marks/README.md`).
pub(crate) const MARKS: &[(&str, &str)] = &[
    (
        "Windows logo",
        "Microsoft trademark · drawn for Open TouchDeck",
    ),
    ("Apple logo", "Apple trademark · Simple Icons, CC0-1.0"),
    (
        "Linux (Tux)",
        "Linus Torvalds trademark · Simple Icons, CC0-1.0",
    ),
    (
        "Brandfetch logo",
        "Brandfetch trademark · Simple Icons, CC0-1.0",
    ),
    (
        "CLIProxyAPI icon",
        "Router-For.ME · EasyCLIProxyAPI, MIT · shows OpenAI's mark",
    ),
    ("Media, Volume and Custom icons", "Lucide · ISC"),
    (
        "Spotify full logo (green, white and black)",
        "Spotify AB trademark · Spotify Design & Branding Guidelines, unmodified",
    ),
    (
        "Spotify icon (green, white and black)",
        "Spotify AB trademark · Spotify Design & Branding Guidelines, unmodified",
    ),
    (
        "Spotify Like icon (like and liked)",
        "Spotify AB trademark · Spotify Design & Branding Guidelines, outline tinted for contrast",
    ),
];

/// Sources for adapted Tile looks, shown alongside the crate licences.
const TILE_LOOK_CREDITS: &[(&str, &[&str])] = &[(
    "Tile looks",
    &[
        "Untitled UI React (free) · MIT · untitledui.com/react",
        "Uiverse.io · MIT · uiverse.io/elements",
        "beUI · MIT · beui.dev",
        "Kumo · MIT · kumo-ui.com",
        "Lightswind · Terms at lightswind.com/license",
    ],
)];

pub(crate) fn fill(ui: &AppWindow) {
    ui.set_version(VERSION.into());
    // Licences' Third-party software. The bundled clock fonts have their own card there.
    let components: Vec<_> = COMPONENTS
        .iter()
        .map(|(name, license)| Component {
            name: (*name).into(),
            license: (*license).into(),
        })
        .chain(
            LOOK_CREDITS
                .iter()
                .chain(TILE_LOOK_CREDITS)
                .map(|(name, sources)| Component {
                    name: (*name).into(),
                    license: sources.join("\n").into(),
                }),
        )
        .collect();
    ui.set_components(ModelRc::from(Rc::new(VecModel::from(components))));
    let marks: Vec<_> = MARKS
        .iter()
        .map(|(name, license)| Component {
            name: (*name).into(),
            license: (*license).into(),
        })
        .collect();
    ui.set_marks(ModelRc::from(Rc::new(VecModel::from(marks))));
    ui.set_trademarks(TRADEMARKS.into());
    ui.set_privacy_url(td_host::integrations::spotify::PRIVACY_URL.into());
    show_update(ui, &td_companion::updates::Status::Idle);
}

pub(crate) fn show_update(ui: &AppWindow, status: &td_companion::updates::Status) {
    use td_companion::updates::Status;
    ui.set_update_ready(matches!(status, Status::Ready { .. }));
    ui.set_update_installing(matches!(status, Status::Installing));
    ui.set_update_checking(matches!(status, Status::Checking));
    ui.set_update_page(match status {
        Status::Available { page, .. } => page.as_str().into(),
        _ => "".into(),
    });
    // Status only: the Updates row's button and switch say the rest.
    let message = match status {
        Status::Idle if !cfg!(windows) => "Automatic on Windows only".into(),
        Status::Idle => "Not checked yet".into(),
        Status::UpToDate => "Up to date".into(),
        Status::Ready { version } => {
            format!("{version} ready. Installing restarts Open TouchDeck.")
        }
        Status::Available { version, .. } => {
            format!("{version} is out. Get it from its release page.")
        }
        Status::Installing => "Installing…".into(),
        Status::Checking => "Checking…".into(),
        // An install failure already says what happened; a failed check says it plainly and
        // keeps the server's words for Details.
        Status::Failed { message } if message.starts_with("Couldn't") => message.clone(),
        Status::Failed { .. } => "Couldn't check for updates. Try again later.".into(),
    };
    ui.set_update_detail(match status {
        Status::Failed { message } if !message.starts_with("Couldn't") => message.as_str().into(),
        _ => "".into(),
    });
    ui.set_update_status(message.into());
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::collections::{BTreeMap, BTreeSet};

    const OWN: [&str; 7] = [
        "td-app",
        "td-companion",
        "td-core",
        "td-host",
        "td-link",
        "td-updater",
        "td-virtual",
    ];

    fn metadata(args: &[&str]) -> Value {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let output = std::process::Command::new(cargo)
            .args(["metadata", "--format-version", "1", "--locked"])
            .args(args)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .expect("cargo runs");
        assert!(
            output.status.success(),
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// Every third-party crate the program's crates declare as a normal, always-on dependency,
    /// on any platform. Dev, build and test-only optional dependencies don't ship.
    fn declared() -> BTreeSet<String> {
        let workspace = metadata(&["--no-deps"]);
        let mut names = BTreeSet::new();
        for package in workspace["packages"].as_array().unwrap() {
            if !OWN.contains(&package["name"].as_str().unwrap()) {
                continue;
            }
            for dependency in package["dependencies"].as_array().unwrap() {
                let name = dependency["name"].as_str().unwrap();
                if dependency["kind"].is_null()
                    && dependency["optional"] == false
                    && !OWN.contains(&name)
                {
                    names.insert(name.to_owned());
                }
            }
        }
        names
    }

    #[test]
    fn components_match_the_manifests() {
        let listed: BTreeSet<String> = COMPONENTS.iter().map(|(name, _)| (*name).into()).collect();
        let declared = declared();
        let missing: Vec<_> = declared.difference(&listed).collect();
        let stale: Vec<_> = listed.difference(&declared).collect();
        assert!(
            missing.is_empty() && stale.is_empty(),
            "update COMPONENTS in about.rs: add {missing:?}, remove {stale:?}"
        );
        let mut sorted = COMPONENTS.to_vec();
        sorted.sort();
        assert_eq!(sorted, COMPONENTS, "COMPONENTS stays in alphabetical order");
    }

    #[test]
    fn components_show_the_licences_crates_io_records() {
        // Only this platform's crates resolve here; CI checks the others on their own runners.
        let resolved = metadata(&["--filter-platform", env!("TD_APP_TARGET")]);
        let mut licenses = BTreeMap::new();
        for package in resolved["packages"].as_array().unwrap() {
            let name = package["name"].as_str().unwrap();
            let license = package["license"].as_str().unwrap_or("").to_owned();
            licenses
                .entry(name.to_owned())
                .or_insert_with(BTreeSet::new)
                .insert(license);
        }
        let mut checked = 0;
        for (name, shown) in COMPONENTS {
            let Some(recorded) = licenses.get(*name) else {
                continue;
            };
            if *name == "slint" {
                assert!(
                    recorded
                        .iter()
                        .all(|l| l.split(" OR ").any(|choice| choice == SLINT_LICENSE))
                );
            } else {
                assert!(
                    recorded.contains(*shown),
                    "{name}: shown {shown:?}, crates.io {recorded:?}"
                );
            }
            checked += 1;
        }
        assert!(
            checked >= 40,
            "only {checked} components resolved on this platform"
        );
    }

    #[test]
    fn trademarks_and_marks_list_every_spotify_svg() {
        assert!(TRADEMARKS.contains("Spotify and the Spotify logo are trademarks of Spotify AB."));
        let marks_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/marks");
        let svgs: Vec<String> = std::fs::read_dir(&marks_dir)
            .expect("ui/marks directory exists")
            .filter_map(|entry| {
                let name = entry.ok()?.file_name().into_string().ok()?;
                (name.starts_with("spotify-") && name.ends_with(".svg")).then_some(name)
            })
            .collect();
        assert_eq!(svgs.len(), 8, "expected eight Spotify SVGs in ui/marks");
        for svg in svgs {
            if svg == "spotify-like.svg" || svg == "spotify-liked.svg" {
                assert!(
                    MARKS
                        .iter()
                        .any(|(name, _)| name.starts_with("Spotify Like icon")),
                    "MARKS in about.rs is missing a Licences row for {svg}"
                );
                continue;
            }
            // spotify-<full|icon>-<colour>.svg needs a Licences row naming its shape and colour.
            let parts: Vec<&str> = svg.trim_end_matches(".svg").split('-').collect();
            let shape = if parts[1] == "full" {
                "Spotify full logo"
            } else {
                "Spotify icon"
            };
            assert!(
                MARKS
                    .iter()
                    .any(|(name, _)| name.starts_with(shape) && name.contains(parts[2])),
                "MARKS in about.rs is missing a Licences row for {svg}"
            );
        }
    }
}
