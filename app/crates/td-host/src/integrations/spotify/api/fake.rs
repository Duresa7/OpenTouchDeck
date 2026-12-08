//! An in-memory `SpotifyApi` for source and Companion tests. It keeps a small player
//! state, logs every call with its bearer and can fail the next call to an endpoint.
//! Use fixture tokens and IDs only.

use super::{Endpoint, SpotifyApi, wire};
use crate::integrations::spotify::{
    model::{
        Artwork, ConnectDeviceId, ConnectTarget, ItemUri, PlaybackContext, PlaybackQueue,
        PlaybackSnapshot, PlaybackState, PlaylistUri, RepeatMode, SavedState, SpotifyError,
    },
    tokens::AccessToken,
};
use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FakeCall {
    Api {
        endpoint: Endpoint,
        bearer: String,
        target: Option<ConnectDeviceId>,
        /// The query value or item the call carried, such as `true`, `context` or a URI.
        argument: Option<String>,
    },
    Artwork(Url),
}

impl FakeCall {
    pub fn endpoint(&self) -> Option<Endpoint> {
        match self {
            Self::Api { endpoint, .. } => Some(*endpoint),
            Self::Artwork(_) => None,
        }
    }
}

/// The player the fake reports. Tests may edit it directly through `FakeSpotifyApi::state`.
#[derive(Debug, Clone)]
pub struct FakeState {
    pub playback: PlaybackSnapshot,
    pub queue: PlaybackQueue,
    pub devices: Vec<ConnectTarget>,
    pub library: BTreeSet<String>,
    pub artwork: HashMap<Url, Artwork>,
    /// When set, any other bearer gets `Unauthorized`.
    pub accepted_bearer: Option<String>,
}

impl Default for FakeState {
    fn default() -> Self {
        Self {
            playback: wire::idle(Instant::now()),
            queue: PlaybackQueue::default(),
            devices: Vec::new(),
            library: BTreeSet::new(),
            artwork: HashMap::new(),
            accepted_bearer: None,
        }
    }
}

#[derive(Default)]
pub struct FakeSpotifyApi {
    state: Mutex<FakeState>,
    failures: Mutex<VecDeque<(Option<Endpoint>, SpotifyError)>>,
    calls: Mutex<Vec<FakeCall>>,
}

impl FakeSpotifyApi {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn state(&self) -> MutexGuard<'_, FakeState> {
        self.state.lock().unwrap()
    }

    /// Fail the next call to `endpoint` once with `error`. Queued failures apply in order.
    pub fn fail_next(&self, endpoint: Endpoint, error: SpotifyError) {
        self.failures
            .lock()
            .unwrap()
            .push_back((Some(endpoint), error));
    }

    pub fn fail_next_artwork(&self, error: SpotifyError) {
        self.failures.lock().unwrap().push_back((None, error));
    }

    pub fn calls(&self) -> Vec<FakeCall> {
        self.calls.lock().unwrap().clone()
    }

    pub fn count(&self, endpoint: Endpoint) -> usize {
        self.calls()
            .iter()
            .filter(|c| c.endpoint() == Some(endpoint))
            .count()
    }

    fn take_failure(&self, endpoint: Option<Endpoint>) -> Result<(), SpotifyError> {
        let mut failures = self.failures.lock().unwrap();
        match failures.iter().position(|(e, _)| *e == endpoint) {
            Some(index) => Err(failures.remove(index).expect("indexed").1),
            None => Ok(()),
        }
    }

    fn call(
        &self,
        endpoint: Endpoint,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
        argument: Option<&str>,
    ) -> Result<MutexGuard<'_, FakeState>, SpotifyError> {
        self.calls.lock().unwrap().push(FakeCall::Api {
            endpoint,
            bearer: token.expose().to_owned(),
            target: target.cloned(),
            argument: argument.map(str::to_owned),
        });
        let state = self.state();
        if state
            .accepted_bearer
            .as_deref()
            .is_some_and(|b| b != token.expose())
        {
            return Err(SpotifyError::Unauthorized);
        }
        drop(state);
        self.take_failure(Some(endpoint))?;
        Ok(self.state())
    }

    /// A player command needs an explicit known target or an active one, as on Spotify.
    fn player(
        &self,
        endpoint: Endpoint,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
        argument: Option<&str>,
    ) -> Result<MutexGuard<'_, FakeState>, SpotifyError> {
        let state = self.call(endpoint, token, target, argument)?;
        let known = match target {
            Some(id) => state.devices.iter().any(|d| d.id.as_ref() == Some(id)),
            None => state.playback.target.is_some(),
        };
        if known {
            Ok(state)
        } else {
            Err(SpotifyError::NoActiveTarget)
        }
    }
}

