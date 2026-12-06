//! Icon packs: its row in the Integrations list and its page, fed from the Companion's
//! `IconPacksSession`. The session holds every rule: the switch, installs with their steps,
//! Remove, Import and what Retry repeats. This module only maps its view to the `IconPacks`
//! global and sends the page's callbacks back as operations.
use super::{Screens, integrations::count, sync};
use crate::{AppWindow, IconPackItem, IconPacks};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::{cell::RefCell, error::Error as _, rc::Rc};
use td_companion::icon_packs::{
    IconPacksSession, IconPacksView, PackInfo, PackOrigin, PackStage, Picker, Retry,
};

/// What the row says before the list has been read.
const ABOUT: &str = "Icons for the picker, searchable offline.";

/// The Icon packs session, the file dialog Import opens, and the page's two lists.
pub(super) struct State {
    session: IconPacksSession,
    picker: RefCell<Picker>,
    curated: Rc<VecModel<IconPackItem>>,
    imported: Rc<VecModel<IconPackItem>>,
}

impl State {
    pub(super) fn new(handle: &td_companion::companion::Handle) -> Self {
        Self {
            session: IconPacksSession::new(handle.icon_packs()),
            picker: RefCell::new(default_picker()),
            curated: Rc::default(),
            imported: Rc::default(),
        }
    }
}

/// The system's file dialog. Tests never open one: theirs fails unless a test sets its own.
#[cfg(not(test))]
fn default_picker() -> Picker {
    std::sync::Arc::new(td_companion::icon_packs::pick_file)
}
#[cfg(test)]
fn default_picker() -> Picker {
    std::sync::Arc::new(|| Err("Tests open no file dialog.".into()))
}

/// Bytes in KB and MB of 1024: "512 B", "12 KB", "8.3 MB", "24 MB".
fn bytes(n: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * 1024;
    if n < KB {
        format!("{n} B")
    } else if n < MB {
        format!("{} KB", ((n as f64 / KB as f64).round() as u64).max(1))
    } else {
        let mb = n as f64 / MB as f64;
        if mb < 10.0 {
            format!("{mb:.1} MB")
        } else {
            format!("{} MB", mb.round() as u64)
        }
    }
}

/// "2,064 icons · 8.3 MB · version 1.2.0": the size on disk once installed, the download before.
fn facts(pack: &PackInfo) -> String {
    let mut parts = vec![format!(
        "{} {}",
        count(u64::from(pack.icons)),
        if pack.icons == 1 { "icon" } else { "icons" }
    )];
    let size = if pack.installed {
        pack.size_bytes
    } else {
        pack.download_bytes
    };
    parts.extend(size.map(bytes));
    parts.extend(pack.version.as_ref().map(|v| format!("version {v}")));
    parts.join(" · ")
}

/// "By Someone · MIT", with the SPDX identifier when the title doesn't already say it.
fn credit(pack: &PackInfo) -> String {
    let license = &pack.license;
    let licence = match &license.spdx {
        Some(spdx) if spdx != &license.title => format!("{} ({spdx})", license.title),
        _ => license.title.clone(),
    };
    let author = pack.author.name.trim();
    if author.is_empty() {
        licence
    } else {
        format!("By {author} · {licence}")
    }
}

/// What the licence asks of whoever shows the icons, and that logos aren't the licence's to give.
fn notes(pack: &PackInfo) -> String {
    let mut notes = Vec::new();
    if pack.attribution {
        notes.push(format!(
            "Credit required: name {} and the licence wherever these icons show, and say they were modified (resized, padded or tinted) for a Tile.",
            if pack.author.name.trim().is_empty() {
                "the author"
            } else {
                pack.author.name.trim()
            }
        ));
    }
    if pack.brands {
        notes.push(
            "Logos are trademarks of their owners; the licence doesn't cover the marks.".to_owned(),
        );
    }
    notes.join(" ")
}

