//! The Spotify scheduler and typed action pipeline.
//!
//! One worker calls [`Engine::step`], which makes at most one Web API request and returns when to call it
//! again. Every other method only touches state under a short lock, so the page model and Live tiles never
//! wait for the network, and requests for one account never overlap.

use super::super::{
    api::SpotifyApi,
    model::{
        Artwork, BusyAction, ConnectTarget, ConnectTargetRow, ConnectionPhase, ItemKind, ItemUri,
        NoticeSeverity, PageNotice, PlaybackControl, PlaybackIntent, PlaybackQueue,
        PlaybackSnapshot, PlaybackState, PlaylistRow, PlaylistShortcut, PlaylistUri, PresetId,
        PresetRow, QueueRow, RepeatMode, RowKey, SavedState, SpotifyAction, SpotifyError,
        SpotifyPageIntent, SpotifyPageModel, SpotifyPlaybackModel, UnavailableReason,
    },
    tokens::{AccessToken, TokenSource},
};
use super::{Demand, SpotifySettings, copy, device_eligibility};
use crate::integrations::LiveSample;
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc::SyncSender},
    time::{Duration, Instant},
};
use td_core::live::LiveValue;
use url::Url;

pub const PLAYING_INTERVAL: Duration = Duration::from_secs(15);
pub const PAUSED_INTERVAL: Duration = Duration::from_secs(30);
pub const IDLE_INTERVAL: Duration = Duration::from_secs(60);
/// The most a poll interval is stretched, so several Companions never poll in step.
pub const POLL_JITTER: Duration = Duration::from_millis(1500);
pub const QUEUE_FLOOR: Duration = Duration::from_secs(30);
pub const TARGETS_FLOOR: Duration = Duration::from_secs(15);
/// A predicted track end is read this long after it, so Spotify has moved on to the next track.
pub const RECONCILE_DELAY: Duration = Duration::from_secs(1);
/// The playback read after a successful command waits this long for Spotify to apply it. Commands
/// that land before it goes out push it back, so a burst shares one read.
pub const FOLLOW_UP_DELAY: Duration = Duration::from_millis(400);
/// A skip whose follow-up read still shows the old track is read once more this long after it.
pub const SKIP_RECHECK_DELAY: Duration = Duration::from_millis(1500);
/// The shortest gap between two automatic playback reads, also at a predicted track boundary or first demand.
pub const PLAYBACK_FLOOR: Duration = Duration::from_secs(5);
/// The shortest gap between two automatic requests of any kind.
pub const REQUEST_SPACING: Duration = Duration::from_secs(1);
pub const RATE_LIMIT_DEFAULT: Duration = Duration::from_secs(30);
pub const RATE_LIMIT_CAP: Duration = Duration::from_secs(600);
pub const RETRY_AFTER_JITTER: Duration = Duration::from_secs(1);
pub const BACKOFF_MIN: Duration = Duration::from_secs(5);
pub const BACKOFF_MAX: Duration = Duration::from_secs(120);
/// A read that fails with a network error or a Spotify server error goes again this long after
/// it, once and quietly. Only a second failure in a row shows an error.
pub const READ_RETRY: Duration = Duration::from_secs(2);
/// Shown playback turns stale only once this many poll intervals pass without a good read.
pub const STALE_INTERVALS: u32 = 2;
/// How often the opt-in request counter writes its line.
pub const METER_WINDOW: Duration = Duration::from_secs(60);
/// Set this environment variable to write the Web API requests per minute to stderr.
pub const TRACE_ENV: &str = "TOUCHDECK_TRACE_SPOTIFY";
/// How long data stays after its last Tile or preview goes away.
pub const CACHE_TTL: Duration = Duration::from_secs(30);
/// Fresh data is sent again this often, so a Live tile's TTL never runs out between idle polls.
pub const HEARTBEAT: Duration = Duration::from_secs(20);
pub const LIVE_TTL_MS: u32 = 60_000;
pub const UP_NEXT_ROWS: usize = 5;
/// How far a Tile's volume down and up parts move the level, in percent.
pub const VOLUME_STEP: u8 = 5;
/// A playback read whose progress differs this much from the last one run forward is sent as a
/// new sample, because a Tile ticks progress itself between samples.
pub const PROGRESS_TOLERANCE: Duration = Duration::from_secs(2);
/// Liked Songs answers kept by track, so a track heard again isn't asked about again.
const LIKED_CACHE: usize = 32;
pub const PLAYLIST_LIMIT: usize = 20;
const LABEL_LIMIT: usize = 64;
const TEXT_LIMIT: usize = 4096;
const PICTURES: usize = 2;
const MODIFY_PLAYBACK: &str = "user-modify-playback-state";
const READ_LIBRARY: &str = "user-library-read";
const MODIFY_LIBRARY: &str = "user-library-modify";

/// Monotonic time and jitter, injected so tests run on a fake clock.
pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;
    /// A random duration from zero to `max`.
    fn jitter(&self, max: Duration) -> Duration;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn jitter(&self, max: Duration) -> Duration {
        let mut bytes = [0; 8];
        let span = max.as_millis() as u64;
        if span == 0 || getrandom::fill(&mut bytes).is_err() {
            return Duration::ZERO;
        }
        Duration::from_millis(u64::from_le_bytes(bytes) % (span + 1))
    }
}

/// Where the typed Plugin settings live. Never holds credentials.
pub trait SettingsStore: Send + Sync {
    fn load(&self) -> Result<SpotifySettings, SpotifyError>;
    fn save(&self, settings: &SpotifySettings) -> Result<(), SpotifyError>;
}

/// `spotify.json` beside the sources config.
pub struct FileSettings(pub PathBuf);

impl SettingsStore for FileSettings {
    /// A missing file is the defaults. One that can't be read or parsed is
    /// [`SpotifyError::SettingsUnreadable`], never the save error.
    fn load(&self) -> Result<SpotifySettings, SpotifyError> {
        match std::fs::read(&self.0) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|_| SpotifyError::SettingsUnreadable)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(SpotifySettings::default())
            }
            Err(_) => Err(SpotifyError::SettingsUnreadable),
        }
    }

    fn save(&self, settings: &SpotifySettings) -> Result<(), SpotifyError> {
        let bytes = serde_json::to_vec(settings).map_err(|_| SpotifyError::Storage)?;
        crate::sources::write_atomic(&self.0, &bytes).map_err(|_| SpotifyError::Storage)
    }
}

#[derive(Default)]
pub struct MemorySettings(pub Mutex<SpotifySettings>);

impl SettingsStore for MemorySettings {
    fn load(&self) -> Result<SpotifySettings, SpotifyError> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn save(&self, settings: &SpotifySettings) -> Result<(), SpotifyError> {
        *self.0.lock().unwrap() = settings.clone();
        Ok(())
    }
}

#[derive(Clone)]
pub struct Deps {
    pub api: Arc<dyn SpotifyApi>,
    pub tokens: Arc<dyn TokenSource>,
    pub clock: Arc<dyn Clock>,
    pub settings: Arc<dyn SettingsStore>,
}

/// Where a waiting Device press gets its answer. The ticket finds its queued command again.
pub struct Done {
    reply: SyncSender<Result<(), SpotifyError>>,
    ticket: u64,
}

impl Done {
    fn send(&self, result: Result<(), SpotifyError>) {
        let _ = self.reply.try_send(result);
    }
}
type Listener = Arc<dyn Fn() + Send + Sync>;

/// A resolved action with what the user saw when they asked for it.
struct Command {
    action: SpotifyAction,
    busy: BusyAction,
    /// The playback generation the intent was captured against.
    playback: Option<u64>,
    /// The target list generation a chosen target came from.
    targets: Option<u64>,
    auth: u64,
    done: Option<Done>,
}

impl Command {
    fn finish(self, result: Result<(), SpotifyError>) {
        if let Some(done) = self.done {
            done.send(result);
        }
    }
}

enum Job {
    Command(Command),
    Playback,
    Queue,
    Targets,
    Saved(ItemUri),
    Artwork(Url),
}

#[derive(Clone)]
struct Cover {
    url: Url,
    id: String,
    artwork: Artwork,
}

type Identity = Option<(Option<ItemUri>, Option<String>)>;

/// One Live stream as last published.
struct Published {
    stream: &'static str,
    value: LiveValue,
    sample: u64,
    /// The heartbeat it went out in.
    beat: u64,
    /// The progress mark it went out with. Only `progress` uses it.
    mark: u64,
}

impl Published {
    /// Still current: sent since the last heartbeat, and its value is the same or, for
    /// progress, hasn't jumped.
    fn holds(&self, value: &LiveValue, beat: u64, mark: u64) -> bool {
        self.beat == beat
            && if self.stream == "progress" {
                self.mark == mark
            } else {
                self.value == *value
            }
    }
}

/// What the opt-in request counter counts. It names the kind of request only, never what was
/// asked for or answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestKind {
    Playback,
    Queue,
    Liked,
    Targets,
    Command,
    /// Cover art from Spotify's image hosts. It isn't a Web API request.
    Artwork,
}

/// Requests per minute, for the debug line [`TRACE_ENV`] turns on.
#[derive(Debug, Default)]
pub struct RequestMeter {
    since: Option<Instant>,
    counts: [u32; 6],
}

impl RequestMeter {
    /// Counts one request. Once [`METER_WINDOW`] has passed since the window began, returns the
    /// line for that window and starts the next one with this request.
    pub fn record(&mut self, kind: RequestKind, now: Instant) -> Option<String> {
        let since = *self.since.get_or_insert(now);
        let line = (now >= since + METER_WINDOW).then(|| {
            let line = self.line(now - since);
            self.counts = [0; 6];
            self.since = Some(now);
            line
        });
        self.counts[kind as usize] += 1;
        line
    }

    /// Counts and timing only: no token, URI, title or Spotify answer ever reaches it.
    fn line(&self, over: Duration) -> String {
        let [playback, queue, liked, targets, commands, artwork] = self.counts;
        let api = playback + queue + liked + targets + commands;
        let per_minute = f64::from(api) * 60.0 / over.as_secs_f64().max(1.0);
        format!(
            "td-spotify Web API requests/min {per_minute:.1} ({api} in {} s): playback \
             {playback}, up next {queue}, liked {liked}, devices {targets}, commands \
             {commands}; artwork {artwork}",
            over.as_secs()
        )
    }
}

