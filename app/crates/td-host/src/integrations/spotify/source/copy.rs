//! UI strings for the Spotify source. docs/copy.md § Spotify lists every one.

use super::super::model::SpotifyError;
use std::time::Duration;

pub const SETUP: &str = "Set up Spotify";
pub const AUTHORIZING: &str = "Waiting for Spotify…";
pub const CONNECTED: &str = "Connected";
pub const IDLE: &str = "Nothing playing";
pub const CLIENT_ID: &str =
    "Enter the 32-character Client ID from the Spotify Developer Dashboard.";
pub const RECONNECT: &str = "Spotify needs you to sign in again. Reconnect Spotify.";
pub const PREMIUM: &str = "Spotify Premium is required for playback controls. Use a Premium account, then reconnect Spotify.";
pub const ACCESS: &str = "Spotify refused access. Check that the app owner has Premium and your account is listed in the Spotify Developer Dashboard, then retry.";
pub const SCOPE: &str = "Reconnect Spotify to allow this.";
/// The Plugin page note and a Like press when the grant lacks a Liked Songs scope.
pub const LIKE_SCOPE: &str = "Reconnect Spotify to use Like.";
pub const NO_TARGET: &str = "Open Spotify on a phone or computer, then retry.";
pub const QUOTA: &str =
    "This Spotify developer account reached its request limit. Wait a few minutes, then retry.";
pub const TIMEOUT: &str = "Spotify sign-in timed out. Reconnect Spotify.";
/// The keychain message for this platform, as the Brandfetch "No keychain" rows in copy.md.
#[cfg(windows)]
pub const CREDENTIALS: &str =
    "Windows Credential Manager isn't available. Restart Open TouchDeck, then retry.";
#[cfg(target_os = "linux")]
pub const CREDENTIALS: &str =
    "No system keychain is available. Start GNOME Keyring or KWallet, then retry.";
#[cfg(not(any(windows, target_os = "linux")))]
pub const CREDENTIALS: &str = "No system keychain is available. Start it, then retry.";
pub const STORAGE: &str = "Couldn't save the Spotify settings on this PC. Check that the disk has free space, then retry.";
pub const SETTINGS_UNREADABLE: &str =
    "Spotify's settings on this PC couldn't be read. Paste your Client ID again, then reconnect.";
pub const SIGN_IN: &str = "Couldn't sign in to Spotify. Reconnect Spotify.";
pub const BROWSER: &str = "Couldn't open the browser. Open it, then reconnect Spotify.";
pub const DENIED: &str = "Spotify sign-in was declined. Reconnect Spotify to allow access.";
pub const STALE: &str = "What's playing changed. Check it, then retry.";
pub const NO_RESPONSE: &str = "Spotify didn't respond. Wait a moment, then retry.";
pub const UNREACHABLE: &str = "Couldn't reach Spotify. Check the internet connection, then retry.";
pub const UNAVAILABLE: &str = "This Spotify control isn't available now.";
pub const OPEN: &str = "Couldn't open Spotify. Check the default browser, then retry.";
pub const BUSY: &str = "Spotify is still finishing the last action. Wait a moment, then retry.";
pub const DISABLED: &str = "Turn on Spotify in Plugins, then retry.";
pub const PLAYLIST: &str = "Paste a Spotify playlist link or URI.";
pub const SAVED: &str = "Added to Liked Songs";
pub const REMOVED: &str = "Removed from Liked Songs";

/// "Spotify received too many requests. Retry in {time}."
pub fn rate_limited(wait: Duration) -> String {
    format!(
        "Spotify received too many requests. Retry in {}.",
        duration(wait)
    )
}

/// "This Spotify developer account reached its request limit. Retry in {time}." when a wait is
/// known, otherwise [`QUOTA`].
pub fn quota_exceeded(wait: Option<Duration>) -> String {
    match wait {
        Some(wait) => format!(
            "This Spotify developer account reached its request limit. Retry in {}.",
            duration(wait)
        ),
        None => QUOTA.into(),
    }
}

/// "1 second", "30 seconds", "2 minutes".
pub fn duration(wait: Duration) -> String {
    let secs = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
    if secs < 60 {
        let secs = secs.max(1);
        format!("{secs} second{}", if secs == 1 { "" } else { "s" })
    } else {
        let minutes = secs.div_ceil(60);
        format!("{minutes} minute{}", if minutes == 1 { "" } else { "s" })
    }
}

/// The sentence a failed request shows. Rate limits carry their own wait.
pub fn error(error: SpotifyError) -> String {
    match error {
        SpotifyError::Unauthorized | SpotifyError::Reconnect | SpotifyError::InvalidGrant => {
            RECONNECT.into()
        }
        SpotifyError::InsufficientScope => SCOPE.into(),
        SpotifyError::AccessRefused => ACCESS.into(),
        SpotifyError::PremiumRequired => PREMIUM.into(),
        SpotifyError::RateLimited { retry_after } => {
            rate_limited(retry_after.unwrap_or(super::RATE_LIMIT_DEFAULT))
        }
        SpotifyError::QuotaExceeded { retry_after } => quota_exceeded(retry_after),
        SpotifyError::NoActiveTarget => NO_TARGET.into(),
        SpotifyError::Idle => IDLE.into(),
        SpotifyError::Transport | SpotifyError::InvalidResponse => UNREACHABLE.into(),
        SpotifyError::NoResponse => NO_RESPONSE.into(),
        SpotifyError::InvalidClientId => CLIENT_ID.into(),
        SpotifyError::Credentials => CREDENTIALS.into(),
        SpotifyError::Storage => STORAGE.into(),
        SpotifyError::SettingsUnreadable => SETTINGS_UNREADABLE.into(),
        SpotifyError::SignIn | SpotifyError::Cancelled => SIGN_IN.into(),
        SpotifyError::SignInTimeout => TIMEOUT.into(),
        SpotifyError::Browser => BROWSER.into(),
        SpotifyError::Denied => DENIED.into(),
        SpotifyError::Stale => STALE.into(),
        SpotifyError::InvalidPlaylist => PLAYLIST.into(),
        SpotifyError::Disabled => DISABLED.into(),
        SpotifyError::Busy => BUSY.into(),
        SpotifyError::Unavailable => UNAVAILABLE.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_read_in_whole_units() {
        assert_eq!(duration(Duration::from_millis(400)), "1 second");
        assert_eq!(duration(Duration::from_secs(30)), "30 seconds");
        assert_eq!(duration(Duration::from_secs(61)), "2 minutes");
        assert_eq!(
            rate_limited(Duration::from_secs(60)),
            "Spotify received too many requests. Retry in 1 minute."
        );
    }
}
