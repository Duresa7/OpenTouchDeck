//! Thin Rust glue between `td_host::integrations::spotify::{SpotifyPageModel, SpotifyPageIntent}`
//! and the Slint `Spotify` global (`ui/spotify.slint`).
//!
//! All OAuth, Web API and polling internals belong to the Spotify source implementation; this
//! module only maps snapshots into Slint models, handles desktop-local affordances (clipboard,
//! Dashboard/privacy links, full-metadata disclosure) and dispatches intents back to the source.
use super::{Screens, integrations::KEYCHAIN, sync};
use crate::{
    AppWindow, Spotify, SpotifyPlaybackView, SpotifyPlaylistItem, SpotifyPresetItem,
    SpotifyQueueItem, SpotifyTargetItem,
};
use slint::{
    ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode,
    VecModel,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Duration,
};
use td_companion::devices::DeviceSummary;
use td_host::integrations::spotify::{
    DASHBOARD_URL,
    api::content_url,
    model::{
        Artwork, BusyAction, ConnectionPhase, NoticeSeverity, PlaybackControl, PlaybackIntent,
        PresetId, PresetRow, RepeatMode, RowKey, SavedState, SpotifyError, SpotifyPageIntent,
        SpotifyPageModel, SpotifyPlaybackModel, UnavailableReason,
    },
    oauth::REDIRECT_URI,
    source::{Demand, Spotify as SpotifyWorker, SpotifySource, Surface, device_eligibility},
};

/// Injectable clipboard writer so headless tests verify the copied string without touching the
/// desktop clipboard.
pub(crate) type ClipboardWriter = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

type CoverCache = Option<(Arc<[u8]>, Image)>;

/// Finds the Spotify link for a row the page shows. The Companion's source answers from its last
/// snapshot, never from a Web API call.
pub(crate) type ContentLinks = Rc<dyn Fn(RowKey) -> Result<String, SpotifyError>>;

/// The links when the source can't give any: every row is unavailable.
fn no_content_links() -> ContentLinks {
    Rc::new(|_| Err(SpotifyError::Unavailable))
}

/// The Companion source's link for a row, from its last snapshot.
fn companion_link(worker: &SpotifyWorker, key: RowKey) -> Result<String, SpotifyError> {
    worker.engine().content_link(key).map(|u| u.to_string())
}

/// The link when it is `https://open.spotify.com/…`; anything else is unavailable.
fn checked_link(link: String) -> Result<String, SpotifyError> {
    match content_url(&link) {
        Some(url) => Ok(url.to_string()),
        None => Err(SpotifyError::Unavailable),
    }
}

struct LocalNotice {
    message: String,
    is_error: bool,
}

/// Where the page's model comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceKind {
    /// The Companion has no Spotify source, so nothing past setup can work in this build.
    Placeholder,
    /// A mock fixture (`TOUCHDECK_SPOTIFY_FIXTURE`) or a test's source.
    Fixture,
    /// The Companion's Spotify worker.
    Companion,
}

/// A playlist shortcut the page sent and the source hasn't shown yet. The draft stays in the
/// form until the source lists it, so an error that arrives later still finds what was typed.
struct PendingPlaylist {
    label: String,
    uri: String,
    rows_before: Vec<(RowKey, String)>,
    notice_before: Option<u64>,
}

pub(super) struct State {
    source: RefCell<Arc<dyn SpotifySource>>,
    kind: Cell<SourceKind>,
    pending_playlist: RefCell<Option<PendingPlaylist>>,
    clipboard: RefCell<ClipboardWriter>,
    content_links: RefCell<ContentLinks>,
    copy_feedback: RefCell<(String, bool)>,
    dispatch_notice: RefCell<Option<LocalNotice>>,
    cover_cache: RefCell<CoverCache>,
    up_next: Rc<VecModel<SpotifyQueueItem>>,
    targets: Rc<VecModel<SpotifyTargetItem>>,
    playlists: Rc<VecModel<SpotifyPlaylistItem>>,
    presets: Rc<VecModel<SpotifyPresetItem>>,
    preview_open: RefCell<bool>,
    /// Holds a keyboard volume step until the keys rest, so a held arrow sends one level.
    volume_timer: Timer,
    /// The level waiting on `volume_timer`, with the track it was set on.
    volume_queued: Cell<Option<(RowKey, u8)>>,
    /// The last level this page sent, shown until Spotify reports again or `volume_hold` ends.
    volume_sent: Cell<Option<SentVolume>>,
    /// Ends `volume_sent` after [`VOLUME_HOLD`] without a new report.
    volume_hold: Timer,
    /// The level, and whether it played, in the last model the page showed.
    volume_reported: Cell<(Option<u8>, bool)>,
}

/// A level the page sent, with the track it went to, and the level and play state reported
/// when it went.
#[derive(Debug, Clone, Copy)]
struct SentVolume {
    key: RowKey,
    percent: u8,
    reported: Option<u8>,
    playing: bool,
}

impl Default for State {
    fn default() -> Self {
        let (initial_source, kind): (Arc<dyn SpotifySource>, SourceKind) = {
            #[cfg(feature = "mock")]
            {
                if let Ok(name) = std::env::var("TOUCHDECK_SPOTIFY_FIXTURE")
                    && let Some(model) = fixtures::by_name(&name)
                {
                    (Arc::new(FixtureSource::new(model)), SourceKind::Fixture)
                } else {
                    (
                        Arc::new(PlaceholderSource::default()),
                        SourceKind::Placeholder,
                    )
                }
            }
            #[cfg(not(feature = "mock"))]
            {
                (
                    Arc::new(PlaceholderSource::default()),
                    SourceKind::Placeholder,
                )
            }
        };
        Self {
            source: RefCell::new(initial_source),
            kind: Cell::new(kind),
            pending_playlist: RefCell::default(),
            clipboard: RefCell::new(Arc::new(system_clipboard_write)),
            content_links: RefCell::new(no_content_links()),
            copy_feedback: RefCell::default(),
            dispatch_notice: RefCell::default(),
            cover_cache: RefCell::default(),
            up_next: Rc::default(),
            targets: Rc::default(),
            playlists: Rc::default(),
            presets: Rc::default(),
            preview_open: RefCell::new(false),
            volume_timer: Timer::default(),
            volume_queued: Cell::new(None),
            volume_sent: Cell::new(None),
            volume_hold: Timer::default(),
            volume_reported: Cell::new((None, false)),
        }
    }
}

/// The fallback source when the Companion has no Spotify worker. It lets the switch and Client
/// ID work and refuses everything else as unavailable.
#[derive(Debug)]
pub(crate) struct PlaceholderSource {
    model: parking_lot::Mutex<SpotifyPageModel>,
}

impl Default for PlaceholderSource {
    fn default() -> Self {
        let presets = default_presets(Surface::VirtualDevice, false);
        Self {
            model: parking_lot::Mutex::new(SpotifyPageModel {
                loaded: true,
                enabled: false,
                switch_enabled: true,
                phase: ConnectionPhase::Off,
                redirect_uri: REDIRECT_URI,
                presets,
                ..SpotifyPageModel::default()
            }),
        }
    }
}

impl SpotifySource for PlaceholderSource {
    fn set_demand(&self, _demand: Demand) {}

    fn page(&self) -> SpotifyPageModel {
        self.model.lock().clone()
    }