#[derive(Default)]
struct State {
    settings: SpotifySettings,
    /// The settings file couldn't be read. Shown as a Problem until the user saves.
    unreadable: bool,
    client_id_draft: String,
    client_id_error: Option<String>,
    /// Rises on Off, Disconnect and Client ID change. Results and commands from an older value are dropped.
    auth: u64,
    generations: u64,
    requested_demand: Demand,
    preview: bool,
    demanded: bool,
    queue_demanded: bool,
    playback: Option<PlaybackSnapshot>,
    identity: Identity,
    playback_gen: u64,
    saved: SavedState,
    /// Liked Songs answers by track URI, oldest first.
    liked: VecDeque<(ItemUri, bool)>,
    queue: Option<PlaybackQueue>,
    queue_gen: u64,
    targets: Vec<ConnectTarget>,
    targets_gen: u64,
    playlists_gen: u64,
    cover: Option<Cover>,
    pictures: VecDeque<(String, Arc<[u8]>)>,
    cover_tried: Option<Url>,
    data_expires: Option<Instant>,
    next_playback: Option<Instant>,
    /// The read that follows the last successful command, apart from the regular cadence.
    follow_up: Option<Instant>,
    /// After a skip: the track it left and when to read once more if that's still playing.
    skip_check: Option<(Identity, Instant)>,
    last_playback: Option<Instant>,
    next_queue: Option<Instant>,
    last_queue: Option<Instant>,
    /// A queue read failed once and goes again at `next_queue`. A second failure waits its floor.
    queue_retried: bool,
    targets_wanted: bool,
    last_targets: Option<Instant>,
    /// A targets read that failed once goes again at this time, without its floor.
    targets_retry: Option<Instant>,
    targets_retried: bool,
    saved_wanted: bool,
    /// The Liked Songs read waits until then after it failed once for this track.
    saved_due: Option<Instant>,
    saved_retried: bool,
    /// When the last playback read succeeded, nothing playing included.
    last_good: Option<Instant>,
    last_request: Option<Instant>,
    cooldown: Option<Instant>,
    rate_strikes: u32,
    quota: bool,
    halted: Option<SpotifyError>,
    backoff: Option<Instant>,
    /// Playback reads that failed in a row.
    failures: u32,
    error: Option<SpotifyError>,
    commands: VecDeque<Command>,
    running: Option<BusyAction>,
    pending_volume: Option<u8>,
    notice: Option<PageNotice>,
    /// Rises with every change listeners should see. Live samples number each stream apart.
    sample: u64,
    /// The page last saw its playback as stale.
    stale: bool,
    heartbeat: Option<Instant>,
    /// Rises with each heartbeat, so every Live value goes again before its TTL runs out.
    beat: u64,
    /// Rises when progress jumps where a Tile can't tick it: new item, play, pause, seek or drift.
    progress_mark: u64,
    /// The Live values as last published, so a stream gets a new sample only when it changes.
    published: Vec<Published>,
    /// Live sample numbers handed out so far.
    minted: u64,
    /// The last housekeeping found Spotify on and connected.
    in_session: bool,
}

impl State {
    fn next_generation(&mut self) -> u64 {
        self.generations += 1;
        self.generations
    }

    fn demand(&self) -> Demand {
        let mut demand = self.requested_demand.clone();
        demand.plugin_preview |= self.preview;
        demand.queue_preview |= self.preview;
        demand
    }

    fn preview(&self) -> bool {
        self.preview || self.requested_demand.plugin_preview
    }

    /// A Like control shows: in the Plugin preview or on a Now playing Tile of an eligible Device.
    fn wants_saved(&self) -> bool {
        self.preview()
            || self
                .requested_demand
                .pages
                .iter()
                .any(|page| page.now_playing && device_eligibility(page.surface).is_ok())
    }

    fn remember_liked(&mut self, uri: &ItemUri, liked: bool) {
        self.liked.retain(|(known, _)| known != uri);
        if self.liked.len() == LIKED_CACHE {
            self.liked.pop_front();
        }
        self.liked.push_back((uri.clone(), liked));
    }

    fn known_liked(&self, uri: &ItemUri) -> Option<bool> {
        self.liked
            .iter()
            .find(|(known, _)| known == uri)
            .map(|(_, liked)| *liked)
    }

    /// The sample number and value `stream` goes out with: the last ones while its value holds,
    /// new ones when it changes or the heartbeat sends every value again. Progress keeps its
    /// value and number until it jumps, because a Tile ticks it forward between samples.
    fn publish(&mut self, stream: &'static str, value: LiveValue) -> (u64, LiveValue) {
        let (beat, mark) = (self.beat, self.progress_mark);
        if let Some(known) = self.published.iter().find(|known| known.stream == stream)
            && known.holds(&value, beat, mark)
        {
            return (known.sample, known.value.clone());
        }
        self.minted += 1;
        let sample = self.minted;
        self.published.retain(|known| known.stream != stream);
        self.published.push(Published {
            stream,
            value: value.clone(),
            sample,
            beat,
            mark,
        });
        (sample, value)
    }

    fn cooling(&self, now: Instant) -> Option<Duration> {
        self.cooldown
            .filter(|until| *until > now)
            .map(|until| until - now)
    }

    fn playback_key(&self) -> Option<RowKey> {
        self.playback.as_ref().map(|_| RowKey {
            generation: self.playback_gen,
            index: 0,
        })
    }

    fn has_data(&self) -> bool {
        self.playback.is_some()
            || self.queue.is_some()
            || !self.targets.is_empty()
            || self.cover.is_some()
    }

    /// Clears every service value: playback, queue, targets, saved state and cover art.
    fn clear_data(&mut self) {
        let had = self.has_data() || !self.pictures.is_empty();
        self.playback = None;
        self.identity = None;
        self.saved = SavedState::Unknown;
        self.liked.clear();
        self.queue = None;
        self.targets.clear();
        self.cover = None;
        self.pictures.clear();
        self.cover_tried = None;
        self.data_expires = None;
        self.next_playback = None;
        self.follow_up = None;
        self.skip_check = None;
        self.next_queue = None;
        self.queue_retried = false;
        self.targets_wanted = false;
        self.targets_retry = None;
        self.targets_retried = false;
        self.saved_wanted = false;
        self.saved_due = None;
        self.saved_retried = false;
        self.last_good = None;
        self.pending_volume = None;
        self.heartbeat = None;
        self.demanded = false;
        self.queue_demanded = false;
        let (playback, queue, targets) = (
            self.next_generation(),
            self.next_generation(),
            self.next_generation(),
        );
        self.playback_gen = playback;
        self.queue_gen = queue;
        self.targets_gen = targets;
        if had {
            self.sample += 1;
        }
    }

    /// Ends the account's session view: data, queued commands and in-flight results.
    fn reset_account(&mut self) {
        self.auth += 1;
        // The next connected step starts a new session, even if no step saw this one end.
        self.in_session = false;
        self.clear_data();
        self.error = None;
        self.halted = None;
        self.notice = None;
        self.running = None;
        for command in self.commands.drain(..) {
            command.finish(Err(SpotifyError::Cancelled));
        }
    }

    fn notice(&mut self, action: Option<BusyAction>, message: String) {
        let generation = self.next_generation();
        self.notice = Some(PageNotice {
            generation,
            action,
            severity: NoticeSeverity::Info,
            message,
            details: None,
        });
    }

    fn fail_notice(&mut self, action: Option<BusyAction>, error: SpotifyError) {
        let generation = self.next_generation();
        self.notice = Some(PageNotice {
            generation,
            action,
            severity: NoticeSeverity::Error,
            message: copy::error(error),
            details: Some(format!("{error:?}")),
        });
    }
}

pub struct Engine {
    deps: Deps,
    state: Mutex<State>,
    worker: Mutex<Option<Listener>>,
    listeners: Mutex<Vec<Listener>>,
    meter: Mutex<RequestMeter>,
    /// [`TRACE_ENV`] is set: write the request counter's line each minute.
    trace: bool,
}

impl Engine {
    pub fn new(deps: Deps) -> Self {
        let (settings, unreadable) = match deps.settings.load() {
            Ok(settings) => (settings, false),
            Err(_) => (SpotifySettings::default(), true),
        };
        let state = State {
            client_id_draft: settings.client_id.clone(),
            settings,
            unreadable,
            sample: 1,
            ..State::default()
        };
        deps.tokens.set_enabled(state.settings.enabled);
        Self {
            deps,
            state: Mutex::new(state),
            worker: Mutex::default(),
            listeners: Mutex::default(),
            meter: Mutex::default(),
            trace: std::env::var_os(TRACE_ENV).is_some(),
        }
    }

    pub(super) fn set_worker(&self, wake: Listener) {
        *self.worker.lock().unwrap() = Some(wake);
    }

    pub(super) fn observe_sign_in(self: &Arc<Self>) {
        let engine = Arc::downgrade(self);
        self.deps.tokens.set_sign_in_listener(Arc::new(move || {
            if let Some(engine) = engine.upgrade() {
                engine.poke();
                engine.changed();
            }
        }));
    }

    /// Called whenever the page model or a Live tile value may have changed.
    pub fn subscribe(&self, listener: Listener) {
        self.listeners.lock().unwrap().push(listener);
    }

    fn poke(&self) {
        let worker = self.worker.lock().unwrap().clone();
        if let Some(worker) = worker {
            worker();
        }
    }

    fn changed(&self) {
        let listeners = self.listeners.lock().unwrap().clone();
        for listener in listeners {
            listener();
        }
    }

    pub fn settings(&self) -> SpotifySettings {
        self.state.lock().unwrap().settings.clone()
    }

    pub fn phase(&self) -> ConnectionPhase {
        let phase = self.deps.tokens.phase();
        let now = self.deps.clock.now();
        let state = self.state.lock().unwrap();
        Self::shown_phase(&state, phase, now)
    }

    fn shown_phase(state: &State, phase: ConnectionPhase, now: Instant) -> ConnectionPhase {
        if state.unreadable {
            ConnectionPhase::Error
        } else if !state.settings.enabled {
            ConnectionPhase::Off
        } else if phase != ConnectionPhase::Connected {
            phase
        } else if state.quota {
            ConnectionPhase::Quota
        } else if state.cooling(now).is_some() {
            ConnectionPhase::RateLimited
        } else if state.halted.is_some() {
            ConnectionPhase::Error
        } else {
            ConnectionPhase::Connected
        }
    }

    /// The Pages Devices show and whether the Companion's Plugin preview is open.
    pub fn set_demand(&self, demand: Demand) {
        {
            let mut state = self.state.lock().unwrap();
            if state.requested_demand == demand {
                return;
            }
            state.requested_demand = demand;
        }
        self.poke();
    }

    pub fn demand(&self) -> Demand {
        self.state.lock().unwrap().demand()
    }

