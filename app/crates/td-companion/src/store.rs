//! What the Companion keeps on disk under its data folder: each Device's Layouts and the Asset
//! files it prepared.
use crate::clock::Clock;
use parking_lot::Mutex;
use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};
use td_core::{Layout, Orientation};

/// Each Device's Layouts by Device id, as `layouts/<device>/<orientation>.json` in canonical
/// form. A Layout lands here once the Companion pushes it to the Device or pulls it from it.
#[derive(Clone)]
pub struct LayoutStore {
    dir: PathBuf,
}
impl LayoutStore {
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self { dir }
    }
    pub fn pushed(&self) -> Self {
        Self::new(self.dir.join("pushed-v1"))
    }
    fn path(&self, device: &str, orientation: Orientation) -> Option<PathBuf> {
        // Device ids are lowercase letters, digits and `-`, so they never leave the folder.
        let safe = !device.is_empty()
            && device
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        safe.then(|| {
            self.dir
                .join(device)
                .join(format!("{}.json", name(orientation)))
        })
    }
    /// Blocking.
    pub fn put(&self, device: &str, layout: &Layout) -> std::io::Result<()> {
        let path = self
            .path(device, layout.orientation)
            .ok_or_else(|| std::io::Error::other("Invalid Device id."))?;
        td_core::app_dirs::write_atomic(&path, &layout.to_canonical_json())
    }
    /// Blocking. A missing or unreadable file reads as no Layout.
    pub fn get(&self, device: &str, orientation: Orientation) -> Option<Layout> {
        let bytes = std::fs::read(self.path(device, orientation)?).ok()?;
        Layout::parse(&bytes).ok()
    }
    /// Blocking. Every Layout stored for the Device.
    pub fn all(&self, device: &str) -> Vec<Layout> {
        [Orientation::Landscape, Orientation::Portrait]
            .into_iter()
            .filter_map(|o| self.get(device, o))
            .collect()
    }
    /// Blocking. Every Layout stored for any Device.
    pub fn everything(&self) -> Vec<Layout> {
        std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .flat_map(|device| self.all(&device))
            .collect()
    }
}
pub fn name(orientation: Orientation) -> &'static str {
    match orientation {
        Orientation::Landscape => "landscape",
        Orientation::Portrait => "portrait",
    }
}

/// Bytes the Asset store may hold.
pub const ASSET_STORE_BYTES: u64 = 256 << 20;
/// How long an Asset stays after it was last stored or read.
pub const ASSET_RECENT: Duration = Duration::from_secs(60 * 60);

#[derive(Debug)]
pub enum PutError {
    /// Neither a tdi1 icon nor a normalized GIF.
    Invalid,
    /// Storing it would pass the quota, and every stored Asset is still in use.
    Full {
        limit: u64,
        actual: u64,
    },
    Io(std::io::Error),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum AssetsToKeepError {
    #[error("couldn't list drafts in {}: {}", .path.display(), .source)]
    ReadDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("couldn't read draft for Device {device}: {source}")]
    OpenDraft {
        device: String,
        #[source]
        source: crate::editor::EditorError,
    },
    #[error("couldn't read Brandfetch provenance: {source}")]
    Provenance {
        #[source]
        source: std::io::Error,
    },
}

