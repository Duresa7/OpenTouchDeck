//! Web API wire shapes and their mapping to the typed model. No I/O.
//!
//! Null and missing fields map to `None`, so a sparse but healthy response never fails a
//! session. A field of the wrong type is a malformed body. Local tracks, ads and unknown item
//! types keep only what Spotify supplied, and no text or link is invented for them.

use super::Endpoint;
use crate::integrations::spotify::model::{
    ConnectDeviceId, ConnectTarget, ItemKind, ItemUri, PlaybackContext, PlaybackControl,
    PlaybackItem, PlaybackQueue, PlaybackSnapshot, PlaybackState, QueueItem, RepeatMode,
    SavedState, SpotifyError,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};
use url::Url;

/// Hosts that serve Spotify cover art. The artwork fetch accepts nothing else.
pub(super) const ARTWORK_HOSTS: &[&str] = &[
    "i.scdn.co",
    "mosaic.scdn.co",
    "image-cdn-ak.spotifycdn.com",
    "image-cdn-fa.spotifycdn.com",
];
const CONTENT_HOST: &str = "open.spotify.com";
/// The smallest cover edge worth fetching. Larger covers only cost bandwidth.
const COVER_EDGE: u32 = 300;
const ID_MAX: usize = 64;

/// A Spotify content link, or `None` unless it is `https://open.spotify.com/…`.
pub fn content_url(raw: &str) -> Option<Url> {
    fixed_https(raw, |host| host == CONTENT_HOST)
}

/// A cover art URL, or `None` unless it is HTTPS on a known Spotify artwork host.
pub fn artwork_url(raw: &str) -> Option<Url> {
    fixed_https(raw, |host| ARTWORK_HOSTS.contains(&host))
}

fn fixed_https(raw: &str, host_allowed: impl Fn(&str) -> bool) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    let allowed = url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.host_str().is_some_and(host_allowed);
    allowed.then_some(url)
}

