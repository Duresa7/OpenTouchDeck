//! Search icon sources for the Layout editor and prepare the chosen icon as an Asset.

use crate::{
    companion::{Change, Handle, RecvError},
    features::{
        assets::{self, AssetError, AssetRef, IconSource},
        brandfetch::{BrandfetchError, BrandfetchLogo, LogoTheme, LogoType},
    },
};
use parking_lot::Mutex;
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use td_core::{app_dirs::Dirs, settings::AppSettings};
use td_host::{catalog, deck_assets::decode_tdi1, icon_pack, icons, packs::PackHit};
use tokio::{sync::watch, task::JoinHandle};

pub const PACK_DEBOUNCE: Duration = Duration::from_millis(150);
pub const BRAND_DEBOUNCE: Duration = Duration::from_millis(400);
pub const LOCAL_LIMIT: usize = 48;
pub const BRAND_LIMIT: usize = 10;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    Builtin,
    Packs,
    Brandfetch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    PacksOff,
    NoPacks,
    BrandfetchOff,
    NoCredentials,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    RateLimited,
    BadQuery,
    Offline,
    Unavailable,
    KeyRefused,
    Quota,
    RenderFailed,
    StoreFull,
    Worker,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thumb {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// `builtin:<asset id>`, `iconify:<prefix>/<name>` or `brand:<domain or brand id>`.
    pub key: String,
    pub name: String,
    /// Pack name or domain.
    pub detail: String,
    pub attribution: String,
    pub thumb: Option<Thumb>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IconPickerView {
    pub source: Source,
    pub unavailable: Option<Unavailable>,
    pub query: String,
    pub hits: Vec<Hit>,
    pub searching: bool,
    /// A search for `query` finished.
    pub searched: bool,
    pub problem: Option<Problem>,
    /// Key of the hit being prepared.
    pub preparing: Option<String>,
}

#[derive(Clone)]
pub struct IconPickerSession {
    inner: Arc<Inner>,
    dirs: Dirs,
    // When both locks are needed, take this before the watch write lock.
    // Search tasks only hold Inner, so dropping the last session drops their owner.
    pick_work: Arc<Mutex<PickWork>>,
}

struct Inner {
    handle: Handle,
    view: watch::Sender<IconPickerView>,
    // Advance the generation under the watch value's write lock, so a new query or close
    // cannot race the check just before old results would be published.
    generation: AtomicU64,
    #[cfg(test)]
    pack_searches: Mutex<Vec<String>>,
}

#[derive(Default)]
struct PickWork {
    job: Option<String>,
    queued_search_now: Option<bool>,
    search: Option<JoinHandle<()>>,
}

impl PickWork {
    fn abort_search(&mut self) {
        if let Some(search) = self.search.take() {
            search.abort();
        }
    }
}

impl Drop for PickWork {
    fn drop(&mut self) {
        self.abort_search();
    }
}

enum SearchResult {
    Unavailable(Unavailable),
    Idle,
    Hits(Vec<Hit>),
}

impl IconPickerSession {
    pub fn new(handle: Handle) -> Self {
        Self {
            dirs: Dirs {
                config: handle.editor_root.join("config"),
            },
            pick_work: Arc::default(),
            inner: Arc::new(Inner {
                handle,
                view: watch::channel(IconPickerView::default()).0,
                generation: AtomicU64::new(0),
                #[cfg(test)]
                pack_searches: Default::default(),
            }),
        }
    }

    /// Uses the Brandfetch page's settings directory. Call before opening the picker.
    pub fn with_settings(mut self, dirs: Dirs) -> Self {
        self.dirs = dirs;
        self
    }

    pub fn view(&self) -> IconPickerView {
        self.inner.view.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<IconPickerView> {
        self.inner.view.subscribe()
    }

    /// Reads source availability and runs its empty-query search.
    pub async fn open(&self, source: Source) {
        let generation = self.reset(IconPickerView {
            source,
            searching: source != Source::Brandfetch,
            ..Default::default()
        });
        self.inner
            .run_search(&self.dirs, source, String::new(), generation)
            .await;
    }

    /// Debounces by source. Enter skips the debounce. During a pick, the latest query
    /// appears in the view immediately and runs when the pick finishes.
    pub async fn search(&self, query: String, now: bool) {
        let query = query.trim().to_owned();
        let mut request = None;
        {
            let mut pick_work = self.pick_work.lock();
            self.inner.view.send_modify(|view| {
                view.query.clone_from(&query);
                if view.preparing.is_some() {
                    view.searched = false;
                    pick_work.queued_search_now = Some(now);
                } else {
                    request = Some((view.source, self.begin_search(view)));
                }
            });
        }
        if let Some((source, generation)) = request {
            self.inner
                .search_query(&self.dirs, source, query, generation, now)
                .await;
        }
    }

    fn begin_search(&self, view: &mut IconPickerView) -> u64 {
        view.hits.clear();
        view.searching = view.unavailable.is_none()
            && (view.source != Source::Brandfetch || brand_query(&view.query));
        view.searched = false;
        view.problem = None;
        self.inner.next_generation()
    }

    /// Prepares a hit through the Companion's RenderJob queue.
    /// An unknown key returns `Problem::Worker`. While a pick is preparing, further picks
    /// return `Problem::Worker` and leave the view and active pick alone.
    pub async fn pick(&self, key: &str) -> Result<String, Problem> {
        let handle = &self.inner.handle;
        let changes = handle.observe();
        let (generation, id) = {
            let mut pick_work = self.pick_work.lock();
            {
                let view = self.inner.view.borrow();
                if view.preparing.is_some() || !view.hits.iter().any(|hit| hit.key == key) {
                    return Err(Problem::Worker);
                }
            }
            let started = icon_source(key)
                .ok_or(Problem::RenderFailed)
                .and_then(|pick| {
                    assets::start_icon(handle, pick).map_err(|error| match error {
                        AssetError::StoreFull { .. } => Problem::StoreFull,
                        AssetError::Job(_) => Problem::Worker,
                        _ => Problem::RenderFailed,
                    })
                })
                .map(|job| {
                    pick_work.job = Some(job.id.clone());
                    (self.inner.generation.load(Ordering::SeqCst), job.id)
                });
            self.inner.view.send_modify(|view| {
                view.preparing = started.is_ok().then(|| key.into());
                view.problem = started.as_ref().err().copied();
            });
            started?
        };
        let result = self.wait_for_pick(&id, changes).await;
        let mut pick_work = self.pick_work.lock();
        let mut request = None;
        let published = self.inner.view.send_if_modified(|view| {
            if !self.inner.is_current(generation) {
                return false;
            }
            pick_work.job = None;
            view.preparing = None;
            if let Some(now) = pick_work.queued_search_now.take() {
                request = Some((
                    view.source,
                    view.query.clone(),
                    self.begin_search(view),
                    now,
                ));
            }
            view.problem = result.as_ref().err().copied();
            true
        });
        if !published {
            return Err(Problem::Worker);
        }
        if let Some((source, query, generation, now)) = request {
            let inner = self.inner.clone();
            let dirs = self.dirs.clone();
            pick_work.abort_search();
            pick_work.search = Some(tokio::spawn(async move {
                inner
                    .search_query(&dirs, source, query, generation, now)
                    .await;
            }));
        }
        result
    }

    /// Cancels a pending pick, invalidates searches and clears the view.
    pub fn close(&self) {
        self.reset(IconPickerView::default());
    }

    fn reset(&self, next: IconPickerView) -> u64 {
        let mut pick_work = self.pick_work.lock();
        let mut generation = 0;
        self.inner.view.send_modify(|view| {
            generation = self.inner.next_generation();
            *view = next;
        });
        pick_work.abort_search();
        pick_work.queued_search_now = None;
        if let Some(id) = pick_work.job.take() {
            let _ = self.inner.handle.jobs.cancel(&id);
        }
        generation
    }

    /// Gets the TDI1 bytes of a `file:<id>` icon from this PC's Asset store.
    pub fn icon_file(&self, icon: &str) -> Option<Vec<u8>> {
        let id = icon.strip_prefix("file:")?;
        self.inner
            .handle
            .assets
            .get(id)
            .filter(|file| icon_pack::is_icon(file))
    }

    async fn wait_for_pick(
        &self,
        id: &str,
        mut changes: tokio::sync::broadcast::Receiver<Change>,
    ) -> Result<String, Problem> {
        let handle = &self.inner.handle;
        let finished = loop {
            if let Some(job) = handle.jobs.get(id)
                && job.state.finished()
            {
                break job;
            }
            match changes.recv().await {
                Ok(Change::JobUpdated(update))
                    if update.0.id == id && update.0.state.finished() =>
                {
                    break update.0;
                }
                Err(RecvError::Closed) => return Err(Problem::Worker),
                Ok(_) | Err(RecvError::Lagged(_)) => {}
            }
        };
        if let Some(error) = finished.error {
            return Err(match error.code.as_str() {
                "asset.store_full" => Problem::StoreFull,
                "brandfetch.key_refused" => Problem::KeyRefused,
                "brandfetch.quota" => Problem::Quota,
                "brandfetch.unavailable" => Problem::Unavailable,
                "internal" | "job.cancelled" => Problem::Worker,
                _ => Problem::RenderFailed,
            });
        }
        let result = finished.result.ok_or(Problem::Worker)?;
        let asset: AssetRef = serde_json::from_value(result).map_err(|_| Problem::Worker)?;
        Ok(format!("file:{}", asset.id))
    }
}

impl Inner {
    fn next_generation(&self) -> u64 {
        self.generation
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1)
    }

    fn is_current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == generation
    }

    async fn search_query(
        self: &Arc<Self>,
        dirs: &Dirs,
        source: Source,
        query: String,
        generation: u64,
        now: bool,
    ) {
        if !now && (source != Source::Brandfetch || brand_query(&query)) {
            let delay = match source {
                Source::Builtin | Source::Packs => PACK_DEBOUNCE,
                Source::Brandfetch => BRAND_DEBOUNCE,
            };
            let mut view = self.view.subscribe();
            tokio::select! {
                biased;
                _ = view.wait_for(|_| !self.is_current(generation)) => return,
                _ = tokio::time::sleep(delay) => {}
            }
        }
        self.run_search(dirs, source, query, generation).await;
    }

    async fn run_search(
        self: &Arc<Self>,
        dirs: &Dirs,
        source: Source,
        query: String,
        generation: u64,
    ) {
        if !self.is_current(generation) {
            return;
        }
        let packs_enabled = if source == Source::Packs {
            self.handle.icon_packs().enabled().await
        } else {
            Ok(true)
        };
        let outcome = match packs_enabled {
            Ok(true) => {
                let work = self.clone();
                let dirs = dirs.clone();
                match tokio::task::spawn_blocking(move || {
                    work.is_current(generation)
                        .then(|| work.lookup(&dirs, source, &query))
                })
                .await
                {
                    Ok(Some(outcome)) => outcome,
                    Ok(None) => return,
                    Err(_) => Err(Problem::Worker),
                }
            }
            Ok(false) => Ok(SearchResult::Unavailable(Unavailable::PacksOff)),
            Err(_) => Err(Problem::Worker),
        };
        self.view.send_if_modified(|view| {
            if !self.is_current(generation) {
                return false;
            }
            view.searching = false;
            view.unavailable = None;
            match outcome {
                Ok(SearchResult::Unavailable(reason)) => view.unavailable = Some(reason),
                Ok(SearchResult::Idle) => {}
                Ok(SearchResult::Hits(hits)) => {
                    view.hits = hits;
                    view.searched = true;
                }
                Err(problem) => {
                    view.problem = Some(problem);
                    view.searched = source != Source::Brandfetch || brand_query(&view.query);
                }
            }
            true
        });
    }

    fn lookup(&self, dirs: &Dirs, source: Source, query: &str) -> Result<SearchResult, Problem> {
        let handle = &self.handle;
        match source {
            Source::Builtin => Ok(SearchResult::Hits(builtin_hits(query))),
            Source::Packs => {
                if !handle.packs.list().iter().any(|pack| pack.installed) {
                    return Ok(SearchResult::Unavailable(Unavailable::NoPacks));
                }
                #[cfg(test)]
                self.pack_searches.lock().push(query.into());
                let hits = handle.packs.search(query, None, LOCAL_LIMIT);
                Ok(SearchResult::Hits(
                    hits.into_iter()
                        .map(|(_, hit)| pack_hit(handle, hit))
                        .collect(),
                ))
            }
            Source::Brandfetch => {
                let settings = AppSettings::load(dirs).map_err(|_| Problem::Worker)?;
                if !settings.brandfetch_enabled {
                    return Ok(SearchResult::Unavailable(Unavailable::BrandfetchOff));
                }
                let status = handle.brandfetch.status().map_err(|_| Problem::Worker)?;
                if status.client_id.is_none() || !status.key_set {
                    return Ok(SearchResult::Unavailable(Unavailable::NoCredentials));
                }
                if !brand_query(query) {
                    return Ok(SearchResult::Idle);
                }
                let hits = match handle.brandfetch.search(query, BRAND_LIMIT) {
                    Ok(hits) => hits,
                    Err(BrandfetchError::NoClientId) => {
                        return Ok(SearchResult::Unavailable(Unavailable::NoCredentials));
                    }
                    Err(BrandfetchError::RateLimited) => return Err(Problem::RateLimited),
                    Err(BrandfetchError::BadQuery) => return Err(Problem::BadQuery),
                    Err(BrandfetchError::Offline) => return Err(Problem::Offline),
                    Err(_) => return Err(Problem::Unavailable),
                };
                Ok(SearchResult::Hits(
                    hits.into_iter()
                        .map(|hit| Hit {
                            key: format!("brand:{}", hit.brand_id),
                            name: hit.name.unwrap_or_else(|| hit.domain.clone()),
                            detail: hit.domain,
                            attribution: String::new(),
                            thumb: None,
                        })
                        .collect(),
                ))
            }
        }
    }
}