/// Asset files: prepared Assets (`<64-hex>.bin`) and icon-cache copies (`<16-hex>.bin`), kept as
/// `assets/<id>.bin`, the name the Device stores them under. Both kinds count against the same
/// byte quota. Past it, the least recently used file goes first across both kinds, unless a
/// stored Layout, pushed Layout, or editor draft names it, an operation pinned it, or it was
/// stored or read within [`ASSET_RECENT`]. A Brandfetch replacement (and its short icon-cache
/// copy) stays while the Asset it replaces is named by a stored Layout, pushed Layout, or editor
/// draft.
#[derive(Clone)]
pub struct AssetStore {
    cache: td_host::icons::IconCache,
    dir: PathBuf,
    data: Option<PathBuf>,
    layouts: LayoutStore,
    clock: Clock,
    quota: u64,
    index: Arc<Mutex<Option<Index>>>,
}
#[derive(Default)]
struct Index {
    files: HashMap<String, Entry>,
    pins: HashMap<String, usize>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    Asset,
    Icon,
}
struct Entry {
    kind: EntryKind,
    bytes: u64,
    used: Used,
}
pub(crate) struct KeptAssets {
    pub(crate) assets: BTreeSet<String>,
    pub(crate) icons: BTreeSet<String>,
}
impl KeptAssets {
    fn contains(&self, kind: EntryKind, id: &str) -> bool {
        match kind {
            EntryKind::Asset => self.assets.contains(id),
            EntryKind::Icon => self.icons.contains(id),
        }
    }
}
pub(crate) fn valid_icon_id(id: &str) -> bool {
    id.len() == 16
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Used {
    Before(SystemTime),
    At(Instant),
}

/// Keeps its Assets in the store until dropped.
pub struct AssetPin {
    index: Arc<Mutex<Option<Index>>>,
    ids: Vec<String>,
}
impl Drop for AssetPin {
    fn drop(&mut self) {
        if let Some(index) = self.index.lock().as_mut() {
            for id in &self.ids {
                if let Some(count) = index.pins.get_mut(id) {
                    *count -= 1;
                    if *count == 0 {
                        index.pins.remove(id);
                    }
                }
            }
        }
    }
}

fn sweep_stale_temps(dir: &std::path::Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if name
            .to_str()
            .and_then(|name| name.strip_prefix('.'))
            .and_then(|name| name.strip_suffix(".tmp"))
            .and_then(|name| name.split_once(".bin."))
            .is_some_and(|(id, pid)| {
                (td_link::asset::valid_asset_id(id) || valid_icon_id(id))
                    && pid
                        .parse::<u32>()
                        .is_ok_and(|value| value.to_string() == pid)
            })
            && entry.file_type().is_ok_and(|t| t.is_file())
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

impl AssetStore {
    pub(crate) fn new(
        dir: PathBuf,
        data: Option<PathBuf>,
        layouts: LayoutStore,
        clock: Clock,
        quota: u64,
    ) -> Self {
        sweep_stale_temps(&dir);
        Self {
            cache: td_host::icons::IconCache::new(dir.clone()),
            dir,
            data,
            layouts,
            clock,
            quota,
            index: Arc::default(),
        }
    }
    fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.bin"))
    }
    /// Blocking. The file for an id, from the built-in set or the store.
    pub fn get(&self, id: &str) -> Option<Vec<u8>> {
        let bytes = if td_link::asset::valid_asset_id(id) {
            let bytes = std::fs::read(self.path(id)).ok()?;
            if td_link::asset::asset_id(&bytes) != id {
                return None;
            }
            bytes
        } else {
            self.cache.get(id)?
        };
        let mut index = self.index.lock();
        if let Some(entry) = self.load(&mut index).files.get_mut(id) {
            entry.used = Used::At(self.clock.now());
            self.touch(id);
        }
        Some(bytes)
    }
    /// Blocking. Whether the store holds a prepared Asset or icon-cache copy with this id.
    /// Unlike [`Self::get`], it doesn't count as a use.
    pub fn has(&self, id: &str) -> bool {
        (td_link::asset::valid_asset_id(id) || valid_icon_id(id)) && self.path(id).is_file()
    }
    /// Blocking. Validates and stores an Asset and returns its content hash.
    pub fn put(&self, file: &[u8]) -> Result<String, PutError> {
        if !td_host::icon_pack::is_icon(file)
            && td_host::gif_normalize::inspect_normalized(file).is_err()
        {
            return Err(PutError::Invalid);
        }
        self.store_file(EntryKind::Asset, td_link::asset::asset_id(file), file)
    }
    /// Blocking. Validates and stores an icon-cache copy and returns its short icon id.
    /// Built-in icons need no file on disk.
    pub(crate) fn put_icon(&self, file: &[u8]) -> Result<String, PutError> {
        if !td_host::icon_pack::is_icon(file) {
            return Err(PutError::Invalid);
        }
        let id = td_host::icon_pack::icon_id(file);
        if td_host::icons::builtin().iter().any(|icon| icon.id == id) {
            return Ok(id);
        }
        self.store_file(EntryKind::Icon, id, file)
    }
    fn store_file(&self, kind: EntryKind, id: String, file: &[u8]) -> Result<String, PutError> {
        let now = self.clock.now();
        let mut guard = self.index.lock();
        let index = self.load(&mut guard);
        if let Some(entry) = index.files.get_mut(&id)
            && self.path(&id).is_file()
        {
            entry.used = Used::At(now);
            self.touch(&id);
            return Ok(id);
        }
        index.files.remove(&id);
        let size = file.len() as u64;
        let mut stored: u64 = index.files.values().map(|e| e.bytes).sum();
        if stored + size > self.quota {
            match self.assets_to_keep() {
                Ok(named) => {
                    let recent = |used: Used| matches!(used, Used::At(at) if now.duration_since(at) < ASSET_RECENT);
                    let mut sweep: Vec<_> = index
                        .files
                        .iter()
                        .filter(|(id, entry)| {
                            !named.contains(entry.kind, id)
                                && !index.pins.contains_key(*id)
                                && !recent(entry.used)
                        })
                        .map(|(id, entry)| (entry.used, id.clone()))
                        .collect();
                    sweep.sort();
                    for (_, old) in sweep {
                        if stored + size <= self.quota {
                            break;
                        }
                        match std::fs::remove_file(self.path(&old)) {
                            Err(e) if e.kind() != std::io::ErrorKind::NotFound => continue,
                            _ => {}
                        }
                        if let Some(entry) = index.files.remove(&old) {
                            stored -= entry.bytes;
                        }
                    }
                }
                Err(error) => {
                    eprintln!("Companion: skipping Asset sweep: {error}");
                }
            }
            if stored + size > self.quota {
                return Err(PutError::Full {
                    limit: self.quota,
                    actual: stored + size,
                });
            }
        }
        td_core::app_dirs::write_atomic(&self.path(&id), file).map_err(PutError::Io)?;
        index.files.insert(
            id.clone(),
            Entry {
                kind,
                bytes: size,
                used: Used::At(now),
            },
        );
        Ok(id)
    }
    /// Keeps these Assets through any sweep until the pin is dropped.
    pub fn pin(&self, ids: impl IntoIterator<Item = String>) -> AssetPin {
        let ids: Vec<String> = ids.into_iter().collect();
        let mut guard = self.index.lock();
        let index = self.load(&mut guard);
        for id in &ids {
            *index.pins.entry(id.clone()).or_default() += 1;
        }
        AssetPin {
            index: self.index.clone(),
            ids,
        }
    }
    fn load<'a>(&self, index: &'a mut Option<Index>) -> &'a mut Index {
        index.get_or_insert_with(|| {
            let mut files = HashMap::new();
            for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
                let name = entry.file_name();
                let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".bin")) else {
                    continue;
                };
                let kind = if td_link::asset::valid_asset_id(id) {
                    EntryKind::Asset
                } else if valid_icon_id(id) {
                    EntryKind::Icon
                } else {
                    continue;
                };
                if let Ok(meta) = entry.metadata()
                    && meta.is_file()
                {
                    files.insert(
                        id.to_owned(),
                        Entry {
                            kind,
                            bytes: meta.len(),
                            used: Used::Before(meta.modified().unwrap_or(SystemTime::UNIX_EPOCH)),
                        },
                    );
                }
            }
            Index {
                files,
                ..Index::default()
            }
        })
    }
    fn touch(&self, id: &str) {
        if let Ok(file) = std::fs::File::options().write(true).open(self.path(id)) {
            let _ = file.set_modified(SystemTime::now());
        }
    }
    pub(crate) fn assets_to_keep(&self) -> Result<KeptAssets, AssetsToKeepError> {
        let layouts = self.layouts.everything();
        let pushed = self.layouts.pushed().everything();
        let mut kept: BTreeSet<String> = layouts
            .iter()
            .chain(&pushed)
            .flat_map(td_host::icons::asset_ids)
            .collect();
        let mut file_ids: BTreeSet<_> = layouts
            .iter()
            .chain(&pushed)
            .flat_map(td_host::icons::file_ids)
            .collect();
        if let Some(data) = self.data.as_deref() {
            let drafts_dir = data.join("editor-drafts-v1");
            match std::fs::read_dir(&drafts_dir) {
                Ok(entries) => {
                    for entry in entries {
                        let entry = entry.map_err(|source| AssetsToKeepError::ReadDir {
                            path: drafts_dir.clone(),
                            source,
                        })?;
                        let file = entry.file_name();
                        let Some(device) =
                            file.to_str().and_then(|name| name.strip_suffix(".json"))
                        else {
                            continue;
                        };
                        let editor = match crate::editor::Editor::open(data.to_path_buf(), device) {
                            Ok(editor) => editor,
                            Err(crate::editor::EditorError::Io(source))
                                if !matches!(
                                    source.kind(),
                                    std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData
                                ) =>
                            {
                                return Err(AssetsToKeepError::OpenDraft {
                                    device: device.to_owned(),
                                    source: crate::editor::EditorError::Io(source),
                                });
                            }
                            Err(error) => {
                                eprintln!(
                                    "Companion: ignoring unusable draft for Device {device}: {error}"
                                );
                                continue;
                            }
                        };
                        for orientation in [Orientation::Landscape, Orientation::Portrait] {
                            if let Some(draft) = editor.draft(orientation) {
                                kept.extend(td_host::icons::asset_ids(draft.layout()));
                                file_ids.extend(td_host::icons::file_ids(draft.layout()));
                            }
                        }
                    }
                }
                Err(source) if source.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(AssetsToKeepError::ReadDir {
                        path: drafts_dir,
                        source,
                    });
                }
            }
        }
        let brandfetch = self
            .data
            .as_deref()
            .map(|data| {
                crate::features::brandfetch::Brandfetch::asset_references_in(
                    &data.join("brandfetch"),
                    &self.dir,
                    &file_ids,
                )
            })
            .transpose()
            .map_err(|source| AssetsToKeepError::Provenance { source })?
            .unwrap_or_default();
        kept.extend(brandfetch.referenced);
        loop {
            let before = kept.len();
            for (old, new) in &brandfetch.replaced_by {
                if kept.contains(old) && !kept.contains(new) {
                    kept.insert(new.clone());
                }
            }
            if kept.len() == before {
                break;
            }
        }
        for id in &kept {
            if let Some(icon) = brandfetch.icon_ids.get(id) {
                file_ids.insert(icon.clone());
            }
        }
        Ok(KeptAssets {
            assets: kept,
            icons: file_ids,
        })
    }
}

