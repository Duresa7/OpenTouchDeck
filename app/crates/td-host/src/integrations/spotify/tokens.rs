//! Token lifecycle seam. Only OAuth, token storage and the Web API adapter handle credential values.

use super::{
    ID,
    model::{ConnectionPhase, SpotifyError},
    oauth::{self, ACCOUNTS, Browser, SCOPES, TokenEndpoint, TokenGrant},
};
use crate::integrations::secrets::{Secret, SecretStore};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fmt,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

const REFRESH_FIELD: &str = "authorization";
pub const REFRESH_RECORD_VERSION: u8 = 1;
/// Refresh this long before the access token expires.
pub const REFRESH_SKEW: Duration = Duration::from_secs(60);
/// A refresh token lasts six months from the user's authorization, and refreshing doesn't
/// restart that clock; Spotify suggests storing the authorization date because the token carries
/// none. Source: https://developer.spotify.com/blog/2026-06-18-refresh-token-expiration
/// 183 days covers the longest six months, and `invalid_grant` still ends a shorter one.
pub const AUTHORIZATION_LIFETIME: Duration = Duration::from_secs(183 * 24 * 60 * 60);

/// Monotonic time for deadlines and expiry, wall time for the authorization timestamp.
pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;
    fn system(&self) -> SystemTime;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn system(&self) -> SystemTime {
        SystemTime::now()
    }
}

/// An in-memory bearer token. Keep it out of logs, serialized models and disk.
#[derive(Clone)]
pub struct AccessToken(String);

impl AccessToken {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken(…)")
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefreshRecord {
    pub version: u8,
    pub client_id: String,
    pub refresh_token: String,
    pub authorized_at: SystemTime,
    pub granted_scopes: BTreeSet<String>,
}

impl fmt::Debug for RefreshRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RefreshRecord")
            .field("version", &self.version)
            .field("authorized_at", &self.authorized_at)
            .field("granted_scopes", &self.granted_scopes)
            .finish_non_exhaustive()
    }
}

pub trait TokenStore: Send + Sync {
    fn load(&self) -> Result<Option<RefreshRecord>, SpotifyError>;
    fn save(&self, record: &RefreshRecord) -> Result<(), SpotifyError>;
    fn clear(&self) -> Result<(), SpotifyError>;
}

/// Uses the logical Integration and field IDs. SecretStore owns credential entry naming.
pub struct SecretTokenStore(pub Arc<dyn SecretStore>);

impl TokenStore for SecretTokenStore {
    fn load(&self) -> Result<Option<RefreshRecord>, SpotifyError> {
        let Some(secret) = self
            .0
            .get(ID, REFRESH_FIELD)
            .map_err(|_| SpotifyError::Credentials)?
        else {
            return Ok(None);
        };
        if secret.origin != ACCOUNTS {
            return Err(SpotifyError::Credentials);
        }
        let record: RefreshRecord =
            serde_json::from_str(&secret.value).map_err(|_| SpotifyError::Credentials)?;
        if record.version != REFRESH_RECORD_VERSION {
            return Err(SpotifyError::Reconnect);
        }
        Ok(Some(record))
    }

    fn save(&self, record: &RefreshRecord) -> Result<(), SpotifyError> {
        let value = serde_json::to_string(record).map_err(|_| SpotifyError::Credentials)?;
        self.0
            .put(
                ID,
                REFRESH_FIELD,
                Secret {
                    origin: ACCOUNTS.into(),
                    value,
                },
            )
            .map_err(|_| SpotifyError::Credentials)
    }

    fn clear(&self) -> Result<(), SpotifyError> {
        self.0
            .delete(ID, REFRESH_FIELD)
            .map_err(|_| SpotifyError::Credentials)
    }
}