fn stage(stage: Option<PackStage>) -> &'static str {
    match stage {
        None | Some(PackStage::Download) => "Downloading…",
        Some(PackStage::Verify) => "Checking…",
        Some(PackStage::Extract) => "Unpacking…",
        Some(PackStage::Done) => "Finishing…",
    }
}

/// The row's line: off or on, and which packs are installed.
fn line(view: &IconPacksView) -> String {
    if !view.loaded {
        return ABOUT.into();
    }
    let installed = view.packs.iter().filter(|p| p.installed);
    let names: Vec<String> = installed
        .clone()
        .map(|p| shown_name(p, installed.clone()))
        .collect();
    let packs = if names.is_empty() {
        format!("None installed. {ABOUT}")
    } else {
        format!("{} installed: {}", names.len(), names.join(", "))
    };
    if view.enabled == Some(false) {
        format!("Off. {packs}")
    } else {
        packs
    }
}

fn name_of(view: &IconPacksView, prefix: &str) -> String {
    view.packs
        .iter()
        .find(|p| p.prefix == prefix)
        .map_or_else(|| prefix.to_owned(), |p| shown_name(p, view.packs.iter()))
}

/// What went wrong, naming the pack when there is one, and the raw cause behind it.
fn problem(view: &IconPacksView) -> (String, String) {
    let Some(error) = &view.error else {
        return Default::default();
    };
    let text = match &view.retry {
        Some(Retry::Load) => format!("Icon packs didn't load. {error}"),
        Some(Retry::Install(prefix)) => {
            format!("{} wasn't installed. {error}", name_of(view, prefix))
        }
        Some(Retry::Remove(prefix)) => {
            format!("{} wasn't removed. {error}", name_of(view, prefix))
        }
        None => error.to_string(),
    };
    let detail = error.source().map(|s| s.to_string()).unwrap_or_default();
    (text, detail)
}

/// Append the prefix if the name matches another pack's name or its name followed by its prefix.
/// Prefixes are unique and contain no parentheses, so suffixed names can't collide.
/// A curated pack's name as the Icons list shows it: the word "Icons" and a version number
/// repeat nothing there. "Tabler Icons" → "Tabler", "Font Awesome 6 Brands" → "Font Awesome
/// Brands". An imported pack keeps its own name.
fn short_name(pack: &PackInfo) -> String {
    let name = pack.name.trim();
    if pack.origin != PackOrigin::Curated {
        return name.to_owned();
    }
    let words: Vec<&str> = name
        .split_whitespace()
        .filter(|w| !w.chars().all(|c| c.is_ascii_digit()))
        .collect();
    let words = match words.split_last() {
        Some((last, rest)) if !rest.is_empty() && last.eq_ignore_ascii_case("icons") => rest,
        _ => &words[..],
    };
    let short = words.join(" ");
    if short.is_empty() {
        name.to_owned()
    } else {
        short
    }
}

fn shown_name<'a>(pack: &PackInfo, mut packs: impl Iterator<Item = &'a PackInfo>) -> String {
    let short = short_name(pack);
    let name = short.as_str();
    let suffix = name.strip_suffix(')').and_then(|s| s.rsplit_once(" ("));
    let shared = packs.any(|other| {
        let other_name = other.name.trim();
        other.prefix != pack.prefix
            && (name.eq_ignore_ascii_case(other_name)
                || suffix.is_some_and(|(base, prefix)| {
                    base.eq_ignore_ascii_case(other_name)
                        && prefix.eq_ignore_ascii_case(&other.prefix)
                }))
    });
    if shared {
        format!("{name} ({})", pack.prefix)
    } else {
        name.to_owned()
    }
}

