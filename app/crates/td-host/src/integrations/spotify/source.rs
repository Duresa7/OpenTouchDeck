//! Registry descriptor and source contract for the Companion's Spotify worker.

use super::{
    ID,
    api::{HttpSpotifyApi, SpotifyApi},
    model::{
        Artwork, ConnectDeviceId, ConnectTarget, ConnectionPhase, ItemUri, PlaybackQueue,
        PlaybackSnapshot, PlaylistUri, RepeatMode, SpotifyError, SpotifyPageIntent,
        SpotifyPageModel, UnavailableReason,
    },
    oauth::{Authorization, Browser, HttpTokenEndpoint, SystemBrowser, TokenEndpoint, TokenGrant},
    tokens::{self, AccessToken, SecretTokenStore, SpotifyTokens, TokenDeps},
};
use crate::{
    integrations::{
        ConfigField, Control, ControlError, DataStream, Delivery, Environment, Error, Integration,
        IntegrationStatus, IntegrationSummary, IntegrationView, LiveSample, PresetTile,
        Registration,
    },
    sources::Reading,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Condvar, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use td_core::Layout;
use td_core::layout::{Action, Page, StreamType, Tile, TileRender};

pub mod copy;
mod engine;
pub mod fake;
#[cfg(test)]
mod tests;

pub use engine::{
    BACKOFF_MAX, BACKOFF_MIN, CACHE_TTL, Clock, Deps, Done, Engine, FileSettings, HEARTBEAT,
    IDLE_INTERVAL, LIVE_TTL_MS, MemorySettings, PAUSED_INTERVAL, PLAYBACK_FLOOR, PLAYING_INTERVAL,
    POLL_JITTER, QUEUE_FLOOR, RATE_LIMIT_CAP, RATE_LIMIT_DEFAULT, READ_RETRY, RECONCILE_DELAY,
    REQUEST_SPACING, RETRY_AFTER_JITTER, STALE_INTERVALS, SettingsStore, SystemClock,
    TARGETS_FLOOR, TRACE_ENV, extrapolate, normalize_playlist, valid_client_id,
};

/// One switch for physical Device delivery and controls. Enable only after the
/// Spotify Terms decision and an attributed renderer for those Devices.
pub const ALLOW_PHYSICAL_SPOTIFY_DEVICES: bool = false;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Pc,
    VirtualDevice,
    PhysicalDevice,
}

pub fn device_eligibility(surface: Surface) -> Result<(), UnavailableReason> {
    if matches!(surface, Surface::PhysicalDevice) && !ALLOW_PHYSICAL_SPOTIFY_DEVICES {
        Err(UnavailableReason::PhysicalDevice)
    } else {
        Ok(())
    }
}

/// The Tile panel and Device push path use the same typed reason.
pub fn tile_eligibility(tile: &Tile, surface: Surface) -> Result<(), UnavailableReason> {
    if matches!(&tile.action, Action::Widget { source, .. } if source == ID) {
        device_eligibility(surface)
    } else {
        Ok(())
    }
}

/// Session-scoped Page report matched to the Layout the Device currently shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisiblePage {
    pub device_id: String,
    pub session: u64,
    pub page_id: String,
    pub surface: Surface,
    pub now_playing: bool,
    pub up_next: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Demand {
    pub pages: Vec<VisiblePage>,
    pub plugin_preview: bool,
    pub queue_preview: bool,
}

impl Demand {
    pub fn needs_playback(&self) -> bool {
        self.plugin_preview
            || self.pages.iter().any(|page| {
                (page.now_playing || page.up_next) && device_eligibility(page.surface).is_ok()
            })
    }