pub trait TokenSource: Send + Sync {
    /// Return a usable bearer, refreshing with expiry skew when needed.
    fn access_token(&self) -> Result<AccessToken, SpotifyError>;
    /// Respond to an explicit Web API 401. If another request has already replaced the
    /// rejected bearer, reuse the replacement. The caller gets one retry for this request.
    fn on_unauthorized(&self, rejected: &AccessToken) -> Result<AccessToken, SpotifyError>;
    /// Start a cancellable attempt for the saved Client ID, returning before consent.
    fn connect(&self, client_id: &str) -> Result<(), SpotifyError>;
    /// Notify the source after the browser attempt has finished and its result is available.
    fn set_sign_in_listener(&self, _listener: Arc<dyn Fn() + Send + Sync>) {}
    fn connection_error(&self) -> Option<SpotifyError> {
        None
    }
    fn cancel(&self);
    /// Block requests, cancel pending work and clear the stored grant.
    fn disconnect(&self) -> Result<(), SpotifyError>;
    /// Turn the flow off while keeping the stored grant. Invalidate in-flight work.
    fn set_enabled(&self, enabled: bool);
    /// Record a changed Client ID and delete any stored grant bound to the old one.
    fn set_client_id(&self, _client_id: &str) -> Result<(), SpotifyError> {
        self.disconnect()
    }
    fn phase(&self) -> ConnectionPhase;
    fn granted_scopes(&self) -> BTreeSet<String>;
}