    fn dispatch(&self, intent: SpotifyPageIntent) -> Result<(), SpotifyError> {
        let mut model = self.model.lock();
        match intent {
            SpotifyPageIntent::SetEnabled(on) => {
                model.enabled = on;
                model.phase = if on {
                    ConnectionPhase::Setup
                } else {
                    ConnectionPhase::Off
                };
                model.status = if on {
                    "Set up Spotify".into()
                } else {
                    String::new()
                };
                model.can_connect = on && !model.client_id.trim().is_empty();
            }
            SpotifyPageIntent::EditClientId(id) => {
                let trimmed = id.trim().to_owned();
                model.client_id = trimmed;
                model.client_id_error = None;
                model.can_connect = model.enabled && !model.client_id.is_empty();
            }
            SpotifyPageIntent::CopyRedirectUri
            | SpotifyPageIntent::OpenDashboard
            | SpotifyPageIntent::OpenPrivacy
            | SpotifyPageIntent::PreviewVisible(_)
            | SpotifyPageIntent::ShowFullMetadata(_) => {}
            _ => return Err(SpotifyError::Unavailable),
        }
        Ok(())
    }
}

#[cfg(any(test, feature = "mock"))]
pub(crate) struct FixtureSource {
    model: parking_lot::Mutex<SpotifyPageModel>,
    intents: parking_lot::Mutex<Vec<SpotifyPageIntent>>,
    demands: parking_lot::Mutex<Vec<Demand>>,
    next_error: parking_lot::Mutex<Option<SpotifyError>>,
}

#[cfg(any(test, feature = "mock"))]
impl FixtureSource {
    pub(crate) fn new(model: SpotifyPageModel) -> Self {
        Self {
            model: parking_lot::Mutex::new(model),
            intents: parking_lot::Mutex::new(Vec::new()),
            demands: parking_lot::Mutex::new(Vec::new()),
            next_error: parking_lot::Mutex::new(None),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_model(&self, model: SpotifyPageModel) {
        *self.model.lock() = model;
    }

    #[cfg(test)]
    pub(crate) fn set_next_error(&self, error: Option<SpotifyError>) {
        *self.next_error.lock() = error;
    }

    #[cfg(test)]
    pub(crate) fn take_intents(&self) -> Vec<SpotifyPageIntent> {
        std::mem::take(&mut *self.intents.lock())
    }

    #[cfg(test)]
    pub(crate) fn demands(&self) -> Vec<Demand> {
        self.demands.lock().clone()
    }
}

#[cfg(any(test, feature = "mock"))]
impl SpotifySource for FixtureSource {
    fn set_demand(&self, demand: Demand) {
        self.demands.lock().push(demand);
    }

    fn page(&self) -> SpotifyPageModel {
        self.model.lock().clone()
    }

    fn dispatch(&self, intent: SpotifyPageIntent) -> Result<(), SpotifyError> {
        self.intents.lock().push(intent);
        if let Some(err) = self.next_error.lock().take() {
            return Err(err);
        }
        Ok(())
    }
}

pub(crate) fn default_presets(surface: Surface, connected: bool) -> Vec<PresetRow> {
    let reason = match device_eligibility(surface) {
        Err(r) => Some(r),
        Ok(()) if !connected => Some(UnavailableReason::UntilConnected),
        Ok(()) => None,
    };
    let eligible = reason.is_none();
    vec![
        PresetRow {
            id: PresetId::NowPlaying,
            label: "Now playing".into(),
            eligible,
            reason,
            sizes: Vec::new(),
        },
        PresetRow {
            id: PresetId::UpNext,
            label: "Up next".into(),
            eligible,
            reason,
            sizes: Vec::new(),
        },
    ]
}

fn phase_str(phase: ConnectionPhase) -> &'static str {
    match phase {
        ConnectionPhase::Off => "off",
        ConnectionPhase::Setup => "setup",
        ConnectionPhase::Authorizing => "authorizing",
        ConnectionPhase::Connected => "connected",
        ConnectionPhase::Reconnect => "reconnect",
        ConnectionPhase::RateLimited => "rate-limited",
        ConnectionPhase::Quota => "quota",
        ConnectionPhase::Error => "error",
    }
}

fn busy_str(busy: Option<BusyAction>) -> &'static str {
    match busy {
        Some(BusyAction::Connect) => "connect",
        Some(BusyAction::Disconnect) => "disconnect",
        Some(BusyAction::Playback) => "playback",
        Some(BusyAction::Targets) => "targets",
        Some(BusyAction::Transfer) => "transfer",
        Some(BusyAction::SavedState) => "saved-state",
        Some(BusyAction::Playlist) => "playlist",
        None => "",
    }
}

fn saved_str(saved: SavedState) -> &'static str {
    match saved {
        SavedState::Unknown => "unknown",
        SavedState::Saved => "saved",
        SavedState::Unsaved => "unsaved",
    }
}

fn preset_id_str(id: PresetId) -> &'static str {
    match id {
        PresetId::NowPlaying => "now-playing",
        PresetId::UpNext => "up-next",
    }
}

fn parse_preset_id(id: &str) -> Option<PresetId> {
    match id {
        "now-playing" => Some(PresetId::NowPlaying),
        "up-next" => Some(PresetId::UpNext),
        _ => None,
    }
}

pub(crate) fn encode_row_key(key: RowKey) -> String {
    format!("{}:{}", key.generation, key.index)
}

pub(crate) fn decode_row_key(text: &str) -> Option<RowKey> {
    let (generation, index) = text.split_once(':')?;
    Some(RowKey {
        generation: generation.parse().ok()?,
        index: index.parse().ok()?,
    })
}

fn parse_repeat_mode(mode: &str) -> Option<RepeatMode> {
    match mode {
        "off" => Some(RepeatMode::Off),
        "context" => Some(RepeatMode::Context),
        "track" => Some(RepeatMode::Track),
        _ => None,
    }
}

/// How long keyboard volume steps rest before the page sends their level.
pub(crate) const VOLUME_SETTLE: Duration = Duration::from_millis(250);

/// How long the page keeps showing a level it sent while Spotify reports nothing new, so the
/// thumb and the number don't jump back to the old level before the next report.
pub(crate) const VOLUME_HOLD: Duration = Duration::from_secs(3);

/// Whether the source queues `action` behind others, so the page can keep taking input while it
/// runs. Connecting and disconnecting can't be queued.
fn queued_by_source(action: BusyAction) -> bool {
    match action {
        BusyAction::Playback
        | BusyAction::Targets
        | BusyAction::Transfer
        | BusyAction::SavedState
        | BusyAction::Playlist => true,
        BusyAction::Connect | BusyAction::Disconnect => false,
    }
}

/// Whether the page's controls wait for the source. Only connecting and disconnecting hold
/// them. Greying the page out for each queued command made every button blink on each volume
/// press, and the disabled playlist field's light edge looked like focus.
fn controls_locked(model: &SpotifyPageModel) -> bool {
    model.pending && !model.busy_action.is_some_and(queued_by_source)
}

fn parse_playback_intent(action: &str) -> Option<PlaybackIntent> {
    match action {
        "play" => Some(PlaybackIntent::Play),
        "pause" => Some(PlaybackIntent::Pause),
        "play-pause" => Some(PlaybackIntent::PlayPause),
        "next" => Some(PlaybackIntent::Next),
        "previous" => Some(PlaybackIntent::Previous),
        "shuffle-on" => Some(PlaybackIntent::Shuffle(true)),
        "shuffle-off" => Some(PlaybackIntent::Shuffle(false)),
        "repeat-off" => Some(PlaybackIntent::Repeat(RepeatMode::Off)),
        "repeat-context" => Some(PlaybackIntent::Repeat(RepeatMode::Context)),
        "repeat-track" => Some(PlaybackIntent::Repeat(RepeatMode::Track)),
        _ => None,
    }
}

fn format_mm_ss(duration: Duration) -> String {
    let total = duration.as_secs();
    let minutes = total / 60;
    let seconds = total % 60;
    format!("{minutes}:{seconds:02}")
}

