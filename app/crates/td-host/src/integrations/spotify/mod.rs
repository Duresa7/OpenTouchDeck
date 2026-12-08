//! Rust contracts for the Spotify Plugin. See docs/spotify-interfaces.md.

pub mod api;
pub mod model;
pub mod oauth;
pub mod source;
pub mod tokens;

pub use model::{
    ConnectionPhase, SpotifyAction, SpotifyError, SpotifyPageIntent, SpotifyPageModel,
};

pub const ID: &str = "spotify";
pub const PRIVACY_URL: &str = "https://github.com/Duresa7/OpenTouchDeck/blob/main/docs/PRIVACY.md";
pub const DASHBOARD_URL: &str = "https://developer.spotify.com/dashboard";
