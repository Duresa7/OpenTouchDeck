//! Blocking Spotify Web API seam. Call it on a worker with bounded I/O.
//!
//! The source gets a token from `TokenSource` and retries one explicit 401 once, with
//! [`authorized`]. The adapter reports HTTP errors as typed values and never retries a
//! request, so an ambiguous write is never replayed.

mod http;
mod wire;

#[cfg(any(test, feature = "testing"))]
pub mod fake;
#[cfg(test)]
mod fixture;
#[cfg(test)]
mod tests;

pub use http::HttpSpotifyApi;
pub use wire::{artwork_url, content_url};

use super::{
    model::{
        Artwork, ConnectDeviceId, ConnectTarget, ItemUri, PlaybackQueue, PlaybackSnapshot,
        PlaylistUri, RepeatMode, SpotifyError,
    },
    tokens::{AccessToken, TokenSource},
};
use std::time::Duration;
use url::Url;

pub trait SpotifyApi: Send + Sync {
    /// Normalize 204 and other healthy empty playback to an idle snapshot.
    fn playback(&self, token: &AccessToken) -> Result<PlaybackSnapshot, SpotifyError>;
    /// The narrower read. It has no target, shuffle or repeat and needs its own scope, which
    /// the default grant lacks. Fakes may keep the default, which reads `playback`.
    fn currently_playing(&self, token: &AccessToken) -> Result<PlaybackSnapshot, SpotifyError> {
        self.playback(token)
    }
    fn queue(&self, token: &AccessToken) -> Result<PlaybackQueue, SpotifyError>;
    fn devices(&self, token: &AccessToken) -> Result<Vec<ConnectTarget>, SpotifyError>;
    /// Transfer with `play: false` to preserve playback state.
    fn transfer(&self, token: &AccessToken, target: &ConnectDeviceId) -> Result<(), SpotifyError>;
    fn play(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
    ) -> Result<(), SpotifyError>;
    fn pause(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
    ) -> Result<(), SpotifyError>;
    fn next(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
    ) -> Result<(), SpotifyError>;
    fn previous(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
    ) -> Result<(), SpotifyError>;
    fn shuffle(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
        enabled: bool,
    ) -> Result<(), SpotifyError>;
    fn repeat(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
        mode: RepeatMode,
    ) -> Result<(), SpotifyError>;
    fn volume(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
        percent: u8,
    ) -> Result<(), SpotifyError>;
    /// `PUT /me/player/seek`. The caller clamps `position` to the item's duration.
    fn seek(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
        position: Duration,
    ) -> Result<(), SpotifyError>;
    fn start_context(
        &self,
        token: &AccessToken,
        target: &ConnectDeviceId,
        playlist: &PlaylistUri,
    ) -> Result<(), SpotifyError>;
    fn save(&self, token: &AccessToken, item: &ItemUri) -> Result<(), SpotifyError>;
    fn remove(&self, token: &AccessToken, item: &ItemUri) -> Result<(), SpotifyError>;
    fn contains(&self, token: &AccessToken, item: &ItemUri) -> Result<bool, SpotifyError>;
    /// Only validated Spotify artwork origins. This method never receives a bearer token.
    fn artwork(&self, url: &Url) -> Result<Artwork, SpotifyError>;
}

/// One Web API call. Use `scope` to gate an action on the granted scopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Endpoint {
    Playback,
    CurrentlyPlaying,
    Queue,
    Devices,
    Transfer,
    Play,
    Pause,
    Next,
    Previous,
    Shuffle,
    Repeat,
    Volume,
    StartContext,
    Save,
    Remove,
    Contains,
    Seek,
}

impl Endpoint {
    pub const ALL: [Endpoint; 17] = [
        Self::Playback,
        Self::CurrentlyPlaying,
        Self::Queue,
        Self::Devices,
        Self::Transfer,
        Self::Play,
        Self::Pause,
        Self::Next,
        Self::Previous,
        Self::Shuffle,
        Self::Repeat,
        Self::Volume,
        Self::StartContext,
        Self::Save,
        Self::Remove,
        Self::Contains,
        Self::Seek,
    ];

    pub fn method(self) -> &'static str {
        match self {
            Self::Playback | Self::CurrentlyPlaying | Self::Queue | Self::Devices => "GET",
            Self::Contains => "GET",
            Self::Next | Self::Previous => "POST",
            Self::Remove => "DELETE",
            Self::Transfer
            | Self::Play
            | Self::Pause
            | Self::Shuffle
            | Self::Repeat
            | Self::Volume
            | Self::StartContext
            | Self::Save
            | Self::Seek => "PUT",
        }
    }

    /// Path under the Web API v1 root.
    pub fn path(self) -> &'static str {
        match self {
            Self::Playback | Self::Transfer => "/me/player",
            Self::CurrentlyPlaying => "/me/player/currently-playing",
            Self::Queue => "/me/player/queue",
            Self::Devices => "/me/player/devices",
            Self::Play | Self::StartContext => "/me/player/play",
            Self::Pause => "/me/player/pause",
            Self::Next => "/me/player/next",
            Self::Previous => "/me/player/previous",
            Self::Shuffle => "/me/player/shuffle",
            Self::Repeat => "/me/player/repeat",
            Self::Volume => "/me/player/volume",
            Self::Seek => "/me/player/seek",
            Self::Save | Self::Remove => "/me/library",
            Self::Contains => "/me/library/contains",
        }
    }

    pub fn scope(self) -> &'static str {
        match self {
            Self::Playback | Self::Queue | Self::Devices => "user-read-playback-state",
            Self::CurrentlyPlaying => "user-read-currently-playing",
            Self::Save | Self::Remove => "user-library-modify",
            Self::Contains => "user-library-read",
            Self::Transfer
            | Self::Play
            | Self::Pause
            | Self::Next
            | Self::Previous
            | Self::Shuffle
            | Self::Repeat
            | Self::Volume
            | Self::Seek
            | Self::StartContext => "user-modify-playback-state",
        }
    }

    /// A write may have reached Spotify when its response is lost, so it is never replayed.
    pub fn is_write(self) -> bool {
        !matches!(self.method(), "GET")
    }

    fn player(self) -> bool {
        !matches!(self, Self::Save | Self::Remove | Self::Contains)
    }
}

/// Run `call` with a bearer from `tokens`. After an explicit 401 ask `on_unauthorized` once
/// for a replacement and retry once. A 401 proves the request was refused, so even a write
/// is safe to send again. No other error is retried.
pub fn authorized<T>(
    tokens: &dyn TokenSource,
    mut call: impl FnMut(&AccessToken) -> Result<T, SpotifyError>,
) -> Result<T, SpotifyError> {
    let token = tokens.access_token()?;
    match call(&token) {
        Err(SpotifyError::Unauthorized) => {
            let replacement = tokens.on_unauthorized(&token)?;
            call(&replacement)
        }
        result => result,
    }
}