fn format_retry_wait(wait: Duration) -> String {
    let secs = wait.as_secs().max(1);
    if secs < 90 {
        format!("{secs} s")
    } else {
        format!("{} min", secs.div_ceil(60))
    }
}

/// What the placeholder says when asked for anything past setup. Restarting brings back the same
/// placeholder, so it offers no fix that wouldn't work.
pub(crate) const PLACEHOLDER_UNAVAILABLE: &str = "Spotify isn't available in this build yet.";

/// Plain-language copy for every `SpotifyError` (matching `docs/copy.md`).
fn spotify_error_message(error: SpotifyError) -> String {
    match error {
        SpotifyError::Unauthorized
        | SpotifyError::Reconnect
        | SpotifyError::InvalidGrant
        | SpotifyError::InsufficientScope => {
            "Spotify needs you to sign in again. Reconnect Spotify.".into()
        }
        SpotifyError::AccessRefused => {
            "Spotify refused access. Check that the app owner has Premium and your account is listed in the Spotify Developer Dashboard, then retry."
                .into()
        }
        SpotifyError::PremiumRequired => {
            "Spotify Premium is required for playback controls. Use a Premium account, then reconnect."
                .into()
        }
        SpotifyError::RateLimited {
            retry_after: Some(wait),
        } => format!(
            "Spotify received too many requests. Retry in {}.",
            format_retry_wait(wait)
        ),
        SpotifyError::RateLimited { retry_after: None } => {
            "Spotify received too many requests. Wait a moment, then retry.".into()
        }
        SpotifyError::QuotaExceeded { .. } => {
            "This Spotify developer account reached its request limit. Retry later.".into()
        }
        SpotifyError::NoActiveTarget => {
            "Open Spotify on a playback device, then retry.".into()
        }
        SpotifyError::Idle => {
            "Nothing is playing. Start playback in Spotify, then retry.".into()
        }
        SpotifyError::Transport => {
            "Can't reach Spotify. Check the internet connection, then retry.".into()
        }
        SpotifyError::NoResponse => "Spotify didn't respond. Wait a moment, then retry.".into(),
        SpotifyError::InvalidResponse => {
            "Spotify didn't answer as expected. Retry in a moment.".into()
        }
        SpotifyError::InvalidClientId => {
            "That doesn't look like a Spotify Client ID. Copy it from the Spotify Developer Dashboard."
                .into()
        }
        SpotifyError::Credentials => {
            if cfg!(windows) {
                "Windows Credential Manager isn't available. Restart Open TouchDeck, then retry."
                    .into()
            } else {
                "No system keychain is available. Start your keyring, then retry.".into()
            }
        }
        SpotifyError::SignIn => "Couldn't sign in to Spotify. Connect Spotify again.".into(),
        SpotifyError::SignInTimeout => {
            "Spotify sign-in timed out. Connect Spotify again.".into()
        }
        SpotifyError::Browser => {
            "Couldn't open the browser for Spotify sign-in. Check the default browser, then retry."
                .into()
        }
        SpotifyError::Denied => {
            "Spotify sign-in was denied. Connect Spotify and allow access to continue.".into()
        }
        SpotifyError::Cancelled => "Spotify sign-in was cancelled.".into(),
        SpotifyError::Disabled => "Turn on Spotify first.".into(),
        SpotifyError::Busy => {
            "Another Spotify action is already running. Wait a moment, then retry.".into()
        }
        SpotifyError::Stale => "Spotify changed while you clicked. Retry the action.".into(),
        SpotifyError::Unavailable => {
            "Spotify isn't available right now. Restart Open TouchDeck, then retry.".into()
        }
        SpotifyError::InvalidPlaylist => {
            "That doesn't look like a Spotify playlist URI or link. Copy it from Spotify, then retry."
                .into()
        }
        SpotifyError::Storage => {
            "Couldn't save Spotify settings. Retry, or restart Open TouchDeck.".into()
        }
        // lane-1 variant: a settings file that can't be read on load, never the save message.
        SpotifyError::SettingsUnreadable => {
            "Spotify's settings on this PC couldn't be read. Paste your Client ID again, then reconnect."
                .into()
        }
    }
}

fn decode_cover(artwork: &Artwork, cache: &RefCell<CoverCache>) -> Option<Image> {
    if let Some((cached_bytes, img)) = cache.borrow().as_ref()
        && Arc::ptr_eq(cached_bytes, &artwork.bytes)
    {
        return Some(img.clone());
    }
    let decoded = image::load_from_memory(&artwork.bytes).ok()?.to_rgba8();
    let (w, h) = decoded.dimensions();
    let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(decoded.as_raw(), w, h);
    let image = Image::from_rgba8(buffer);
    *cache.borrow_mut() = Some((Arc::clone(&artwork.bytes), image.clone()));
    Some(image)
}

