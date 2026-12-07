//! The production Web API adapter over ureq.
//!
//! Requests go to the fixed `https://api.spotify.com/v1/` root with a global deadline, no
//! redirects and bounded bodies. Errors carry no server text. Artwork uses a second agent
//! that never sees a bearer and only reaches Spotify's artwork hosts, redirects included.

use super::{Endpoint, SpotifyApi, wire};
use crate::integrations::spotify::{
    model::{
        Artwork, ConnectDeviceId, ConnectTarget, ItemUri, PlaybackQueue, PlaybackSnapshot,
        PlaylistUri, RepeatMode, SpotifyError,
    },
    tokens::AccessToken,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use ureq::tls::{RootCerts, TlsConfig};
use url::Url;

const API_BASE: &str = "https://api.spotify.com/v1/";
const TIMEOUT: Duration = Duration::from_secs(10);
const JSON_LIMIT: u64 = 2 * 1024 * 1024;
const ERROR_LIMIT: u64 = 64 * 1024;
pub(super) const ARTWORK_LIMIT: u64 = 4 * 1024 * 1024;
const ARTWORK_REDIRECTS: usize = 3;
const ARTWORK_TYPES: &[&str] = &["image/jpeg", "image/png", "image/webp"];
/// Both player reads return episodes only when asked to.
const ITEM_TYPES: (&str, &str) = ("additional_types", "track,episode");

/// Where artwork may come from. Production allows only Spotify's artwork hosts.
enum ArtworkOrigins {
    Spotify,
    #[cfg(test)]
    Fixture(url::Origin),
}

impl ArtworkOrigins {
    fn allows(&self, url: &Url) -> bool {
        match self {
            Self::Spotify => wire::artwork_url(url.as_str()).is_some(),
            #[cfg(test)]
            Self::Fixture(origin) => {
                url.origin() == *origin && url.username().is_empty() && url.password().is_none()
            }
        }
    }
}

pub struct HttpSpotifyApi {
    api: ureq::Agent,
    images: ureq::Agent,
    base: Url,
    artwork: ArtworkOrigins,
}

struct Reply {
    status: u16,
    body: Vec<u8>,
    retry_after: Option<String>,
}

fn agent(https_only: bool, timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(https_only)
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(timeout))
        .tls_config(
            TlsConfig::builder()
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

fn success(status: u16) -> bool {
    (200..300).contains(&status)
}

fn header(response: &ureq::http::Response<ureq::Body>, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

fn target_query(target: Option<&ConnectDeviceId>) -> Result<Vec<(&str, &str)>, SpotifyError> {
    match target {
        None => Ok(Vec::new()),
        Some(id) if wire::device_id(&id.0) => Ok(vec![("device_id", id.0.as_str())]),
        Some(_) => Err(SpotifyError::Stale),
    }
}

impl Default for HttpSpotifyApi {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpSpotifyApi {
    pub fn new() -> Self {
        Self {
            api: agent(true, TIMEOUT),
            images: agent(true, TIMEOUT),
            base: Url::parse(API_BASE).expect("the Web API root is a valid URL"),
            artwork: ArtworkOrigins::Spotify,
        }
    }

    /// Plain HTTP against a loopback fixture that serves both the API and the artwork.
    #[cfg(test)]
    pub(super) fn fixture(origin: &Url, timeout: Duration) -> Self {
        Self {
            api: agent(false, timeout),
            images: agent(false, timeout),
            base: origin.join("/v1/").expect("fixture root"),
            artwork: ArtworkOrigins::Fixture(origin.origin()),
        }
    }

    #[cfg(test)]
    pub(super) fn agents(&self) -> (&ureq::Agent, &ureq::Agent, &Url) {
        (&self.api, &self.images, &self.base)
    }

    /// One attempt. A transport failure is returned, never retried.
    fn send(
        &self,
        token: &AccessToken,
        endpoint: Endpoint,
        query: &[(&str, &str)],
        body: Option<Vec<u8>>,
    ) -> Result<Reply, SpotifyError> {
        let mut url = self
            .base
            .join(endpoint.path().trim_start_matches('/'))
            .map_err(|_| SpotifyError::InvalidResponse)?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let bearer = format!("Bearer {}", token.expose());
        let uri = url.as_str();
        let sent = match endpoint.method() {
            "GET" | "DELETE" => {
                let request = if endpoint.method() == "GET" {
                    self.api.get(uri)
                } else {
                    self.api.delete(uri)
                };
                request
                    .header("Authorization", &bearer)
                    .header("Accept", "application/json")
                    .call()
            }
            _ => {
                let request = if endpoint.method() == "POST" {
                    self.api.post(uri)
                } else {
                    self.api.put(uri)
                };
                let request = request
                    .header("Authorization", &bearer)
                    .header("Accept", "application/json");
                match body {
                    Some(body) => request
                        .header("Content-Type", "application/json")
                        .send(&body[..]),
                    // Spotify answers 411 to a body-less PUT or POST without a length.
                    None => request.send_empty(),
                }
            }
        };
        let mut response = sent.map_err(|_| SpotifyError::Transport)?;
        let status = response.status().as_u16();
        let retry_after = header(&response, "retry-after");
        let limit = if success(status) {
            JSON_LIMIT
        } else {
            ERROR_LIMIT
        };
        match response.body_mut().with_config().limit(limit).read_to_vec() {
            Ok(body) => Ok(Reply {
                status,
                body,
                retry_after,
            }),
            // The status already decides a write or an error. Its body is optional.
            Err(_) if endpoint.is_write() || !success(status) => Ok(Reply {
                status,
                body: Vec::new(),
                retry_after,
            }),
            Err(ureq::Error::BodyExceedsLimit(_)) => Err(SpotifyError::InvalidResponse),
            Err(_) => Err(SpotifyError::Transport),
        }
    }

    fn checked(&self, endpoint: Endpoint, reply: Reply) -> Result<Vec<u8>, SpotifyError> {
        if success(reply.status) {
            Ok(reply.body)
        } else {
            Err(wire::error(
                endpoint,
                reply.status,
                &reply.body,
                reply.retry_after.as_deref(),
            ))
        }
    }

    fn read(
        &self,
        token: &AccessToken,
        endpoint: Endpoint,
        query: &[(&str, &str)],
    ) -> Result<Vec<u8>, SpotifyError> {
        let reply = self.send(token, endpoint, query, None)?;
        self.checked(endpoint, reply)
    }

    fn write(
        &self,
        token: &AccessToken,
        endpoint: Endpoint,
        query: &[(&str, &str)],
        body: Option<Vec<u8>>,
    ) -> Result<(), SpotifyError> {
        let reply = self.send(token, endpoint, query, body)?;
        self.checked(endpoint, reply).map(drop)
    }

    fn player_write(
        &self,
        token: &AccessToken,
        endpoint: Endpoint,
        target: Option<&ConnectDeviceId>,
        query: Vec<(&str, &str)>,
    ) -> Result<(), SpotifyError> {
        let query: Vec<(&str, &str)> = query.into_iter().chain(target_query(target)?).collect();
        self.write(token, endpoint, &query, None)
    }

    fn library(&self, item: &ItemUri) -> Result<(), SpotifyError> {
        if wire::library_uri(&item.0) {
            Ok(())
        } else {
            Err(SpotifyError::Unavailable)
        }
    }
}

impl SpotifyApi for HttpSpotifyApi {
    fn playback(&self, token: &AccessToken) -> Result<PlaybackSnapshot, SpotifyError> {
        let body = self.read(token, Endpoint::Playback, &[ITEM_TYPES])?;
        wire::playback(&body, Instant::now())
    }

    fn currently_playing(&self, token: &AccessToken) -> Result<PlaybackSnapshot, SpotifyError> {
        let body = self.read(token, Endpoint::CurrentlyPlaying, &[ITEM_TYPES])?;
        wire::playback(&body, Instant::now())
    }

    fn queue(&self, token: &AccessToken) -> Result<PlaybackQueue, SpotifyError> {
        wire::queue(&self.read(token, Endpoint::Queue, &[])?)
    }

    fn devices(&self, token: &AccessToken) -> Result<Vec<ConnectTarget>, SpotifyError> {
        wire::devices(&self.read(token, Endpoint::Devices, &[])?)
    }

    fn transfer(&self, token: &AccessToken, target: &ConnectDeviceId) -> Result<(), SpotifyError> {
        target_query(Some(target))?;
        let body = wire::transfer_body(&target.0);
        self.write(token, Endpoint::Transfer, &[], Some(body))
    }

    fn play(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
    ) -> Result<(), SpotifyError> {
        self.player_write(token, Endpoint::Play, target, Vec::new())
    }

    fn pause(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
    ) -> Result<(), SpotifyError> {
        self.player_write(token, Endpoint::Pause, target, Vec::new())
    }

    fn next(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
    ) -> Result<(), SpotifyError> {
        self.player_write(token, Endpoint::Next, target, Vec::new())
    }

    fn previous(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
    ) -> Result<(), SpotifyError> {
        self.player_write(token, Endpoint::Previous, target, Vec::new())
    }

    fn shuffle(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
        enabled: bool,
    ) -> Result<(), SpotifyError> {
        let state = if enabled { "true" } else { "false" };
        self.player_write(token, Endpoint::Shuffle, target, vec![("state", state)])
    }

    fn repeat(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
        mode: RepeatMode,
    ) -> Result<(), SpotifyError> {
        let state = vec![("state", mode.as_str())];
        self.player_write(token, Endpoint::Repeat, target, state)
    }

    fn volume(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
        percent: u8,
    ) -> Result<(), SpotifyError> {
        let percent = percent.min(100).to_string();
        let query = vec![("volume_percent", percent.as_str())];
        self.player_write(token, Endpoint::Volume, target, query)
    }

    fn seek(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
        position: Duration,
    ) -> Result<(), SpotifyError> {
        let position = position.as_millis().to_string();
        let query = vec![("position_ms", position.as_str())];
        self.player_write(token, Endpoint::Seek, target, query)
    }

    fn start_context(
        &self,
        token: &AccessToken,
        target: &ConnectDeviceId,
        playlist: &PlaylistUri,
    ) -> Result<(), SpotifyError> {
        if !wire::playlist_uri(&playlist.0) {
            return Err(SpotifyError::InvalidPlaylist);
        }
        let query = target_query(Some(target))?;
        let body = wire::start_body(&playlist.0);
        self.write(token, Endpoint::StartContext, &query, Some(body))
    }

    fn save(&self, token: &AccessToken, item: &ItemUri) -> Result<(), SpotifyError> {
        self.library(item)?;
        self.write(token, Endpoint::Save, &[("uris", &item.0)], None)
    }

    fn remove(&self, token: &AccessToken, item: &ItemUri) -> Result<(), SpotifyError> {
        self.library(item)?;
        self.write(token, Endpoint::Remove, &[("uris", &item.0)], None)
    }

    fn contains(&self, token: &AccessToken, item: &ItemUri) -> Result<bool, SpotifyError> {
        self.library(item)?;
        wire::contains(&self.read(token, Endpoint::Contains, &[("uris", &item.0)])?)
    }

    fn artwork(&self, url: &Url) -> Result<Artwork, SpotifyError> {
        let mut current = url.clone();
        for _ in 0..=ARTWORK_REDIRECTS {
            if !self.artwork.allows(&current) {
                return Err(SpotifyError::InvalidResponse);
            }
            // Deliberately no Authorization header: artwork hosts never get the bearer.
            let mut response = self
                .images
                .get(current.as_str())
                .header("Accept", ARTWORK_TYPES.join(", "))
                .call()
                .map_err(|_| SpotifyError::Transport)?;
            match response.status().as_u16() {
                301 | 302 | 303 | 307 | 308 => {
                    let location =
                        header(&response, "location").ok_or(SpotifyError::InvalidResponse)?;
                    current = current
                        .join(&location)
                        .map_err(|_| SpotifyError::InvalidResponse)?;
                }
                200 => {
                    let content_type = header(&response, "content-type")
                        .and_then(|v| v.split(';').next().map(|t| t.trim().to_ascii_lowercase()))
                        .filter(|t| ARTWORK_TYPES.contains(&t.as_str()))
                        .ok_or(SpotifyError::InvalidResponse)?;
                    let bytes = response
                        .body_mut()
                        .with_config()
                        .limit(ARTWORK_LIMIT)
                        .read_to_vec()
                        .map_err(|e| match e {
                            ureq::Error::BodyExceedsLimit(_) => SpotifyError::InvalidResponse,
                            _ => SpotifyError::Transport,
                        })?;
                    if bytes.is_empty() {
                        return Err(SpotifyError::InvalidResponse);
                    }
                    return Ok(Artwork {
                        content_type,
                        bytes: Arc::from(bytes),
                    });
                }
                404 | 410 => return Err(SpotifyError::Unavailable),
                429 => {
                    let retry_after =
                        wire::retry_after(header(&response, "retry-after").as_deref());
                    return Err(SpotifyError::RateLimited { retry_after });
                }
                500..=599 => return Err(SpotifyError::Transport),
                _ => return Err(SpotifyError::InvalidResponse),
            }
        }
        Err(SpotifyError::InvalidResponse)
    }
}
