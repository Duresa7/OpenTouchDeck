//! Icon packs: its row in the Integrations list and its page, fed from the Companion's
//! `IconPacksSession`. The session holds every rule: the switch, installs with their steps,
//! Remove, Import and what Retry repeats. This module only maps its view to the `IconPacks`
//! global and sends the page's callbacks back as operations.
use super::{Screens, integrations::count, sync, wake};
use crate::{AppWindow, IconPackItem, IconPackMeta, IconPacks};
use slint::{
    ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel,
};
use std::{
    cell::RefCell,
    collections::HashMap,
    error::Error as _,
    rc::Rc,
    sync::{Arc, Mutex},
};
use td_companion::icon_packs::{
    IconPacksSession, IconPacksView, PackInfo, PackOrigin, PackStage, Picker, Retry,
};
use td_companion::icon_picker::Thumb;

/// What the row says before the list has been read.
const ABOUT: &str = "Icons for the picker, searchable offline.";

/// The most sample icons a pack shows: four in its row, all of them on its page.
const SAMPLES: usize = 6;

/// The Icon packs session, the file dialog Import opens, and the page's two lists.
pub(super) struct State {
    session: IconPacksSession,
    picker: RefCell<Picker>,
    curated: Rc<VecModel<IconPackItem>>,
    imported: Rc<VecModel<IconPackItem>>,
    // The same packs' facts one by one, for the list's aligned columns and the page's rows.
    curated_meta: Rc<VecModel<IconPackMeta>>,
    imported_meta: Rc<VecModel<IconPackMeta>>,
    /// Each installed pack's sample icons, by [`sample_key`]: `None` while a worker draws them.
    drawn: Arc<Mutex<HashMap<String, Option<Vec<Thumb>>>>>,
    /// The same icons as the window shows them, so a refresh doesn't copy them again.
    samples: RefCell<HashMap<String, ModelRc<Image>>>,
}