fn item(view: &IconPacksView, pack: &PackInfo) -> IconPackItem {
    let installing = view.installing.as_deref() == Some(pack.prefix.as_str());
    IconPackItem {
        prefix: pack.prefix.as_str().into(),
        name: shown_name(pack, view.packs.iter()).into(),
        facts: facts(pack).into(),
        credit: credit(pack).into(),
        licence_url: pack
            .license
            .url
            .as_deref()
            .filter(|url| url.starts_with("https://"))
            .unwrap_or_default()
            .into(),
        notes: notes(pack).into(),
        installed: pack.installed,
        installing,
        stage: if installing { stage(view.stage) } else { "" }.into(),
    }
}

impl Screens {
    pub(super) fn wire_icon_packs(self: &Rc<Self>, ui: &AppWindow) {
        let page = ui.global::<IconPacks>();
        page.set_curated(ModelRc::from(self.icon_packs.curated.clone()));
        page.set_imported(ModelRc::from(self.icon_packs.imported.clone()));
        on!(self, page, on_set_enabled, |s, on: bool| {
            let session = s.icon_packs.session.clone();
            s.spawn(async move {
                let _ = session.set_enabled(on).await;
            });
        });
        on!(self, page, on_download, |s, prefix: SharedString| {
            let session = s.icon_packs.session.clone();
            s.spawn(async move {
                let _ = session.install(&prefix).await;
            });
        });
        on!(self, page, on_remove, |s, prefix: SharedString| {
            let session = s.icon_packs.session.clone();
            s.spawn(async move {
                let _ = session.remove(&prefix).await;
            });
        });
        on!(self, page, on_import, |s| {
            let session = s.icon_packs.session.clone();
            let picker = s.icon_packs.picker.borrow().clone();
            s.spawn(async move {
                let _ = session.import_file(picker).await;
            });
        });
        on!(self, page, on_open_url, |s, url: SharedString| {
            if let Some(ui) = s.ui.upgrade() {
                ui.invoke_open_url(url);
            }
        });
        on!(self, page, on_retry, |s| {
            let session = s.icon_packs.session.clone();
            s.spawn(async move {
                let _ = session.retry().await;
            });
        });
        self.watch("icon-packs".into(), self.icon_packs.session.subscribe());
        // The row's line needs the list, so it's read now rather than when the page opens.
        self.load_icon_packs();
    }

    /// Reads the switch and the list again, as opening the page does.
    pub(super) fn load_icon_packs(&self) {
        let session = self.icon_packs.session.clone();
        self.spawn(async move {
            let _ = session.load().await;
        });
    }

    /// Opens one Icon pack's page: the packs are read as the old Icon packs page read them.
    pub(super) fn open_pack(&self, ui: &AppWindow, prefix: &str) {
        let _ = (ui, prefix); // The page reads its pack from the window's `sub` ("pack:<prefix>").
        self.open_integration(super::integrations::ICON_PACKS);
    }

    /// A pack's name for the back arrow, once the list is read.
    pub(super) fn pack_name(&self, prefix: &str) -> Option<String> {
        let view = self.icon_packs.session.view();
        view.packs
            .iter()
            .find(|p| p.prefix == prefix)
            .map(|p| shown_name(p, view.packs.iter()))
    }

    #[cfg(test)]
    pub(crate) fn set_pack_picker(&self, picker: Picker) {
        *self.icon_packs.picker.borrow_mut() = picker;
    }