/// `spotify:<kind>:<base62 id>` with one of `kinds`.
fn spotify_uri(raw: &str, kinds: &[&str]) -> bool {
    let mut parts = raw.split(':');
    let (Some("spotify"), Some(kind), Some(id), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    kinds.contains(&kind)
        && (1..=ID_MAX).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// The library routes accept these item kinds.
pub(super) fn library_uri(raw: &str) -> bool {
    spotify_uri(raw, &["track", "episode", "album", "show", "audiobook"])
}

pub(super) fn playlist_uri(raw: &str) -> bool {
    spotify_uri(raw, &["playlist"])
}

pub(super) fn device_id(raw: &str) -> bool {
    !raw.is_empty() && raw.len() <= 128 && !raw.chars().any(char::is_control)
}

#[derive(Deserialize)]
struct ExternalUrls {
    spotify: Option<String>,
}

#[derive(Deserialize)]
struct Image {
    url: Option<String>,
    width: Option<u32>,
}

#[derive(Deserialize)]
struct Named {
    name: Option<String>,
}

#[derive(Deserialize)]
struct Album {
    name: Option<String>,
    images: Option<Vec<Image>>,
}

#[derive(Deserialize)]
struct Track {
    uri: Option<String>,
    name: Option<String>,
    artists: Option<Vec<Option<Named>>>,
    album: Option<Album>,
    duration_ms: Option<u64>,
    is_local: Option<bool>,
    external_urls: Option<ExternalUrls>,
}

#[derive(Deserialize)]
struct Show {
    name: Option<String>,
    images: Option<Vec<Image>>,
}

#[derive(Deserialize)]
struct Episode {
    uri: Option<String>,
    name: Option<String>,
    show: Option<Show>,
    images: Option<Vec<Image>>,
    duration_ms: Option<u64>,
    external_urls: Option<ExternalUrls>,
}

#[derive(Deserialize)]
struct Context {
    #[serde(rename = "type")]
    kind: Option<String>,
    uri: Option<String>,
    external_urls: Option<ExternalUrls>,
}

#[derive(Deserialize)]
struct Device {
    id: Option<String>,
    is_active: Option<bool>,
    is_private_session: Option<bool>,
    is_restricted: Option<bool>,
    name: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    volume_percent: Option<i64>,
    supports_volume: Option<bool>,
}

/// `true` means Spotify disallows the action.
#[derive(Deserialize, Default)]
struct Disallows {
    interrupting_playback: Option<bool>,
    pausing: Option<bool>,
    resuming: Option<bool>,
    skipping_next: Option<bool>,
    skipping_prev: Option<bool>,
    toggling_repeat_context: Option<bool>,
    toggling_repeat_track: Option<bool>,
    toggling_shuffle: Option<bool>,
    transferring_playback: Option<bool>,
    seeking: Option<bool>,
}

/// The reference documents the flags on `actions`. Responses nest them under `disallows`.
#[derive(Deserialize)]
struct Actions {
    disallows: Option<Disallows>,
    #[serde(flatten)]
    direct: Disallows,
}

#[derive(Deserialize)]
struct Player {
    device: Option<Device>,
    repeat_state: Option<String>,
    shuffle_state: Option<bool>,
    context: Option<Context>,
    progress_ms: Option<u64>,
    is_playing: Option<bool>,
    item: Option<Value>,
    currently_playing_type: Option<String>,
    actions: Option<Actions>,
}

#[derive(Deserialize)]
struct Queue {
    currently_playing: Option<Value>,
    queue: Option<Vec<Value>>,
}

#[derive(Deserialize)]
struct Devices {
    devices: Option<Vec<Option<Device>>>,
}

#[derive(Deserialize)]
struct ErrorBody {
    error: Option<ErrorObject>,
}

#[derive(Deserialize)]
struct ErrorObject {
    message: Option<String>,
    reason: Option<String>,
}

#[derive(Serialize)]
struct TransferBody<'a> {
    device_ids: [&'a str; 1],
    play: bool,
}

#[derive(Serialize)]
struct StartBody<'a> {
    context_uri: &'a str,
}

pub(super) fn transfer_body(target: &str) -> Vec<u8> {
    json_bytes(&TransferBody {
        device_ids: [target],
        play: false,
    })
}

pub(super) fn start_body(playlist: &str) -> Vec<u8> {
    json_bytes(&StartBody {
        context_uri: playlist,
    })
}

fn json_bytes(value: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec(value).expect("request bodies are plain structs")
}

fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, SpotifyError> {
    serde_json::from_slice(body).map_err(|_| SpotifyError::InvalidResponse)
}

fn blank(body: &[u8]) -> bool {
    body.iter().all(u8::is_ascii_whitespace)
}

fn text(value: Option<String>) -> Option<String> {
    value.filter(|s| !s.trim().is_empty())
}

fn link(urls: Option<ExternalUrls>) -> Option<Url> {
    urls.and_then(|u| u.spotify)
        .as_deref()
        .and_then(content_url)
}

/// The smallest cover at least `COVER_EDGE` wide, else the widest. Spotify lists widest first.
fn cover(images: Option<Vec<Image>>) -> Option<Url> {
    let images: Vec<(Option<u32>, Url)> = images
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| Some((i.width, artwork_url(i.url.as_deref()?)?)))
        .collect();
    let big_enough = images
        .iter()
        .filter(|(w, _)| w.is_some_and(|w| w >= COVER_EDGE))
        .min_by_key(|(w, _)| *w);
    let widest = images.iter().max_by_key(|(w, _)| w.unwrap_or(0));
    big_enough
        .or(widest)
        .or(images.first())
        .map(|(_, url)| url.clone())
}

fn item(value: Value) -> Result<Option<PlaybackItem>, SpotifyError> {
    if value.is_null() {
        return Ok(None);
    }
    let kind = value.get("type").and_then(Value::as_str).map(str::to_owned);
    let item = match kind.as_deref() {
        Some("track") => track(serde_json::from_value(value).map_err(invalid)?),
        Some("episode") => episode(serde_json::from_value(value).map_err(invalid)?),
        _ => {
            if !value.is_object() {
                return Err(SpotifyError::InvalidResponse);
            }
            PlaybackItem {
                kind: ItemKind::Unknown,
                uri: None,
                title: None,
                artists: Vec::new(),
                collection: None,
                duration: None,
                local: false,
                content_url: None,
                artwork_url: None,
            }
        }
    };
    Ok(Some(item))
}

fn invalid(_: serde_json::Error) -> SpotifyError {
    SpotifyError::InvalidResponse
}