fn brand_query(query: &str) -> bool {
    query.chars().nth(1).is_some()
}

fn icon_source(key: &str) -> Option<IconSource> {
    let (source, id) = key.split_once(':')?;
    match source {
        "builtin" => Some(IconSource::Builtin { id: id.into() }),
        "iconify" => {
            let (prefix, name) = id.split_once('/')?;
            Some(IconSource::Pack {
                prefix: prefix.into(),
                name: name.into(),
            })
        }
        "brand" => Some(IconSource::Brandfetch(BrandfetchLogo {
            brand: id.into(),
            logo_type: LogoType::Icon,
            theme: LogoTheme::Auto,
            padding: 0,
            background: None,
            tint: None,
        })),
        _ => None,
    }
}

fn builtin_hits(query: &str) -> Vec<Hit> {
    let query = query.to_lowercase();
    let mut hits: Vec<_> = icons::builtin()
        .iter()
        .filter_map(|icon| {
            if query.is_empty() {
                return Some((0, icon));
            }
            let terms = [&icon.name, &icon.label].into_iter().chain(&icon.tags);
            catalog::rank(&query, terms).map(|rank| (rank, icon))
        })
        .collect();
    // The sort is stable, so an empty query keeps the built-in index order.
    hits.sort_by_key(|(rank, _)| *rank);
    hits.into_iter()
        .take(LOCAL_LIMIT)
        .map(|(_, icon)| Hit {
            key: format!("builtin:{}", icon.id),
            name: icon.label.clone(),
            detail: "Built-in".into(),
            attribution: String::new(),
            thumb: decode_tdi1(&icon.file).ok().map(Thumb::from),
        })
        .collect()
}

