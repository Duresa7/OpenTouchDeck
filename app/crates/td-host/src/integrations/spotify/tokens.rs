//! Token lifecycle seam. Only OAuth, token storage and the Web API adapter handle credential values.

use super::{
    ID,
    model::{ConnectionPhase, SpotifyError},
    oauth::ACCOUNTS,
};
use crate::integrations::secrets::{Secret, SecretStore};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, sync::Arc, time::SystemTime};

const REFRESH_FIELD: &str = "authorization";
pub const REFRESH_RECORD_VERSION: u8 = 1;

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

#[derive(Clone, Serialize, Deserialize)]
pub struct RefreshRecord {
    pub version: u8,
    pub client_id: String,
    pub refresh_token: String,
    pub authorized_at: SystemTime,
    pub granted_scopes: BTreeSet<String>,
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
    fn cancel(&self);
    /// Block requests, cancel pending work and clear the stored grant.
    fn disconnect(&self) -> Result<(), SpotifyError>;
    /// Turn the flow off while keeping the stored grant. Invalidate in-flight work.
    fn set_enabled(&self, enabled: bool);
    fn phase(&self) -> ConnectionPhase;
    fn granted_scopes(&self) -> BTreeSet<String>;
}