fn activate(state: &mut FakeState, id: &ConnectDeviceId) {
    for device in &mut state.devices {
        device.active = device.id.as_ref() == Some(id);
    }
    state.playback.target = state.devices.iter().find(|d| d.active).cloned();
    state.playback.volume_percent = state
        .playback
        .target
        .as_ref()
        .and_then(|t| t.volume_percent);
}

fn sync_saved(state: &mut FakeState) {
    let uri = state.playback.item.as_ref().and_then(|i| i.uri.clone());
    if let Some(uri) = uri {
        state.playback.saved = if state.library.contains(&uri.0) {
            SavedState::Saved
        } else {
            SavedState::Unsaved
        };
    }
}

impl SpotifyApi for FakeSpotifyApi {
    fn playback(&self, token: &AccessToken) -> Result<PlaybackSnapshot, SpotifyError> {
        let state = self.call(Endpoint::Playback, token, None, None)?;
        let mut snapshot = state.playback.clone();
        snapshot.sampled_at = Instant::now();
        Ok(snapshot)
    }

    fn currently_playing(&self, token: &AccessToken) -> Result<PlaybackSnapshot, SpotifyError> {
        let state = self.call(Endpoint::CurrentlyPlaying, token, None, None)?;
        let mut snapshot = state.playback.clone();
        snapshot.sampled_at = Instant::now();
        snapshot.target = None;
        snapshot.shuffle = None;
        snapshot.repeat = None;
        Ok(snapshot)
    }

    fn queue(&self, token: &AccessToken) -> Result<PlaybackQueue, SpotifyError> {
        Ok(self.call(Endpoint::Queue, token, None, None)?.queue.clone())
    }

    fn devices(&self, token: &AccessToken) -> Result<Vec<ConnectTarget>, SpotifyError> {
        Ok(self
            .call(Endpoint::Devices, token, None, None)?
            .devices
            .clone())
    }

    fn transfer(&self, token: &AccessToken, target: &ConnectDeviceId) -> Result<(), SpotifyError> {
        let mut state = self.player(Endpoint::Transfer, token, Some(target), None)?;
        activate(&mut state, target);
        Ok(())
    }

    fn play(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
    ) -> Result<(), SpotifyError> {
        let mut state = self.player(Endpoint::Play, token, target, None)?;
        if let Some(id) = target {
            activate(&mut state, id);
        }
        state.playback.state = PlaybackState::Playing;
        Ok(())
    }

    fn pause(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
    ) -> Result<(), SpotifyError> {
        let mut state = self.player(Endpoint::Pause, token, target, None)?;
        state.playback.state = PlaybackState::Paused;
        Ok(())
    }

    fn next(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
    ) -> Result<(), SpotifyError> {
        let mut state = self.player(Endpoint::Next, token, target, None)?;
        if !state.queue.up_next.is_empty() {
            let next = state.queue.up_next.remove(0).item;
            state.playback.duration = next.duration;
            state.playback.item = Some(next.clone());
            state.playback.saved = SavedState::Unknown;
            state.queue.current = Some(next);
        }
        Ok(())
    }