    /// Runs housekeeping and at most one request. Returns when to call again, or `None` to wait for a poke.
    pub fn step(&self) -> Option<Instant> {
        let now = self.deps.clock.now();
        let phase = self.deps.tokens.phase();
        let (job, auth, changed) = {
            let mut state = self.state.lock().unwrap();
            let changed = Self::housekeeping(&mut state, phase, now);
            let job = Self::take_job(&mut state, &*self.deps.tokens, phase, now);
            (job, state.auth, changed)
        };
        if changed {
            self.changed();
        }
        if let Some(job) = job {
            self.run(job, auth);
            self.changed();
        }
        let now = self.deps.clock.now();
        let state = self.state.lock().unwrap();
        Self::next_wake(&state, phase, now)
    }

    fn connected(state: &State, phase: ConnectionPhase) -> bool {
        state.settings.enabled && phase == ConnectionPhase::Connected
    }

    fn housekeeping(state: &mut State, phase: ConnectionPhase, now: Instant) -> bool {
        let before = state.sample;
        let connected = Self::connected(state, phase);
        if connected && !state.in_session {
            // Connect finished, Spotify was turned on or the app started with a grant. The last
            // session's floors and backoff don't hold back this one's first read.
            state.last_playback = None;
            state.last_queue = None;
            state.backoff = None;
            state.failures = 0;
        }
        state.in_session = connected;
        let demand = state.demand();
        let needs = connected && demand.needs_playback();
        let needs_queue = needs && demand.needs_queue();
        if needs && !state.demanded {
            let floor = state.last_playback.map(|last| last + PLAYBACK_FLOOR);
            state.next_playback = Some(floor.map_or(now, |floor| floor.max(now)));
            state.data_expires = None;
        } else if !needs && state.demanded {
            state.next_playback = None;
            state.follow_up = None;
            state.skip_check = None;
            state.next_queue = None;
            state.data_expires = Some(now + CACHE_TTL);
        }
        if needs_queue && !state.queue_demanded {
            let floor = state.last_queue.map(|last| last + QUEUE_FLOOR);
            state.next_queue = Some(floor.map_or(now, |floor| floor.max(now)));
        } else if !needs_queue {
            state.next_queue = None;
        }
        state.demanded = needs;
        state.queue_demanded = needs_queue;
        if state.data_expires.is_some_and(|at| at <= now) {
            state.clear_data();
        }
        if !needs || !state.has_data() {
            state.heartbeat = None;
        } else if Self::fresh(state, phase, now) && state.heartbeat.is_some_and(|at| at <= now) {
            state.beat += 1;
            state.sample += 1;
            state.heartbeat = Some(now + HEARTBEAT);
        }
        // Playback can turn stale with no request landing, so the page hears of it.
        let stale = !Self::fresh(state, phase, now);
        if stale != state.stale {
            state.stale = stale;
            state.sample += 1;
        }
        state.sample != before
    }

    /// Shown values are current. A rate limit, the quota or a halt makes them stale at once.
    /// Failed playback reads do only once [`STALE_INTERVALS`] pass without a good one, so a
    /// blip that the next read recovers from never shows.
    fn fresh(state: &State, phase: ConnectionPhase, now: Instant) -> bool {
        Self::connected(state, phase)
            && state.cooling(now).is_none()
            && !state.quota
            && state.halted.is_none()
            && Self::stale_at(state).is_none_or(|at| now < at)
    }

    /// When playback turns stale while its reads keep failing, or `None` while they succeed.
    fn stale_at(state: &State) -> Option<Instant> {
        if state.failures == 0 {
            return None;
        }
        match state.last_good {
            Some(good) => Some(good + Self::interval(state) * STALE_INTERVALS + POLL_JITTER),
            // With no good read yet there is nothing current to show.
            None => state.last_request,
        }
    }

    fn take_job(
        state: &mut State,
        tokens: &dyn TokenSource,
        phase: ConnectionPhase,
        now: Instant,
    ) -> Option<Job> {
        if !Self::connected(state, phase) {
            let error = if state.settings.enabled {
                SpotifyError::Reconnect
            } else {
                SpotifyError::Disabled
            };
            state.running = None;
            for command in state.commands.drain(..) {
                command.finish(Err(error));
            }
            return None;
        }
        if let Some(wait) = state.cooling(now) {
            let error = SpotifyError::RateLimited {
                retry_after: Some(wait),
            };
            for command in state.commands.drain(..) {
                command.finish(Err(error));
            }
            state.running = None;
            return None;
        }
        while let Some(command) = state.commands.pop_front() {
            let stale = command.auth != state.auth
                || command
                    .playback
                    .is_some_and(|generation| generation != state.playback_gen)
                || command
                    .targets
                    .is_some_and(|generation| generation != state.targets_gen);
            if stale {
                let busy = command.busy;
                command.finish(Err(SpotifyError::Stale));
                state.fail_notice(Some(busy), SpotifyError::Stale);
                if matches!(state.running, Some(running) if running == busy) {
                    state.running = None;
                }
                continue;
            }
            state.running = Some(command.busy);
            return Some(Job::Command(command));
        }
        state.running = None;
        if state.quota || state.halted.is_some() {
            return None;
        }
        if state.backoff.is_some_and(|until| until > now)
            || state
                .last_request
                .is_some_and(|last| last + REQUEST_SPACING > now)
        {
            return None;
        }
        if state.targets_wanted && Self::targets_due(state, now) <= now {
            state.targets_wanted = false;
            state.targets_retry = None;
            return Some(Job::Targets);
        }
        if !state.demanded {
            return None;
        }
        if [state.next_playback, state.follow_up]
            .into_iter()
            .flatten()
            .any(|due| due <= now)
        {
            return Some(Job::Playback);
        }
        if let Some(url) = Self::wanted_cover(state)
            && state.cover_tried.as_ref() != Some(&url)
        {
            state.cover_tried = Some(url.clone());
            return Some(Job::Artwork(url));
        }
        if state.queue_demanded && state.next_queue.is_some_and(|due| due <= now) {
            return Some(Job::Queue);
        }
        if state.saved_wanted
            && state.wants_saved()
            && state.saved_due.is_none_or(|due| due <= now)
        {
            state.saved_wanted = false;
            state.saved_due = None;
            let uri = state.playback.as_ref().and_then(library_item).cloned();
            if let Some(uri) = uri
                && tokens.granted_scopes().contains(READ_LIBRARY)
            {
                return Some(Job::Saved(uri));
            }
        }
        None
    }

    /// When the wanted targets read may go: its quiet retry, else its floor after the last one.
    fn targets_due(state: &State, now: Instant) -> Instant {
        match (state.targets_retry, state.last_targets) {
            (Some(retry), _) => retry,
            (None, Some(last)) => (last + TARGETS_FLOOR).max(now),
            (None, None) => now,
        }
    }

    fn wanted_cover(state: &State) -> Option<Url> {
        let url = state
            .playback
            .as_ref()?
            .item
            .as_ref()?
            .artwork_url
            .clone()?;
        (state.cover.as_ref().map(|cover| &cover.url) != Some(&url)).then_some(url)
    }

    fn next_wake(state: &State, phase: ConnectionPhase, now: Instant) -> Option<Instant> {
        if !Self::connected(state, phase) {
            return state.data_expires;
        }
        let mut wakes: Vec<Instant> = Vec::new();
        wakes.extend(state.data_expires);
        if Self::fresh(state, phase, now) {
            wakes.extend(state.heartbeat);
            // Wake as playback turns stale, so the page and Tiles show it then.
            wakes.extend(Self::stale_at(state));
        }
        if let Some(wait) = state.cooling(now) {
            wakes.push(now + wait);
            return wakes.into_iter().min();
        }
        if !state.commands.is_empty() {
            return Some(now);
        }
        if !state.quota && state.halted.is_none() {
            let gate = [
                state.backoff,
                state.last_request.map(|last| last + REQUEST_SPACING),
            ]
            .into_iter()
            .flatten()
            .max()
            .unwrap_or(now);
            let mut due = Vec::new();
            if state.targets_wanted {
                due.push(Self::targets_due(state, now));
            }
            if state.demanded {
                due.extend(state.next_playback);
                due.extend(state.follow_up);
                if state.queue_demanded {
                    due.extend(state.next_queue);
                }
                if Self::wanted_cover(state)
                    .is_some_and(|url| state.cover_tried.as_ref() != Some(&url))
                {
                    due.push(now);
                }
                if state.saved_wanted && state.wants_saved() {
                    due.push(state.saved_due.unwrap_or(now));
                }
            }
            wakes.extend(due.into_iter().map(|at| at.max(gate)));
        }
        wakes.into_iter().min()
    }

    fn call<T>(
        &self,
        kind: RequestKind,
        request: impl Fn(&AccessToken) -> Result<T, SpotifyError>,
    ) -> Result<T, SpotifyError> {
        super::super::api::authorized(&*self.deps.tokens, |token| {
            self.count(kind);
            request(token)
        })
    }

    /// Counts one request for the opt-in debug line.
    fn count(&self, kind: RequestKind) {
        let now = self.deps.clock.now();
        let line = self.meter.lock().unwrap().record(kind, now);
        if let Some(line) = line.filter(|_| self.trace) {
            eprintln!("{line}");
        }
    }