    pub fn needs_queue(&self) -> bool {
        (self.plugin_preview && self.queue_preview)
            || self
                .pages
                .iter()
                .any(|page| page.up_next && device_eligibility(page.surface).is_ok())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpotifySettings {
    pub enabled: bool,
    pub client_id: String,
    pub playlists: Vec<super::model::PlaylistShortcut>,
}

/// The existing Companion Integration session owns publication and calls these methods.
/// Browser consent, polling and playback actions run outside the registry and UI locks.
pub trait SpotifySource: Send + Sync {
    fn set_demand(&self, demand: Demand);
    fn page(&self) -> SpotifyPageModel;
    fn dispatch(&self, intent: SpotifyPageIntent) -> Result<(), SpotifyError>;
}

/// The Integration stream a Tile binds that makes it an Up next Tile.
pub const UP_NEXT_STREAM: &str = "up_next";
/// The Now playing streams. All but the first four are numbers sent only while known.
const NOW_PLAYING_STREAMS: [&str; 10] = [
    "title", "artist", "cover", "state", "shuffle", "repeat", "volume", "progress", "duration",
    "liked",
];
/// The numeric Now playing streams the Spotify look adds to the four every Now playing Tile binds.
const TILE_NUMBERS: [&str; 6] = [
    "shuffle", "repeat", "volume", "progress", "duration", "liked",
];

/// Brings saved Spotify Now playing Tiles up to the preset's streams. A Tile saved before the
/// preset gained its numbers declares only title, artist, cover and state, and a Device takes
/// only the streams a Tile declares. Adds the missing numbers and changes nothing else, and
/// never touches another Tile. Returns whether a Tile changed. Physical Devices refuse Spotify
/// Tiles, so never call it for a Layout bound for one.
pub fn upgrade_now_playing(layout: &mut Layout) -> bool {
    let mut changed = false;
    for page in &mut layout.pages {
        let Page::Grid { tiles, .. } = page else {
            continue;
        };
        for tile in tiles {
            let spotify = matches!(&tile.action, Action::Widget { source, .. } if source == ID);
            if !spotify || tile.render != Some(TileRender::NowPlaying) {
                continue;
            }
            let Some(streams) = tile.streams.as_mut() else {
                continue;
            };
            for stream in TILE_NUMBERS {
                if !streams.contains_key(stream) {
                    streams.insert(stream.into(), StreamType::Number);
                    changed = true;
                }
            }
        }
    }
    changed
}

/// What a Spotify Tile on a visible Page asks for: `(now_playing, up_next)`.
pub fn tile_demand(tile: &Tile) -> Option<(bool, bool)> {
    let Action::Widget { source, field, .. } = &tile.action else {
        return None;
    };
    if source != ID {
        return None;
    }
    let up_next = field == UP_NEXT_STREAM;
    let now_playing = tile.render == Some(TileRender::NowPlaying)
        || NOW_PLAYING_STREAMS.contains(&field.as_str());
    Some((now_playing, up_next))
}

/// The Spotify source: one account's scheduler, worker thread and action pipeline. The Companion reaches it through
/// the registry for demand and the Plugin page, and through [`Control`] for Live tiles and Device presses.
pub struct Spotify {
    engine: Arc<Engine>,
    worker: Option<Arc<Signal>>,
    /// Opens what a Tile's cover or title links to in the default app: the Spotify app or the web player.
    /// It opens nothing until [`Self::with_links`] sets the transport's browser.
    links: Arc<dyn Browser>,
}

/// The Now playing part that opens what's playing in Spotify: a tap on the cover or the title.
pub const OPEN: &str = td_core::live::OPEN_PART;

/// Now playing parts only the Spotify look draws, besides [`OPEN`], `shuffle` and `repeat`. They reach
/// [`Control::act`]. A drag on the volume or progress bar reaches [`Control::set`] instead.
pub const TILE_PARTS: [&str; 3] = ["volume_down", "volume_up", "like"];

/// The Now playing streams a drag sets: `volume` in percent and `progress` in milliseconds.
const SETTABLE: [&str; 2] = ["volume", "progress"];

/// How long a drag's value waits for Spotify, as the Companion's part lane waits for `act`.
const SET_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Signal {
    poked: Mutex<bool>,
    wake: Condvar,
    stop: AtomicBool,
}

impl Spotify {
    /// A source driven by the caller's [`Engine::step`], for tests on a fake clock.
    pub fn manual(deps: Deps) -> Self {
        Self {
            engine: Arc::new(Engine::new(deps)),
            worker: None,
            links: Arc::new(OfflineBrowser),
        }
    }

    /// Opens Tile links with `links`: the system browser in production, a fake in tests.
    pub fn with_links(mut self, links: Arc<dyn Browser>) -> Self {
        self.links = links;
        self
    }

    /// A source with its own worker thread. The worker sleeps until the next due request or a change.
    pub fn start(deps: Deps) -> Self {
        let engine = Arc::new(Engine::new(deps));
        let signal = Arc::new(Signal::default());
        let poke = Arc::downgrade(&signal);
        engine.set_worker(Arc::new(move || {
            if let Some(signal) = poke.upgrade() {
                *signal.poked.lock().unwrap() = true;
                signal.wake.notify_one();
            }
        }));
        engine.observe_sign_in();
        let weak = Arc::downgrade(&engine);
        let worker = signal.clone();
        std::thread::Builder::new()
            .name("spotify".into())
            .spawn(move || run(weak, worker))
            .expect("the Spotify worker thread starts");
        Self {
            engine,
            worker: Some(signal),
            links: Arc::new(OfflineBrowser),
        }
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }
}

fn run(engine: Weak<Engine>, signal: Arc<Signal>) {
    while !signal.stop.load(Ordering::Acquire) {
        let Some(next) = engine.upgrade().map(|engine| engine.step()) else {
            break;
        };
        let mut poked = signal.poked.lock().unwrap();
        while !*poked && !signal.stop.load(Ordering::Acquire) {
            match next {
                Some(at) => {
                    let wait = at.saturating_duration_since(std::time::Instant::now());
                    if wait.is_zero() {
                        break;
                    }
                    poked = signal.wake.wait_timeout(poked, wait).unwrap().0;
                    if std::time::Instant::now() >= at {
                        break;
                    }
                }
                None => poked = signal.wake.wait(poked).unwrap(),
            }
        }
        *poked = false;
    }
}

impl Drop for Spotify {
    fn drop(&mut self) {
        if let Some(signal) = &self.worker {
            signal.stop.store(true, Ordering::Release);
            signal.wake.notify_one();
        }
    }
}

impl SpotifySource for Spotify {
    fn set_demand(&self, demand: Demand) {
        self.engine.set_demand(demand);
    }

    fn page(&self) -> SpotifyPageModel {
        self.engine.page()
    }

    fn dispatch(&self, intent: SpotifyPageIntent) -> Result<(), SpotifyError> {
        self.engine.dispatch(intent)
    }
}

impl Control for Spotify {
    fn live(&self) -> Vec<LiveSample> {
        self.engine.live()
    }

    fn subscribe(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.engine.subscribe(wake);
    }

    fn act(&self, account: &str, action: &str, timeout: Duration) -> Result<(), ControlError> {
        if !account.is_empty() {
            return Err(ControlError::UnknownAccount);
        }
        if action == OPEN {
            // The link comes from the last snapshot and is always https://open.spotify.com/….
            let link = self
                .engine
                .playing_link()
                .map_err(|error| ControlError::Unavailable(copy::error(error)))?;
            return self
                .links
                .open(&link)
                .map_err(|_| ControlError::Unavailable(copy::OPEN.into()));
        }
        if !matches!(
            action,
            "previous"
                | "play_pause"
                | "next"
                | "shuffle"
                | "repeat"
                | "volume_down"
                | "volume_up"
                | "like"
        ) {
            return Err(ControlError::UnknownAction);
        }
        self.engine
            .act(action, timeout)
            .map_err(|error| ControlError::Unavailable(part_error(action, error)))
    }

    /// A drag on the Now playing Tile: `volume` from 0 to 100, or `progress` in milliseconds,
    /// which seeks. Refused while nothing is playing.
    fn set(&self, account: &str, stream: &str, value: f64) -> Result<(), ControlError> {
        if !account.is_empty() {
            return Err(ControlError::UnknownAccount);
        }
        if !SETTABLE.contains(&stream) {
            return Err(ControlError::NotSettable);
        }
        if !value.is_finite() {
            return Err(ControlError::OutOfRange);
        }
        self.engine
            .set(stream, value, SET_TIMEOUT)
            .map_err(|error| ControlError::Unavailable(part_error(stream, error)))
    }

    fn picture(&self, id: &str) -> Option<Arc<[u8]>> {
        self.engine.picture(id)
    }
}

/// What a failed Tile press shows. Like names the reconnect it needs when the grant lacks a scope.
fn part_error(part: &str, error: SpotifyError) -> String {
    match error {
        SpotifyError::InsufficientScope if part == "like" => copy::LIKE_SCOPE.into(),
        error => copy::error(error),
    }
}

/// The registry entry. Settings persist through the source; the grant stays with [`TokenSource`].
struct Registered {
    spotify: Arc<Spotify>,
    delivery: BTreeMap<String, Delivery>,
}

impl Integration for Registered {
    fn summary(&self) -> IntegrationSummary {
        let settings = self.spotify.engine.settings();
        let phase = self.spotify.engine.phase();
        let (state, message) = match phase {
            ConnectionPhase::Off => ("off", None),
            ConnectionPhase::Setup => ("not_configured", None),
            ConnectionPhase::Authorizing => ("connecting", None),
            ConnectionPhase::Connected => ("ok", None),
            _ => ("error", Some(self.spotify.engine.page().status)),
        };
        IntegrationSummary {
            revision: 0,
            id: ID.into(),
            name: "Spotify".into(),
            icon: ID.into(),
            enabled: settings.enabled,
            status: IntegrationStatus {
                state: state.into(),
                message,
                delivery: self.delivery.values().cloned().collect(),
            },
            config_schema: vec![
                ConfigField {
                    name: "enabled".into(),
                    kind: "boolean".into(),
                    secret: false,
                },
                ConfigField {
                    name: "client_id".into(),
                    kind: "string".into(),
                    secret: false,
                },
            ],
            streams: [
                ("title", "text"),
                ("artist", "text"),
                ("cover", "image"),
                ("state", "numeric"),
            ]
            .into_iter()
            .chain(TILE_NUMBERS.map(|id| (id, "numeric")))
            .chain([(UP_NEXT_STREAM, "text")])
            .map(|(id, kind)| DataStream {
                id: id.into(),
                kind: kind.into(),
                unit: None,
                settable: SETTABLE.contains(&id),
            })
            .collect(),
            actions: ["previous", "play_pause", "next"]
                .into_iter()
                .chain(TILE_PARTS)
                .map(String::from)
                .collect(),
            presets: vec![
                PresetTile {
                    id: "now_playing".into(),
                    name: "Now playing".into(),
                    action: json!({"type":"widget","source":ID,"account":"","field":"title"}),
                    render: Some(TileRender::NowPlaying),
                    streams: Some(
                        [
                            ("title", StreamType::Text),
                            ("artist", StreamType::Text),
                            ("cover", StreamType::Image),
                            ("state", StreamType::Number),
                        ]
                        .into_iter()
                        .chain(TILE_NUMBERS.map(|id| (id, StreamType::Number)))
                        .map(|(id, kind)| (id.to_owned(), kind))
                        .collect(),
                    ),
                    warn: None,
                    style: None,
                    input: false,
                },
                PresetTile {
                    id: UP_NEXT_STREAM.into(),
                    name: "Up next".into(),
                    action: json!({"type":"widget","source":ID,"account":"","field":UP_NEXT_STREAM}),
                    render: None,
                    streams: None,
                    warn: None,
                    style: None,
                    input: false,
                },
            ],
        }
    }

    fn view(&self) -> Result<IntegrationView, Error> {
        let settings = self.spotify.engine.settings();
        Ok(IntegrationView {
            detail: None,
            summary: self.summary(),
            config: json!({"enabled": settings.enabled, "client_id": settings.client_id}),
            secrets: Default::default(),
        })
    }

    fn configure(&mut self, config: Value) -> Result<IntegrationView, Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Config {
            enabled: bool,
            #[serde(default)]
            client_id: String,
        }
        let config: Config = serde_json::from_value(config).map_err(|_| Error::ConfigInvalid)?;
        if !config.client_id.trim().is_empty() && !valid_client_id(config.client_id.trim()) {
            return Err(Error::ConfigField {
                field: "client_id",
                message: copy::CLIENT_ID,
            });
        }
        self.spotify
            .engine
            .configure(config.enabled, &config.client_id)
            .map_err(|error| match error {
                SpotifyError::Storage => Error::Storage,
                SpotifyError::Credentials => Error::Credentials,
                _ => Error::ConfigInvalid,
            })?;
        self.view()
    }

    fn secret_put(&mut self, _: &str, _: &str) -> Result<(), Error> {
        Err(Error::ConfigInvalid)
    }

    fn secret_delete(&mut self, _: &str) -> Result<(), Error> {
        Err(Error::ConfigInvalid)
    }

    fn refresh(&mut self) {
        let _ = self.spotify.engine.dispatch(SpotifyPageIntent::Retry);
    }

    fn tick(&mut self) {}

    fn readings(&self) -> Vec<Reading> {
        Vec::new()
    }

    fn live(&self) -> Vec<LiveSample> {
        self.spotify.engine.live()
    }

    fn delivered(&mut self, delivery: Delivery) {
        self.delivery.insert(delivery.device.clone(), delivery);
    }

    fn control(&self) -> Option<Arc<dyn Control>> {
        Some(self.spotify.clone())
    }

    fn spotify(&self) -> Option<Arc<Spotify>> {
        Some(self.spotify.clone())
    }
}

/// Network transport for Spotify OAuth, Web API and browser sign-in.
/// Production uses the fixed Spotify HTTPS origins; tests and mock mode use [`Self::offline`]
/// so no test can contact real Spotify hosts or launch a browser.
#[derive(Clone)]
pub struct SpotifyTransport {
    endpoint: Arc<dyn TokenEndpoint>,
    api: Arc<dyn SpotifyApi>,
    browser: Arc<dyn Browser>,
}

impl SpotifyTransport {
    pub fn production() -> Self {
        Self {
            endpoint: Arc::new(HttpTokenEndpoint::new()),
            api: Arc::new(HttpSpotifyApi::new()),
            browser: Arc::new(SystemBrowser),
        }
    }