fn track(track: Track) -> PlaybackItem {
    let local = track.is_local.unwrap_or(false);
    let album = track.album;
    PlaybackItem {
        kind: ItemKind::Track,
        uri: track
            .uri
            .filter(|uri| !local && spotify_uri(uri, &["track"]))
            .map(ItemUri),
        title: text(track.name),
        artists: track
            .artists
            .unwrap_or_default()
            .into_iter()
            .filter_map(|a| text(a?.name))
            .collect(),
        collection: text(album.as_ref().and_then(|a| a.name.clone())),
        duration: track.duration_ms.map(Duration::from_millis),
        local,
        content_url: if local {
            None
        } else {
            link(track.external_urls)
        },
        artwork_url: if local {
            None
        } else {
            cover(album.and_then(|a| a.images))
        },
    }
}

fn episode(episode: Episode) -> PlaybackItem {
    let (show_name, show_images) = match episode.show {
        Some(show) => (show.name, show.images),
        None => (None, None),
    };
    PlaybackItem {
        kind: ItemKind::Episode,
        uri: episode
            .uri
            .filter(|uri| spotify_uri(uri, &["episode"]))
            .map(ItemUri),
        title: text(episode.name),
        artists: Vec::new(),
        collection: text(show_name),
        duration: episode.duration_ms.map(Duration::from_millis),
        local: false,
        content_url: link(episode.external_urls),
        artwork_url: cover(episode.images).or_else(|| cover(show_images)),
    }
}

fn target(device: Device) -> ConnectTarget {
    let supports_volume = device.supports_volume.unwrap_or(false);
    ConnectTarget {
        id: device.id.filter(|id| device_id(id)).map(ConnectDeviceId),
        name: text(device.name).unwrap_or_default(),
        kind: text(device.kind).unwrap_or_default(),
        active: device.is_active.unwrap_or(false),
        restricted: device.is_restricted.unwrap_or(false),
        private_session: device.is_private_session.unwrap_or(false),
        supports_volume,
        volume_percent: device
            .volume_percent
            .filter(|v| supports_volume && (0..=100).contains(v))
            .map(|v| v as u8),
    }
}

fn repeat(raw: Option<String>) -> Option<RepeatMode> {
    match raw.as_deref() {
        Some("off") => Some(RepeatMode::Off),
        Some("context") => Some(RepeatMode::Context),
        Some("track") => Some(RepeatMode::Track),
        _ => None,
    }
}

fn allowed(actions: Option<Actions>, target: Option<&ConnectTarget>) -> BTreeSet<PlaybackControl> {
    let (nested, direct) = match actions {
        Some(a) => (a.disallows.unwrap_or_default(), a.direct),
        None => (Disallows::default(), Disallows::default()),
    };
    let off = |pick: fn(&Disallows) -> Option<bool>| {
        pick(&nested).unwrap_or(false) || pick(&direct).unwrap_or(false)
    };
    let restricted = target.is_some_and(|t| t.restricted);
    let mut allowed = BTreeSet::new();
    let mut allow = |control, refused: bool| {
        if !refused {
            allowed.insert(control);
        }
    };
    allow(PlaybackControl::Transfer, off(|d| d.transferring_playback));
    allow(
        PlaybackControl::StartContext,
        off(|d| d.interrupting_playback),
    );
    if target.is_some() && !restricted {
        allow(PlaybackControl::Play, off(|d| d.resuming));
        allow(PlaybackControl::Pause, off(|d| d.pausing));
        allow(PlaybackControl::Next, off(|d| d.skipping_next));
        allow(PlaybackControl::Previous, off(|d| d.skipping_prev));
        allow(PlaybackControl::Shuffle, off(|d| d.toggling_shuffle));
        allow(
            PlaybackControl::Repeat,
            off(|d| d.toggling_repeat_context) && off(|d| d.toggling_repeat_track),
        );
        allow(
            PlaybackControl::Volume,
            !target.is_some_and(|t| t.supports_volume),
        );
        allow(PlaybackControl::Seek, off(|d| d.seeking));
    }
    allowed
}

/// Nothing playing: no item, target or controls beyond starting playback somewhere.
pub(super) fn idle(sampled_at: Instant) -> PlaybackSnapshot {
    PlaybackSnapshot {
        sampled_at,
        state: PlaybackState::Idle,
        item: None,
        context: None,
        progress: None,
        duration: None,
        allowed: allowed(None, None),
        shuffle: None,
        repeat: None,
        target: None,
        volume_percent: None,
        saved: SavedState::Unknown,
    }
}