impl Screens {
    pub(super) fn wire_spotify(self: &Rc<Self>, ui: &AppWindow) {
        let page = ui.global::<Spotify>();
        page.set_keychain(KEYCHAIN.into());
        page.set_privacy_url(td_host::integrations::spotify::PRIVACY_URL.into());
        page.set_up_next(ModelRc::from(self.spotify.up_next.clone()));
        page.set_targets(ModelRc::from(self.spotify.targets.clone()));
        page.set_playlists(ModelRc::from(self.spotify.playlists.clone()));
        page.set_presets(ModelRc::from(self.spotify.presets.clone()));

        on!(self, page, on_set_enabled, |s, on: bool| {
            s.dispatch_spotify(SpotifyPageIntent::SetEnabled(on));
        });
        on!(self, page, on_edit_client_id, |s, id: SharedString| {
            s.dispatch_spotify(SpotifyPageIntent::EditClientId(id.into()));
        });
        on!(self, page, on_connect, |s| {
            s.dispatch_spotify(SpotifyPageIntent::Connect);
        });
        on!(self, page, on_reconnect, |s| {
            s.dispatch_spotify(SpotifyPageIntent::Reconnect);
        });
        on!(self, page, on_cancel_connect, |s| {
            s.dispatch_spotify(SpotifyPageIntent::CancelConnect);
        });
        on!(self, page, on_disconnect, |s| {
            s.dispatch_spotify(SpotifyPageIntent::Disconnect);
        });
        on!(self, page, on_retry, |s| {
            s.dispatch_spotify(SpotifyPageIntent::Retry);
        });
        on!(self, page, on_copy_redirect_uri, |s| {
            let uri = s.spotify.source.borrow().page().redirect_uri;
            let result = (s.spotify.clipboard.borrow())(uri);
            *s.spotify.copy_feedback.borrow_mut() = match result {
                Ok(()) => ("Copied".into(), false),
                Err(_) => (
                    "Couldn't copy. Select the Redirect URI and copy it.".into(),
                    true,
                ),
            };
            s.dispatch_spotify(SpotifyPageIntent::CopyRedirectUri);
        });
        on!(self, page, on_open_dashboard, |s| {
            s.dispatch_spotify(SpotifyPageIntent::OpenDashboard);
            if let Some(ui) = s.ui.upgrade() {
                ui.invoke_open_url(DASHBOARD_URL.into());
            }
        });
        on!(self, page, on_open_privacy, |s| {
            let url = s.spotify.source.borrow().page().privacy_url;
            s.dispatch_spotify(SpotifyPageIntent::OpenPrivacy);
            if let Some(ui) = s.ui.upgrade() {
                ui.invoke_open_url(url.into());
            }
        });
        on!(
            self,
            page,
            on_playback_action,
            |s, key: SharedString, action: SharedString| {
                if let (Some(key), Some(action)) =
                    (decode_row_key(&key), parse_playback_intent(&action))
                {
                    s.dispatch_spotify(SpotifyPageIntent::PlaybackAction { key, action });
                }
            }
        );
        on!(
            self,
            page,
            on_set_volume,
            |s, key: SharedString, percent: i32| {
                if let Some(key) = decode_row_key(&key) {
                    s.send_volume(key, percent);
                }
            }
        );
        on!(
            self,
            page,
            on_step_volume,
            |s, key: SharedString, percent: i32| {
                if let Some(key) = decode_row_key(&key) {
                    s.queue_volume(key, percent);
                }
            }
        );
        on!(
            self,
            page,
            on_set_shuffle,
            |s, key: SharedString, on: bool| {
                if let Some(key) = decode_row_key(&key) {
                    s.send_shuffle(key, on);
                }
            }
        );
        on!(
            self,
            page,
            on_set_repeat,
            |s, key: SharedString, mode: SharedString| {
                let mode = parse_repeat_mode(&mode);
                if let (Some(key), Some(mode)) = (decode_row_key(&key), mode) {
                    s.send_repeat(key, mode);
                }
            }
        );
        on!(self, page, on_refresh_targets, |s| {
            s.dispatch_spotify(SpotifyPageIntent::RefreshTargets);
        });
        on!(self, page, on_transfer_playback, |s, key: SharedString| {
            if let Some(key) = decode_row_key(&key) {
                s.dispatch_spotify(SpotifyPageIntent::TransferPlayback(key));
            }
        });
        on!(self, page, on_open_content, |s, key: SharedString| {
            if let Some(key) = decode_row_key(&key) {
                s.open_spotify_content(key);
            }
        });
        on!(self, page, on_show_full_metadata, |s, key: SharedString| {
            if let Some(parsed) = decode_row_key(&key) {
                let model = s.spotify.source.borrow().page();
                if let Some(ui) = s.ui.upgrade() {
                    let g = ui.global::<Spotify>();
                    if model.playback.key == Some(parsed) {
                        g.set_full_metadata_title(model.playback.title.as_str().into());
                        g.set_full_metadata_artist(model.playback.artist.as_str().into());
                        g.set_full_metadata_album(model.playback.album.as_str().into());
                        g.set_full_metadata_key(key.clone());
                        g.set_full_metadata_can_open(model.playback.can_open);
                        g.set_full_metadata_open(true);
                    } else if let Some(row) = model.up_next.iter().find(|r| r.key == parsed) {
                        g.set_full_metadata_title(row.title.as_str().into());
                        g.set_full_metadata_artist(row.subtitle.as_str().into());
                        g.set_full_metadata_album(SharedString::new());
                        g.set_full_metadata_key(key.clone());
                        g.set_full_metadata_can_open(row.can_open);
                        g.set_full_metadata_open(true);
                    }
                }
                s.dispatch_spotify(SpotifyPageIntent::ShowFullMetadata(parsed));
            }
        });
        on!(
            self,
            page,
            on_set_saved,
            |s, key: SharedString, saved: bool| {
                if let Some(key) = decode_row_key(&key) {
                    s.dispatch_spotify(SpotifyPageIntent::SetSaved { key, saved });
                }
            }
        );
        on!(
            self,
            page,
            on_set_playlist,
            |s, label: SharedString, uri: SharedString| {
                let before = s.spotify.source.borrow().page();
                *s.spotify.pending_playlist.borrow_mut() = Some(PendingPlaylist {
                    label: label.trim().to_owned(),
                    uri: uri.to_string(),
                    rows_before: before
                        .playlists
                        .iter()
                        .map(|row| (row.key, row.label.clone()))
                        .collect(),
                    notice_before: before.notice.as_ref().map(|n| n.generation),
                });
                // The draft clears in refresh once the source lists the shortcut.
                let ok = s.dispatch_spotify(SpotifyPageIntent::SetPlaylist {
                    label: label.into(),
                    uri: uri.into(),
                });
                if !ok {
                    *s.spotify.pending_playlist.borrow_mut() = None;
                }
            }
        );
        on!(self, page, on_remove_playlist, |s, key: SharedString| {
            if let Some(key) = decode_row_key(&key) {
                s.dispatch_spotify(SpotifyPageIntent::RemovePlaylist(key));
            }
        });
        on!(
            self,
            page,
            on_start_playlist,
            |s, shortcut: SharedString, target: SharedString| {
                if let (Some(shortcut), Some(target)) =
                    (decode_row_key(&shortcut), decode_row_key(&target))
                {
                    s.dispatch_spotify(SpotifyPageIntent::StartPlaylist { shortcut, target });
                }
            }
        );
        on!(self, page, on_add_preset, |s, id: SharedString| {
            // A preset the page shows as unavailable, such as on a physical Device, is never added.
            let eligible =
                slint::Model::iter(&*s.spotify.presets).any(|row| row.id == id && row.eligible);
            if eligible && let Some(id) = parse_preset_id(&id) {
                s.dispatch_spotify(SpotifyPageIntent::AddPreset(id));
            }
        });
    }

    pub(super) fn open_spotify(&self) {
        *self.spotify.copy_feedback.borrow_mut() = (String::new(), false);
        *self.spotify.dispatch_notice.borrow_mut() = None;
        *self.spotify.pending_playlist.borrow_mut() = None;
        if let Some(ui) = self.ui.upgrade() {
            let g = ui.global::<Spotify>();
            g.set_full_metadata_open(false);
            g.set_draft_playlist_label(SharedString::new());
            g.set_draft_playlist_uri(SharedString::new());
        }
        *self.spotify.preview_open.borrow_mut() = true;
        // Only PreviewVisible: the Pages in the source's demand belong to Live's round.
        let _ = self
            .spotify
            .source
            .borrow()
            .dispatch(SpotifyPageIntent::PreviewVisible(true));
        self.refresh();
    }

    pub(super) fn close_spotify(&self) {
        // A volume step still resting goes out now rather than being lost with the page.
        if let Some((key, percent)) = self.spotify.volume_queued.take() {
            self.send_volume(key, i32::from(percent));
        }
        if *self.spotify.preview_open.borrow() {
            *self.spotify.preview_open.borrow_mut() = false;
            let _ = self
                .spotify
                .source
                .borrow()
                .dispatch(SpotifyPageIntent::PreviewVisible(false));
        }
        *self.spotify.copy_feedback.borrow_mut() = (String::new(), false);
        *self.spotify.dispatch_notice.borrow_mut() = None;
        *self.spotify.pending_playlist.borrow_mut() = None;
        if let Some(ui) = self.ui.upgrade() {
            let g = ui.global::<Spotify>();
            g.set_full_metadata_open(false);
            g.set_draft_playlist_label(SharedString::new());
            g.set_draft_playlist_uri(SharedString::new());
        }
    }

    // The page's playback commands. Every shuffle, repeat and volume control reaches the source
    // through one of these.