    pub fn offline() -> Self {
        Self {
            endpoint: Arc::new(OfflineTokenEndpoint),
            api: Arc::new(OfflineSpotifyApi),
            browser: Arc::new(OfflineBrowser),
        }
    }

    pub fn custom(
        endpoint: Arc<dyn TokenEndpoint>,
        api: Arc<dyn SpotifyApi>,
        browser: Arc<dyn Browser>,
    ) -> Self {
        Self {
            endpoint,
            api,
            browser,
        }
    }
}

struct OfflineTokenEndpoint;

impl TokenEndpoint for OfflineTokenEndpoint {
    fn exchange(&self, _: &str, _: &Authorization) -> Result<TokenGrant, SpotifyError> {
        Err(SpotifyError::Transport)
    }

    fn refresh(&self, _: &str, _: &str) -> Result<TokenGrant, SpotifyError> {
        Err(SpotifyError::Transport)
    }
}

struct OfflineBrowser;

impl Browser for OfflineBrowser {
    fn open(&self, _: &url::Url) -> Result<(), SpotifyError> {
        Err(SpotifyError::Browser)
    }
}

struct OfflineSpotifyApi;

impl SpotifyApi for OfflineSpotifyApi {
    fn playback(&self, _: &AccessToken) -> Result<PlaybackSnapshot, SpotifyError> {
        Err(SpotifyError::Transport)
    }
    fn queue(&self, _: &AccessToken) -> Result<PlaybackQueue, SpotifyError> {
        Err(SpotifyError::Transport)
    }
    fn devices(&self, _: &AccessToken) -> Result<Vec<ConnectTarget>, SpotifyError> {
        Err(SpotifyError::Transport)
    }
    fn transfer(&self, _: &AccessToken, _: &ConnectDeviceId) -> Result<(), SpotifyError> {
        Err(SpotifyError::Transport)
    }
    fn play(&self, _: &AccessToken, _: Option<&ConnectDeviceId>) -> Result<(), SpotifyError> {
        Err(SpotifyError::Transport)
    }
    fn pause(&self, _: &AccessToken, _: Option<&ConnectDeviceId>) -> Result<(), SpotifyError> {
        Err(SpotifyError::Transport)
    }
    fn next(&self, _: &AccessToken, _: Option<&ConnectDeviceId>) -> Result<(), SpotifyError> {
        Err(SpotifyError::Transport)
    }
    fn previous(&self, _: &AccessToken, _: Option<&ConnectDeviceId>) -> Result<(), SpotifyError> {
        Err(SpotifyError::Transport)
    }
    fn shuffle(
        &self,
        _: &AccessToken,
        _: Option<&ConnectDeviceId>,
        _: bool,
    ) -> Result<(), SpotifyError> {
        Err(SpotifyError::Transport)
    }
    fn repeat(
        &self,
        _: &AccessToken,
        _: Option<&ConnectDeviceId>,
        _: RepeatMode,
    ) -> Result<(), SpotifyError> {
        Err(SpotifyError::Transport)
    }
    fn volume(
        &self,
        _: &AccessToken,
        _: Option<&ConnectDeviceId>,
        _: u8,
    ) -> Result<(), SpotifyError> {
        Err(SpotifyError::Transport)
    }
    fn seek(
        &self,
        _: &AccessToken,
        _: Option<&ConnectDeviceId>,
        _: Duration,
    ) -> Result<(), SpotifyError> {
        Err(SpotifyError::Transport)
    }
    fn start_context(
        &self,
        _: &AccessToken,
        _: &ConnectDeviceId,
        _: &PlaylistUri,
    ) -> Result<(), SpotifyError> {
        Err(SpotifyError::Transport)
    }
    fn save(&self, _: &AccessToken, _: &ItemUri) -> Result<(), SpotifyError> {
        Err(SpotifyError::Transport)
    }
    fn remove(&self, _: &AccessToken, _: &ItemUri) -> Result<(), SpotifyError> {
        Err(SpotifyError::Transport)
    }
    fn contains(&self, _: &AccessToken, _: &ItemUri) -> Result<bool, SpotifyError> {
        Err(SpotifyError::Transport)
    }
    fn artwork(&self, _: &url::Url) -> Result<Artwork, SpotifyError> {
        Err(SpotifyError::Transport)
    }
}

fn create(env: &Environment) -> Result<Box<dyn Integration>, Error> {
    let settings: Arc<dyn SettingsStore> = match &env.config_file {
        Some(file) => Arc::new(FileSettings(file.with_file_name("spotify.json"))),
        None => Arc::new(MemorySettings::default()),
    };
    let deps = TokenDeps {
        endpoint: env.spotify.endpoint.clone(),
        store: Arc::new(SecretTokenStore(env.secrets.clone())),
        browser: env.spotify.browser.clone(),
        clock: Arc::new(tokens::SystemClock),
    };
    // Unreadable settings leave Spotify in a Problem state and the grant untouched. The
    // other Plugins still load, and the file is rewritten only when the user saves.
    let tokens = Arc::new(match settings.load() {
        Ok(loaded) => SpotifyTokens::new(
            deps,
            loaded.enabled,
            (!loaded.client_id.is_empty()).then_some(loaded.client_id.as_str()),
        ),
        Err(_) => SpotifyTokens::with_unknown_client(deps, false),
    });
    let api = env.spotify.api.clone();
    let spotify = Spotify::start(Deps {
        api,
        tokens,
        clock: Arc::new(SystemClock),
        settings,
    })
    // The offline transport opens nothing, so tests and mock mode never launch a browser.
    .with_links(env.spotify.browser.clone());
    Ok(Box::new(Registered {
        spotify: Arc::new(spotify),
        delivery: BTreeMap::new(),
    }))
}

inventory::submit! { Registration(create) }