    fn run(&self, job: Job, auth: u64) {
        let api = &self.deps.api;
        match job {
            Job::Command(command) => {
                let result = self.execute(&command.action);
                let now = self.deps.clock.now();
                let mut state = self.state.lock().unwrap();
                if state.auth != auth {
                    command.finish(Err(SpotifyError::Cancelled));
                    return;
                }
                Self::after_command(&mut state, &*self.deps.clock, command, result, now);
            }
            Job::Playback => {
                let result = self.call(RequestKind::Playback, |token| api.playback(token));
                let now = self.deps.clock.now();
                let mut state = self.state.lock().unwrap();
                if state.auth != auth {
                    return;
                }
                state.last_request = Some(now);
                state.last_playback = Some(now);
                state.next_playback = None;
                match result {
                    Ok(snapshot) => {
                        Self::succeeded(&mut state);
                        state.last_good = Some(now);
                        Self::apply_playback(&mut state, &*self.deps.clock, snapshot, now);
                        Self::after_read(&mut state, now);
                    }
                    Err(SpotifyError::Idle | SpotifyError::NoActiveTarget) => {
                        Self::succeeded(&mut state);
                        state.last_good = Some(now);
                        let idle = PlaybackSnapshot {
                            sampled_at: now,
                            state: PlaybackState::Idle,
                            item: None,
                            context: None,
                            progress: None,
                            duration: None,
                            allowed: Default::default(),
                            shuffle: None,
                            repeat: None,
                            target: None,
                            volume_percent: None,
                            saved: SavedState::Unknown,
                        };
                        Self::apply_playback(&mut state, &*self.deps.clock, idle, now);
                        Self::after_read(&mut state, now);
                    }
                    Err(error) => {
                        // The retry delay, cooldown or backoff decides when the next read goes out.
                        Self::failed(&mut state, &*self.deps.clock, error, now);
                        state.next_playback = Some(now);
                    }
                }
            }
            Job::Queue => {
                let result = self.call(RequestKind::Queue, |token| api.queue(token));
                let now = self.deps.clock.now();
                let mut state = self.state.lock().unwrap();
                if state.auth != auth {
                    return;
                }
                state.last_request = Some(now);
                state.last_queue = Some(now);
                state.next_queue = Some(now + QUEUE_FLOOR + self.deps.clock.jitter(POLL_JITTER));
                match result {
                    Ok(queue) => {
                        Self::side_succeeded(&mut state);
                        state.queue_retried = false;
                        if state.queue.as_ref() != Some(&queue) {
                            state.queue_gen = state.next_generation();
                            state.queue = Some(queue);
                            state.sample += 1;
                        }
                    }
                    Err(SpotifyError::Idle | SpotifyError::NoActiveTarget) => {
                        Self::side_succeeded(&mut state);
                        state.queue_retried = false;
                        if state.queue.take().is_some() {
                            state.queue_gen = state.next_generation();
                            state.sample += 1;
                        }
                    }
                    Err(error) => {
                        if Self::side_failed(&mut state, &*self.deps.clock, error, now)
                            && !std::mem::replace(&mut state.queue_retried, true)
                        {
                            state.next_queue = Some(now + READ_RETRY);
                        }
                    }
                }
            }
            Job::Targets => {
                let result = self.call(RequestKind::Targets, |token| api.devices(token));
                let now = self.deps.clock.now();
                let mut state = self.state.lock().unwrap();
                if state.auth != auth {
                    return;
                }
                state.last_request = Some(now);
                state.last_targets = Some(now);
                match result {
                    Ok(targets) => {
                        Self::side_succeeded(&mut state);
                        state.targets_retried = false;
                        if state.targets != targets {
                            state.targets_gen = state.next_generation();
                            state.targets = targets;
                        }
                    }
                    Err(error) => {
                        if Self::side_failed(&mut state, &*self.deps.clock, error, now)
                            && !std::mem::replace(&mut state.targets_retried, true)
                        {
                            state.targets_wanted = true;
                            state.targets_retry = Some(now + READ_RETRY);
                        } else {
                            state.fail_notice(Some(BusyAction::Targets), error);
                        }
                    }
                }
            }
            Job::Saved(uri) => {
                let result = self.call(RequestKind::Liked, |token| api.contains(token, &uri));
                let now = self.deps.clock.now();
                let mut state = self.state.lock().unwrap();
                if state.auth != auth {
                    return;
                }
                state.last_request = Some(now);
                let current = state.playback.as_ref().and_then(library_item) == Some(&uri);
                match result {
                    Ok(liked) => {
                        Self::side_succeeded(&mut state);
                        state.remember_liked(&uri, liked);
                        let saved = saved_state(liked);
                        if current && state.saved != saved {
                            state.saved = saved;
                            state.sample += 1;
                        }
                    }
                    Err(error) => {
                        // Like stays unknown for this track after the one retry.
                        if Self::side_failed(&mut state, &*self.deps.clock, error, now)
                            && current
                            && !std::mem::replace(&mut state.saved_retried, true)
                        {
                            state.saved_wanted = true;
                            state.saved_due = Some(now + READ_RETRY);
                        }
                    }
                }
            }
            Job::Artwork(url) => {
                self.count(RequestKind::Artwork);
                let result = api.artwork(&url);
                let now = self.deps.clock.now();
                let mut state = self.state.lock().unwrap();
                if state.auth != auth {
                    return;
                }
                state.last_request = Some(now);
                if let Ok(artwork) = result
                    && Self::wanted_cover(&state).as_ref() == Some(&url)
                {
                    let id = format!("sha256:{:x}", Sha256::digest(&artwork.bytes));
                    if !state.pictures.iter().any(|(key, _)| key == &id) {
                        if state.pictures.len() == PICTURES {
                            state.pictures.pop_front();
                        }
                        state
                            .pictures
                            .push_back((id.clone(), artwork.bytes.clone()));
                    }
                    state.cover = Some(Cover { url, id, artwork });
                    state.sample += 1;
                }
            }
        }
    }

    fn execute(&self, action: &SpotifyAction) -> Result<(), SpotifyError> {
        let api = &self.deps.api;
        self.call(RequestKind::Command, |bearer| match action {
            SpotifyAction::Play { target } => api.play(bearer, target.as_ref()),
            SpotifyAction::Pause { target } => api.pause(bearer, target.as_ref()),
            SpotifyAction::Next { target } => api.next(bearer, target.as_ref()),
            SpotifyAction::Previous { target } => api.previous(bearer, target.as_ref()),
            SpotifyAction::Shuffle { target, enabled } => {
                api.shuffle(bearer, target.as_ref(), *enabled)
            }
            SpotifyAction::Repeat { target, mode } => api.repeat(bearer, target.as_ref(), *mode),
            SpotifyAction::Volume { target, percent } => {
                api.volume(bearer, target.as_ref(), *percent)
            }
            SpotifyAction::Seek { target, position } => {
                api.seek(bearer, target.as_ref(), *position)
            }
            SpotifyAction::Transfer { target } => api.transfer(bearer, target),
            SpotifyAction::Save { item } => api.save(bearer, item),
            SpotifyAction::Remove { item } => api.remove(bearer, item),
            SpotifyAction::StartContext { target, playlist } => {
                api.start_context(bearer, target, playlist)
            }
        })
    }

    fn succeeded(state: &mut State) {
        state.failures = 0;
        state.backoff = None;
        state.rate_strikes = 0;
        if !matches!(
            state.error,
            Some(SpotifyError::QuotaExceeded { .. }) if state.quota
        ) {
            state.error = None;
        }
    }

    /// Records a failed request. Rate limits share one cooldown for reads and writes.
    fn failed(state: &mut State, clock: &dyn Clock, error: SpotifyError, now: Instant) {
        match error {
            SpotifyError::RateLimited { retry_after } => {
                state.rate_strikes += 1;
                let wait = match retry_after {
                    Some(wait) => wait + clock.jitter(RETRY_AFTER_JITTER),
                    None => {
                        let doublings = (state.rate_strikes - 1).min(16);
                        (RATE_LIMIT_DEFAULT * 2u32.pow(doublings)
                            + clock.jitter(RETRY_AFTER_JITTER))
                        .min(RATE_LIMIT_CAP)
                    }
                };
                state.cooldown = Some(now + wait);
                state.error = Some(SpotifyError::RateLimited {
                    retry_after: Some(wait),
                });
            }
            SpotifyError::QuotaExceeded { retry_after } => {
                let wait =
                    retry_after.unwrap_or(RATE_LIMIT_DEFAULT) + clock.jitter(RETRY_AFTER_JITTER);
                state.cooldown = Some(now + wait);
                state.quota = true;
                state.error = Some(error);
            }
            SpotifyError::Transport
            | SpotifyError::InvalidResponse
            | SpotifyError::Busy
            | SpotifyError::Unavailable => {
                state.failures += 1;
                let wait = if state.failures == 1 {
                    // A network blip or a Spotify 5xx: read once more, quietly.
                    READ_RETRY
                } else {
                    state.error = Some(error);
                    let doublings = (state.failures - 2).min(16);
                    (BACKOFF_MIN * 2u32.pow(doublings)).min(BACKOFF_MAX)
                };
                state.backoff = Some(now + wait);
            }
            SpotifyError::Idle | SpotifyError::NoActiveTarget | SpotifyError::Stale => {}
            _ => {
                state.halted = Some(error);
                state.error = Some(error);
            }
        }
    }

    /// A queue, Liked Songs or targets read went through. It says nothing about playback reads,
    /// so their failures and error stand.
    fn side_succeeded(state: &mut State) {
        state.rate_strikes = 0;
    }

    /// A queue, Liked Songs or targets read failed. A rate limit, the quota or a lost grant acts
    /// on the whole source, as for any request. Anything else stays with that read: playback,
    /// the page status and the Tiles carry on. Returns whether the read may go once more.
    fn side_failed(
        state: &mut State,
        clock: &dyn Clock,
        error: SpotifyError,
        now: Instant,
    ) -> bool {
        match error {
            SpotifyError::RateLimited { .. }
            | SpotifyError::QuotaExceeded { .. }
            | SpotifyError::Unauthorized
            | SpotifyError::Reconnect
            | SpotifyError::InvalidGrant => {
                Self::failed(state, clock, error, now);
                false
            }
            SpotifyError::Transport | SpotifyError::InvalidResponse | SpotifyError::Busy => true,
            _ => false,
        }
    }

    fn interval(state: &State) -> Duration {
        match state.playback.as_ref().map(|playback| playback.state) {
            Some(PlaybackState::Playing) => PLAYING_INTERVAL,
            Some(PlaybackState::Paused) => PAUSED_INTERVAL,
            _ => IDLE_INTERVAL,
        }
    }

    fn apply_playback(
        state: &mut State,
        clock: &dyn Clock,
        mut snapshot: PlaybackSnapshot,
        now: Instant,
    ) {
        if let Some(item) = snapshot.item.as_mut() {
            for text in [&mut item.title, &mut item.collection]
                .into_iter()
                .flatten()
            {
                bound(text);
            }
            item.artists.iter_mut().for_each(bound);
        }
        let identity: Identity = snapshot
            .item
            .as_ref()
            .map(|item| (item.uri.clone(), item.title.clone()));
        let saved_before = state.saved;
        if identity != state.identity || state.playback.is_none() {
            state.playback_gen = state.next_generation();
            state.identity = identity;
            state.saved = snapshot.saved;
            state.saved_wanted = snapshot.item.is_some();
            state.saved_due = None;
            state.saved_retried = false;
            if state.queue_demanded {
                let floor = state.last_queue.map(|last| last + QUEUE_FLOOR);
                state.next_queue = Some(floor.map_or(now, |floor| floor.max(now)));
            }
        }
        // A track heard before, or the one a skip left, takes its Liked Songs answer from the cache.
        let cached = library_item(&snapshot).and_then(|uri| state.known_liked(uri));
        if state.saved == SavedState::Unknown
            && let Some(liked) = cached
        {
            state.saved = saved_state(liked);
            state.saved_wanted = false;
        }
        let previous_artwork = state
            .playback
            .as_ref()
            .and_then(|playback| playback.item.as_ref())
            .and_then(|item| item.artwork_url.as_ref());
        let current_artwork = snapshot
            .item
            .as_ref()
            .and_then(|item| item.artwork_url.as_ref());
        if current_artwork != previous_artwork {
            state.cover = None;
            state.cover_tried = None;
        }
        // Progress a Tile can't tick forward to from its last sample.
        let jumped = state.playback.as_ref().is_none_or(|old| {
            old.state != snapshot.state
                || old.item != snapshot.item
                || old.duration != snapshot.duration
                || drifted(old, &snapshot)
        });
        if jumped {
            state.progress_mark += 1;
        }
        let changed = jumped
            || state.playback.as_ref().is_some_and(|old| {
                old.shuffle != snapshot.shuffle
                    || old.repeat != snapshot.repeat
                    || old.volume_percent != snapshot.volume_percent
            })
            || state.saved != saved_before;
        state.pending_volume = None;
        state.playback = Some(snapshot);
        let mut wait = Self::interval(state) + clock.jitter(POLL_JITTER);
        if let Some(playback) = state.playback.as_ref()
            && playback.state == PlaybackState::Playing
            && let (Some(progress), Some(duration)) = (playback.progress, playback.duration)
            && progress < duration
        {
            let boundary = duration.saturating_sub(progress) + RECONCILE_DELAY;
            wait = wait.min(boundary.max(PLAYBACK_FLOOR));
        }
        state.next_playback = Some(now + wait);
        if changed {
            state.sample += 1;
        }
        if state.heartbeat.is_none() {
            state.heartbeat = Some(now + HEARTBEAT);
        }
    }