    /// Sets the volume where `key` plays to `percent` now, replacing a step still resting.
    pub(crate) fn send_volume(&self, key: RowKey, percent: i32) {
        self.spotify.volume_timer.stop();
        self.spotify.volume_queued.set(None);
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Spotify>().set_volume_draft(-1);
        }
        let percent = percent.clamp(0, 100) as u8;
        // Show the level sent until Spotify reports again, or the hold ends without a report.
        let (reported, playing) = self.spotify.volume_reported.get();
        let sent = SentVolume {
            key,
            percent,
            reported,
            playing,
        };
        self.spotify.volume_sent.set(Some(sent));
        let expire = || {
            if let Some(screens) = super::SCREENS.with(|s| s.borrow().upgrade()) {
                screens.spotify.volume_sent.set(None);
                screens.refresh();
            }
        };
        let hold = &self.spotify.volume_hold;
        hold.start(TimerMode::SingleShot, VOLUME_HOLD, expire);
        if !self.dispatch_spotify(SpotifyPageIntent::SetVolume { key, percent }) {
            self.clear_sent_volume();
            self.refresh();
        }
    }

    fn clear_sent_volume(&self) {
        self.spotify.volume_hold.stop();
        self.spotify.volume_sent.set(None);
    }

    /// The level to show: one this page sent while Spotify hasn't reported since, else the
    /// reported one. A new report, another track or device, or playback stopping or starting
    /// ends the hold. A paused player keeps it: Spotify takes a volume while paused.
    fn shown_volume(&self, pb: &SpotifyPlaybackModel) -> Option<u8> {
        self.spotify
            .volume_reported
            .set((pb.volume_percent, pb.playing));
        let Some(sent) = self.spotify.volume_sent.get() else {
            return pb.volume_percent;
        };
        let reported = pb.volume_percent != sent.reported;
        let moved_on = pb.key != Some(sent.key)
            || !pb.available
            || !pb.has_volume
            || pb.playing != sent.playing;
        if reported || moved_on {
            self.clear_sent_volume();
            return pb.volume_percent;
        }
        Some(sent.percent)
    }

    /// Shows `percent` at once and sends it once the steps rest for [`VOLUME_SETTLE`], so a run of
    /// key presses sends one level.
    pub(crate) fn queue_volume(self: &Rc<Self>, key: RowKey, percent: i32) {
        let percent = percent.clamp(0, 100) as u8;
        self.spotify.volume_queued.set(Some((key, percent)));
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Spotify>().set_volume_draft(i32::from(percent));
        }
        let weak = Rc::downgrade(self);
        let send = move || {
            if let Some(s) = weak.upgrade()
                && let Some((key, percent)) = s.spotify.volume_queued.take()
            {
                s.send_volume(key, i32::from(percent));
            }
        };
        let timer = &self.spotify.volume_timer;
        timer.start(TimerMode::SingleShot, VOLUME_SETTLE, send);
    }

    /// Turns shuffle on or off where `key` plays.
    pub(crate) fn send_shuffle(&self, key: RowKey, on: bool) {
        self.dispatch_spotify(SpotifyPageIntent::PlaybackAction {
            key,
            action: PlaybackIntent::Shuffle(on),
        });
    }

    /// Sets the repeat mode where `key` plays.
    pub(crate) fn send_repeat(&self, key: RowKey, mode: RepeatMode) {
        self.dispatch_spotify(SpotifyPageIntent::PlaybackAction {
            key,
            action: PlaybackIntent::Repeat(mode),
        });
    }

    /// Opens the row's Spotify link in the browser through the window's open-URL path. Only a
    /// link the source gives and `content_url` accepts (`https://open.spotify.com/…`) opens;
    /// anything else opens nothing and says the link is unavailable.
    fn open_spotify_content(&self, key: RowKey) {
        if !self.dispatch_spotify(SpotifyPageIntent::OpenContent(key)) {
            return;
        }
        let link = (self.spotify.content_links.borrow())(key);
        match link.and_then(checked_link) {
            Ok(url) => {
                if let Some(ui) = self.ui.upgrade() {
                    ui.invoke_open_url(url.into());
                }
            }
            Err(err) => {
                *self.spotify.dispatch_notice.borrow_mut() = Some(LocalNotice {
                    message: spotify_error_message(err),
                    is_error: true,
                });
                self.refresh();
            }
        }
    }

    fn dispatch_spotify(&self, intent: SpotifyPageIntent) -> bool {
        let ui_only = matches!(
            intent,
            SpotifyPageIntent::CopyRedirectUri
                | SpotifyPageIntent::OpenDashboard
                | SpotifyPageIntent::OpenPrivacy
                | SpotifyPageIntent::PreviewVisible(_)
                | SpotifyPageIntent::ShowFullMetadata(_)
        );
        let ok = match self.spotify.source.borrow().dispatch(intent) {
            Ok(()) => {
                if !ui_only {
                    *self.spotify.dispatch_notice.borrow_mut() = None;
                }
                true
            }
            Err(err) => {
                let placeholder = self.spotify.kind.get() == SourceKind::Placeholder;
                *self.spotify.dispatch_notice.borrow_mut() = Some(LocalNotice {
                    message: if placeholder && err == SpotifyError::Unavailable {
                        PLACEHOLDER_UNAVAILABLE.into()
                    } else {
                        spotify_error_message(err)
                    },
                    is_error: !matches!(err, SpotifyError::Cancelled),
                });
                false
            }
        };
        self.refresh();
        ok
    }

    /// True while a mock `TOUCHDECK_SPOTIFY_FIXTURE` drives the page.
    pub(super) fn has_spotify_fixture(&self) -> bool {
        self.spotify.kind.get() == SourceKind::Fixture
    }

    /// Drives the page from the Companion's Spotify worker, refreshing on the UI thread
    /// whenever its model changes. Without one the placeholder stays.
    pub(super) fn attach_companion_spotify(&self) {
        if self.has_spotify_fixture() {
            return;
        }
        let Some(spotify) = self.handle.integrations().spotify() else {
            return;
        };
        td_host::integrations::Control::subscribe(&*spotify, Arc::new(super::wake));
        let worker = spotify.clone();
        self.use_spotify_source(spotify, SourceKind::Companion);
        let links: ContentLinks = Rc::new(move |key| companion_link(&worker, key));
        *self.spotify.content_links.borrow_mut() = links;
    }

    /// A test's own source, such as a [`FixtureSource`] or a manual [`td_host`] source.
    #[cfg(test)]
    pub(crate) fn set_spotify_source(&self, source: Arc<dyn SpotifySource>) {
        self.use_spotify_source(source, SourceKind::Fixture);
    }

    /// The fallback used when the Companion has no Spotify worker.
    #[cfg(test)]
    pub(crate) fn use_spotify_placeholder(&self) {
        self.use_spotify_source(
            Arc::new(PlaceholderSource::default()),
            SourceKind::Placeholder,
        );
    }

    fn use_spotify_source(&self, source: Arc<dyn SpotifySource>, kind: SourceKind) {
        // A page that opened before this source attached still wants its preview, so the new
        // source hears it now rather than waiting for the page to close and open again.
        if *self.spotify.preview_open.borrow() {
            let _ = source.dispatch(SpotifyPageIntent::PreviewVisible(true));
        }
        *self.spotify.source.borrow_mut() = source;
        self.spotify.kind.set(kind);
        *self.spotify.cover_cache.borrow_mut() = None;
        *self.spotify.content_links.borrow_mut() = no_content_links();
        self.spotify.volume_timer.stop();
        self.spotify.volume_queued.set(None);
        self.clear_sent_volume();
        self.spotify.volume_reported.set((None, false));
        *self.spotify.copy_feedback.borrow_mut() = (String::new(), false);
        *self.spotify.dispatch_notice.borrow_mut() = None;
        *self.spotify.pending_playlist.borrow_mut() = None;
        if let Some(ui) = self.ui.upgrade() {
            let g = ui.global::<Spotify>();
            g.set_draft_playlist_label(SharedString::new());
            g.set_draft_playlist_uri(SharedString::new());
            g.set_volume_draft(-1);
        }
        self.refresh();
    }

    /// A test's own row links, standing in for the Companion source's.
    #[cfg(test)]
    pub(crate) fn set_spotify_links(&self, links: ContentLinks) {
        *self.spotify.content_links.borrow_mut() = links;
    }

    #[cfg(test)]
    pub(crate) fn set_spotify_clipboard(&self, writer: ClipboardWriter) {
        *self.spotify.clipboard.borrow_mut() = writer;
    }

    pub(super) fn refresh_spotify(&self, ui: &AppWindow, devices: &[DeviceSummary]) {
        let mut model = self.spotify.source.borrow().page();
        // The Device the editor would open on decides where a Spotify Tile would go.
        let surface = self
            .editor_choice(devices)
            .and_then(|id| devices.iter().find(|d| d.id.as_str() == id))
            .map(|device| td_companion::devices::spotify_surface(Some(device)));
        model.presets = presets_on(model.presets, surface);
        let page = ui.global::<Spotify>();
        page.set_loaded(model.loaded);
        page.set_enabled(model.enabled);
        page.set_switch_enabled(model.switch_enabled);
        page.set_phase(phase_str(model.phase).into());
        page.set_pending(model.pending);
        page.set_locked(controls_locked(&model));
        page.set_status(model.status.as_str().into());
        page.set_status_severity(status_severity(&model).into());
        page.set_details(model.details.as_deref().unwrap_or_default().into());
        page.set_client_id(model.client_id.as_str().into());
        page.set_client_id_error(model.client_id_error.as_deref().unwrap_or_default().into());
        page.set_redirect_uri(model.redirect_uri.into());
        page.set_privacy_url(model.privacy_url.into());
        page.set_can_connect(model.can_connect);
        page.set_can_disconnect(model.can_disconnect);
        page.set_can_retry(model.can_retry);
        page.set_like_needs_reconnect(model.like_needs_reconnect);
        page.set_busy_action(busy_str(model.busy_action).into());
        {
            let fb = self.spotify.copy_feedback.borrow();
            page.set_copy_feedback(fb.0.as_str().into());
            page.set_copy_feedback_error(fb.1);
        }

        let local_notice = self.spotify.dispatch_notice.borrow();
        match (&model.notice, local_notice.as_ref()) {
            // A failed action of this page outranks the model's last message, or it would go unseen.
            (_, Some(local)) => {
                page.set_notice(local.message.as_str().into());
                page.set_notice_details(SharedString::new());
                page.set_notice_action(SharedString::new());
                page.set_notice_severity(if local.is_error { "error" } else { "info" }.into());
            }
            (Some(notice), None) => {
                page.set_notice(notice.message.as_str().into());
                page.set_notice_details(notice.details.as_deref().unwrap_or_default().into());
                page.set_notice_action(busy_str(notice.action).into());
                page.set_notice_severity(
                    match notice.severity {
                        NoticeSeverity::Error => "error",
                        NoticeSeverity::Info => "info",
                    }
                    .into(),
                );
            }
            (None, None) => {
                page.set_notice(SharedString::new());
                page.set_notice_details(SharedString::new());
                page.set_notice_action(SharedString::new());
                page.set_notice_severity("info".into());
            }
        }
        drop(local_notice);
        self.confirm_playlist(ui, &model);

        let pb = &model.playback;
        let volume = self.shown_volume(pb);
        let cover = pb
            .cover
            .as_ref()
            .and_then(|art| decode_cover(art, &self.spotify.cover_cache));
        let progress_pct = match (pb.progress, pb.duration) {
            (Some(pos), Some(dur)) if dur.as_millis() > 0 => {
                ((pos.as_millis() * 100) / dur.as_millis()).min(100) as i32
            }
            _ => -1,
        };
        page.set_playback(SpotifyPlaybackView {
            available: pb.available,
            stale: pb.stale,
            playing: pb.playing,
            key: pb.key.map(encode_row_key).unwrap_or_default().into(),
            title: pb.title.as_str().into(),
            artist: pb.artist.as_str().into(),
            album: pb.album.as_str().into(),
            has_cover: cover.is_some(),
            cover: cover.unwrap_or_default(),
            progress_text: pb.progress.map(format_mm_ss).unwrap_or_default().into(),
            duration_text: pb.duration.map(format_mm_ss).unwrap_or_default().into(),
            progress_pct,
            can_open: pb.can_open,
            can_play: pb.allowed.contains(&PlaybackControl::Play),
            can_pause: pb.allowed.contains(&PlaybackControl::Pause),
            can_previous: pb.allowed.contains(&PlaybackControl::Previous),
            can_next: pb.allowed.contains(&PlaybackControl::Next),
            can_shuffle: pb.allowed.contains(&PlaybackControl::Shuffle),
            shuffle: pb.shuffle.unwrap_or(false),
            can_repeat: pb.allowed.contains(&PlaybackControl::Repeat),
            repeat: pb.repeat.unwrap_or_default().as_str().into(),
            has_volume: pb.has_volume,
            can_volume: pb.allowed.contains(&PlaybackControl::Volume),
            volume_percent: i32::from(volume.unwrap_or(0)),
            saved: saved_str(pb.saved).into(),
            can_save: pb.allowed.contains(&PlaybackControl::Save),
            can_remove: pb.allowed.contains(&PlaybackControl::Remove),
        });

        sync(
            &self.spotify.up_next,
            model
                .up_next
                .iter()
                .map(|row| SpotifyQueueItem {
                    key: encode_row_key(row.key).into(),
                    title: row.title.as_str().into(),
                    subtitle: row.subtitle.as_str().into(),
                    can_open: row.can_open,
                })
                .collect(),
        );
        let active_target_key = model
            .targets
            .iter()
            .find(|t| t.active)
            .or_else(|| model.targets.iter().find(|t| !t.restricted))
            .or_else(|| model.targets.first())
            .map(|t| encode_row_key(t.key))
            .unwrap_or_default();
        page.set_active_target_key(active_target_key.into());

        let shared_preset_reason = model
            .presets
            .first()
            .and_then(|first| first.reason)
            .filter(|first| {
                model.presets.len() > 1
                    && model
                        .presets
                        .iter()
                        .all(|p| !p.eligible && p.reason == Some(*first))
            })
            .map(UnavailableReason::message)
            .unwrap_or_default();
        page.set_shared_preset_reason(shared_preset_reason.into());

        sync(
            &self.spotify.targets,
            model
                .targets
                .iter()
                .map(|row| SpotifyTargetItem {
                    key: encode_row_key(row.key).into(),
                    name: row.name.as_str().into(),
                    active: row.active,
                    restricted: row.restricted,
                    supports_volume: row.supports_volume,
                    can_transfer: row.can_transfer,
                })
                .collect(),
        );
        sync(
            &self.spotify.playlists,
            model
                .playlists
                .iter()
                .map(|row| SpotifyPlaylistItem {
                    key: encode_row_key(row.key).into(),
                    label: row.label.as_str().into(),
                    can_start: row.can_start,
                })
                .collect(),
        );
        sync(
            &self.spotify.presets,
            model
                .presets
                .iter()
                .map(|row| SpotifyPresetItem {
                    id: preset_id_str(row.id).into(),
                    label: row.label.as_str().into(),
                    eligible: row.eligible,
                    reason: row
                        .reason
                        .map(UnavailableReason::message)
                        .unwrap_or_default()
                        .into(),
                })
                .collect(),
        );
    }
}