/// Map `GET /me/player` or, without target and modes, `/me/player/currently-playing`.
pub(super) fn playback(body: &[u8], sampled_at: Instant) -> Result<PlaybackSnapshot, SpotifyError> {
    if blank(body) {
        return Ok(idle(sampled_at));
    }
    let player: Player = parse(body)?;
    let ad = player.currently_playing_type.as_deref() == Some("ad");
    let item = match player.item {
        Some(value) if !ad => item(value)?,
        _ => None,
    };
    let target = player.device.map(target);
    let context = player.context.and_then(|c| {
        Some(PlaybackContext {
            kind: text(c.kind)?,
            uri: text(c.uri)?,
            content_url: link(c.external_urls),
        })
    });
    let state = if player.is_playing == Some(true) {
        PlaybackState::Playing
    } else if item.is_some() || target.is_some() {
        PlaybackState::Paused
    } else {
        PlaybackState::Idle
    };
    if state == PlaybackState::Idle {
        return Ok(idle(sampled_at));
    }
    Ok(PlaybackSnapshot {
        sampled_at,
        state,
        duration: item.as_ref().and_then(|i| i.duration),
        progress: player.progress_ms.map(Duration::from_millis),
        allowed: allowed(player.actions, target.as_ref()),
        shuffle: player.shuffle_state,
        repeat: repeat(player.repeat_state),
        volume_percent: target.as_ref().and_then(|t| t.volume_percent),
        target,
        item,
        context,
        saved: SavedState::Unknown,
    })
}

pub(super) fn queue(body: &[u8]) -> Result<PlaybackQueue, SpotifyError> {
    if blank(body) {
        return Ok(PlaybackQueue::default());
    }
    let queue: Queue = parse(body)?;
    let current = match queue.currently_playing {
        Some(value) => item(value)?,
        None => None,
    };
    let mut up_next = Vec::new();
    for value in queue.queue.unwrap_or_default() {
        if let Some(item) = item(value)? {
            up_next.push(QueueItem { item });
        }
    }
    Ok(PlaybackQueue { current, up_next })
}

pub(super) fn devices(body: &[u8]) -> Result<Vec<ConnectTarget>, SpotifyError> {
    if blank(body) {
        return Ok(Vec::new());
    }
    let devices: Devices = parse(body)?;
    Ok(devices
        .devices
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .map(target)
        .collect())
}

/// One URI was asked about, so exactly one flag must come back.
pub(super) fn contains(body: &[u8]) -> Result<bool, SpotifyError> {
    match parse::<Vec<bool>>(body)?.as_slice() {
        [saved] => Ok(*saved),
        _ => Err(SpotifyError::InvalidResponse),
    }
}

/// Seconds only. Spotify sends no HTTP-date, and a malformed value is treated as absent.
pub(super) fn retry_after(raw: Option<&str>) -> Option<Duration> {
    raw?.trim().parse::<u64>().ok().map(Duration::from_secs)
}

/// Map a non-success status. The body is read for Spotify's `reason` and never surfaced.
pub(super) fn error(
    endpoint: Endpoint,
    status: u16,
    body: &[u8],
    retry_after_header: Option<&str>,
) -> SpotifyError {
    let detail = serde_json::from_slice::<ErrorBody>(body)
        .ok()
        .and_then(|b| b.error);
    let reason = detail.as_ref().and_then(|d| d.reason.as_deref());
    let message = detail
        .as_ref()
        .and_then(|d| d.message.as_deref())
        .unwrap_or("")
        .to_ascii_lowercase();
    let scope = message.contains("insufficient client scope");
    if reason == Some("NO_ACTIVE_DEVICE") {
        return SpotifyError::NoActiveTarget;
    }
    match status {
        401 if scope => SpotifyError::InsufficientScope,
        401 => SpotifyError::Unauthorized,
        403 if scope => SpotifyError::InsufficientScope,
        // Provisional: Spotify documents no Free-account body. Any other 403 is ambiguous.
        403 if reason == Some("PREMIUM_REQUIRED") => SpotifyError::PremiumRequired,
        403 => SpotifyError::AccessRefused,
        404 if endpoint.player() => SpotifyError::NoActiveTarget,
        404 => SpotifyError::Unavailable,
        429 => {
            let retry_after = retry_after(retry_after_header);
            if reason == Some("QUOTA_EXCEEDED") {
                SpotifyError::QuotaExceeded { retry_after }
            } else {
                SpotifyError::RateLimited { retry_after }
            }
        }
        400 if endpoint == Endpoint::StartContext => SpotifyError::InvalidPlaylist,
        500..=599 => SpotifyError::Transport,
        _ => SpotifyError::InvalidResponse,
    }
}