    /// Settles the follow-up read and a skip's recheck once a playback read lands.
    fn after_read(state: &mut State, now: Instant) {
        let followed_up = state.follow_up.is_some_and(|due| due <= now);
        if followed_up {
            state.follow_up = None;
        }
        let Some((from, at)) = state.skip_check.clone() else {
            return;
        };
        if state.identity != from {
            // The skip landed.
            state.skip_check = None;
        } else if followed_up || now >= at {
            // Still the old track: read once more at the recheck time, never again after it.
            state.skip_check = None;
            if now < at {
                state.follow_up = Some(at);
            }
        }
    }

    fn after_command(
        state: &mut State,
        clock: &dyn Clock,
        command: Command,
        result: Result<(), SpotifyError>,
        now: Instant,
    ) {
        state.running = None;
        let busy = command.busy;
        match result {
            Ok(()) => {
                Self::succeeded(state);
                match &command.action {
                    SpotifyAction::Next { .. }
                    | SpotifyAction::Previous { .. }
                    | SpotifyAction::Transfer { .. }
                    | SpotifyAction::StartContext { .. } => {
                        // What the user saw is gone: later intents captured against it are stale.
                        state.playback_gen = state.next_generation();
                        state.saved = SavedState::Unknown;
                    }
                    SpotifyAction::Play { .. } | SpotifyAction::Pause { .. } => {
                        let playing = matches!(command.action, SpotifyAction::Play { .. });
                        state.progress_mark += 1;
                        if let Some(playback) = state.playback.as_mut() {
                            playback.progress = extrapolate(playback, now);
                            playback.sampled_at = now;
                            playback.state = if playing {
                                PlaybackState::Playing
                            } else {
                                PlaybackState::Paused
                            };
                        }
                    }
                    SpotifyAction::Shuffle { enabled, .. } => {
                        if let Some(playback) = state.playback.as_mut() {
                            playback.shuffle = Some(*enabled);
                        }
                    }
                    SpotifyAction::Repeat { mode, .. } => {
                        if let Some(playback) = state.playback.as_mut() {
                            playback.repeat = Some(*mode);
                        }
                    }
                    SpotifyAction::Volume { percent, .. } => {
                        if let Some(playback) = state.playback.as_mut() {
                            playback.volume_percent = Some(*percent);
                        }
                    }
                    SpotifyAction::Seek { position, .. } => {
                        state.progress_mark += 1;
                        if let Some(playback) = state.playback.as_mut() {
                            playback.progress = Some(*position);
                            playback.sampled_at = now;
                        }
                    }
                    SpotifyAction::Save { item } => {
                        state.saved = SavedState::Saved;
                        state.remember_liked(item, true);
                        state.notice(Some(busy), copy::SAVED.into());
                    }
                    SpotifyAction::Remove { item } => {
                        state.saved = SavedState::Unsaved;
                        state.remember_liked(item, false);
                        state.notice(Some(busy), copy::REMOVED.into());
                    }
                }
                if matches!(command.action, SpotifyAction::Transfer { .. }) {
                    state.targets_wanted = state.preview();
                }
                if matches!(
                    command.action,
                    SpotifyAction::Next { .. } | SpotifyAction::Previous { .. }
                ) {
                    state.skip_check = Some((state.identity.clone(), now + SKIP_RECHECK_DELAY));
                }
                if state.demanded {
                    // The rate-limit, backoff and spacing gates in `take_job` still apply to it.
                    state.follow_up = Some(now + FOLLOW_UP_DELAY);
                }
                state.sample += 1;
                command.finish(Ok(()));
            }
            Err(error) => {
                if matches!(
                    error,
                    SpotifyError::RateLimited { .. } | SpotifyError::QuotaExceeded { .. }
                ) {
                    Self::failed(state, clock, error, now);
                } else if matches!(
                    error,
                    SpotifyError::Unauthorized
                        | SpotifyError::Reconnect
                        | SpotifyError::InvalidGrant
                ) {
                    state.halted = Some(error);
                    state.error = Some(error);
                }
                if matches!(command.action, SpotifyAction::Volume { .. }) {
                    state.pending_volume = None;
                }
                state.fail_notice(Some(busy), error);
                command.finish(Err(error));
            }
        }
    }

    // ---- Intents ------------------------------------------------------------------------------

    pub fn dispatch(&self, intent: SpotifyPageIntent) -> Result<(), SpotifyError> {
        self.dispatch_with(intent, None)
    }

    /// Dispatches a press from a Device's Now playing Tile and waits for Spotify's answer:
    /// `previous`, `play_pause`, `next`, `shuffle`, `repeat`, `volume_down`, `volume_up` or `like`.
    /// Shuffle toggles and repeat moves to its next mode (off, all, one, off) from the last snapshot.
    pub fn act(&self, action: &str, timeout: Duration) -> Result<(), SpotifyError> {
        if action == "like" {
            // Both Liked Songs scopes, or the Tile couldn't show the answer it changes.
            self.scope(READ_LIBRARY)?;
            self.scope(MODIFY_LIBRARY)?;
        }
        let intent = {
            let state = self.state.lock().unwrap();
            let key = state.playback_key().ok_or(SpotifyError::Idle)?;
            let playback = Self::current(&state, key)?;
            match action {
                "previous" => SpotifyPageIntent::PlaybackAction {
                    key,
                    action: PlaybackIntent::Previous,
                },
                "play_pause" => SpotifyPageIntent::PlaybackAction {
                    key,
                    action: PlaybackIntent::PlayPause,
                },
                "next" => SpotifyPageIntent::PlaybackAction {
                    key,
                    action: PlaybackIntent::Next,
                },
                "shuffle" => SpotifyPageIntent::PlaybackAction {
                    key,
                    action: PlaybackIntent::Shuffle(!playback.shuffle.unwrap_or(false)),
                },
                "repeat" => SpotifyPageIntent::PlaybackAction {
                    key,
                    action: PlaybackIntent::Repeat(match playback.repeat.unwrap_or_default() {
                        RepeatMode::Off => RepeatMode::Context,
                        RepeatMode::Context => RepeatMode::Track,
                        RepeatMode::Track => RepeatMode::Off,
                    }),
                },
                "volume_down" | "volume_up" => {
                    // Step from a level still on its way, so quick presses add up.
                    let level = state
                        .pending_volume
                        .or(playback.volume_percent)
                        .ok_or(SpotifyError::Unavailable)?;
                    let percent = if action == "volume_up" {
                        level.saturating_add(VOLUME_STEP).min(100)
                    } else {
                        level.saturating_sub(VOLUME_STEP)
                    };
                    SpotifyPageIntent::SetVolume { key, percent }
                }
                "like" => SpotifyPageIntent::SetSaved {
                    key,
                    saved: match state.saved {
                        SavedState::Saved => false,
                        SavedState::Unsaved => true,
                        SavedState::Unknown => return Err(SpotifyError::Unavailable),
                    },
                },
                _ => return Err(SpotifyError::Unavailable),
            }
        };
        self.wait(intent, timeout)
    }

    /// Applies a drag on a Device's Now playing Tile and waits for Spotify's answer: `volume` in
    /// percent, 0 to 100, or `progress` in milliseconds into the item, which seeks.
    pub fn set(&self, stream: &str, value: f64, timeout: Duration) -> Result<(), SpotifyError> {
        if !value.is_finite() {
            return Err(SpotifyError::Unavailable);
        }
        let key = self
            .state
            .lock()
            .unwrap()
            .playback_key()
            .ok_or(SpotifyError::Idle)?;
        let intent = match stream {
            "volume" => SpotifyPageIntent::SetVolume {
                key,
                percent: value.round().clamp(0.0, 100.0) as u8,
            },
            "progress" => SpotifyPageIntent::Seek {
                key,
                // Saturates at both ends; the handler clamps it to the item's duration.
                position: Duration::from_millis(value.round().max(0.0) as u64),
            },
            _ => return Err(SpotifyError::Unavailable),
        };
        self.wait(intent, timeout)
    }

    /// Dispatches a Device's intent and waits up to `timeout` for Spotify's answer.
    fn wait(&self, intent: SpotifyPageIntent, timeout: Duration) -> Result<(), SpotifyError> {
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        let ticket = self.state.lock().unwrap().next_generation();
        self.dispatch_with(intent, Some(Done { reply, ticket }))?;
        if let Ok(result) = answer.recv_timeout(timeout) {
            return result;
        }
        // Still queued: drop it so a late press can't fire after the Device gave up.
        let cancelled = {
            let mut state = self.state.lock().unwrap();
            let queued = state
                .commands
                .iter()
                .position(|command| command.done.as_ref().is_some_and(|d| d.ticket == ticket));
            queued
                .and_then(|index| state.commands.remove(index))
                .is_some()
        };
        if cancelled {
            self.poke();
            self.changed();
            return Err(SpotifyError::Busy);
        }
        // Already sent: it may still land, so say only that Spotify hasn't answered.
        answer.try_recv().unwrap_or(Err(SpotifyError::NoResponse))
    }

    fn dispatch_with(
        &self,
        intent: SpotifyPageIntent,
        done: Option<Done>,
    ) -> Result<(), SpotifyError> {
        let result = self.handle(intent, done);
        self.poke();
        self.changed();
        result
    }