    fn previous(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
    ) -> Result<(), SpotifyError> {
        self.player(Endpoint::Previous, token, target, None)
            .map(drop)
    }

    fn shuffle(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
        enabled: bool,
    ) -> Result<(), SpotifyError> {
        let argument = enabled.to_string();
        let mut state = self.player(Endpoint::Shuffle, token, target, Some(&argument))?;
        state.playback.shuffle = Some(enabled);
        Ok(())
    }

    fn repeat(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
        mode: RepeatMode,
    ) -> Result<(), SpotifyError> {
        let mut state = self.player(Endpoint::Repeat, token, target, Some(mode.as_str()))?;
        state.playback.repeat = Some(mode);
        Ok(())
    }

    fn volume(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
        percent: u8,
    ) -> Result<(), SpotifyError> {
        let percent = percent.min(100);
        let argument = percent.to_string();
        let mut state = self.player(Endpoint::Volume, token, target, Some(&argument))?;
        state.playback.volume_percent = Some(percent);
        if let Some(target) = &mut state.playback.target {
            target.volume_percent = Some(percent);
        }
        Ok(())
    }

    fn seek(
        &self,
        token: &AccessToken,
        target: Option<&ConnectDeviceId>,
        position: Duration,
    ) -> Result<(), SpotifyError> {
        let argument = position.as_millis().to_string();
        let mut state = self.player(Endpoint::Seek, token, target, Some(&argument))?;
        state.playback.progress = Some(position);
        Ok(())
    }

    fn start_context(
        &self,
        token: &AccessToken,
        target: &ConnectDeviceId,
        playlist: &PlaylistUri,
    ) -> Result<(), SpotifyError> {
        let argument = Some(playlist.0.as_str());
        let mut state = self.player(Endpoint::StartContext, token, Some(target), argument)?;
        if !wire::playlist_uri(&playlist.0) {
            return Err(SpotifyError::InvalidPlaylist);
        }
        activate(&mut state, target);
        state.playback.state = PlaybackState::Playing;
        state.playback.context = Some(PlaybackContext {
            kind: "playlist".into(),
            uri: playlist.0.clone(),
            content_url: None,
        });
        Ok(())
    }

    fn save(&self, token: &AccessToken, item: &ItemUri) -> Result<(), SpotifyError> {
        let mut state = self.call(Endpoint::Save, token, None, Some(&item.0))?;
        if !wire::library_uri(&item.0) {
            return Err(SpotifyError::Unavailable);
        }
        state.library.insert(item.0.clone());
        sync_saved(&mut state);
        Ok(())
    }

    fn remove(&self, token: &AccessToken, item: &ItemUri) -> Result<(), SpotifyError> {
        let mut state = self.call(Endpoint::Remove, token, None, Some(&item.0))?;
        if !wire::library_uri(&item.0) {
            return Err(SpotifyError::Unavailable);
        }
        state.library.remove(&item.0);
        sync_saved(&mut state);
        Ok(())
    }

    fn contains(&self, token: &AccessToken, item: &ItemUri) -> Result<bool, SpotifyError> {
        let state = self.call(Endpoint::Contains, token, None, Some(&item.0))?;
        if !wire::library_uri(&item.0) {
            return Err(SpotifyError::Unavailable);
        }
        Ok(state.library.contains(&item.0))
    }

    /// Mirrors production: only Spotify artwork origins, and no bearer is involved.
    fn artwork(&self, url: &Url) -> Result<Artwork, SpotifyError> {
        self.calls
            .lock()
            .unwrap()
            .push(FakeCall::Artwork(url.clone()));
        if wire::artwork_url(url.as_str()).is_none() {
            return Err(SpotifyError::InvalidResponse);
        }
        self.take_failure(None)?;
        self.state()
            .artwork
            .get(url)
            .cloned()
            .ok_or(SpotifyError::Unavailable)
    }
}
