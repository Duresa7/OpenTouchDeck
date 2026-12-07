//! Registry descriptor and source contract for the Companion's Spotify worker.

use super::{
    ID,
    model::{SpotifyError, SpotifyPageIntent, SpotifyPageModel, UnavailableReason},
};
use crate::{
    integrations::{
        ConfigField, Delivery, Environment, Error, Integration, IntegrationStatus,
        IntegrationSummary, IntegrationView, Registration,
    },
    sources::Reading,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use td_core::layout::{Action, Tile};

/// One switch for physical Device delivery and controls. Enable only after the
/// Spotify Terms decision and an attributed renderer for those Devices.
pub const ALLOW_PHYSICAL_SPOTIFY_DEVICES: bool = false;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Pc,
    VirtualDevice,
    PhysicalDevice,
}

pub fn device_eligibility(surface: Surface) -> Result<(), UnavailableReason> {
    if matches!(surface, Surface::PhysicalDevice) && !ALLOW_PHYSICAL_SPOTIFY_DEVICES {
        Err(UnavailableReason::PhysicalDevice)
    } else {
        Ok(())
    }
}

/// The Tile panel and Device push path use the same typed reason.
pub fn tile_eligibility(tile: &Tile, surface: Surface) -> Result<(), UnavailableReason> {
    if matches!(&tile.action, Action::Widget { source, .. } if source == ID) {
        device_eligibility(surface)
    } else {
        Ok(())
    }
}

/// Session-scoped Page report matched to the Layout the Device currently shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisiblePage {
    pub device_id: String,
    pub session: u64,
    pub page_id: String,
    pub surface: Surface,
    pub now_playing: bool,
    pub up_next: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Demand {
    pub pages: Vec<VisiblePage>,
    pub plugin_preview: bool,
    pub queue_preview: bool,
}

impl Demand {
    pub fn needs_playback(&self) -> bool {
        self.plugin_preview
            || self.pages.iter().any(|page| {
                (page.now_playing || page.up_next) && device_eligibility(page.surface).is_ok()
            })
    }

    pub fn needs_queue(&self) -> bool {
        (self.plugin_preview && self.queue_preview)
            || self
                .pages
                .iter()
                .any(|page| page.up_next && device_eligibility(page.surface).is_ok())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpotifySettings {
    pub enabled: bool,
    pub client_id: String,
    pub playlists: Vec<super::model::PlaylistShortcut>,
}

/// The existing Companion Integration session owns publication and calls these methods.
/// Browser consent, polling and playback actions run outside the registry and UI locks.
pub trait SpotifySource: Send + Sync {
    fn set_demand(&self, demand: Demand);
    fn page(&self) -> SpotifyPageModel;
    fn dispatch(&self, intent: SpotifyPageIntent) -> Result<(), SpotifyError>;
}

/// Replaced by the source implementation when authorization and polling are wired.
struct SpotifyRegistration;

impl Integration for SpotifyRegistration {
    fn summary(&self) -> IntegrationSummary {
        IntegrationSummary {
            revision: 0,
            id: ID.into(),
            name: "Spotify".into(),
            icon: ID.into(),
            enabled: false,
            status: IntegrationStatus {
                state: "off".into(),
                message: None,
                delivery: Vec::new(),
            },
            config_schema: vec![
                ConfigField {
                    name: "enabled".into(),
                    kind: "boolean".into(),
                    secret: false,
                },
                ConfigField {
                    name: "client_id".into(),
                    kind: "string".into(),
                    secret: false,
                },
            ],
            streams: Vec::new(),
            actions: Vec::new(),
            presets: Vec::new(),
        }
    }

    fn view(&self) -> Result<IntegrationView, Error> {
        Ok(IntegrationView {
            detail: None,
            summary: self.summary(),
            config: json!({"enabled": false, "client_id": ""}),
            secrets: Default::default(),
        })
    }

    fn configure(&mut self, config: Value) -> Result<IntegrationView, Error> {
        if config != self.view()?.config {
            return Err(Error::ConfigInvalid);
        }
        self.view()
    }

    fn secret_put(&mut self, _: &str, _: &str) -> Result<(), Error> {
        Err(Error::ConfigInvalid)
    }

    fn secret_delete(&mut self, _: &str) -> Result<(), Error> {
        Err(Error::ConfigInvalid)
    }

    fn refresh(&mut self) {}
    fn tick(&mut self) {}
    fn readings(&self) -> Vec<Reading> {
        Vec::new()
    }
    fn delivered(&mut self, _: Delivery) {}
}

fn create(_: &Environment) -> Result<Box<dyn Integration>, Error> {
    Ok(Box::new(SpotifyRegistration))
}

inventory::submit! { Registration(create) }