    fn handle(&self, intent: SpotifyPageIntent, done: Option<Done>) -> Result<(), SpotifyError> {
        let tokens = &self.deps.tokens;
        match intent {
            SpotifyPageIntent::SetEnabled(enabled) => {
                if enabled {
                    self.page_open();
                }
                self.set_enabled(enabled)
            }
            SpotifyPageIntent::EditClientId(id) => self.edit_client_id(id),
            SpotifyPageIntent::Connect | SpotifyPageIntent::Reconnect => {
                self.page_open();
                let client_id = {
                    let state = self.state.lock().unwrap();
                    if !state.settings.enabled {
                        return Err(SpotifyError::Disabled);
                    }
                    if !valid_client_id(&state.settings.client_id) {
                        return Err(SpotifyError::InvalidClientId);
                    }
                    state.settings.client_id.clone()
                };
                let result = tokens.connect(&client_id);
                let mut state = self.state.lock().unwrap();
                match result {
                    Ok(()) => {
                        state.halted = None;
                        state.error = None;
                        state.notice = None;
                    }
                    Err(error) => state.fail_notice(Some(BusyAction::Connect), error),
                }
                result
            }
            SpotifyPageIntent::CancelConnect => {
                tokens.cancel();
                Ok(())
            }
            SpotifyPageIntent::Disconnect => {
                self.state.lock().unwrap().reset_account();
                let result = tokens.disconnect();
                if let Err(error) = result {
                    self.state
                        .lock()
                        .unwrap()
                        .fail_notice(Some(BusyAction::Disconnect), error);
                }
                result
            }
            SpotifyPageIntent::Retry => {
                let now = self.deps.clock.now();
                let mut state = self.state.lock().unwrap();
                if let Some(wait) = state.cooling(now) {
                    return Err(Self::cooling_error(&state, wait));
                }
                state.quota = false;
                state.halted = None;
                state.error = None;
                state.backoff = None;
                state.failures = 0;
                state.notice = None;
                state.next_playback = state.demanded.then_some(now);
                if state.queue_demanded {
                    state.next_queue = Some(now);
                }
                Ok(())
            }
            SpotifyPageIntent::CopyRedirectUri
            | SpotifyPageIntent::OpenDashboard
            | SpotifyPageIntent::OpenPrivacy => Ok(()),
            SpotifyPageIntent::PreviewVisible(visible) => {
                self.state.lock().unwrap().preview = visible;
                Ok(())
            }
            SpotifyPageIntent::PlaybackAction { key, action } => {
                let mut state = self.guard()?;
                let playback = Self::current(&state, key)?;
                let target = playback
                    .target
                    .as_ref()
                    .and_then(|target| target.id.clone());
                let (action, control) = match action {
                    PlaybackIntent::Play => (SpotifyAction::Play { target }, PlaybackControl::Play),
                    PlaybackIntent::Pause => {
                        (SpotifyAction::Pause { target }, PlaybackControl::Pause)
                    }
                    PlaybackIntent::PlayPause if playback.state == PlaybackState::Playing => {
                        (SpotifyAction::Pause { target }, PlaybackControl::Pause)
                    }
                    PlaybackIntent::PlayPause => {
                        (SpotifyAction::Play { target }, PlaybackControl::Play)
                    }
                    PlaybackIntent::Next => (SpotifyAction::Next { target }, PlaybackControl::Next),
                    PlaybackIntent::Previous => (
                        SpotifyAction::Previous { target },
                        PlaybackControl::Previous,
                    ),
                    PlaybackIntent::Shuffle(enabled) => (
                        SpotifyAction::Shuffle { target, enabled },
                        PlaybackControl::Shuffle,
                    ),
                    PlaybackIntent::Repeat(mode) => (
                        SpotifyAction::Repeat { target, mode },
                        PlaybackControl::Repeat,
                    ),
                };
                if !playback.allowed.contains(&control) {
                    return Err(SpotifyError::Unavailable);
                }
                self.scope(MODIFY_PLAYBACK)?;
                let generation = state.playback_gen;
                Self::enqueue(
                    &mut state,
                    action,
                    BusyAction::Playback,
                    Some(generation),
                    None,
                    done,
                );
                Ok(())
            }
            SpotifyPageIntent::SetVolume { key, percent } => {
                let mut state = self.guard()?;
                let playback = Self::current(&state, key)?;
                if !has_volume(playback) {
                    return Err(SpotifyError::Unavailable);
                }
                self.scope(MODIFY_PLAYBACK)?;
                let target = playback
                    .target
                    .as_ref()
                    .and_then(|target| target.id.clone());
                let percent = percent.min(100);
                let generation = state.playback_gen;
                let auth = state.auth;
                state.pending_volume = Some(percent);
                let queued = state.commands.iter_mut().find(|command| {
                    matches!(command.action, SpotifyAction::Volume { .. }) && command.auth == auth
                });
                if let Some(queued) = queued {
                    // Coalesce: the newest level replaces one that hasn't gone out yet.
                    queued.action = SpotifyAction::Volume { target, percent };
                    queued.playback = Some(generation);
                    if let Some(old) = std::mem::replace(&mut queued.done, done) {
                        old.send(Ok(()));
                    }
                } else {
                    Self::enqueue(
                        &mut state,
                        SpotifyAction::Volume { target, percent },
                        BusyAction::Playback,
                        Some(generation),
                        None,
                        done,
                    );
                }
                Ok(())
            }
            SpotifyPageIntent::Seek { key, position } => {
                let mut state = self.guard()?;
                let playback = Self::current(&state, key)?;
                if !playback.allowed.contains(&PlaybackControl::Seek) {
                    return Err(SpotifyError::Unavailable);
                }
                self.scope(MODIFY_PLAYBACK)?;
                let target = playback
                    .target
                    .as_ref()
                    .and_then(|target| target.id.clone());
                let position = playback
                    .duration
                    .map_or(position, |duration| position.min(duration));
                let generation = state.playback_gen;
                let auth = state.auth;
                let queued = state.commands.iter_mut().find(|command| {
                    matches!(command.action, SpotifyAction::Seek { .. }) && command.auth == auth
                });
                if let Some(queued) = queued {
                    // Coalesce: a drag's newest position replaces one that hasn't gone out yet.
                    queued.action = SpotifyAction::Seek { target, position };
                    queued.playback = Some(generation);
                    if let Some(old) = std::mem::replace(&mut queued.done, done) {
                        old.send(Ok(()));
                    }
                } else {
                    Self::enqueue(
                        &mut state,
                        SpotifyAction::Seek { target, position },
                        BusyAction::Playback,
                        Some(generation),
                        None,
                        done,
                    );
                }
                Ok(())
            }
            SpotifyPageIntent::RefreshTargets => {
                let mut state = self.guard()?;
                state.targets_wanted = true;
                state.targets_retried = false;
                Ok(())
            }
            SpotifyPageIntent::TransferPlayback(key) => {
                let mut state = self.guard()?;
                let target = Self::target(&state, key)?;
                self.scope(MODIFY_PLAYBACK)?;
                let generation = state.targets_gen;
                Self::enqueue(
                    &mut state,
                    SpotifyAction::Transfer { target },
                    BusyAction::Transfer,
                    None,
                    Some(generation),
                    done,
                );
                Ok(())
            }
            SpotifyPageIntent::OpenContent(key) | SpotifyPageIntent::ShowFullMetadata(key) => {
                self.content_link(key).map(|_| ())
            }
            SpotifyPageIntent::SetSaved { key, saved } => {
                let mut state = self.guard()?;
                let playback = Self::current(&state, key)?;
                let item = playback
                    .item
                    .as_ref()
                    .filter(|item| item.kind == ItemKind::Track && !item.local)
                    .and_then(|item| item.uri.clone())
                    .ok_or(SpotifyError::Unavailable)?;
                self.scope(MODIFY_LIBRARY)?;
                let action = if saved {
                    SpotifyAction::Save { item }
                } else {
                    SpotifyAction::Remove { item }
                };
                let generation = state.playback_gen;
                Self::enqueue(
                    &mut state,
                    action,
                    BusyAction::SavedState,
                    Some(generation),
                    None,
                    done,
                );
                Ok(())
            }
            SpotifyPageIntent::SetPlaylist { label, uri } => {
                let label = label.trim().to_owned();
                if label.is_empty() || label.chars().count() > LABEL_LIMIT {
                    return Err(SpotifyError::InvalidPlaylist);
                }
                let uri = normalize_playlist(&uri).ok_or(SpotifyError::InvalidPlaylist)?;
                self.change_settings(|settings| {
                    if let Some(existing) = settings
                        .playlists
                        .iter_mut()
                        .find(|shortcut| shortcut.uri == uri)
                    {
                        existing.label = label;
                    } else if settings.playlists.len() >= PLAYLIST_LIMIT {
                        return Err(SpotifyError::InvalidPlaylist);
                    } else {
                        settings.playlists.push(PlaylistShortcut { label, uri });
                    }
                    Ok(())
                })
            }
            SpotifyPageIntent::RemovePlaylist(key) => {
                {
                    let state = self.state.lock().unwrap();
                    if key.generation != state.playlists_gen
                        || key.index as usize >= state.settings.playlists.len()
                    {
                        return Err(SpotifyError::Stale);
                    }
                }
                self.change_settings(|settings| {
                    settings.playlists.remove(key.index as usize);
                    Ok(())
                })
            }
            SpotifyPageIntent::StartPlaylist { shortcut, target } => {
                let mut state = self.guard()?;
                if shortcut.generation != state.playlists_gen {
                    return Err(SpotifyError::Stale);
                }
                let playlist = state
                    .settings
                    .playlists
                    .get(shortcut.index as usize)
                    .map(|shortcut| shortcut.uri.clone())
                    .ok_or(SpotifyError::Stale)?;
                let target = Self::target(&state, target)?;
                self.scope(MODIFY_PLAYBACK)?;
                let generation = state.targets_gen;
                Self::enqueue(
                    &mut state,
                    SpotifyAction::StartContext { target, playlist },
                    BusyAction::Playlist,
                    None,
                    Some(generation),
                    done,
                );
                Ok(())
            }
            SpotifyPageIntent::AddPreset(_) => {
                if self.phase() == ConnectionPhase::Connected {
                    Ok(())
                } else {
                    Err(SpotifyError::Unavailable)
                }
            }
        }
    }

    /// Only the open Plugin page turns Spotify on from its switch or connects, so its preview is
    /// demand from then on, even if its PreviewVisible never reached this source. The first read
    /// after sign-in then goes out without the page being opened again.
    fn page_open(&self) {
        self.state.lock().unwrap().preview = true;
    }