impl Screens {
    /// Clears the playlist form once the source lists what was sent, or forgets the send when
    /// the source reports it failed. A draft edited since stays.
    fn confirm_playlist(&self, ui: &AppWindow, model: &SpotifyPageModel) {
        let mut pending = self.spotify.pending_playlist.borrow_mut();
        let Some(sent) = pending.as_ref() else {
            return;
        };
        let listed = model.playlists.iter().any(|row| {
            row.label == sent.label
                && !sent
                    .rows_before
                    .iter()
                    .any(|(key, label)| *key == row.key && *label == row.label)
        });
        let failed = model.notice.as_ref().is_some_and(|n| {
            n.action == Some(BusyAction::Playlist)
                && n.severity == NoticeSeverity::Error
                && Some(n.generation) != sent.notice_before
        });
        if listed {
            let g = ui.global::<Spotify>();
            if g.get_draft_playlist_label().trim() == sent.label
                && g.get_draft_playlist_uri() == sent.uri.as_str()
            {
                g.set_draft_playlist_label(SharedString::new());
                g.set_draft_playlist_uri(SharedString::new());
            }
            *pending = None;
        } else if failed {
            *pending = None;
        }
    }
}

/// Spotify presets refuse a physical Device with its reason. `None` means no Device, so the
/// model's own eligibility stands.
fn presets_on(presets: Vec<PresetRow>, surface: Option<Surface>) -> Vec<PresetRow> {
    let Some(Err(reason)) = surface.map(device_eligibility) else {
        return presets;
    };
    presets
        .into_iter()
        .map(|row| PresetRow {
            eligible: false,
            reason: Some(reason),
            ..row
        })
        .collect()
}

