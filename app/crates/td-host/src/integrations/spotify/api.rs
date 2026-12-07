//! Blocking Spotify Web API seam. Call it on a worker with bounded I/O.
//!
//! The source gets a token from `TokenSource` and retries one explicit 401 once.
//! The adapter reports HTTP errors as typed values and never retries an ambiguous write.

use super::{
    model::{
        Artwork, ConnectDeviceId, ConnectTarget, ItemUri, PlaybackQueue, PlaybackSnapshot,
        PlaylistUri, RepeatMode, SpotifyError,
    },
    tokens::AccessToken,
};
use url::Url;

pub trait SpotifyApi: Send + Sync {
    /// Normalize 204 and other healthy empty playback to an idle snapshot.
    fn playback(&self, token: &AccessToken) -> Result<PlaybackSnapshot, SpotifyError>;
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