    pub(super) fn refresh_icon_packs(&self, ui: &AppWindow) {
        let view = self.icon_packs.session.view();
        let page = ui.global::<IconPacks>();
        page.set_line(line(&view).into());
        page.set_on(view.enabled == Some(true));
        page.set_known(view.enabled.is_some());
        page.set_loaded(view.loaded);
        page.set_busy(view.busy || view.picking);
        page.set_importing(view.picking);
        let (text, detail) = problem(&view);
        page.set_error(text.into());
        page.set_error_detail(detail.into());
        page.set_can_retry(view.retry.is_some());
        let of = |origin: PackOrigin| -> Vec<IconPackItem> {
            view.packs
                .iter()
                .filter(|p| p.origin == origin)
                .map(|p| item(&view, p))
                .collect()
        };
        sync(&self.icon_packs.curated, of(PackOrigin::Curated));
        sync(&self.icon_packs.imported, of(PackOrigin::Imported));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use td_companion::icon_packs::{Error, PackAuthor, PackError, PackLicense};

    fn pack(prefix: &str, name: &str, installed: bool) -> PackInfo {
        PackInfo {
            prefix: prefix.into(),
            name: name.into(),
            origin: PackOrigin::Curated,
            installed,
            version: Some("1.0.0".into()),
            download_bytes: Some(8_700_000),
            size_bytes: Some(2_000),
            icons: 2064,
            license: PackLicense {
                title: "MIT".into(),
                spdx: None,
                url: None,
            },
            author: PackAuthor {
                name: "Someone".into(),
                url: None,
            },
            attribution: false,
            brands: false,
            palette: false,
            samples: Vec::new(),
        }
    }

    #[test]
    fn curated_names_drop_icons_and_versions() {
        let named = |name: &str, origin| {
            let mut p = pack("x", name, false);
            p.origin = origin;
            short_name(&p)
        };
        assert_eq!(named("Tabler Icons", PackOrigin::Curated), "Tabler");
        assert_eq!(
            named("Material Design Icons", PackOrigin::Curated),
            "Material Design"
        );
        assert_eq!(
            named("Font Awesome 6 Brands", PackOrigin::Curated),
            "Font Awesome Brands"
        );
        assert_eq!(named("Icons", PackOrigin::Curated), "Icons");
        assert_eq!(named("Tabler Icons", PackOrigin::Imported), "Tabler Icons");
    }

    #[test]
    fn sizes_read_in_kb_and_mb() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(1024), "1 KB");
        assert_eq!(bytes(12 * 1024 + 300), "12 KB");
        assert_eq!(bytes(8_700_000), "8.3 MB");
        assert_eq!(bytes(24 * 1024 * 1024), "24 MB");
    }

    #[test]
    fn facts_give_the_download_size_before_install_and_the_disk_size_after() {
        let mut mono = pack("mono", "Mono", false);
        assert_eq!(facts(&mono), "2,064 icons · 8.3 MB · version 1.0.0");
        mono.installed = true;
        mono.icons = 1;
        mono.version = None;
        assert_eq!(facts(&mono), "1 icon · 2 KB");
    }

    #[test]
    fn the_credit_names_the_author_and_the_licence() {
        let mut mono = pack("mono", "Mono", false);
        assert_eq!(credit(&mono), "By Someone · MIT");
        mono.license.title = "CC BY 4.0".into();
        mono.license.spdx = Some("CC-BY-4.0".into());
        assert_eq!(credit(&mono), "By Someone · CC BY 4.0 (CC-BY-4.0)");
        mono.author.name = " ".into();
        assert_eq!(credit(&mono), "CC BY 4.0 (CC-BY-4.0)");
    }

    #[test]
    fn notes_ask_for_credit_and_warn_that_logos_are_trademarks() {
        let mut mono = pack("mono", "Mono", false);
        assert_eq!(notes(&mono), "");
        mono.attribution = true;
        assert!(notes(&mono).starts_with("Credit required: name Someone and the licence"));
        assert!(notes(&mono).contains("modified (resized, padded or tinted)"));
        mono.attribution = false;
        mono.brands = true;
        assert_eq!(
            notes(&mono),
            "Logos are trademarks of their owners; the licence doesn't cover the marks."
        );
    }

    #[test]
    fn only_https_licence_pages_are_linked() {
        let view = IconPacksView::default();
        let mut mono = pack("mono", "Mono", false);
        assert_eq!(item(&view, &mono).licence_url, "");
        mono.license.url = Some("http://example.com/licence".into());
        assert_eq!(item(&view, &mono).licence_url, "");
        mono.license.url = Some("https://example.com/licence".into());
        assert_eq!(
            item(&view, &mono).licence_url,
            "https://example.com/licence"
        );
    }

    #[test]
    fn the_line_names_what_is_installed_and_says_when_it_is_off() {
        let mut view = IconPacksView::default();
        assert_eq!(line(&view), ABOUT);
        view.loaded = true;
        view.enabled = Some(true);
        view.packs = vec![pack("a", "Alpha", true), pack("b", "Beta", false)];
        assert_eq!(line(&view), "1 installed: Alpha");
        view.packs[1].installed = true;
        assert_eq!(line(&view), "2 installed: Alpha, Beta");
        view.enabled = Some(false);
        assert_eq!(line(&view), "Off. 2 installed: Alpha, Beta");
        view.packs.clear();
        assert_eq!(line(&view), format!("Off. None installed. {ABOUT}"));
    }

    #[test]
    fn a_problem_names_the_pack_that_failed() {
        let mut view = IconPacksView {
            packs: vec![pack("mono", "Mono", false)],
            error: Some(Arc::new(Error::Pack(PackError::Integrity))),
            retry: Some(Retry::Install("mono".into())),
            ..Default::default()
        };
        assert_eq!(
            problem(&view).0,
            "Mono wasn't installed. The downloaded Icon pack doesn't match its pinned checksum, so it wasn't installed."
        );
        view.retry = Some(Retry::Remove("gone".into()));
        assert!(problem(&view).0.starts_with("gone wasn't removed. "));
        view.retry = None;
        view.error = Some(Arc::new(Error::Settings(std::io::Error::other("bad json"))));
        assert_eq!(
            problem(&view),
            (
                "App preferences could not be read or saved".into(),
                "bad json".into()
            )
        );
        view.error = None;
        assert_eq!(problem(&view), (String::new(), String::new()));
    }

    #[test]
    fn packs_that_share_a_name_are_told_apart_by_their_prefix() {
        let mut yours = pack("yours", "My Icons", true);
        yours.origin = PackOrigin::Imported;
        let view = IconPacksView {
            packs: vec![
                pack("mono", " Mono ", false),
                pack("mine", " My Icons ", true),
                yours,
            ],
            ..Default::default()
        };
        assert_eq!(item(&view, &view.packs[0]).name, "Mono");
        assert_eq!(item(&view, &view.packs[1]).name, "My Icons (mine)");
        assert_eq!(item(&view, &view.packs[2]).name, "My Icons (yours)");
    }

    #[test]
    fn the_summary_and_problems_use_the_disambiguated_names() {
        let mut view = IconPacksView {
            packs: vec![
                pack("mine", "My Icons", true),
                pack("yours", "My Icons", true),
            ],
            loaded: true,
            error: Some(Arc::new(Error::Pack(PackError::NotFound))),
            retry: Some(Retry::Install("mine".into())),
            ..Default::default()
        };
        let install = problem(&view).0;
        view.retry = Some(Retry::Remove("yours".into()));
        assert_eq!(
            (line(&view), install, problem(&view).0),
            (
                "2 installed: My Icons (mine), My Icons (yours)".into(),
                "My Icons (mine) wasn't installed. No Icon pack or icon with that name.".into(),
                "My Icons (yours) wasn't removed. No Icon pack or icon with that name.".into(),
            )
        );
    }

    #[test]
    fn only_the_installing_pack_shows_its_step() {
        let view = IconPacksView {
            packs: vec![pack("a", "Alpha", false), pack("b", "Beta", false)],
            installing: Some("b".into()),
            stage: Some(PackStage::Verify),
            ..Default::default()
        };
        assert!(!item(&view, &view.packs[0]).installing);
        assert_eq!(item(&view, &view.packs[0]).stage, "");
        let beta = item(&view, &view.packs[1]);
        assert!(beta.installing);
        assert_eq!(beta.stage, "Checking…");
    }
}