/// The status bar's tone. It is never green: errors are red and everything else is info.
fn status_severity(model: &SpotifyPageModel) -> &'static str {
    match model.phase {
        ConnectionPhase::Error | ConnectionPhase::Quota => "error",
        // A connected source with a problem says so in its status, with details.
        ConnectionPhase::Connected if model.details.is_some() => "error",
        _ => "info",
    }
}

/// Copies `text` to the OS clipboard. On Windows uses the Win32 Unicode clipboard API without
/// spawning any console process; on Unix tries `wl-copy` / `xclip` / `pbcopy`.
#[cfg(windows)]
fn system_clipboard_write(text: &str) -> Result<(), String> {
    use std::ffi::c_void;

    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenClipboard(hwnd_new_owner: *mut c_void) -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(format: u32, handle: *mut c_void) -> *mut c_void;
        fn CloseClipboard() -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
        fn GlobalLock(mem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(mem: *mut c_void) -> i32;
        fn GlobalFree(mem: *mut c_void) -> *mut c_void;
    }

    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    // SAFETY: Standard Win32 clipboard sequence. Memory ownership transfers to the OS on
    // successful `SetClipboardData`; on failure we free the allocation before returning.
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return Err("OpenClipboard failed".into());
        }
        let result = (|| -> Result<(), String> {
            if EmptyClipboard() == 0 {
                return Err("EmptyClipboard failed".into());
            }
            let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
            if hmem.is_null() {
                return Err("GlobalAlloc failed".into());
            }
            let ptr = GlobalLock(hmem);
            if ptr.is_null() {
                GlobalFree(hmem);
                return Err("GlobalLock failed".into());
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr.cast::<u16>(), wide.len());
            GlobalUnlock(hmem);
            if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                GlobalFree(hmem);
                return Err("SetClipboardData failed".into());
            }
            Ok(())
        })();
        CloseClipboard();
        result
    }
}

#[cfg(not(windows))]
fn system_clipboard_write(text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let candidates: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else {
        &[
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
        ]
    };
    for (program, args) in candidates {
        if let Ok(mut child) = Command::new(program)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            if child.wait().is_ok_and(|status| status.success()) {
                return Ok(());
            }
        }
    }
    Err("clipboard tool unavailable".into())
}

/// Fixture `SpotifyPageModel` builders for headless tests and native snapshots (with synthetic
/// JPEG cover artwork so no external images are fetched or committed).
#[cfg(any(test, feature = "mock"))]
pub(crate) mod fixtures {
    use super::*;
    use std::collections::BTreeSet;
    use td_host::integrations::spotify::model::{
        ConnectTargetRow, PlaylistRow, QueueRow, SpotifyPlaybackModel,
    };

