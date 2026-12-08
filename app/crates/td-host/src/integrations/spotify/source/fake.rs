//! In-memory Spotify fakes for the source and Companion tests. They never reach the network and use only
//! fixture IDs and tokens.

use super::super::{
    api::SpotifyApi,
    model::{
        Artwork, ConnectDeviceId, ConnectTarget, ConnectionPhase, ItemKind, ItemUri,
        PlaybackControl, PlaybackItem, PlaybackQueue, PlaybackSnapshot, PlaybackState, PlaylistUri,
        QueueItem, RepeatMode, SavedState, SpotifyError,
    },
    tokens::{AccessToken, TokenSource},
};
use super::{Clock, Deps, MemorySettings};
use std::{
    collections::{BTreeSet, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use td_core::Layout;
use url::Url;

pub const TARGET: &str = "fixture-target";

/// A clock tests move by hand, with a fixed jitter.
pub struct FakeClock {
    now: Mutex<Instant>,
    jitter: Mutex<Duration>,
}

impl Default for FakeClock {
    fn default() -> Self {
        Self {
            now: Mutex::new(Instant::now()),
            jitter: Mutex::new(Duration::ZERO),
        }
    }
}

impl FakeClock {
    pub fn advance(&self, by: Duration) {
        *self.now.lock().unwrap() += by;
    }

    pub fn set(&self, at: Instant) {
        let mut now = self.now.lock().unwrap();
        *now = (*now).max(at);
    }

    pub fn set_jitter(&self, jitter: Duration) {
        *self.jitter.lock().unwrap() = jitter;
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Instant {
        *self.now.lock().unwrap()
    }

    fn jitter(&self, max: Duration) -> Duration {
        (*self.jitter.lock().unwrap()).min(max)
    }
}

/// A token source that is already connected unless a test says otherwise.
pub struct FakeTokens {
    pub phase: Mutex<ConnectionPhase>,
    pub scopes: Mutex<BTreeSet<String>>,
    pub calls: Mutex<Vec<String>>,
    /// Answers the next `set_client_id` with this error.
    pub client_id_error: Mutex<Option<SpotifyError>>,
    issued: Mutex<u32>,
}

impl Default for FakeTokens {
    fn default() -> Self {
        Self {
            phase: Mutex::new(ConnectionPhase::Connected),
            scopes: Mutex::new(
                [
                    "user-read-playback-state",
                    "user-modify-playback-state",
                    "user-library-read",
                    "user-library-modify",
                ]
                .map(String::from)
                .into(),
            ),
            calls: Mutex::default(),
            client_id_error: Mutex::default(),
            issued: Mutex::new(1),
        }
    }
}

impl FakeTokens {
    pub fn set_phase(&self, phase: ConnectionPhase) {
        *self.phase.lock().unwrap() = phase;
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn log(&self, call: &str) {
        self.calls.lock().unwrap().push(call.into());
    }
}

impl TokenSource for FakeTokens {
    fn access_token(&self) -> Result<AccessToken, SpotifyError> {
        if *self.phase.lock().unwrap() != ConnectionPhase::Connected {
            return Err(SpotifyError::Reconnect);
        }
        Ok(AccessToken::new(format!(
            "fixture-token-{}",
            self.issued.lock().unwrap()
        )))
    }

    fn on_unauthorized(&self, rejected: &AccessToken) -> Result<AccessToken, SpotifyError> {
        self.log("on_unauthorized");
        let mut issued = self.issued.lock().unwrap();
        if rejected.expose() == format!("fixture-token-{issued}") {
            *issued += 1;
        }
        Ok(AccessToken::new(format!("fixture-token-{issued}")))
    }

    fn connect(&self, client_id: &str) -> Result<(), SpotifyError> {
        self.log(&format!("connect {client_id}"));
        self.set_phase(ConnectionPhase::Authorizing);
        Ok(())
    }

    fn cancel(&self) {
        self.log("cancel");
    }

    fn disconnect(&self) -> Result<(), SpotifyError> {
        self.log("disconnect");
        self.set_phase(ConnectionPhase::Setup);
        Ok(())
    }

    fn set_enabled(&self, enabled: bool) {
        self.log(&format!("set_enabled {enabled}"));
    }

    fn set_client_id(&self, client_id: &str) -> Result<(), SpotifyError> {
        self.log(&format!("set_client_id {client_id}"));
        if let Some(error) = self.client_id_error.lock().unwrap().take() {
            return Err(error);
        }
        self.disconnect()
    }

    fn phase(&self) -> ConnectionPhase {
        *self.phase.lock().unwrap()
    }

    fn granted_scopes(&self) -> BTreeSet<String> {
        self.scopes.lock().unwrap().clone()
    }
}

/// A Spotify account in memory. Each request is logged by name; `fail` answers the next requests with errors.
pub struct FakeApi {
    clock: Arc<FakeClock>,
    pub playback: Mutex<Option<PlaybackSnapshot>>,
    pub queue: Mutex<PlaybackQueue>,
    pub targets: Mutex<Vec<ConnectTarget>>,
    pub saved: Mutex<bool>,
    calls: Mutex<Vec<String>>,
    failures: Mutex<VecDeque<SpotifyError>>,
    /// Failures for the next requests of one name, such as `contains`, left for other requests.
    failures_for: Mutex<VecDeque<(String, SpotifyError)>>,
}

impl FakeApi {
    pub fn new(clock: Arc<FakeClock>) -> Self {
        Self {
            clock,
            playback: Mutex::new(None),
            queue: Mutex::default(),
            targets: Mutex::new(vec![target(TARGET, true), target("fixture-speaker", false)]),
            saved: Mutex::new(false),
            calls: Mutex::default(),
            failures: Mutex::default(),
            failures_for: Mutex::default(),
        }
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    pub fn take_calls(&self) -> Vec<String> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }

    pub fn count(&self, name: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|call| call.split(' ').next() == Some(name))
            .count()
    }

    pub fn fail(&self, error: SpotifyError) {
        self.failures.lock().unwrap().push_back(error);
    }

    /// Answers the next request named `name`, such as `playback` or `contains`, with `error`.
    /// Requests of other names go through.
    pub fn fail_next(&self, name: &str, error: SpotifyError) {
        self.failures_for
            .lock()
            .unwrap()
            .push_back((name.into(), error));
    }

    pub fn play(&self, uri: &str, title: &str, state: PlaybackState) {
        *self.playback.lock().unwrap() = Some(snapshot(uri, title, state, self.clock.now()));
    }

    pub fn set_up_next(&self, titles: &[&str]) {
        *self.queue.lock().unwrap() = PlaybackQueue {
            current: None,
            up_next: titles
                .iter()
                .enumerate()
                .map(|(index, title)| QueueItem {
                    item: item(&format!("spotify:track:fixturenext{index}"), title),
                })
                .collect(),
        };
    }

    fn request(&self, call: String) -> Result<(), SpotifyError> {
        let name = call.split(' ').next().unwrap_or_default().to_owned();
        self.calls.lock().unwrap().push(call);
        let mut targeted = self.failures_for.lock().unwrap();
        if let Some(index) = targeted.iter().position(|(failing, _)| *failing == name) {
            let (_, error) = targeted.remove(index).expect("the position is in range");
            return Err(error);
        }
        drop(targeted);
        match self.failures.lock().unwrap().pop_front() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn token(token: &AccessToken) -> Result<(), SpotifyError> {
        if token.expose().starts_with("fixture-token-") {
            Ok(())
        } else {
            Err(SpotifyError::Unauthorized)
        }
    }

    fn write(
        &self,
        token: &AccessToken,
        call: String,
        apply: impl FnOnce(&mut Option<PlaybackSnapshot>),
    ) -> Result<(), SpotifyError> {
        Self::token(token)?;
        self.request(call)?;
        apply(&mut self.playback.lock().unwrap());
        Ok(())
    }
}

fn on(target: Option<&ConnectDeviceId>) -> String {
    target.map_or_else(|| "-".into(), |target| target.0.clone())
}

impl SpotifyApi for FakeApi {
    fn playback(&self, token: &AccessToken) -> Result<PlaybackSnapshot, SpotifyError> {
        Self::token(token)?;
        self.request("playback".into())?;
        let mut playback = self.playback.lock().unwrap();
        Ok(match playback.as_mut() {
            Some(snapshot) => {
                let now = self.clock.now();
                snapshot.progress = super::extrapolate(snapshot, now);
                snapshot.sampled_at = now;
                snapshot.clone()
            }
            None => PlaybackSnapshot {
                sampled_at: self.clock.now(),
                state: PlaybackState::Idle,
                item: None,
                context: None,
                progress: None,
                duration: None,
                allowed: BTreeSet::new(),
                shuffle: None,
                repeat: None,
                target: None,
                volume_percent: None,
                saved: SavedState::Unknown,
            },
        })
    }

    fn queue(&self, token: &AccessToken) -> Result<PlaybackQueue, SpotifyError> {
        Self::token(token)?;
        self.request("queue".into())?;
        Ok(self.queue.lock().unwrap().clone())
    }

    fn devices(&self, token: &AccessToken) -> Result<Vec<ConnectTarget>, SpotifyError> {
        Self::token(token)?;
        self.request("devices".into())?;
        Ok(self.targets.lock().unwrap().clone())
    }

    fn transfer(&self, token: &AccessToken, target: &ConnectDeviceId) -> Result<(), SpotifyError> {
        self.write(token, format!("transfer {}", target.0), |_| {})
    }

    fn play(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
    ) -> Result<(), SpotifyError> {
        self.write(token, format!("play {}", on(target)), |playback| {
            if let Some(playback) = playback {
                playback.state = PlaybackState::Playing;
            }
        })
    }

    fn pause(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
    ) -> Result<(), SpotifyError> {
        self.write(token, format!("pause {}", on(target)), |playback| {
            if let Some(playback) = playback {
                playback.state = PlaybackState::Paused;
            }
        })
    }

    fn next(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
    ) -> Result<(), SpotifyError> {
        self.write(token, format!("next {}", on(target)), |_| {})
    }

    fn previous(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
    ) -> Result<(), SpotifyError> {
        self.write(token, format!("previous {}", on(target)), |_| {})
    }

    fn shuffle(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
        enabled: bool,
    ) -> Result<(), SpotifyError> {
        let _ = target;
        self.write(token, format!("shuffle {enabled}"), |playback| {
            if let Some(playback) = playback {
                playback.shuffle = Some(enabled);
            }
        })
    }

    fn repeat(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
        mode: RepeatMode,
    ) -> Result<(), SpotifyError> {
        let _ = target;
        self.write(token, format!("repeat {}", mode.as_str()), |playback| {
            if let Some(playback) = playback {
                playback.repeat = Some(mode);
            }
        })
    }

    fn volume(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
        percent: u8,
    ) -> Result<(), SpotifyError> {
        let _ = target;
        self.write(token, format!("volume {percent}"), |playback| {
            if let Some(playback) = playback {
                playback.volume_percent = Some(percent);
            }
        })
    }

    fn seek(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
        position: Duration,
    ) -> Result<(), SpotifyError> {
        let _ = target;
        let now = self.clock.now();
        self.write(
            token,
            format!("seek {}", position.as_millis()),
            |playback| {
                if let Some(playback) = playback {
                    playback.progress = Some(position);
                    playback.sampled_at = now;
                }
            },
        )
    }

    fn start_context(
        &self,
        token: &AccessToken,
        target: &ConnectDeviceId,
        playlist: &PlaylistUri,
    ) -> Result<(), SpotifyError> {
        self.write(token, format!("start {} {}", target.0, playlist.0), |_| {})
    }

    fn save(&self, token: &AccessToken, item: &ItemUri) -> Result<(), SpotifyError> {
        self.write(token, format!("save {}", item.0), |_| {})?;
        *self.saved.lock().unwrap() = true;
        Ok(())
    }

    fn remove(&self, token: &AccessToken, item: &ItemUri) -> Result<(), SpotifyError> {
        self.write(token, format!("remove {}", item.0), |_| {})?;
        *self.saved.lock().unwrap() = false;
        Ok(())
    }

    fn contains(&self, token: &AccessToken, item: &ItemUri) -> Result<bool, SpotifyError> {
        Self::token(token)?;
        self.request(format!("contains {}", item.0))?;
        Ok(*self.saved.lock().unwrap())
    }

    fn artwork(&self, url: &Url) -> Result<Artwork, SpotifyError> {
        self.request(format!("artwork {url}"))?;
        Ok(Artwork {
            content_type: "image/jpeg".into(),
            bytes: Arc::from(url.as_str().as_bytes()),
        })
    }
}

pub fn target(id: &str, active: bool) -> ConnectTarget {
    ConnectTarget {
        id: Some(ConnectDeviceId(id.into())),
        name: format!("Fixture {id}"),
        kind: "Computer".into(),
        active,
        restricted: false,
        private_session: false,
        supports_volume: true,
        volume_percent: Some(50),
    }
}

pub fn item(uri: &str, title: &str) -> PlaybackItem {
    let id = uri.rsplit(':').next().unwrap_or_default();
    PlaybackItem {
        kind: ItemKind::Track,
        uri: Some(ItemUri(uri.into())),
        title: Some(title.into()),
        artists: vec!["Fixture Artist".into()],
        collection: Some("Fixture Album".into()),
        duration: Some(Duration::from_secs(200)),
        local: false,
        content_url: Url::parse(&format!("https://open.spotify.com/track/{id}")).ok(),
        artwork_url: Url::parse(&format!("https://i.scdn.co/image/{id}")).ok(),
    }
}

pub fn snapshot(uri: &str, title: &str, state: PlaybackState, at: Instant) -> PlaybackSnapshot {
    PlaybackSnapshot {
        sampled_at: at,
        state,
        item: Some(item(uri, title)),
        context: None,
        progress: Some(Duration::ZERO),
        duration: Some(Duration::from_secs(200)),
        allowed: [
            PlaybackControl::Play,
            PlaybackControl::Pause,
            PlaybackControl::Next,
            PlaybackControl::Previous,
            PlaybackControl::Shuffle,
            PlaybackControl::Repeat,
            PlaybackControl::Volume,
            PlaybackControl::Transfer,
            PlaybackControl::StartContext,
            PlaybackControl::Save,
            PlaybackControl::Remove,
            PlaybackControl::Seek,
        ]
        .into(),
        shuffle: Some(false),
        repeat: Some(RepeatMode::Off),
        target: Some(target(TARGET, true)),
        volume_percent: Some(50),
        saved: SavedState::Unknown,
    }
}

/// A connected, turned-on source with these fakes and a valid fixture Client ID.
pub struct Rig {
    pub clock: Arc<FakeClock>,
    pub api: Arc<FakeApi>,
    pub tokens: Arc<FakeTokens>,
    pub settings: Arc<MemorySettings>,
}

pub const CLIENT_ID: &str = "0123456789abcdef0123456789abcdef";

impl Default for Rig {
    fn default() -> Self {
        let clock = Arc::new(FakeClock::default());
        let settings = MemorySettings::default();
        {
            let mut stored = settings.0.lock().unwrap();
            stored.enabled = true;
            stored.client_id = CLIENT_ID.into();
        }
        Self {
            api: Arc::new(FakeApi::new(clock.clone())),
            clock,
            tokens: Arc::new(FakeTokens::default()),
            settings: Arc::new(settings),
        }
    }
}

impl Rig {
    pub fn deps(&self) -> Deps {
        Deps {
            api: self.api.clone(),
            tokens: self.tokens.clone(),
            clock: self.clock.clone(),
            settings: self.settings.clone(),
        }
    }
}

/// A Layout saved before the Spotify Now playing preset gained its numbers: a Spotify Now playing
/// Tile that declares only title, artist, cover and state, beside a Media Now playing Tile.
pub fn old_now_playing_layout() -> Layout {
    let tile = |id: &str, row: u8, col_span: u8, source: &str| {
        serde_json::json!({
            "id": id, "label": id, "row": row, "col": 0, "rowSpan": 1, "colSpan": col_span,
            "icon": null, "render": "now-playing",
            "streams": {"title": "text", "artist": "text", "cover": "image", "state": "number"},
            "action": {"type": "widget", "source": source, "account": "", "field": "title"}
        })
    };
    let value = serde_json::json!({
        "schema": 2, "name": "Spotify", "orientation": "landscape",
        "pages": [{
            "kind": "grid", "id": "main", "title": "Spotify", "rows": 2, "cols": 2,
            "tiles": [tile("np", 0, 2, "spotify"), tile("media", 1, 1, "media")]
        }]
    });
    Layout::parse(&serde_json::to_vec(&value).expect("JSON")).expect("a valid Layout")
}
