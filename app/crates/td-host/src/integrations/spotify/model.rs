//! Typed service data and the PC/Virtual Device page contract. Credentials stay in `tokens`.

use std::{
    collections::BTreeSet,
    sync::Arc,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConnectionPhase {
    #[default]
    Off,
    Setup,
    Authorizing,
    Connected,
    Reconnect,
    RateLimited,
    Quota,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotifyError {
    Unauthorized,
    Reconnect,
    InvalidGrant,
    InsufficientScope,
    /// HTTP 403 has no guaranteed reason distinguishing Premium from allowlist failures.
    AccessRefused,
    PremiumRequired,
    RateLimited {
        retry_after: Option<Duration>,
    },
    QuotaExceeded {
        retry_after: Option<Duration>,
    },
    NoActiveTarget,
    Idle,
    Transport,
    /// A Device press was sent, but Spotify didn't answer before the Device stopped waiting.
    NoResponse,
    InvalidResponse,
    InvalidClientId,
    Credentials,
    SignIn,
    SignInTimeout,
    Browser,
    Denied,
    Cancelled,
    Disabled,
    Busy,
    Stale,
    Unavailable,
    InvalidPlaylist,
    /// Saving the Plugin settings failed.
    Storage,
    /// The settings file was there at load but couldn't be read or parsed. Nothing failed to save.
    SettingsUnreadable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybackState {
    Playing,
    Paused,
    #[default]
    Idle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RepeatMode {
    #[default]
    Off,
    Context,
    Track,
}

impl RepeatMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Context => "context",
            Self::Track => "track",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SavedState {
    #[default]
    Unknown,
    Saved,
    Unsaved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    Track,
    Episode,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PlaylistUri(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemUri(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectDeviceId(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackItem {
    pub kind: ItemKind,
    pub uri: Option<ItemUri>,
    pub title: Option<String>,
    pub artists: Vec<String>,
    /// Album for a track and show for an episode.
    pub collection: Option<String>,
    pub duration: Option<Duration>,
    pub local: bool,
    /// Validated Spotify HTTPS links from the API adapter.
    pub content_url: Option<Url>,
    pub artwork_url: Option<Url>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackContext {
    pub kind: String,
    pub uri: String,
    pub content_url: Option<Url>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectTarget {
    /// Spotify can omit the target ID. Such a row is display-only.
    pub id: Option<ConnectDeviceId>,
    pub name: String,
    pub kind: String,
    pub active: bool,
    pub restricted: bool,
    pub private_session: bool,
    pub supports_volume: bool,
    pub volume_percent: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlaybackControl {
    Play,
    Pause,
    Next,
    Previous,
    Shuffle,
    Repeat,
    Volume,
    Transfer,
    StartContext,
    Save,
    Remove,
    Seek,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackSnapshot {
    pub sampled_at: Instant,
    pub state: PlaybackState,
    pub item: Option<PlaybackItem>,
    pub context: Option<PlaybackContext>,
    pub progress: Option<Duration>,
    pub duration: Option<Duration>,
    pub allowed: BTreeSet<PlaybackControl>,
    pub shuffle: Option<bool>,
    pub repeat: Option<RepeatMode>,
    pub target: Option<ConnectTarget>,
    pub volume_percent: Option<u8>,
    pub saved: SavedState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueItem {
    pub item: PlaybackItem,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlaybackQueue {
    pub current: Option<PlaybackItem>,
    pub up_next: Vec<QueueItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistShortcut {
    pub label: String,
    pub uri: PlaylistUri,
}

/// Resolved commands. The source validates eligibility and resolves UI row keys before
/// building an action. A target captured for an action is carried through the retry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpotifyAction {
    Play {
        target: Option<ConnectDeviceId>,
    },
    Pause {
        target: Option<ConnectDeviceId>,
    },
    Next {
        target: Option<ConnectDeviceId>,
    },
    Previous {
        target: Option<ConnectDeviceId>,
    },
    Shuffle {
        target: Option<ConnectDeviceId>,
        enabled: bool,
    },
    Repeat {
        target: Option<ConnectDeviceId>,
        mode: RepeatMode,
    },
    Volume {
        target: Option<ConnectDeviceId>,
        percent: u8,
    },
    /// Moves playback to `position` in the current item, already clamped to its duration.
    Seek {
        target: Option<ConnectDeviceId>,
        position: Duration,
    },
    Transfer {
        target: ConnectDeviceId,
    },
    Save {
        item: ItemUri,
    },
    Remove {
        item: ItemUri,
    },
    StartContext {
        target: ConnectDeviceId,
        playlist: PlaylistUri,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artwork {
    pub content_type: String,
    pub bytes: Arc<[u8]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnavailableReason {
    PhysicalDevice,
    TileTooSmall,
    UntilConnected,
}

impl UnavailableReason {
    pub fn message(self) -> &'static str {
        match self {
            Self::PhysicalDevice => "Spotify Tiles work only on the Virtual Device.",
            Self::TileTooSmall => "Choose a larger Tile to fit the Spotify mark and track link.",
            Self::UntilConnected => "Connect Spotify to use this Tile.",
        }
    }
}

/// Spotify variants for the four adaptive Media looks. Fit must leave room for the
/// Spotify mark and content link, with uncovered, uncropped artwork when shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileLook {
    ArtAndControls,
    WideArt,
    CompactArt,
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileSizeEligibility {
    pub look: TileLook,
    pub width_px: u16,
    pub height_px: u16,
    pub unavailable: Option<UnavailableReason>,
}

/// A row identity scoped to the snapshot that created it. It carries no Spotify ID or URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RowKey {
    pub generation: u64,
    pub index: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SpotifyPlaybackModel {
    pub available: bool,
    pub stale: bool,
    pub playing: bool,
    pub key: Option<RowKey>,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover: Option<Artwork>,
    pub progress: Option<Duration>,
    pub duration: Option<Duration>,
    pub can_open: bool,
    pub allowed: BTreeSet<PlaybackControl>,
    pub shuffle: Option<bool>,
    pub repeat: Option<RepeatMode>,
    pub has_volume: bool,
    pub volume_percent: Option<u8>,
    pub saved: SavedState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueRow {
    pub key: RowKey,
    pub title: String,
    pub subtitle: String,
    pub can_open: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectTargetRow {
    pub key: RowKey,
    pub name: String,
    pub active: bool,
    pub restricted: bool,
    pub supports_volume: bool,
    pub can_transfer: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistRow {
    pub key: RowKey,
    pub label: String,
    pub can_start: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetId {
    NowPlaying,
    UpNext,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresetRow {
    pub id: PresetId,
    pub label: String,
    pub eligible: bool,
    pub reason: Option<UnavailableReason>,
    pub sizes: Vec<TileSizeEligibility>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusyAction {
    Connect,
    Disconnect,
    Playback,
    Targets,
    Transfer,
    SavedState,
    Playlist,
}

/// How a page notice reads: news about something that worked, or a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NoticeSeverity {
    #[default]
    Info,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageNotice {
    pub generation: u64,
    pub action: Option<BusyAction>,
    pub severity: NoticeSeverity,
    pub message: String,
    pub details: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotifyPageModel {
    pub loaded: bool,
    pub enabled: bool,
    pub switch_enabled: bool,
    pub phase: ConnectionPhase,
    pub pending: bool,
    pub status: String,
    pub details: Option<String>,
    pub client_id: String,
    pub client_id_error: Option<String>,
    pub redirect_uri: &'static str,
    pub privacy_url: &'static str,
    pub can_connect: bool,
    pub can_disconnect: bool,
    pub playback: SpotifyPlaybackModel,
    pub up_next: Vec<QueueRow>,
    pub targets: Vec<ConnectTargetRow>,
    pub playlists: Vec<PlaylistRow>,
    pub presets: Vec<PresetRow>,
    pub can_retry: bool,
    pub notice: Option<PageNotice>,
    pub busy_action: Option<BusyAction>,
    /// Connected, but the stored grant lacks a Liked Songs scope: the page asks to reconnect.
    pub like_needs_reconnect: bool,
}

impl Default for SpotifyPageModel {
    fn default() -> Self {
        Self {
            loaded: false,
            enabled: false,
            switch_enabled: false,
            phase: ConnectionPhase::Off,
            pending: false,
            status: String::new(),
            details: None,
            client_id: String::new(),
            client_id_error: None,
            redirect_uri: super::oauth::REDIRECT_URI,
            privacy_url: super::PRIVACY_URL,
            can_connect: false,
            can_disconnect: false,
            playback: SpotifyPlaybackModel::default(),
            up_next: Vec::new(),
            targets: Vec::new(),
            playlists: Vec::new(),
            presets: Vec::new(),
            can_retry: false,
            notice: None,
            busy_action: None,
            like_needs_reconnect: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackIntent {
    Play,
    Pause,
    PlayPause,
    Next,
    Previous,
    Shuffle(bool),
    Repeat(RepeatMode),
}

/// UI callbacks. The window handles clipboard, Dashboard, privacy and metadata presentation.
/// Content links and mutations are resolved and validated against current row keys in Rust.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpotifyPageIntent {
    SetEnabled(bool),
    EditClientId(String),
    Connect,
    Reconnect,
    CancelConnect,
    Disconnect,
    Retry,
    CopyRedirectUri,
    OpenDashboard,
    OpenPrivacy,
    PreviewVisible(bool),
    PlaybackAction { key: RowKey, action: PlaybackIntent },
    SetVolume { key: RowKey, percent: u8 },
    Seek { key: RowKey, position: Duration },
    RefreshTargets,
    TransferPlayback(RowKey),
    OpenContent(RowKey),
    ShowFullMetadata(RowKey),
    SetSaved { key: RowKey, saved: bool },
    SetPlaylist { label: String, uri: String },
    RemovePlaylist(RowKey),
    StartPlaylist { shortcut: RowKey, target: RowKey },
    AddPreset(PresetId),
}