    fn enqueue(
        state: &mut State,
        action: SpotifyAction,
        busy: BusyAction,
        playback: Option<u64>,
        targets: Option<u64>,
        done: Option<Done>,
    ) {
        let auth = state.auth;
        state.running = Some(busy);
        state.commands.push_back(Command {
            action,
            busy,
            playback,
            targets,
            auth,
            done,
        });
    }

    /// The state lock, when commands may run now: on, connected and not cooling down.
    fn guard(&self) -> Result<std::sync::MutexGuard<'_, State>, SpotifyError> {
        let phase = self.deps.tokens.phase();
        let now = self.deps.clock.now();
        let state = self.state.lock().unwrap();
        if !state.settings.enabled {
            return Err(SpotifyError::Disabled);
        }
        if phase != ConnectionPhase::Connected {
            return Err(SpotifyError::Reconnect);
        }
        if let Some(wait) = state.cooling(now) {
            return Err(Self::cooling_error(&state, wait));
        }
        Ok(state)
    }

    /// Why a request waits during a cooldown: the developer quota or a rate limit.
    fn cooling_error(state: &State, wait: Duration) -> SpotifyError {
        if state.quota {
            SpotifyError::QuotaExceeded {
                retry_after: Some(wait),
            }
        } else {
            SpotifyError::RateLimited {
                retry_after: Some(wait),
            }
        }
    }

    fn scope(&self, scope: &str) -> Result<(), SpotifyError> {
        if self.deps.tokens.granted_scopes().contains(scope) {
            Ok(())
        } else {
            Err(SpotifyError::InsufficientScope)
        }
    }

    fn current(state: &State, key: RowKey) -> Result<&PlaybackSnapshot, SpotifyError> {
        if Some(key) != state.playback_key() {
            return Err(SpotifyError::Stale);
        }
        let playback = state.playback.as_ref().ok_or(SpotifyError::Stale)?;
        if playback.item.is_none() {
            return Err(SpotifyError::Idle);
        }
        Ok(playback)
    }

    fn target(
        state: &State,
        key: RowKey,
    ) -> Result<super::super::model::ConnectDeviceId, SpotifyError> {
        if key.generation != state.targets_gen {
            return Err(SpotifyError::Stale);
        }
        let target = state
            .targets
            .get(key.index as usize)
            .ok_or(SpotifyError::Stale)?;
        if target.restricted {
            return Err(SpotifyError::Unavailable);
        }
        target.id.clone().ok_or(SpotifyError::Unavailable)
    }

    fn set_enabled(&self, enabled: bool) -> Result<(), SpotifyError> {
        {
            let mut state = self.state.lock().unwrap();
            if state.settings.enabled == enabled {
                return Ok(());
            }
            let mut next = state.settings.clone();
            next.enabled = enabled;
            self.deps.settings.save(&next)?;
            state.settings = next;
            state.unreadable = false;
            if !enabled {
                // Off keeps the grant and stops all traffic and display data.
                state.reset_account();
            }
        }
        self.deps.tokens.set_enabled(enabled);
        Ok(())
    }

    fn edit_client_id(&self, id: String) -> Result<(), SpotifyError> {
        let id = id.trim().to_owned();
        {
            let mut state = self.state.lock().unwrap();
            state.client_id_draft = id.clone();
            if !valid_client_id(&id) {
                state.client_id_error = Some(copy::CLIENT_ID.into());
                return Err(SpotifyError::InvalidClientId);
            }
            state.client_id_error = None;
            if state.settings.client_id == id {
                return Ok(());
            }
            let mut next = state.settings.clone();
            let previous = std::mem::replace(&mut next.client_id, id.clone());
            self.deps.settings.save(&next)?;
            state.settings = next;
            state.unreadable = false;
            if !previous.is_empty() {
                state.reset_account();
            }
        }
        // A grant belongs to the Client ID that made it; update the token source's saved ID too.
        self.deps.tokens.set_client_id(&id)?;
        Ok(())
    }

    fn change_settings(
        &self,
        change: impl FnOnce(&mut SpotifySettings) -> Result<(), SpotifyError>,
    ) -> Result<(), SpotifyError> {
        let mut state = self.state.lock().unwrap();
        let mut next = state.settings.clone();
        change(&mut next)?;
        self.deps.settings.save(&next)?;
        state.settings = next;
        state.unreadable = false;
        state.playlists_gen = state.next_generation();
        Ok(())
    }

    /// Applies stored settings from the Plugin config: the switch and Client ID.
    /// The switch is applied even when the Client ID change fails; the first error is returned.
    pub fn configure(&self, enabled: bool, client_id: &str) -> Result<(), SpotifyError> {
        let id = self.configure_client_id(client_id);
        let switch = self.set_enabled(enabled);
        self.poke();
        self.changed();
        id.and(switch)
    }

    fn configure_client_id(&self, client_id: &str) -> Result<(), SpotifyError> {
        if self.settings().client_id == client_id.trim() {
            return Ok(());
        }
        if !client_id.trim().is_empty() {
            return self.edit_client_id(client_id.to_owned());
        }
        let mut state = self.state.lock().unwrap();
        let mut next = state.settings.clone();
        next.client_id.clear();
        self.deps.settings.save(&next)?;
        state.settings = next;
        state.unreadable = false;
        state.client_id_draft.clear();
        state.reset_account();
        drop(state);
        match self.deps.tokens.set_client_id("") {
            Ok(()) | Err(SpotifyError::InvalidClientId) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// The validated `open.spotify.com` link of what's playing, for a tap on a Tile's cover or title.
    /// It reads the last snapshot only: it never calls the Web API.
    pub fn playing_link(&self) -> Result<Url, SpotifyError> {
        let key = self
            .state
            .lock()
            .unwrap()
            .playback_key()
            .ok_or(SpotifyError::Idle)?;
        self.content_link(key)
    }

    /// The validated Spotify link for a row the page shows, or `Stale` once the row is gone.
    pub fn content_link(&self, key: RowKey) -> Result<Url, SpotifyError> {
        let state = self.state.lock().unwrap();
        if Some(key) == state.playback_key() {
            return state
                .playback
                .as_ref()
                .and_then(|playback| playback.item.as_ref())
                .and_then(|item| item.content_url.clone())
                .ok_or(SpotifyError::Unavailable);
        }
        if key.generation == state.queue_gen {
            return state
                .queue
                .as_ref()
                .and_then(|queue| queue.up_next.get(key.index as usize))
                .ok_or(SpotifyError::Stale)?
                .item
                .content_url
                .clone()
                .ok_or(SpotifyError::Unavailable);
        }
        Err(SpotifyError::Stale)
    }

    // ---- Views --------------------------------------------------------------------------------

    pub fn page(&self) -> SpotifyPageModel {
        let phase = self.deps.tokens.phase();
        let connection_error = self.deps.tokens.connection_error();
        let scopes = self.deps.tokens.granted_scopes();
        let now = self.deps.clock.now();
        let state = self.state.lock().unwrap();
        let shown = Self::shown_phase(&state, phase, now);
        let connected = shown == ConnectionPhase::Connected;
        let stale = !Self::fresh(&state, phase, now);
        let (status, details) = match (shown, connection_error) {
            (ConnectionPhase::Off, _) => (String::new(), None),
            (ConnectionPhase::Authorizing, _) => (copy::AUTHORIZING.to_owned(), None),
            (ConnectionPhase::RateLimited, _) => (
                copy::rate_limited(state.cooling(now).unwrap_or_default()),
                None,
            ),
            (ConnectionPhase::Quota, _) => (copy::quota_exceeded(state.cooling(now)), None),
            (_, Some(error)) => (copy::error(error), Some(format!("{error:?}"))),
            (ConnectionPhase::Setup, _) => (copy::SETUP.to_owned(), None),
            (ConnectionPhase::Connected, _) => match state.error {
                Some(error) => (copy::error(error), Some(format!("{error:?}"))),
                None => (copy::CONNECTED.to_owned(), None),
            },
            (ConnectionPhase::Reconnect, _) => (copy::RECONNECT.to_owned(), None),
            (ConnectionPhase::Error, _) if state.unreadable => {
                let error = SpotifyError::SettingsUnreadable;
                (copy::error(error), Some(format!("{error:?}")))
            }
            (ConnectionPhase::Error, _) => {
                let error = state
                    .halted
                    .or(state.error)
                    .unwrap_or(SpotifyError::Unavailable);
                (copy::error(error), Some(format!("{error:?}")))
            }
        };
        let playback = state.playback.as_ref().map(|playback| {
            let item = playback.item.as_ref();
            SpotifyPlaybackModel {
                available: item.is_some(),
                stale,
                playing: playback.state == PlaybackState::Playing,
                key: state.playback_key(),
                title: item.and_then(|item| item.title.clone()).unwrap_or_else(|| {
                    if item.is_none() {
                        copy::IDLE.to_owned()
                    } else {
                        String::new()
                    }
                }),
                artist: item.map(subtitle).unwrap_or_default(),
                album: item
                    .and_then(|item| item.collection.clone())
                    .unwrap_or_default(),
                cover: state.cover.as_ref().map(|cover| cover.artwork.clone()),
                progress: if stale {
                    playback.progress
                } else {
                    extrapolate(playback, now)
                },
                duration: playback.duration,
                can_open: item.is_some_and(|item| item.content_url.is_some()),
                allowed: if connected {
                    playback.allowed.clone()
                } else {
                    Default::default()
                },
                shuffle: playback.shuffle,
                repeat: playback.repeat,
                has_volume: connected && has_volume(playback),
                volume_percent: state.pending_volume.or(playback.volume_percent),
                saved: state.saved,
            }
        });
        let up_next = state
            .queue
            .as_ref()
            .map(|queue| {
                queue
                    .up_next
                    .iter()
                    .take(UP_NEXT_ROWS)
                    .enumerate()
                    .map(|(index, row)| QueueRow {
                        key: RowKey {
                            generation: state.queue_gen,
                            index: index as u32,
                        },
                        title: row.item.title.clone().unwrap_or_default(),
                        subtitle: subtitle(&row.item),
                        can_open: row.item.content_url.is_some(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let targets = state
            .targets
            .iter()
            .enumerate()
            .map(|(index, target)| ConnectTargetRow {
                key: RowKey {
                    generation: state.targets_gen,
                    index: index as u32,
                },
                name: target.name.clone(),
                active: target.active,
                restricted: target.restricted,
                supports_volume: target.supports_volume,
                can_transfer: connected
                    && target.id.is_some()
                    && !target.restricted
                    && !target.active,
            })
            .collect();
        let can_start = connected
            && scopes.contains(MODIFY_PLAYBACK)
            && state
                .targets
                .iter()
                .any(|target| target.id.is_some() && !target.restricted);
        let playlists = state
            .settings
            .playlists
            .iter()
            .enumerate()
            .map(|(index, shortcut)| PlaylistRow {
                key: RowKey {
                    generation: state.playlists_gen,
                    index: index as u32,
                },
                label: shortcut.label.clone(),
                can_start,
            })
            .collect();
        let presets = [
            (PresetId::NowPlaying, "Now playing"),
            (PresetId::UpNext, "Up next"),
        ]
        .into_iter()
        .map(|(id, label)| PresetRow {
            id,
            label: label.into(),
            eligible: connected,
            reason: (!connected).then_some(UnavailableReason::UntilConnected),
            sizes: Vec::new(),
        })
        .collect();
        let valid_id = valid_client_id(&state.settings.client_id);
        let like_needs_reconnect =
            connected && !(scopes.contains(READ_LIBRARY) && scopes.contains(MODIFY_LIBRARY));
        let reconnectable = matches!(
            shown,
            ConnectionPhase::Setup | ConnectionPhase::Reconnect | ConnectionPhase::Error
        );
        SpotifyPageModel {
            loaded: true,
            enabled: state.settings.enabled,
            switch_enabled: true,
            phase: shown,
            pending: shown == ConnectionPhase::Authorizing || state.running.is_some(),
            status,
            details,
            client_id: state.client_id_draft.clone(),
            client_id_error: state.client_id_error.clone(),
            can_connect: state.settings.enabled
                && valid_id
                && (like_needs_reconnect || reconnectable),
            can_disconnect: !matches!(shown, ConnectionPhase::Off | ConnectionPhase::Setup),
            playback: playback.unwrap_or_default(),
            up_next,
            targets,
            playlists,
            presets,
            // A quiet retry is already on its way after a single failed read.
            can_retry: state.cooling(now).is_none()
                && (state.quota || state.halted.is_some() || state.error.is_some()),
            notice: state.notice.clone(),
            busy_action: state.running,
            like_needs_reconnect,
            ..SpotifyPageModel::default()
        }
    }

    /// Live tile values: Now playing's streams and Up next. Off sends nothing, so Tiles show stale.
    /// `shuffle`, `repeat`, `volume`, `progress`, `duration` and `liked` are sent only while known.
    /// Each stream keeps its sample number until its value changes, so a Device gets only what
    /// changed. Progress gets a new one only when it jumps, and every stream gets one each
    /// [`HEARTBEAT`] so its TTL never runs out.
    pub fn live(&self) -> Vec<LiveSample> {
        let phase = self.deps.tokens.phase();
        let scopes = self.deps.tokens.granted_scopes();
        let now = self.deps.clock.now();
        let mut state = self.state.lock().unwrap();
        if !state.settings.enabled {
            // Turned on again, every value goes out under a new sample number.
            state.published.clear();
            return Vec::new();
        }
        let item = state
            .playback
            .as_ref()
            .and_then(|playback| playback.item.as_ref());
        let playback = match state.playback.as_ref().map(|playback| playback.state) {
            Some(PlaybackState::Playing) if item.is_some() => 2.0,
            Some(PlaybackState::Paused) if item.is_some() => 1.0,
            _ => 0.0,
        };
        let up_next = state
            .queue
            .as_ref()
            .and_then(|queue| queue.up_next.first())
            .map(|row| {
                let title = row.item.title.clone().unwrap_or_default();
                let by = subtitle(&row.item);
                if by.is_empty() {
                    title
                } else {
                    format!("{title} · {by}")
                }
            })
            .unwrap_or_default();
        let mut values = vec![
            (
                "title",
                LiveValue::Text(item.and_then(|item| item.title.clone()).unwrap_or_default()),
            ),
            (
                "artist",
                LiveValue::Text(item.map(subtitle).unwrap_or_default()),
            ),
            (
                "cover",
                LiveValue::Image(item.and(state.cover.as_ref()).map(|cover| cover.id.clone())),
            ),
            ("state", LiveValue::Number(playback)),
            ("up_next", LiveValue::Text(up_next)),
        ];
        if let Some(current) = state.playback.as_ref().filter(|_| item.is_some()) {
            let liked = scopes.contains(READ_LIBRARY) && scopes.contains(MODIFY_LIBRARY);
            let progress = if Self::fresh(&state, phase, now) {
                extrapolate(current, now)
            } else {
                current.progress
            };
            let numbers = [
                ("shuffle", current.shuffle.map(flag)),
                ("repeat", current.repeat.map(repeat_number)),
                (
                    "volume",
                    state
                        .pending_volume
                        .or(current.volume_percent)
                        .filter(|_| has_volume(current))
                        .map(f64::from),
                ),
                ("progress", progress.map(millis)),
                ("duration", current.duration.map(millis)),
                (
                    "liked",
                    match state.saved {
                        SavedState::Saved if liked => Some(1.0),
                        SavedState::Unsaved if liked => Some(0.0),
                        _ => None,
                    },
                ),
            ];
            values.extend(
                numbers
                    .into_iter()
                    .filter_map(|(stream, value)| Some((stream, LiveValue::Number(value?)))),
            );
        }
        // A stream that stops reporting starts afresh when it comes back.
        state
            .published
            .retain(|known| values.iter().any(|(stream, _)| *stream == known.stream));
        values
            .into_iter()
            .map(|(stream, value)| {
                let (sample, value) = state.publish(stream, value);
                LiveSample {
                    account: String::new(),
                    stream: stream.into(),
                    sample,
                    ttl_ms: LIVE_TTL_MS,
                    value,
                }
            })
            .collect()
    }

    pub fn picture(&self, id: &str) -> Option<Arc<[u8]>> {
        self.state
            .lock()
            .unwrap()
            .pictures
            .iter()
            .find(|(key, _)| key == id)
            .map(|(_, bytes)| bytes.clone())
    }
}

fn bound(text: &mut String) {
    if text.len() > TEXT_LIMIT {
        let mut end = TEXT_LIMIT;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
}

/// Artists for a track, or the show for an episode.
fn subtitle(item: &super::super::model::PlaybackItem) -> String {
    if item.artists.is_empty() {
        item.collection.clone().unwrap_or_default()
    } else {
        item.artists.join(", ")
    }
}

/// The current item's URI when Liked Songs can hold it: a Spotify track, not a local file.
fn library_item(playback: &PlaybackSnapshot) -> Option<&ItemUri> {
    playback
        .item
        .as_ref()
        .filter(|item| item.kind == ItemKind::Track && !item.local)
        .and_then(|item| item.uri.as_ref())
}

fn saved_state(liked: bool) -> SavedState {
    if liked {
        SavedState::Saved
    } else {
        SavedState::Unsaved
    }
}

/// The `repeat` stream: 0 off, 1 all, 2 one.
fn repeat_number(mode: RepeatMode) -> f64 {
    match mode {
        RepeatMode::Off => 0.0,
        RepeatMode::Context => 1.0,
        RepeatMode::Track => 2.0,
    }
}

/// A `0` or `1` stream.
fn flag(on: bool) -> f64 {
    f64::from(u8::from(on))
}

fn millis(duration: Duration) -> f64 {
    duration.as_millis() as f64
}

/// A progress jump that running the last read forward doesn't explain, such as a seek in
/// another Spotify app.
fn drifted(old: &PlaybackSnapshot, new: &PlaybackSnapshot) -> bool {
    match (extrapolate(old, new.sampled_at), new.progress) {
        (Some(expected), Some(actual)) => expected.abs_diff(actual) > PROGRESS_TOLERANCE,
        (expected, actual) => expected.is_some() != actual.is_some(),
    }
}

fn has_volume(playback: &PlaybackSnapshot) -> bool {
    playback.allowed.contains(&PlaybackControl::Volume)
        && playback
            .target
            .as_ref()
            .is_some_and(|target| target.supports_volume)
}

/// Progress now, from the monotonic sample time while playing, never past the duration.
pub fn extrapolate(playback: &PlaybackSnapshot, now: Instant) -> Option<Duration> {
    let progress = playback.progress?;
    let progress = if playback.state == PlaybackState::Playing {
        progress + now.saturating_duration_since(playback.sampled_at)
    } else {
        progress
    };
    Some(match playback.duration {
        Some(duration) => progress.min(duration),
        None => progress,
    })
}

/// Spotify Client IDs are 32 hex digits.
pub fn valid_client_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// A playlist URI or `open.spotify.com` link, as `spotify:playlist:<id>`.
pub fn normalize_playlist(input: &str) -> Option<PlaylistUri> {
    let input = input.trim();
    let id = if let Some(id) = input.strip_prefix("spotify:playlist:") {
        id.to_owned()
    } else {
        let url = Url::parse(input).ok()?;
        if url.scheme() != "https" || url.host_str() != Some("open.spotify.com") {
            return None;
        }
        let mut segments = url.path_segments()?.filter(|segment| !segment.is_empty());
        let mut first = segments.next()?;
        if first.starts_with("intl-") {
            first = segments.next()?;
        }
        if first != "playlist" {
            return None;
        }
        let id = segments.next()?.to_owned();
        if segments.next().is_some() {
            return None;
        }
        id
    };
    let valid = id.len() == 22 && id.bytes().all(|byte| byte.is_ascii_alphanumeric());
    valid.then(|| PlaylistUri(format!("spotify:playlist:{id}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(state: PlaybackState, progress: u64, at: Instant) -> PlaybackSnapshot {
        PlaybackSnapshot {
            sampled_at: at,
            state,
            item: None,
            context: None,
            progress: Some(Duration::from_secs(progress)),
            duration: Some(Duration::from_secs(200)),
            allowed: Default::default(),
            shuffle: None,
            repeat: None,
            target: None,
            volume_percent: None,
            saved: SavedState::Unknown,
        }
    }

    #[test]
    fn only_a_progress_jump_the_tile_cannot_tick_to_is_a_new_sample() {
        let start = Instant::now();
        let later = start + Duration::from_secs(15);
        let old = sample(PlaybackState::Playing, 30, start);
        assert!(!drifted(&old, &sample(PlaybackState::Playing, 45, later)));
        assert!(!drifted(&old, &sample(PlaybackState::Playing, 46, later)));
        assert!(drifted(&old, &sample(PlaybackState::Playing, 120, later)));
        assert!(drifted(&old, &sample(PlaybackState::Playing, 10, later)));
        let paused = sample(PlaybackState::Paused, 30, start);
        assert!(!drifted(&paused, &sample(PlaybackState::Paused, 30, later)));
        assert!(drifted(&paused, &sample(PlaybackState::Paused, 45, later)));
    }
}