    /// Generates a crisp 160x160 synthetic JPEG album cover (abstract geometric gradient + circle)
    /// entirely in memory.
    pub(crate) fn synthetic_artwork() -> Artwork {
        let size = 160u32;
        let mut rgb = Vec::with_capacity((size * size * 3) as usize);
        for y in 0..size {
            for x in 0..size {
                let dx = x as f32 - 80.0;
                let dy = y as f32 - 80.0;
                let dist = (dx * dx + dy * dy).sqrt();
                let (r, g, b) = if dist < 44.0 {
                    (240u8, 178u8, 72u8)
                } else if dist < 50.0 {
                    (26u8, 32u8, 46u8)
                } else {
                    let t = (x + y) as f32 / (2.0 * size as f32);
                    (
                        (24.0 + 36.0 * t) as u8,
                        (44.0 + 92.0 * (1.0 - t)) as u8,
                        (96.0 + 110.0 * t) as u8,
                    )
                };
                rgb.extend_from_slice(&[r, g, b]);
            }
        }
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 90);
        encoder
            .encode(&rgb, size, size, image::ExtendedColorType::Rgb8)
            .expect("synthetic JPEG encodes");
        Artwork {
            content_type: "image/jpeg".into(),
            bytes: Arc::from(bytes),
        }
    }

    pub(crate) fn off() -> SpotifyPageModel {
        SpotifyPageModel {
            loaded: true,
            enabled: false,
            switch_enabled: true,
            phase: ConnectionPhase::Off,
            presets: default_presets(Surface::VirtualDevice, false),
            ..SpotifyPageModel::default()
        }
    }

    pub(crate) fn setup() -> SpotifyPageModel {
        SpotifyPageModel {
            loaded: true,
            enabled: true,
            switch_enabled: true,
            phase: ConnectionPhase::Setup,
            status: "Set up Spotify".into(),
            client_id: "fixture-spotify-client-id-0001".into(),
            can_connect: true,
            presets: default_presets(Surface::VirtualDevice, false),
            ..SpotifyPageModel::default()
        }
    }

    pub(crate) fn authorizing() -> SpotifyPageModel {
        SpotifyPageModel {
            loaded: true,
            enabled: true,
            switch_enabled: false,
            phase: ConnectionPhase::Authorizing,
            pending: true,
            status: "Waiting for Spotify…".into(),
            client_id: "fixture-spotify-client-id-0001".into(),
            busy_action: Some(BusyAction::Connect),
            presets: default_presets(Surface::VirtualDevice, false),
            ..SpotifyPageModel::default()
        }
    }

    pub(crate) fn connected() -> SpotifyPageModel {
        let mut allowed = BTreeSet::new();
        for c in [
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
        ] {
            allowed.insert(c);
        }
        SpotifyPageModel {
            loaded: true,
            enabled: true,
            switch_enabled: true,
            phase: ConnectionPhase::Connected,
            status: "Connected".into(),
            client_id: "fixture-spotify-client-id-0001".into(),
            can_disconnect: true,
            playback: SpotifyPlaybackModel {
                available: true,
                stale: false,
                playing: true,
                key: Some(RowKey {
                    generation: 7,
                    index: 0,
                }),
                title: "Night Drive".into(),
                artist: "The Midnight Signals".into(),
                album: "Harbour Lights (Deluxe)".into(),
                cover: Some(synthetic_artwork()),
                progress: Some(Duration::from_secs(94)),
                duration: Some(Duration::from_secs(248)),
                can_open: true,
                allowed,
                shuffle: Some(true),
                repeat: Some(RepeatMode::Context),
                has_volume: true,
                volume_percent: Some(65),
                saved: SavedState::Saved,
            },
            up_next: vec![
                QueueRow {
                    key: RowKey {
                        generation: 7,
                        index: 1,
                    },
                    title: "Signal Path".into(),
                    subtitle: "Glass Observatory · Telemetry".into(),
                    can_open: true,
                },
                QueueRow {
                    key: RowKey {
                        generation: 7,
                        index: 2,
                    },
                    title: "Quiet Frequency".into(),
                    subtitle: "Nora Lin · After Hours".into(),
                    can_open: true,
                },
            ],
            targets: vec![
                ConnectTargetRow {
                    key: RowKey {
                        generation: 7,
                        index: 10,
                    },
                    name: "Desk PC".into(),
                    active: true,
                    restricted: false,
                    supports_volume: true,
                    can_transfer: true,
                },
                ConnectTargetRow {
                    key: RowKey {
                        generation: 7,
                        index: 11,
                    },
                    name: "Living Room Speaker".into(),
                    active: false,
                    restricted: false,
                    supports_volume: true,
                    can_transfer: true,
                },
                ConnectTargetRow {
                    key: RowKey {
                        generation: 7,
                        index: 12,
                    },
                    name: "Car Stereo".into(),
                    active: false,
                    restricted: true,
                    supports_volume: false,
                    can_transfer: false,
                },
            ],
            playlists: vec![
                PlaylistRow {
                    key: RowKey {
                        generation: 7,
                        index: 20,
                    },
                    label: "Deep Focus".into(),
                    can_start: true,
                },
                PlaylistRow {
                    key: RowKey {
                        generation: 7,
                        index: 21,
                    },
                    label: "Evening Synth".into(),
                    can_start: true,
                },
            ],
            presets: default_presets(Surface::VirtualDevice, true),
            ..SpotifyPageModel::default()
        }
    }

    pub(crate) fn long_metadata() -> SpotifyPageModel {
        let mut model = connected();
        model.playback.title = "Symphony No. 9 in D Minor, Op. 125 — IV. Presto / Allegro Assai (Live Remastered Studio Recording Edition)".into();
        model.playback.artist = "The Metropolitan Chamber Philharmonic Orchestra, Clara Vance-Montgomery, and the Northern Conservatory Chorus".into();
        model.playback.album = "Complete Late Orchestral Masterworks Anthology Volume IV (2026 Expanded Collector's Archive)".into();
        model.up_next = vec![QueueRow {
            key: RowKey {
                generation: 8,
                index: 1,
            },
            title: "An Unusually Long Instrumental Track Title That Continues Across Several Words to Verify Elision and Wrapping".into(),
            subtitle: "Collaborative Acoustic Ensemble Featuring International Guest Musicians · Expanded Edition".into(),
            can_open: true,
        }];
        model
    }

    pub(crate) fn reconnect() -> SpotifyPageModel {
        SpotifyPageModel {
            loaded: true,
            enabled: true,
            switch_enabled: true,
            phase: ConnectionPhase::Reconnect,
            status: "Spotify needs you to sign in again. Reconnect Spotify.".into(),
            details: Some("OAuth token refresh returned invalid_grant.".into()),
            client_id: "fixture-spotify-client-id-0001".into(),
            can_connect: true,
            can_disconnect: true,
            presets: default_presets(Surface::VirtualDevice, false),
            ..SpotifyPageModel::default()
        }
    }

    pub(crate) fn rate_limited() -> SpotifyPageModel {
        SpotifyPageModel {
            loaded: true,
            enabled: true,
            switch_enabled: true,
            phase: ConnectionPhase::RateLimited,
            status: "Spotify received too many requests. Retry in 45 s.".into(),
            details: Some("HTTP 429 Too Many Requests (Retry-After: 45).".into()),
            client_id: "fixture-spotify-client-id-0001".into(),
            can_disconnect: true,
            // Cooldown is active ("Retry in 45 s."), so Retry stays gated until it expires.
            can_retry: false,
            presets: default_presets(Surface::VirtualDevice, true),
            ..SpotifyPageModel::default()
        }
    }

    pub(crate) fn quota() -> SpotifyPageModel {
        SpotifyPageModel {
            loaded: true,
            enabled: true,
            switch_enabled: true,
            phase: ConnectionPhase::Quota,
            status: "This Spotify developer account reached its request limit. Retry later.".into(),
            details: Some("HTTP 429 QUOTA_EXCEEDED.".into()),
            client_id: "fixture-spotify-client-id-0001".into(),
            can_disconnect: true,
            can_retry: true,
            presets: default_presets(Surface::VirtualDevice, true),
            ..SpotifyPageModel::default()
        }
    }

    pub(crate) fn access_error() -> SpotifyPageModel {
        SpotifyPageModel {
            loaded: true,
            enabled: true,
            switch_enabled: true,
            phase: ConnectionPhase::Error,
            status: "Spotify refused access. Check that the app owner has Premium and your account is listed in the Spotify Developer Dashboard, then retry.".into(),
            details: Some("HTTP 403 Forbidden from GET /v1/me/player.".into()),
            client_id: "fixture-spotify-client-id-0001".into(),
            can_disconnect: true,
            can_retry: true,
            presets: default_presets(Surface::VirtualDevice, false),
            ..SpotifyPageModel::default()
        }
    }

    pub(crate) fn premium_error() -> SpotifyPageModel {
        SpotifyPageModel {
            loaded: true,
            enabled: true,
            switch_enabled: true,
            phase: ConnectionPhase::Error,
            status: "Spotify Premium is required for playback controls. Use a Premium account, then reconnect.".into(),
            details: Some("HTTP 403 PREMIUM_REQUIRED.".into()),
            client_id: "fixture-spotify-client-id-0001".into(),
            can_connect: true,
            can_disconnect: true,
            can_retry: false,
            notice: None,
            presets: default_presets(Surface::VirtualDevice, true),
            ..SpotifyPageModel::default()
        }
    }

    #[cfg(feature = "mock")]
    pub(crate) fn connect_error() -> SpotifyPageModel {
        let mut model = setup();
        model.notice = Some(td_host::integrations::spotify::model::PageNotice {
            generation: 10,
            action: Some(BusyAction::Connect),
            severity: NoticeSeverity::Error,
            message: spotify_error_message(SpotifyError::Transport),
            details: None,
        });
        model
    }

    /// Connected, with a problem the source reports in its status. Never a green bar.
    #[cfg(feature = "mock")]
    pub(crate) fn connected_problem() -> SpotifyPageModel {
        let mut model = connected();
        model.status = spotify_error_message(SpotifyError::Transport);
        model.details = Some("Transport".into());
        model
    }

    /// The placeholder's refusal, as the page shows it without a Companion source.
    #[cfg(feature = "mock")]
    pub(crate) fn placeholder_unavailable() -> SpotifyPageModel {
        let mut model = setup();
        model.notice = Some(td_host::integrations::spotify::model::PageNotice {
            generation: 11,
            action: Some(BusyAction::Connect),
            severity: NoticeSeverity::Error,
            message: PLACEHOLDER_UNAVAILABLE.into(),
            details: None,
        });
        model
    }

    #[cfg(feature = "mock")]
    pub(crate) fn esp32_unavailable() -> SpotifyPageModel {
        let mut model = connected();
        model.presets = default_presets(Surface::PhysicalDevice, true);
        model
    }

    #[cfg(feature = "mock")]
    pub(crate) fn by_name(name: &str) -> Option<SpotifyPageModel> {
        match name {
            "off" => Some(off()),
            "setup" => Some(setup()),
            "connect-error" => Some(connect_error()),
            "authorizing" | "waiting" => Some(authorizing()),
            "connected" => Some(connected()),
            "long-metadata" => Some(long_metadata()),
            "reconnect" => Some(reconnect()),
            "rate-limited" => Some(rate_limited()),
            "quota" => Some(quota()),
            "access-error" | "error" => Some(access_error()),
            "premium-error" => Some(premium_error()),
            "esp32" => Some(esp32_unavailable()),
            "connected-problem" => Some(connected_problem()),
            "placeholder" => Some(placeholder_unavailable()),
            _ => None,
        }
    }
}