impl State {
    pub(super) fn new(handle: &td_companion::companion::Handle) -> Self {
        Self {
            session: IconPacksSession::new(handle.icon_packs()),
            picker: RefCell::new(default_picker()),
            curated: Rc::default(),
            imported: Rc::default(),
            curated_meta: Rc::default(),
            imported_meta: Rc::default(),
            drawn: Arc::default(),
            samples: RefCell::default(),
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
    parts.extend(size(pack).map(bytes));
    parts.extend(pack.version.as_ref().map(|v| format!("version {v}")));
    parts.join(" · ")
}

/// The size on disk once installed, the download before.
fn size(pack: &PackInfo) -> Option<u64> {
    if pack.installed {
        pack.size_bytes
    } else {
        pack.download_bytes
    }
}

/// The licence's title, with the SPDX identifier when the title doesn't already say it.
fn licence(pack: &PackInfo) -> String {
    let license = &pack.license;
    match &license.spdx {
        Some(spdx) if spdx != &license.title => format!("{} ({spdx})", license.title),
        _ => license.title.clone(),
    }
}

/// One line under a curated pack's name on its page: what it is for. An imported pack has none.
fn blurb(prefix: &str) -> &'static str {
    match prefix {
        "logos" => "Logos of software and services",
        "devicon" => "Programming languages and tools",
        "skill-icons" => "Icons for languages and developer tools",
        "fa6-brands" => "The brand set of Font Awesome Free",
        "mdi" => "Material Design Icons, made by its community",
        "tabler" => "Outline icons on a 24 px grid",
        "lucide" => "Clean, consistent outline icons",
        _ => "",
    }
}

/// A pack's facts one by one, for its page: "2,064" icons, "8.3 MB", the licence's short title.
fn meta(pack: &PackInfo, samples: ModelRc<Image>) -> IconPackMeta {
    let number = count(u64::from(pack.icons));
    IconPackMeta {
        icons: format!(
            "{number} {}",
            if pack.icons == 1 { "icon" } else { "icons" }
        )
        .into(),
        count: number.into(),
        size: size(pack).map(bytes).unwrap_or_default().into(),
        author: pack.author.name.trim().into(),
        licence: pack.license.title.clone().into(),
        version: pack.version.clone().unwrap_or_default().into(),
        progress: 0.0,
        mono: !pack.palette,
        samples,
        blurb: if pack.origin == PackOrigin::Curated {
            blurb(&pack.prefix)
        } else {
            ""
        }
        .into(),
    }
}

/// "By Someone · MIT", with the SPDX identifier when the title doesn't already say it.
fn credit(pack: &PackInfo) -> String {
    let licence = licence(pack);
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
    // "Skill" alone reads as a word, not a pack, so Skill Icons keeps its full name.
    let words = match words.split_last() {
        Some((last, rest))
            if !rest.is_empty()
                && last.eq_ignore_ascii_case("icons")
                && !(rest.len() == 1 && rest[0].eq_ignore_ascii_case("skill")) =>
        {
            rest
        }
        _ => &words[..],
    };
    let short = words.join(" ");
    if short.is_empty() {
        name.to_owned()
    } else {
        short
    }
}

/// The name a pack shows: its [`short_name`], with its prefix appended when that matches another
/// pack's shown name, or that name followed by its prefix. Prefixes are unique and contain no
/// parentheses, so suffixed names can't collide.
fn shown_name<'a>(pack: &PackInfo, mut packs: impl Iterator<Item = &'a PackInfo>) -> String {
    let short = short_name(pack);
    let name = short.as_str();
    let suffix = name.strip_suffix(')').and_then(|s| s.rsplit_once(" ("));
    let shared = packs.any(|other| {
        let other_short = short_name(other);
        let other_name = other_short.as_str();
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

/// Which install of a pack its drawn samples belong to: a curated pack updated to another
/// version draws them again.
fn sample_key(pack: &PackInfo) -> String {
    format!(
        "{}@{}",
        pack.prefix,
        pack.version.as_deref().unwrap_or_default()
    )
}

fn image(thumb: &Thumb) -> Image {
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        &thumb.rgba,
        thumb.width,
        thumb.height,
    ))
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
        page.set_curated_meta(ModelRc::from(self.icon_packs.curated_meta.clone()));
        page.set_imported_meta(ModelRc::from(self.icon_packs.imported_meta.clone()));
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

    /// An installed pack's sample icons, once a worker has drawn them. The first call for a
    /// pack starts the worker, which wakes the window when it's done.
    fn pack_samples(&self, pack: &PackInfo) -> ModelRc<Image> {
        if !pack.installed {
            return ModelRc::default();
        }
        let key = sample_key(pack);
        if let Some(images) = self.icon_packs.samples.borrow().get(&key) {
            return images.clone();
        }
        let drawn = self.icon_packs.drawn.clone();
        let state = drawn.lock().unwrap().get(&key).cloned();
        let thumbs = match state {
            Some(Some(thumbs)) => thumbs,
            Some(None) => return ModelRc::default(),
            None => {
                drawn.lock().unwrap().insert(key.clone(), None);
                let service = self.handle.icon_packs();
                let (prefix, key) = (pack.prefix.clone(), key);
                self.spawn(async move {
                    let thumbs = service.samples(&prefix, SAMPLES).await;
                    // A pack removed meanwhile has lost its entry: its icons aren't kept.
                    if let Some(entry) = drawn.lock().unwrap().get_mut(&key) {
                        *entry = Some(thumbs);
                    }
                    wake();
                });
                return ModelRc::default();
            }
        };
        let images: Vec<Image> = thumbs.iter().map(image).collect();
        let images = ModelRc::new(VecModel::from(images));
        self.icon_packs
            .samples
            .borrow_mut()
            .insert(key, images.clone());
        images
    }

    /// Drops the samples of packs that are no longer installed, so installing one again draws
    /// them again.
    fn forget_samples(&self, packs: &[PackInfo]) {
        let kept = |key: &String| packs.iter().any(|p| p.installed && sample_key(p) == *key);
        self.icon_packs
            .drawn
            .lock()
            .unwrap()
            .retain(|key, _| kept(key));
        self.icon_packs
            .samples
            .borrow_mut()
            .retain(|key, _| kept(key));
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
        let meta_of = |origin: PackOrigin| -> Vec<IconPackMeta> {
            view.packs
                .iter()
                .filter(|p| p.origin == origin)
                .map(|p| meta(p, self.pack_samples(p)))
                .collect()
        };
        self.forget_samples(&view.packs);
        sync(&self.icon_packs.curated_meta, meta_of(PackOrigin::Curated));
        sync(
            &self.icon_packs.imported_meta,
            meta_of(PackOrigin::Imported),
        );
        // A removed import has no page left: leave it on the trail, as a removed Device's page is.
        if view.loaded {
            let moved = self.window.trail.borrow_mut().leave(|place| {
                matches!(place.sub(), crate::nav::Sub::Pack(id)
                    if !view.packs.iter().any(|p| p.prefix == id))
            });
            if moved.is_some() {
                self.show_place(ui);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        assert_eq!(named("Skill Icons", PackOrigin::Curated), "Skill Icons");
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
    fn the_list_columns_give_the_count_and_size_without_the_version() {
        let mut mono = pack("mono", "Mono", false);
        let m = meta(&mono, ModelRc::default());
        assert_eq!(
            (m.icons.as_str(), m.count.as_str(), m.size.as_str()),
            ("2,064 icons", "2,064", "8.3 MB")
        );
        assert_eq!((m.author.as_str(), m.licence.as_str()), ("Someone", "MIT"));
        assert_eq!(m.version, "1.0.0");
        mono.installed = true;
        mono.icons = 1;
        assert_eq!(meta(&mono, ModelRc::default()).icons, "1 icon");
        assert_eq!(meta(&mono, ModelRc::default()).size, "2 KB");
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
        // A curated "Line Icons" shows as "Line", so an imported "Line" shares its name.
        let mut yours = pack("yours", "Line", true);
        yours.origin = PackOrigin::Imported;
        let mut theirs = pack("theirs", "Line Icons", true);
        theirs.origin = PackOrigin::Imported;
        let view = IconPacksView {
            packs: vec![
                pack("mono", " Mono ", false),
                pack("mine", " Line Icons ", true),
                yours,
                theirs,
            ],
            ..Default::default()
        };
        assert_eq!(item(&view, &view.packs[0]).name, "Mono");
        assert_eq!(item(&view, &view.packs[1]).name, "Line (mine)");
        assert_eq!(item(&view, &view.packs[2]).name, "Line (yours)");
        // An imported pack keeps its whole name, which no other pack shows.
        assert_eq!(item(&view, &view.packs[3]).name, "Line Icons");
    }

    #[test]
    fn the_summary_and_problems_use_the_disambiguated_names() {
        let mut view = IconPacksView {
            packs: vec![
                pack("mine", "Line Icons", true),
                pack("yours", "Line Icons", true),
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
                "2 installed: Line (mine), Line (yours)".into(),
                "Line (mine) wasn't installed. No Icon pack or icon with that name.".into(),
                "Line (yours) wasn't removed. No Icon pack or icon with that name.".into(),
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