#[cfg(test)]
mod quota {
    use super::*;

    fn icon(shade: u8) -> Vec<u8> {
        td_host::icon_pack::pack_any(&image::RgbaImage::from_pixel(
            64,
            64,
            image::Rgba([shade * 40, 0, 0, 255]),
        ))
    }
    const ICON: u64 = td_host::icon_pack::FILE_BYTES as u64;

    fn store(files: u64) -> (tempfile::TempDir, AssetStore, LayoutStore, Clock) {
        let dir = tempfile::tempdir().unwrap();
        let layouts = LayoutStore::new(dir.path().join("layouts"));
        let clock = Clock::default();
        let assets = AssetStore::new(
            dir.path().join("assets"),
            Some(dir.path().to_owned()),
            layouts.clone(),
            clock.clone(),
            files * ICON,
        );
        (dir, assets, layouts, clock)
    }

    fn save_draft(dir: &std::path::Path, device: &str, layout: Layout) {
        let mut editor = crate::editor::Editor::open(dir.to_owned(), device).unwrap();
        editor.start(layout).unwrap();
        editor.persist().unwrap();
    }

    fn save_replacements(dir: &std::path::Path, pairs: &[(&str, &str)]) {
        let map: serde_json::Map<String, serde_json::Value> = pairs
            .iter()
            .map(|(old, new)| {
                (
                    (*old).to_owned(),
                    serde_json::Value::String((*new).to_owned()),
                )
            })
            .collect();
        let path = dir.join("brandfetch/provenance.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, serde_json::json!({ "replaced_by": map }).to_string()).unwrap();
    }

    fn layout_using(id: &str) -> Layout {
        Layout::parse(
            serde_json::json!({
                "schema":2,"name":"Kept","orientation":"landscape",
                "pages":[{"kind":"grid","id":"main","title":"Main","rows":1,"cols":1,
                "tiles":[{"id":"t0","label":"Kept","row":0,"col":0,"rowSpan":1,"colSpan":1,
                "icon":null,"asset":format!("sha256:{id}"),"action":{"type":"none"}}]}]
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap()
    }

    fn layout_using_file(id: &str) -> Layout {
        Layout::parse(
            serde_json::json!({
                "schema":2,"name":"Kept","orientation":"landscape",
                "pages":[{"kind":"grid","id":"main","title":"Main","rows":1,"cols":1,
                "tiles":[{"id":"t0","label":"Kept","row":0,"col":0,"rowSpan":1,"colSpan":1,
                "icon":format!("file:{id}"),"asset":null,"action":{"type":"none"}}]}]
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap()
    }

    const LATER: Duration = Duration::from_secs(2 * 60 * 60);

    #[test]
    fn refuses_past_the_quota_when_nothing_can_go() {
        let (_dir, assets, _, _) = store(2);
        assets.put(&icon(1)).unwrap();
        assets.put(&icon(2)).unwrap();
        match assets.put(&icon(3)) {
            Err(PutError::Full { limit, actual }) => {
                assert_eq!((limit, actual), (2 * ICON, 3 * ICON));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            assets.put(&icon(1)).ok(),
            Some(td_link::asset::asset_id(&icon(1)))
        );
    }

    #[test]
    fn sweeps_the_oldest_orphan_and_keeps_layout_and_pinned_assets() {
        let (_dir, assets, layouts, clock) = store(3);
        let kept = assets.put(&icon(1)).unwrap();
        clock.advance(Duration::from_secs(1));
        let pinned = assets.put(&icon(2)).unwrap();
        clock.advance(Duration::from_secs(1));
        let orphan = assets.put(&icon(3)).unwrap();
        layouts.put("mock0001", &layout_using(&kept)).unwrap();
        let _pin = assets.pin([pinned.clone()]);
        clock.advance(LATER);
        let newest = assets.put(&icon(4)).unwrap();
        assert!(assets.get(&kept).is_some());
        assert!(assets.get(&pinned).is_some());
        assert!(assets.get(&orphan).is_none());
        assert!(assets.get(&newest).is_some());
        assert!(matches!(assets.put(&icon(5)), Err(PutError::Full { .. })));
    }

    #[test]
    fn a_dropped_pin_lets_its_asset_go() {
        let (_dir, assets, _, clock) = store(1);
        let first = assets.put(&icon(1)).unwrap();
        let pin = assets.pin([first.clone()]);
        clock.advance(LATER);
        assert!(matches!(assets.put(&icon(2)), Err(PutError::Full { .. })));
        drop(pin);
        assets.put(&icon(2)).unwrap();
        assert!(assets.get(&first).is_none());
    }

    #[test]
    fn recently_used_assets_survive_and_reads_count_as_use() {
        let (_dir, assets, _, clock) = store(2);
        let read = assets.put(&icon(1)).unwrap();
        let unread = assets.put(&icon(2)).unwrap();
        clock.advance(LATER);
        assets.get(&read).unwrap();
        assets.put(&icon(3)).unwrap();
        assert!(assets.get(&unread).is_none());
        assert!(matches!(assets.put(&icon(4)), Err(PutError::Full { .. })));
    }

    #[test]
    fn files_from_an_earlier_run_count_and_go_first() {
        let (dir, assets, layouts, clock) = store(2);
        let old = assets.put(&icon(1)).unwrap();
        let used = assets.put(&icon(2)).unwrap();
        let again = AssetStore::new(
            dir.path().join("assets"),
            Some(dir.path().to_owned()),
            layouts,
            clock.clone(),
            2 * ICON,
        );
        again.get(&used).unwrap();
        clock.advance(LATER);
        again.put(&icon(3)).unwrap();
        assert!(again.get(&old).is_none());
        assert!(again.get(&used).is_some());
    }

    #[test]
    fn startup_preserves_unrelated_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let id = "a".repeat(64);
        let names = [
            ".foo.tmp".to_owned(),
            format!(".{id}.bin.worker.tmp"),
            format!(".{id}.bin..tmp"),
            format!(".{id}.bin.4294967296.tmp"),
            format!(".{id}.other.123.tmp"),
            format!(".{}.bin.123.tmp", "g".repeat(64)),
        ];
        for name in &names {
            std::fs::write(dir.path().join(name), b"unrelated").unwrap();
        }
        let stale = dir.path().join(format!(".{id}.bin.123.tmp"));
        std::fs::write(&stale, b"partial asset").unwrap();
        let nested = dir.path().join(format!(".{id}.bin.456.tmp"));
        std::fs::create_dir(&nested).unwrap();
        let _assets = AssetStore::new(
            dir.path().to_owned(),
            None,
            LayoutStore::new(dir.path().join("layouts")),
            Clock::default(),
            ICON,
        );
        for name in &names {
            assert_eq!(std::fs::read(dir.path().join(name)).unwrap(), b"unrelated");
        }
        assert!(!stale.exists());
        assert!(nested.is_dir());
    }

    #[test]
    fn startup_sweeps_stale_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let assets_dir = dir.path().join("assets");
        std::fs::create_dir_all(&assets_dir).unwrap();
        let stale_a = assets_dir.join(format!(".{}.bin.999.tmp", "a".repeat(64)));
        let stale_b = assets_dir.join(format!(
            ".{}.bin.{}.tmp",
            "b".repeat(64),
            std::process::id()
        ));
        let cached_icon = assets_dir.join("0123456789abcdef.bin");
        let existing_bytes = icon(1);
        let existing_id = td_link::asset::asset_id(&existing_bytes);
        let existing_asset = assets_dir.join(format!("{existing_id}.bin"));
        std::fs::write(&stale_a, vec![0u8; 3 * ICON as usize]).unwrap();
        std::fs::write(&stale_b, vec![0u8; 2 * ICON as usize]).unwrap();
        std::fs::write(&cached_icon, &existing_bytes).unwrap();
        std::fs::write(&existing_asset, &existing_bytes).unwrap();

        let layouts = LayoutStore::new(dir.path().join("layouts"));
        let clock = Clock::default();
        let assets = AssetStore::new(
            assets_dir.clone(),
            Some(dir.path().to_owned()),
            layouts,
            clock,
            2 * ICON,
        );

        assert!(!stale_a.exists());
        assert!(!stale_b.exists());
        assert!(cached_icon.exists());
        assert!(existing_asset.exists());

        assets.put(&icon(2)).unwrap();
        let asset_bytes_on_disk: u64 = std::fs::read_dir(&assets_dir)
            .unwrap()
            .flatten()
            .map(|e| e.metadata().unwrap().len())
            .sum();
        assert_eq!(asset_bytes_on_disk, 2 * ICON);
    }

    #[test]
    fn a_draft_keeps_its_asset_until_released() {
        let (dir, assets, _, clock) = store(2);
        let drafted = assets.put(&icon(1)).unwrap();
        clock.advance(Duration::from_secs(1));
        let orphan = assets.put(&icon(2)).unwrap();
        save_draft(dir.path(), "mock0001", layout_using(&drafted));
        clock.advance(LATER);

        let third = assets.put(&icon(3)).unwrap();
        assert!(assets.has(&drafted));
        assert!(!assets.has(&orphan));
        assert!(assets.has(&third));
        assert!(matches!(assets.put(&icon(4)), Err(PutError::Full { .. })));

        std::fs::remove_file(dir.path().join("editor-drafts-v1/mock0001.json")).unwrap();
        let fourth = assets.put(&icon(4)).unwrap();
        assert!(!assets.has(&drafted));
        assert!(assets.has(&third));
        assert!(assets.has(&fourth));
    }

    #[test]
    fn multi_hop_replacements_keep_the_whole_chain() {
        let (dir, assets, _, clock) = store(4);
        let a = assets.put(&icon(1)).unwrap();
        clock.advance(Duration::from_secs(1));
        let b = assets.put(&icon(2)).unwrap();
        clock.advance(Duration::from_secs(1));
        let c = assets.put(&icon(3)).unwrap();
        clock.advance(Duration::from_secs(1));
        let orphan = assets.put(&icon(4)).unwrap();
        save_draft(dir.path(), "mock0001", layout_using(&a));
        save_replacements(
            dir.path(),
            &[(a.as_str(), b.as_str()), (b.as_str(), c.as_str())],
        );
        clock.advance(LATER);

        let newest = assets.put(&icon(5)).unwrap();
        assert!(assets.has(&a));
        assert!(assets.has(&b));
        assert!(assets.has(&c));
        assert!(!assets.has(&orphan));
        assert!(assets.has(&newest));
        assert!(matches!(assets.put(&icon(6)), Err(PutError::Full { .. })));
    }

    #[test]
    fn a_replacement_cycle_terminates_and_keeps_both() {
        let (dir, assets, layouts, clock) = store(3);
        let a = assets.put(&icon(1)).unwrap();
        clock.advance(Duration::from_secs(1));
        let b = assets.put(&icon(2)).unwrap();
        clock.advance(Duration::from_secs(1));
        let orphan = assets.put(&icon(3)).unwrap();
        layouts.put("mock0001", &layout_using(&a)).unwrap();
        save_replacements(
            dir.path(),
            &[(a.as_str(), b.as_str()), (b.as_str(), a.as_str())],
        );
        clock.advance(LATER);

        let newest = assets.put(&icon(4)).unwrap();
        assert!(assets.has(&a));
        assert!(assets.has(&b));
        assert!(!assets.has(&orphan));
        assert!(assets.has(&newest));
        assert!(matches!(assets.put(&icon(5)), Err(PutError::Full { .. })));
    }

    #[test]
    fn an_invalid_draft_does_not_block_eviction() {
        let (dir, assets, _, clock) = store(2);
        let first = assets.put(&icon(1)).unwrap();
        clock.advance(Duration::from_secs(1));
        let second = assets.put(&icon(2)).unwrap();
        let drafts = dir.path().join("editor-drafts-v1");
        std::fs::create_dir_all(&drafts).unwrap();
        std::fs::write(
            drafts.join("mock0001.json"),
            format!(r#"{{"broken":"sha256:{first}""#),
        )
        .unwrap();
        clock.advance(LATER);

        let third = assets.put(&icon(3)).unwrap();
        assert!(!assets.has(&first));
        assert!(assets.has(&second));
        assert!(assets.has(&third));
    }

    #[test]
    fn an_unreadable_drafts_folder_defers_eviction() {
        let (dir, assets, _, clock) = store(2);
        let first = assets.put(&icon(1)).unwrap();
        clock.advance(Duration::from_secs(1));
        let second = assets.put(&icon(2)).unwrap();
        std::fs::write(dir.path().join("editor-drafts-v1"), b"not a directory").unwrap();
        clock.advance(LATER);

        assert!(matches!(
            assets.put(&icon(3)),
            Err(PutError::Full { limit, actual }) if (limit, actual) == (2 * ICON, 3 * ICON)
        ));
        assert!(assets.has(&first));
        assert!(assets.has(&second));
    }

    #[test]
    fn an_old_unreferenced_icon_cache_copy_is_evicted_before_a_newer_asset() {
        let (_dir, assets, _, clock) = store(2);
        let old_icon = assets.put_icon(&icon(1)).unwrap();
        clock.advance(Duration::from_secs(1));
        let newer_asset = assets.put(&icon(2)).unwrap();
        clock.advance(LATER);

        let newest = assets.put(&icon(3)).unwrap();
        assert!(!assets.has(&old_icon));
        assert!(assets.get(&old_icon).is_none());
        assert!(assets.has(&newer_asset));
        assert!(assets.has(&newest));
    }

    #[test]
    fn an_icon_cache_copy_named_by_a_stored_layout_survives_the_sweep() {
        let (_dir, assets, layouts, clock) = store(2);
        let kept_icon = assets.put_icon(&icon(1)).unwrap();
        clock.advance(Duration::from_secs(1));
        let orphan_asset = assets.put(&icon(2)).unwrap();
        layouts
            .put("mock0001", &layout_using_file(&kept_icon))
            .unwrap();
        clock.advance(LATER);

        let newest = assets.put(&icon(3)).unwrap();
        assert!(assets.has(&kept_icon));
        assert!(!assets.has(&orphan_asset));
        assert!(assets.has(&newest));
        assert!(matches!(assets.put(&icon(4)), Err(PutError::Full { .. })));
    }

    #[test]
    fn an_icon_cache_copy_named_only_by_a_draft_survives_the_sweep() {
        let (dir, assets, _, clock) = store(2);
        let drafted_icon = assets.put_icon(&icon(1)).unwrap();
        clock.advance(Duration::from_secs(1));
        let orphan_asset = assets.put(&icon(2)).unwrap();
        save_draft(dir.path(), "mock0001", layout_using_file(&drafted_icon));
        clock.advance(LATER);

        let third = assets.put(&icon(3)).unwrap();
        assert!(assets.has(&drafted_icon));
        assert!(!assets.has(&orphan_asset));
        assert!(assets.has(&third));
        assert!(matches!(assets.put(&icon(4)), Err(PutError::Full { .. })));

        std::fs::remove_file(dir.path().join("editor-drafts-v1/mock0001.json")).unwrap();
        let fourth = assets.put(&icon(4)).unwrap();
        assert!(!assets.has(&drafted_icon));
        assert!(assets.has(&third));
        assert!(assets.has(&fourth));
    }
}
