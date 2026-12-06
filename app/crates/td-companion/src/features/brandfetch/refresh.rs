//! Provenance for downloaded Brandfetch logos and their manually refreshed replacements.
//! A refresh prepares Assets and records replacement pairs for Layout drafts. Devices are
//! updated only when the person sends their draft.
use super::{
    Brandfetch, BrandfetchError, BrandfetchLogo,
    client::{self, FileFormat, Original, draw},
};
use crate::{
    features::assets::{self, Fit},
    store::{AssetStore, valid_icon_id},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
};
use td_host::{icon_pack, icons::IconCache};
use td_link::asset::{asset_id, valid_asset_id};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Record {
    logo: BrandfetchLogo,
    fit: Fit,
    /// The SHA-256 of the cached original. Older records may have an empty hash.
    original: String,
    format: FileFormat,
}

#[derive(Default, Serialize, Deserialize)]
struct Book {
    #[serde(default)]
    logos: BTreeMap<String, Record>,
    /// Each Asset a refresh replaced, and the latest Asset that replaced it.
    #[serde(default)]
    replaced_by: BTreeMap<String, String>,
    /// The short ids used by file icons, including older versions still used in Layouts.
    #[serde(default)]
    icon_ids: BTreeMap<String, String>,
}

impl Book {
    fn asset_ids(&self) -> BTreeSet<String> {
        self.logos
            .keys()
            .chain(self.replaced_by.keys())
            .chain(self.replaced_by.values())
            .cloned()
            .collect()
    }

    /// Backfill provenance written before short icon ids were recorded.
    fn identify_icons(&mut self, asset_dir: &Path) {
        let mut missing = BTreeSet::new();
        for id in self.asset_ids() {
            if self.icon_ids.contains_key(&id) {
                continue;
            }
            if let Some(file) = std::fs::read(asset_dir.join(format!("{id}.bin")))
                .ok()
                .filter(|file| icon_pack::is_icon(file) && asset_id(file) == id)
            {
                self.icon_ids.insert(id, icon_pack::icon_id(&file));
            } else {
                missing.insert(id);
            }
        }
        // An older picker may still have its short copy after the full Asset was evicted.
        if !missing.is_empty() {
            let cache = IconCache::new(asset_dir.to_owned());
            for entry in std::fs::read_dir(asset_dir).into_iter().flatten().flatten() {
                let name = entry.file_name();
                let Some(icon) = name
                    .to_str()
                    .and_then(|name| name.strip_suffix(".bin"))
                    .filter(|id| valid_icon_id(id))
                else {
                    continue;
                };
                if let Some(file) = cache.get(icon) {
                    let id = asset_id(&file);
                    if missing.remove(&id) {
                        self.icon_ids.insert(id, icon.to_owned());
                    }
                }
                if missing.is_empty() {
                    break;
                }
            }
        }
    }
}

/// How many picked logos one manual refresh fetched, and how many rendered differently.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RefreshReport {
    /// Picks fetched and saved during the run.
    pub refreshed: u32,
    /// Picks whose rendered icon changed.
    pub changed: u32,
}

/// Whether a manual refresh finished or stopped early for Companion shutdown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RefreshState {
    Completed,
    Stopped,
}

pub(super) struct Summary {
    pub logos: u32,
    pub replaced_by: BTreeMap<String, String>,
}

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Default)]
pub(crate) struct AssetReferences {
    pub(crate) replaced_by: BTreeMap<String, String>,
    pub(crate) referenced: BTreeSet<String>,
    pub(crate) icon_ids: BTreeMap<String, String>,
}

/// A missing file is an empty book. Only valid ids can name files.
fn read_book_path(path: &Path) -> io::Result<Book> {
    let mut book: Book = match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Book::default(),
        Err(error) => return Err(error),
    };
    book.logos.retain(|id, record| {
        valid_asset_id(id) && (record.original.is_empty() || valid_asset_id(&record.original))
    });
    book.replaced_by
        .retain(|old, new| valid_asset_id(old) && valid_asset_id(new));
    book.icon_ids
        .retain(|id, icon| valid_asset_id(id) && valid_icon_id(icon));
    Ok(book)
}

