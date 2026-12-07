//! Credential access shared by Pairings and Integrations.

const SERVICE: &str = "touchdeck";

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{migrate, purge};

#[cfg(windows)]
pub use windows::{delete, password, secret, set_password, set_secret};

#[cfg(not(windows))]
pub use native::{delete, password, secret, set_password, set_secret};

fn optional<T>(result: keyring::Result<T>) -> keyring::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(not(windows))]
mod native {
    use super::*;

    pub fn secret(id: &str) -> keyring::Result<Option<Vec<u8>>> {
        optional(keyring::Entry::new(SERVICE, id)?.get_secret())
    }

    pub fn password(id: &str) -> keyring::Result<Option<String>> {
        optional(keyring::Entry::new(SERVICE, id)?.get_password())
    }

    pub fn set_secret(id: &str, value: &[u8]) -> keyring::Result<()> {
        keyring::Entry::new(SERVICE, id)?.set_secret(value)
    }

    pub fn set_password(id: &str, value: &str) -> keyring::Result<()> {
        keyring::Entry::new(SERVICE, id)?.set_password(value)
    }

    pub fn delete(id: &str) -> keyring::Result<()> {
        optional(keyring::Entry::new(SERVICE, id)?.delete_credential()).map(|_| ())
    }
}