/// A Dashboard Client ID: 32 hexadecimal characters.
pub fn valid_client_id(client_id: &str) -> bool {
    client_id.len() == 32 && client_id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub struct TokenDeps {
    pub endpoint: Arc<dyn TokenEndpoint>,
    pub store: Arc<dyn TokenStore>,
    pub browser: Arc<dyn Browser>,
    pub clock: Arc<dyn Clock>,
}

/// [`TokenSource`] over the Accounts endpoint and the secret store. Construct it from the
/// saved Plugin settings and call [`SpotifyTokens::set_client_id`] when the saved ID changes.
pub struct SpotifyTokens(Arc<Inner>);

struct Inner {
    deps: TokenDeps,
    state: Mutex<State>,
    refreshed: Condvar,
}

struct Live {
    token: AccessToken,
    expires: Instant,
}

struct Attempt {
    id: u64,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct State {
    enabled: bool,
    client_id: Option<String>,
    record: Option<RefreshRecord>,
    access: Option<Live>,
    /// The grant ended. Connect again to replace it.
    reconnect: bool,
    /// The store failed. Requests stay blocked until Disconnect succeeds.
    blocked: bool,
    /// The Plugin settings couldn't be read, so the stored grant's Client ID can't be checked.
    /// The grant is left alone until a Client ID is saved.
    client_unknown: bool,
    /// Bumped by disconnect, Client ID change, an ended grant and each new grant.
    /// Results started under an older generation are discarded.
    generation: u64,
    /// Bumped by off and by every generation change. A refresh overtaken only by off still
    /// stores a rotated refresh token for the same grant, but drops the bearer.
    session: u64,
    attempt: Option<Attempt>,
    attempts: u64,
    refreshing: bool,
    refreshes: u64,
    refresh_outcome: Option<SpotifyError>,
    last_error: Option<SpotifyError>,
    sign_in_listener: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl State {
    fn cancel_attempt(&mut self) {
        self.last_error = None;
        if let Some(attempt) = self.attempt.take() {
            attempt.cancel.store(true, Ordering::SeqCst);
        }
    }

    fn stop(&mut self) {
        self.session += 1;
        self.cancel_attempt();
        self.access = None;
    }

    fn invalidate(&mut self) {
        self.generation += 1;
        self.stop();
    }
}

impl SpotifyTokens {
    /// Loads the stored grant without network activity. A grant bound to another Client ID
    /// is deleted.
    pub fn new(deps: TokenDeps, enabled: bool, client_id: Option<&str>) -> Self {
        let client_id = client_id
            .filter(|id| valid_client_id(id))
            .map(str::to_owned);
        let mut state = State {
            enabled,
            client_id,
            ..State::default()
        };
        match deps.store.load() {
            Ok(Some(record)) if Some(&record.client_id) == state.client_id.as_ref() => {
                state.record = Some(record);
            }
            Ok(Some(_)) => state.blocked = deps.store.clear().is_err(),
            Ok(None) => {}
            Err(SpotifyError::Reconnect) => {
                state.reconnect = true;
                state.blocked = deps.store.clear().is_err();
            }
            Err(_) => state.blocked = true,
        }
        Self(Arc::new(Inner {
            deps,
            state: Mutex::new(state),
            refreshed: Condvar::new(),
        }))
    }

    /// The token source when the Plugin settings couldn't be read. The stored grant is neither
    /// used nor deleted; the first saved Client ID keeps it when it matches and deletes it otherwise.
    pub fn with_unknown_client(deps: TokenDeps, enabled: bool) -> Self {
        Self(Arc::new(Inner {
            deps,
            state: Mutex::new(State {
                enabled,
                client_unknown: true,
                ..State::default()
            }),
            refreshed: Condvar::new(),
        }))
    }

    /// Delete the grant when the saved Client ID changes. Late results for the old ID are discarded.
    pub fn set_client_id(&self, client_id: &str) -> Result<(), SpotifyError> {
        let mut state = self.0.lock();
        if state.client_id.as_deref() == Some(client_id) {
            return Ok(());
        }
        self.0.change_client(&mut state, client_id)
    }

    /// The last sign-in failure, cleared by the next attempt or grant.
    pub fn last_error(&self) -> Option<SpotifyError> {
        self.0.lock().last_error
    }

    /// When the stored grant needs a fresh sign-in.
    pub fn authorization_expires_at(&self) -> Option<SystemTime> {
        let state = self.0.lock();
        state
            .record
            .as_ref()
            .map(|record| record.authorized_at + AUTHORIZATION_LIFETIME)
    }
}

impl Drop for SpotifyTokens {
    fn drop(&mut self) {
        self.0.lock().cancel_attempt();
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Delete the stored grant. A failed delete blocks requests until Disconnect succeeds.
    fn purge(&self, state: &mut State) -> Result<(), SpotifyError> {
        state.invalidate();
        state.record = None;
        state.reconnect = false;
        match self.deps.store.clear() {
            Ok(()) => {
                state.blocked = false;
                Ok(())
            }
            Err(_) => {
                state.blocked = true;
                Err(SpotifyError::Credentials)
            }
        }
    }

    fn change_client(&self, state: &mut State, client_id: &str) -> Result<(), SpotifyError> {
        if std::mem::take(&mut state.client_unknown)
            && valid_client_id(client_id)
            && let Ok(Some(record)) = self.deps.store.load()
            && record.client_id == client_id
        {
            state.invalidate();
            state.client_id = Some(client_id.to_owned());
            state.record = Some(record);
            return Ok(());
        }
        let purged = self.purge(state);
        state.client_id = valid_client_id(client_id).then(|| client_id.to_owned());
        purged?;
        if state.client_id.is_none() {
            return Err(SpotifyError::InvalidClientId);
        }
        Ok(())
    }

    /// The grant to refresh, or why requests can't run.
    fn ready(&self, state: &mut State) -> Result<(String, RefreshRecord), SpotifyError> {
        if !state.enabled {
            return Err(SpotifyError::Disabled);
        }
        if state.blocked {
            return Err(SpotifyError::Credentials);
        }
        let (Some(client_id), Some(record)) = (&state.client_id, &state.record) else {
            return Err(if state.reconnect {
                SpotifyError::Reconnect
            } else {
                SpotifyError::Unauthorized
            });
        };
        if self.deps.clock.system() >= record.authorized_at + AUTHORIZATION_LIFETIME {
            return Err(self.end_grant(state));
        }
        Ok((client_id.clone(), record.clone()))
    }

    /// The grant can't be refreshed: delete it and ask for a new sign-in.
    fn end_grant(&self, state: &mut State) -> SpotifyError {
        match self.purge(state) {
            Ok(()) => {
                state.reconnect = true;
                SpotifyError::Reconnect
            }
            Err(error) => error,
        }
    }

    fn bearer(&self, rejected: Option<&AccessToken>) -> Result<AccessToken, SpotifyError> {
        let mut state = self.lock();
        if let Some(rejected) = rejected
            && state
                .access
                .as_ref()
                .is_some_and(|live| live.token.expose() == rejected.expose())
        {
            state.access = None;
        }
        loop {
            let (client_id, record) = self.ready(&mut state)?;
            if let Some(live) = &state.access
                && self.deps.clock.now() + REFRESH_SKEW < live.expires
            {
                return Ok(live.token.clone());
            }
            if state.refreshing {
                let seen = state.refreshes;
                state = self
                    .refreshed
                    .wait_while(state, |s| s.refreshing && s.refreshes == seen)
                    .unwrap_or_else(|e| e.into_inner());
                if state.refreshes != seen
                    && let Some(error) = state.refresh_outcome
                {
                    return Err(error);
                }
                continue;
            }
            state.refreshing = true;
            let started = (state.generation, state.session);
            drop(state);
            let result = self
                .deps
                .endpoint
                .refresh(&client_id, &record.refresh_token);
            state = self.lock();
            let outcome = self.apply_refresh(&mut state, started, &record, result);
            state.refreshing = false;
            state.refreshes += 1;
            // Waiters retry after a stale refresh, as this caller does.
            state.refresh_outcome = outcome
                .as_ref()
                .err()
                .copied()
                .filter(|error| *error != SpotifyError::Stale);
            self.refreshed.notify_all();
            match outcome {
                // Off, disconnect, an ID change or a new grant overtook this refresh.
                Err(SpotifyError::Stale) => continue,
                outcome => return outcome,
            }
        }
    }

    fn apply_refresh(
        &self,
        state: &mut State,
        (generation, session): (u64, u64),
        old: &RefreshRecord,
        result: Result<TokenGrant, SpotifyError>,
    ) -> Result<AccessToken, SpotifyError> {
        if state.generation != generation {
            return Err(SpotifyError::Stale);
        }
        let grant = match result {
            Ok(grant) => grant,
            Err(SpotifyError::InvalidGrant) => return Err(self.end_grant(state)),
            Err(error) => return Err(error),
        };
        let mut record = old.clone();
        if let Some(refresh_token) = grant.refresh_token {
            record.refresh_token = refresh_token;
        }
        if let Some(scopes) = grant.granted_scopes {
            record.granted_scopes = scopes;
        }
        if record != *old && self.deps.store.save(&record).is_err() {
            // The old refresh token may already be revoked by the rotation.
            return Err(self.end_grant(state));
        }
        state.record = Some(record);
        if state.session != session {
            return Err(SpotifyError::Stale);
        }
        state.access = Some(Live {
            token: grant.access_token.clone(),
            expires: self.deps.clock.now() + grant.expires_in,
        });
        Ok(grant.access_token)
    }

    fn run_attempt(&self, id: u64, client_id: &str, cancel: &AtomicBool) {
        let cancelled = || cancel.load(Ordering::SeqCst);
        let result = oauth::authorize(
            client_id,
            self.deps.browser.as_ref(),
            self.deps.clock.as_ref(),
            &cancelled,
        )
        .and_then(|authorization| {
            if cancelled() {
                return Err(SpotifyError::Cancelled);
            }
            self.deps.endpoint.exchange(client_id, &authorization)
        });
        let listener = {
            let mut state = self.lock();
            if state.attempt.as_ref().map(|attempt| attempt.id) != Some(id) {
                return;
            }
            state.attempt = None;
            state.last_error = result
                .and_then(|grant| self.save_grant(&mut state, client_id, grant))
                .err();
            state.sign_in_listener.clone()
        };
        if let Some(listener) = listener {
            listener();
        }
    }

    fn save_grant(
        &self,
        state: &mut State,
        client_id: &str,
        grant: TokenGrant,
    ) -> Result<(), SpotifyError> {
        let refresh_token = grant.refresh_token.ok_or(SpotifyError::InvalidResponse)?;
        let record = RefreshRecord {
            version: REFRESH_RECORD_VERSION,
            client_id: client_id.to_owned(),
            refresh_token,
            authorized_at: self.deps.clock.system(),
            granted_scopes: grant
                .granted_scopes
                .unwrap_or_else(|| SCOPES.iter().map(|&scope| scope.to_owned()).collect()),
        };
        self.deps
            .store
            .save(&record)
            .map_err(|_| SpotifyError::Credentials)?;
        // Refreshes of the replaced grant are now stale.
        state.generation += 1;
        state.record = Some(record);
        state.reconnect = false;
        state.access = Some(Live {
            token: grant.access_token,
            expires: self.deps.clock.now() + grant.expires_in,
        });
        Ok(())
    }
}

impl TokenSource for SpotifyTokens {
    fn access_token(&self) -> Result<AccessToken, SpotifyError> {
        self.0.bearer(None)
    }

    fn on_unauthorized(&self, rejected: &AccessToken) -> Result<AccessToken, SpotifyError> {
        self.0.bearer(Some(rejected))
    }

    fn connect(&self, client_id: &str) -> Result<(), SpotifyError> {
        if !valid_client_id(client_id) {
            return Err(SpotifyError::InvalidClientId);
        }
        let mut state = self.0.lock();
        if !state.enabled {
            return Err(SpotifyError::Disabled);
        }
        if state.blocked {
            return Err(SpotifyError::Credentials);
        }
        if state.attempt.is_some() {
            return Err(SpotifyError::Busy);
        }
        if state.client_id.as_deref() != Some(client_id) {
            self.0.change_client(&mut state, client_id)?;
        }
        state.attempts += 1;
        let id = state.attempts;
        let cancel = Arc::new(AtomicBool::new(false));
        state.attempt = Some(Attempt {
            id,
            cancel: cancel.clone(),
        });
        state.last_error = None;
        let inner = self.0.clone();
        let client_id = client_id.to_owned();
        let spawned = std::thread::Builder::new()
            .name("spotify-sign-in".into())
            .spawn(move || inner.run_attempt(id, &client_id, &cancel));
        if spawned.is_err() {
            state.attempt = None;
            return Err(SpotifyError::SignIn);
        }
        Ok(())
    }

    fn set_sign_in_listener(&self, listener: Arc<dyn Fn() + Send + Sync>) {
        self.0.lock().sign_in_listener = Some(listener);
    }

    fn connection_error(&self) -> Option<SpotifyError> {
        let state = self.0.lock();
        state
            .blocked
            .then_some(SpotifyError::Credentials)
            .or(state.last_error)
    }

    fn cancel(&self) {
        self.0.lock().cancel_attempt();
    }

    fn disconnect(&self) -> Result<(), SpotifyError> {
        let mut state = self.0.lock();
        self.0.purge(&mut state)
    }

    fn set_enabled(&self, enabled: bool) {
        let mut state = self.0.lock();
        if !enabled {
            state.stop();
        }
        state.enabled = enabled;
    }

    fn set_client_id(&self, client_id: &str) -> Result<(), SpotifyError> {
        SpotifyTokens::set_client_id(self, client_id)
    }

    fn phase(&self) -> ConnectionPhase {
        let state = self.0.lock();
        if !state.enabled {
            ConnectionPhase::Off
        } else if state.blocked {
            ConnectionPhase::Error
        } else if state.attempt.is_some() {
            ConnectionPhase::Authorizing
        } else if state.record.is_some() {
            ConnectionPhase::Connected
        } else if state.reconnect {
            ConnectionPhase::Reconnect
        } else {
            ConnectionPhase::Setup
        }
    }

    fn granted_scopes(&self) -> BTreeSet<String> {
        let state = self.0.lock();
        state
            .record
            .as_ref()
            .map(|record| record.granted_scopes.clone())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests;