impl Brandfetch {
    pub(crate) fn replacements(&self) -> BTreeMap<String, String> {
        let book = self.read_book();
        let mut replacements = BTreeMap::new();
        for (old, new) in &book.replaced_by {
            replacements.insert(format!("sha256:{old}"), format!("sha256:{new}"));
            if let (Some(old_icon), Some(new_icon)) =
                (book.icon_ids.get(old), book.icon_ids.get(new))
                && old_icon != new_icon
            {
                replacements.insert(format!("file:{old_icon}"), format!("file:{new_icon}"));
            }
        }
        replacements
    }
    fn book_path(&self) -> PathBuf {
        self.0.dir.join("provenance.json")
    }
    fn originals(&self) -> PathBuf {
        self.0.dir.join("originals")
    }
    fn original_path(&self, sha: &str, format: FileFormat) -> PathBuf {
        self.originals()
            .join(format!("{sha}.{}", format.extension()))
    }
    /// Replacement edges, Brandfetch Assets named by short icon ids, and recorded short icon ids.
    pub(crate) fn asset_references_in(
        dir: &Path,
        asset_dir: &Path,
        file_ids: &BTreeSet<String>,
    ) -> io::Result<AssetReferences> {
        let path = dir.join("provenance.json");
        let book = match read_book_path(&path) {
            Ok(book) => book,
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                eprintln!(
                    "Companion: ignoring invalid Brandfetch provenance in {}: {error}",
                    path.display()
                );
                Book::default()
            }
            Err(error) => return Err(error),
        };
        let referenced = if file_ids.is_empty() {
            BTreeSet::new()
        } else {
            book.asset_ids()
                .into_iter()
                .filter(|id| {
                    if let Some(icon) = book.icon_ids.get(id) {
                        return file_ids.contains(icon);
                    }
                    // Older provenance can refer to a Layout before the next manual refresh.
                    std::fs::read(asset_dir.join(format!("{id}.bin"))).is_ok_and(|file| {
                        icon_pack::is_icon(&file) && file_ids.contains(&icon_pack::icon_id(&file))
                    })
                })
                .collect()
        };
        Ok(AssetReferences {
            replaced_by: book.replaced_by,
            referenced,
            icon_ids: book.icon_ids,
        })
    }
    fn read_book(&self) -> Book {
        read_book_path(&self.book_path()).unwrap_or_default()
    }
    fn write_book(&self, book: &Book) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(book).map_err(std::io::Error::other)?;
        td_core::app_dirs::write_atomic(&self.book_path(), &bytes)?;
        // Originals no record names any more go too.
        let keep: BTreeSet<_> = book
            .logos
            .values()
            .filter(|r| !r.original.is_empty())
            .filter_map(|r| {
                self.original_path(&r.original, r.format)
                    .file_name()
                    .map(std::ffi::OsStr::to_owned)
            })
            .collect();
        for entry in std::fs::read_dir(self.originals())
            .into_iter()
            .flatten()
            .flatten()
        {
            if !keep.contains(&entry.file_name()) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        Ok(())
    }
    fn save_original(&self, original: &Original, sha: &str) -> std::io::Result<()> {
        td_core::app_dirs::write_atomic(&self.original_path(sha, original.format), &original.bytes)
    }
    /// Records the pick's options, original file and both ids of the rendered icon.
    pub(super) fn record(
        &self,
        asset: &str,
        icon: String,
        logo: &BrandfetchLogo,
        fit: Fit,
        original: &Original,
    ) -> std::io::Result<()> {
        let _book = self.0.book.lock();
        let mut book = read_book_path(&self.book_path())?;
        let sha = sha(&original.bytes);
        self.save_original(original, &sha)?;
        book.logos.insert(
            asset.into(),
            Record {
                logo: logo.clone(),
                fit,
                original: sha,
                format: original.format,
            },
        );
        book.icon_ids.insert(asset.into(), icon);
        // A pick that gives an Asset back is current again, whatever replaced it before.
        book.replaced_by.remove(asset);
        self.write_book(&book)
    }
    pub(super) fn summary(&self) -> Summary {
        let book = self.read_book();
        Summary {
            logos: book.logos.len() as u32,
            replaced_by: book.replaced_by,
        }
    }
    /// Keep provenance for Assets still used by a Layout or saved as short file icons.
    fn drop_missing(&self, assets: &AssetStore, book: &mut Book) {
        let kept = if book
            .logos
            .keys()
            .chain(book.replaced_by.values())
            .any(|id| !assets.has(id))
        {
            match assets.assets_to_keep() {
                Ok(kept) => kept.assets,
                Err(error) => {
                    eprintln!("Companion: skipping Brandfetch provenance cleanup: {error}");
                    return;
                }
            }
        } else {
            BTreeSet::new()
        };
        let icon_ids = &book.icon_ids;
        let present = |id: &str| {
            assets.has(id)
                || kept.contains(id)
                || icon_ids.get(id).is_some_and(|icon| assets.has(icon))
        };
        book.logos.retain(|id, _| present(id));
        book.replaced_by.retain(|_, new| present(new));
        let used = book.asset_ids();
        book.icon_ids.retain(|id, _| used.contains(id));
    }

    /// Fetch each pick in use from the start of this run. Network requests never hold the book
    /// lock. Partial successes stay in `report` if a later logo stops the run.
    pub(super) fn refresh(
        &self,
        assets: &AssetStore,
        asset_dir: &Path,
        stopped: impl Fn() -> bool,
        report: &mut RefreshReport,
    ) -> Result<RefreshState, BrandfetchError> {
        if stopped() {
            return Ok(RefreshState::Stopped);
        }
        let (key, revision) = {
            let revision = self.0.key_revision.read();
            (self.key()?.ok_or(BrandfetchError::NoKey)?, *revision)
        };
        let net = self.0.net.read().clone();
        let logos = {
            let _book = self.0.book.lock();
            let mut book = read_book_path(&self.book_path()).map_err(provenance_error)?;
            book.identify_icons(asset_dir);
            self.drop_missing(assets, &mut book);
            // Older refreshes could have saved the replacement only as a full Asset.
            for target in book.replaced_by.values() {
                if book
                    .icon_ids
                    .get(target)
                    .is_some_and(|icon| !assets.has(icon))
                    && let Some(file) = assets.get(target)
                {
                    assets
                        .put_icon(&file)
                        .map_err(|error| storage_error(assets::stored(error)))?;
                }
            }
            if !book.logos.is_empty() || self.book_path().exists() {
                self.write_book(&book).map_err(storage_error)?;
            }
            if book.logos.is_empty() {
                BTreeMap::new()
            } else {
                let in_use = assets.assets_to_keep().map_err(storage_error)?;
                book.logos
                    .into_iter()
                    .filter(|(id, _)| in_use.assets.contains(id))
                    .collect()
            }
        };
        for (asset, record) in logos {
            if stopped() {
                return Ok(RefreshState::Stopped);
            }
            if *self.0.key_revision.read() != revision {
                return Err(BrandfetchError::KeyChanged);
            }
            let original = client::fetch(
                net.http.as_ref(),
                &net.base,
                &net.files,
                &key,
                &record.logo,
                &stopped,
            );
            if stopped() {
                return Ok(RefreshState::Stopped);
            }
            if *self.0.key_revision.read() != revision {
                return Err(BrandfetchError::KeyChanged);
            }
            let result =
                original.and_then(|original| self.refresh_logo(assets, &asset, &record, &original));
            match result {
                Ok(Some(changed)) => {
                    report.refreshed += 1;
                    report.changed += u32::from(changed);
                }
                Ok(None) | Err(BrandfetchError::NotFound | BrandfetchError::NoLogo) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(RefreshState::Completed)
    }

    fn refresh_logo(
        &self,
        assets: &AssetStore,
        asset: &str,
        record: &Record,
        original: &Original,
    ) -> Result<Option<bool>, BrandfetchError> {
        // Book before AssetStore's index. Eviction only reads the on-disk book.
        let _book = self.0.book.lock();
        let mut book = read_book_path(&self.book_path()).map_err(provenance_error)?;
        // A repick (or another logo refreshing to this Asset) may have changed this entry.
        if book.logos.get(asset) != Some(record) {
            return Ok(None);
        }
        let sha = sha(&original.bytes);
        let new = if sha == record.original && original.format == record.format && assets.has(asset)
        {
            asset.to_owned()
        } else {
            let image =
                draw(original, &record.logo, record.fit).map_err(BrandfetchError::Unavailable)?;
            let file = icon_pack::pack_any(&image);
            let new = assets
                .put(&file)
                .map_err(|error| storage_error(assets::stored(error)))?;
            let icon = icon_pack::icon_id(&file);
            if (new != asset || book.replaced_by.values().any(|target| target == asset))
                && !assets.has(&icon)
            {
                assets
                    .put_icon(&file)
                    .map_err(|error| storage_error(assets::stored(error)))?;
            }
            book.icon_ids.insert(new.clone(), icon);
            new
        };
        self.save_original(original, &sha).map_err(storage_error)?;
        let changed = new != asset;
        if changed {
            // Drafts that still use an older version skip straight to the current one.
            for target in book.replaced_by.values_mut() {
                if target == asset {
                    target.clone_from(&new);
                }
            }
            book.replaced_by.insert(asset.to_owned(), new.clone());
            book.replaced_by.remove(&new);
            book.logos.remove(asset);
        }
        book.logos.insert(
            new,
            Record {
                original: sha,
                format: original.format,
                ..record.clone()
            },
        );
        self.write_book(&book).map_err(storage_error)?;
        Ok(Some(changed))
    }
}

fn storage_error(error: impl std::fmt::Display) -> BrandfetchError {
    BrandfetchError::Store(error.to_string())
}

fn provenance_error(error: io::Error) -> BrandfetchError {
    BrandfetchError::Store(format!("Couldn't read logo provenance: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::brandfetch::{LogoTheme, LogoType, client};
    use parking_lot::Mutex;
    use std::{sync::Arc, time::Duration};

    /// Answers the Brand API with one SVG per brand. Tests can change the example logo's color.
    struct Fake {
        color: Mutex<String>,
        seen: Mutex<Vec<String>>,
    }
    impl client::Http for Arc<Fake> {
        fn get(&self, url: &str, _: Option<&client::ApiKey>) -> Result<client::Response, String> {
            let ok = |body: String| client::Response {
                status: 200,
                reason: None,
                body: body.into_bytes(),
            };
            if let Some(brand) = url.split("/v2/brands/").nth(1) {
                self.seen.lock().push(brand.to_owned());
                return Ok(ok(format!(
                    r#"{{"logos":[{{"type":"icon","theme":"light","formats":[{{"src":"https://asset.brandfetch.io/{brand}.svg","format":"svg"}}]}}]}}"#
                )));
            }
            let brand = url.rsplit('/').next().unwrap().trim_end_matches(".svg");
            let color = if brand == "example.com" {
                self.color.lock().clone()
            } else {
                let n = brand
                    .bytes()
                    .fold(0u32, |h, b| h.wrapping_mul(31) + u32::from(b));
                format!("#{:06x}", n & 0xff_ffff)
            };
            Ok(ok(format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="{color}"/></svg>"#
            )))
        }
    }
    struct Rig {
        dir: tempfile::TempDir,
        bf: Brandfetch,
        fake: Arc<Fake>,
        assets: AssetStore,
        layouts: crate::store::LayoutStore,
        clock: crate::clock::Clock,
    }
    fn rig() -> Rig {
        rig_with_quota(crate::store::ASSET_STORE_BYTES)
    }
    fn rig_with_quota(quota: u64) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let bf = Brandfetch::new(dir.path().join("brandfetch"), true);
        let fake = Arc::new(Fake {
            color: Mutex::new("#ff0000".into()),
            seen: Mutex::new(Vec::new()),
        });
        bf.0.net.write().http = Arc::new(fake.clone());
        bf.save_key("test-api-key".into()).unwrap();
        let layouts = crate::store::LayoutStore::new(dir.path().join("layouts"));
        let clock = crate::clock::Clock::default();
        let assets = AssetStore::new(
            dir.path().join("assets"),
            Some(dir.path().to_owned()),
            layouts.clone(),
            clock.clone(),
            quota,
        );
        Rig {
            dir,
            bf,
            fake,
            assets,
            layouts,
            clock,
        }
    }
    fn logo(brand: &str) -> BrandfetchLogo {
        BrandfetchLogo {
            brand: brand.into(),
            logo_type: LogoType::Icon,
            theme: LogoTheme::Auto,
            padding: 4,
            background: None,
            tint: None,
        }
    }
    /// Picks a brand's logo as the render Job does, and returns its Asset id.
    fn pick(r: &Rig, brand: &str) -> String {
        let original = r.bf.fetch(&logo(brand), &|| false).unwrap();
        let image = draw(&original, &logo(brand), Fit::Contain).unwrap();
        let file = icon_pack::pack_any(&image);
        let id = r.assets.put(&file).unwrap();
        r.bf.record(
            &id,
            icon_pack::icon_id(&file),
            &logo(brand),
            Fit::Contain,
            &original,
        )
        .unwrap();
        id
    }
    fn calls(r: &Rig) -> u32 {
        r.fake.seen.lock().len() as u32
    }
    fn refresh(r: &Rig) -> RefreshReport {
        let mut report = RefreshReport::default();
        assert_eq!(
            r.bf.refresh(
                &r.assets,
                &r.dir.path().join("assets"),
                || false,
                &mut report,
            )
            .unwrap(),
            RefreshState::Completed
        );
        report
    }

    fn packed_icon(shade: u8) -> Vec<u8> {
        td_host::icon_pack::pack_any(&image::RgbaImage::from_pixel(
            64,
            64,
            image::Rgba([shade * 40, 0, 0, 255]),
        ))
    }
    fn layout_using(id: &str) -> td_core::Layout {
        let icon = id.starts_with("file:").then_some(id);
        let asset = icon.is_none().then(|| format!("sha256:{id}"));
        td_core::Layout::parse(
            serde_json::json!({
                "schema":2,"name":"Kept","orientation":"landscape",
                "pages":[{"kind":"grid","id":"main","title":"Main","rows":1,"cols":1,
                "tiles":[{"id":"t0","label":"Kept","row":0,"col":0,"rowSpan":1,"colSpan":1,
                "icon":icon,"asset":asset,"action":{"type":"none"}}]}]
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap()
    }
    fn save_draft_using(r: &Rig, id: &str) {
        let layout = String::from_utf8(layout_using(id).to_canonical_json()).unwrap();
        let stored = serde_json::json!({
            "version": 1,
            "drafts": [{
                "layout": layout,
                "unconfirmed": false,
                "known": null,
                "conflict": null,
                "rejected": [],
            }],
        });
        let path = r.dir.path().join("editor-drafts-v1/mock0001.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, serde_json::to_vec(&stored).unwrap()).unwrap();
    }

    #[test]
    fn a_replacement_survives_eviction_until_the_layout_it_replaces_is_gone() {
        for as_file in [false, true] {
            let r = rig_with_quota(5 * td_host::icon_pack::FILE_BYTES as u64);
            let first = pick(&r, "example.com");
            let reference = if as_file {
                let file = r.assets.get(&first).unwrap();
                format!("file:{}", icon_pack::icon_id(&file))
            } else {
                first.clone()
            };
            r.layouts
                .put("mock0001", &layout_using(&reference))
                .unwrap();
            *r.fake.color.lock() = "#0000ff".into();
            assert_eq!(refresh(&r).changed, 1);
            let second = r.bf.summary().replaced_by[&first].clone();
            let pinned = r.assets.put(&packed_icon(1)).unwrap();
            let _pin = r.assets.pin([pinned]);
            let expendable = r.assets.put(&packed_icon(2)).unwrap();

            r.clock.advance(Duration::from_secs(2 * 60 * 60));
            let trigger = r.assets.put(&packed_icon(3)).unwrap();

            assert!(r.assets.has(&first));
            assert!(
                r.assets.has(&second),
                "the stored Layout still uses the logo it replaces"
            );
            assert!(!r.assets.has(&expendable));
            assert!(r.assets.has(&trigger));

            r.layouts.put("mock0001", &layout_using(&trigger)).unwrap();
            let next = r.assets.put(&packed_icon(4)).unwrap();
            assert!(!r.assets.has(&first));
            assert!(r.assets.has(&next));
            let last = r.assets.put(&packed_icon(5)).unwrap();
            assert!(
                !r.assets.has(&second),
                "no stored Layout uses the logo it replaces any more"
            );
            assert!(r.assets.has(&last));
        }
    }

    #[test]
    fn a_replacement_survives_eviction_while_a_draft_uses_the_logo_it_replaces() {
        for as_file in [false, true] {
            let r = rig_with_quota(5 * td_host::icon_pack::FILE_BYTES as u64);
            let first = pick(&r, "example.com");
            let reference = if as_file {
                let file = r.assets.get(&first).unwrap();
                format!("file:{}", icon_pack::icon_id(&file))
            } else {
                first.clone()
            };
            save_draft_using(&r, &reference);
            *r.fake.color.lock() = "#0000ff".into();
            assert_eq!(refresh(&r).changed, 1);
            let second = r.bf.summary().replaced_by[&first].clone();
            let expendable = r.assets.put(&packed_icon(1)).unwrap();

            r.clock.advance(Duration::from_secs(2 * 60 * 60));
            let trigger = r.assets.put(&packed_icon(2)).unwrap();
            assert!(r.assets.has(&first));
            let last = r.assets.put(&packed_icon(3)).unwrap();
            assert!(r.assets.has(&first));

            assert!(
                r.assets.has(&second),
                "the draft still uses the logo it replaces"
            );
            assert!(!r.assets.has(&expendable));
            assert!(r.assets.has(&trigger));
            assert!(r.assets.has(&last));
        }
    }

    #[test]
    fn refresh_fetches_only_picked_logos_still_on_a_tile() {
        let r = rig();
        let used = pick(&r, "used.example");
        let removed = pick(&r, "removed.example");
        r.layouts.put("mock0001", &layout_using(&removed)).unwrap();
        // Removing the second logo from every Tile keeps its provenance but skips fetching it.
        r.layouts.put("mock0001", &layout_using(&used)).unwrap();
        r.fake.seen.lock().clear();
        assert_eq!(
            refresh(&r),
            RefreshReport {
                refreshed: 1,
                changed: 0
            }
        );
        assert_eq!(*r.fake.seen.lock(), ["used.example"]);
        assert_eq!(r.bf.summary().logos, 2);

        let plain = r.assets.put(&packed_icon(1)).unwrap();
        r.layouts.put("mock0001", &layout_using(&plain)).unwrap();
        r.fake.seen.lock().clear();
        assert_eq!(
            refresh(&r),
            RefreshReport {
                refreshed: 0,
                changed: 0
            }
        );
        assert!(r.fake.seen.lock().is_empty());
    }

    #[test]
    fn a_logo_whose_asset_is_gone_is_forgotten_without_a_call() {
        let r = rig();
        let gone = pick(&r, "brand0.example");
        let kept = pick(&r, "brand1.example");
        r.layouts.put("mock0001", &layout_using(&kept)).unwrap();
        std::fs::remove_file(r.dir.path().join("assets").join(format!("{gone}.bin"))).unwrap();
        let before = calls(&r);
        assert_eq!(
            refresh(&r),
            RefreshReport {
                refreshed: 1,
                changed: 0
            }
        );
        assert_eq!(calls(&r), before + 1);
        assert_eq!(r.bf.summary().logos, 1);
        assert!(r.assets.has(&kept));
    }

    #[test]
    fn records_whose_ids_are_not_hashes_are_dropped_when_read() {
        let r = rig();
        let id = pick(&r, "example.com");
        let mut book: serde_json::Value =
            serde_json::from_slice(&std::fs::read(r.bf.book_path()).unwrap()).unwrap();
        let record = book["logos"][&id].clone();
        let mut bad = record.clone();
        bad["original"] = "../../evil".into();
        book["logos"]["../not-an-id"] = record.clone();
        book["logos"]["a".repeat(64)] = bad;
        let mut upper = record;
        upper["original"] = "A".repeat(64).into();
        book["logos"]["b".repeat(64)] = upper;
        let mut replaced = serde_json::Map::new();
        replaced.insert(id.clone(), "..".into());
        replaced.insert("..".into(), id.clone().into());
        book["replaced_by"] = replaced.into();
        std::fs::write(r.bf.book_path(), serde_json::to_vec(&book).unwrap()).unwrap();
        let read = r.bf.read_book();
        assert_eq!(read.logos.keys().collect::<Vec<_>>(), [&id]);
        assert!(read.replaced_by.is_empty());
    }
}