fn pack_hit(handle: &Handle, hit: PackHit) -> Hit {
    let mut attribution = if hit.attribution {
        format!(
            "Icons from {} by {} ({}); resized, padded or tinted.",
            hit.pack, hit.author.name, hit.license.title
        )
    } else {
        let license = hit.license.spdx.as_deref().unwrap_or(&hit.license.title);
        format!("Icons from {} ({license}).", hit.pack)
    };
    if hit.brands {
        attribution.push_str(" Logos belong to their owners.");
    }
    let thumb = handle
        .packs
        .render(&hit.prefix, &hit.name, catalog::Options::default())
        .ok()
        .map(Thumb::from);
    Hit {
        key: format!("iconify:{}/{}", hit.prefix, hit.name),
        name: hit.name,
        detail: hit.pack,
        attribution,
        thumb,
    }
}

impl From<image::RgbaImage> for Thumb {
    fn from(image: image::RgbaImage) -> Self {
        let (width, height) = image.dimensions();
        Self {
            width,
            height,
            rgba: image.into_raw().into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        companion::{Companion, Config},
        features::brandfetch::{API_BASE, ApiKey, FixtureHttp, Http, Response},
        jobs::JobState,
    };

    struct Rig {
        picker: IconPickerSession,
        handle: Handle,
        _companion: Companion,
        dir: tempfile::TempDir,
    }

    impl Rig {
        async fn start() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let companion = Companion::start(Config::mock(dir.path().to_owned()))
                .await
                .unwrap();
            let handle = companion.handle();
            Self {
                picker: handle.icon_picker(),
                handle,
                _companion: companion,
                dir,
            }
        }

        fn set_brandfetch_enabled(&self, enabled: bool) {
            AppSettings::set_brandfetch_enabled(
                &Dirs {
                    config: self.dir.path().join("config"),
                },
                enabled,
            )
            .unwrap();
        }

        fn enable_brandfetch(&self) {
            self.set_brandfetch_enabled(true);
            self.handle
                .brandfetch()
                .save_client_id("test-client-id".into())
                .unwrap();
            self.handle
                .brandfetch()
                .save_key("test-api-key".into())
                .unwrap();
        }

        fn install_pack(&self) {
            self.handle
                .packs
                .import(
                    br#"{"prefix":"test-picker","info":{"name":"Test icons"},"icons":{
                        "mail":{"body":"<path fill=\"currentColor\" d=\"M1 1h14v10H1z\"/>"},
                        "play":{"body":"<path fill=\"currentColor\" d=\"M2 1l12 7-12 7z\"/>"}
                    }}"#,
                )
                .unwrap();
        }
    }

    #[derive(Default)]
    struct RecordingHttp {
        requests: parking_lot::Mutex<Vec<(String, bool)>>,
        status: Option<u16>,
        offline: bool,
    }

    impl Http for RecordingHttp {
        fn get(&self, url: &str, bearer: Option<&ApiKey>) -> Result<Response, String> {
            self.requests.lock().push((url.into(), bearer.is_some()));
            if self.offline {
                return Err("fixture is offline".into());
            }
            if let Some(status) = self.status {
                return Ok(Response {
                    status,
                    reason: None,
                    body: vec![],
                });
            }
            FixtureHttp.get(url, bearer)
        }
    }

    #[tokio::test]
    async fn two_quick_queries_search_once_with_the_last() {
        let rig = Rig::start().await;
        rig.install_pack();
        rig.picker.open(Source::Packs).await;
        rig.picker.inner.pack_searches.lock().clear();
        tokio::time::pause();

        let first = rig.picker.search("mail".into(), false);
        tokio::pin!(first);
        assert!(futures_util::poll!(&mut first).is_pending());
        tokio::time::advance(Duration::from_millis(50)).await;
        let last = rig.picker.search("play".into(), false);
        tokio::pin!(last);
        assert!(futures_util::poll!(&mut last).is_pending());

        first.await;
        last.await;
        assert_eq!(&*rig.picker.inner.pack_searches.lock(), &["play"]);
        let view = rig.picker.view();
        assert_eq!(view.query, "play");
        assert!(view.searched);
        assert_eq!(view.hits.len(), 1);
        assert_eq!(view.hits[0].key, "iconify:test-picker/play");
    }

    #[tokio::test]
    async fn brandfetch_is_unavailable_without_both_credentials() {
        let rig = Rig::start().await;
        let brandfetch = rig.handle.brandfetch();
        rig.set_brandfetch_enabled(true);

        rig.picker.open(Source::Brandfetch).await;
        assert_eq!(
            rig.picker.view().unavailable,
            Some(Unavailable::NoCredentials)
        );
        brandfetch.save_client_id("test-client-id".into()).unwrap();
        rig.picker.open(Source::Brandfetch).await;
        assert_eq!(
            rig.picker.view().unavailable,
            Some(Unavailable::NoCredentials)
        );
        brandfetch.forget_client_id().unwrap();
        brandfetch.save_key("test-api-key".into()).unwrap();
        rig.picker.open(Source::Brandfetch).await;
        assert_eq!(
            rig.picker.view().unavailable,
            Some(Unavailable::NoCredentials)
        );

        rig.set_brandfetch_enabled(false);
        rig.picker.open(Source::Brandfetch).await;
        assert_eq!(
            rig.picker.view().unavailable,
            Some(Unavailable::BrandfetchOff)
        );
    }

    #[tokio::test]
    async fn brandfetch_uses_the_window_settings_directory() {
        let rig = Rig::start().await;
        let dirs = Dirs {
            config: rig.dir.path().join("window-settings"),
        };
        AppSettings::set_brandfetch_enabled(&dirs, true).unwrap();
        let picker = rig.handle.icon_picker().with_settings(dirs);

        picker.open(Source::Brandfetch).await;
        assert_eq!(picker.view().unavailable, Some(Unavailable::NoCredentials));
    }

    #[tokio::test]
    async fn a_one_letter_brand_query_sends_nothing() {
        let rig = Rig::start().await;
        rig.enable_brandfetch();
        let http = Arc::new(RecordingHttp::default());
        rig.handle.brandfetch().use_http(http.clone());
        rig.picker.open(Source::Brandfetch).await;
        tokio::time::pause();

        rig.picker.search(" m ".into(), false).await;
        rig.picker.search("m".into(), true).await;
        assert!(http.requests.lock().is_empty());
        let view = rig.picker.view();
        assert!(view.hits.is_empty());
        assert!(!view.searching && !view.searched);
    }

    #[tokio::test]
    async fn search_errors_map_to_problems() {
        let rig = Rig::start().await;
        rig.enable_brandfetch();
        rig.picker.open(Source::Brandfetch).await;
        for (status, expected) in [
            (Some(429), Problem::RateLimited),
            (Some(400), Problem::BadQuery),
            (Some(500), Problem::Unavailable),
            (None, Problem::Offline),
        ] {
            rig.handle.brandfetch().use_http(Arc::new(RecordingHttp {
                status,
                offline: status.is_none(),
                ..Default::default()
            }));
            rig.picker.search("example".into(), true).await;
            assert_eq!(rig.picker.view().problem, Some(expected));
        }
    }

    #[tokio::test]
    async fn picking_a_pack_icon_stores_a_tdi1_asset() {
        let rig = Rig::start().await;
        rig.install_pack();
        rig.picker.open(Source::Packs).await;
        let file = rig.picker.pick("iconify:test-picker/mail").await.unwrap();
        let id = file.strip_prefix("file:").unwrap();
        assert_eq!(id.len(), 16);
        assert!(
            id.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        assert!(rig.picker.icon_file(&file).unwrap().starts_with(b"TDI1"));
    }

    #[tokio::test]
    async fn a_brand_pick_records_the_logo_for_refresh() {
        let rig = Rig::start().await;
        rig.enable_brandfetch();
        rig.picker.open(Source::Brandfetch).await;
        rig.picker.search("example".into(), true).await;
        let view = rig.picker.view();
        let hit = view
            .hits
            .iter()
            .find(|hit| hit.detail == "music.example")
            .unwrap();
        let file = rig.picker.pick(&hit.key).await.unwrap();
        assert!(rig.picker.icon_file(&file).unwrap().starts_with(b"TDI1"));
        assert_eq!(rig.handle.brandfetch().status().unwrap().logos, 1);
    }

    #[tokio::test]
    async fn closing_during_a_pick_cancels_its_job() {
        let rig = Rig::start().await;
        rig.enable_brandfetch();
        let http = Arc::new(RecordingHttp::default());
        rig.handle.brandfetch().use_http(http.clone());
        rig.picker.open(Source::Brandfetch).await;
        rig.picker.search("example".into(), true).await;
        let view = rig.picker.view();
        let jobs = &rig.handle.jobs;
        jobs.hold();

        let pick = rig.picker.pick(&view.hits[0].key);
        tokio::pin!(pick);
        let pending = futures_util::poll!(&mut pick);
        let active = jobs.list();
        rig.picker.close();
        jobs.release();

        assert!(pending.is_pending());
        assert!(rig.picker.view().preparing.is_none());
        assert_eq!(active.len(), 1);
        assert_eq!(pick.await, Err(Problem::Worker));
        assert_eq!(jobs.get(&active[0].id).unwrap().state, JobState::Cancelled);
        assert!(http.requests.lock().iter().all(|(_, bearer)| !bearer));
    }

    #[tokio::test]
    async fn brand_search_never_sends_the_key() {
        let rig = Rig::start().await;
        rig.enable_brandfetch();
        let http = Arc::new(RecordingHttp::default());
        rig.handle.brandfetch().use_http(http.clone());
        rig.picker.open(Source::Brandfetch).await;
        rig.picker.search("example / music".into(), true).await;
        assert_eq!(
            &*http.requests.lock(),
            &[(
                format!("{API_BASE}/v2/search/example%20%2F%20music?c=test-client-id&limit=10"),
                false
            )],
        );
        let view = rig.picker.view();
        assert_eq!(view.hits.len(), 3);
        assert_eq!(view.hits[2].name, "nameless.example");
        assert!(view.hits.iter().all(|hit| hit.thumb.is_none()));
    }
}
