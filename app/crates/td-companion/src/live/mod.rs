//! Live values for Live tiles. The Companion reads the Integration streams that connected Devices' Layouts bind and
//! sends each Device what changed over the link, never through the API ([ADR 0004](../../../../../docs/adr/0004-firmware-draws-live-tiles.md)).

mod covers;
mod router;

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::Duration;

use parking_lot::{Condvar, Mutex};
use td_core::{Layout, layout::Page, live::LiveValue};
use td_host::integrations::{
    Delivery, LiveSample,
    spotify::{
        self,
        source::{Demand, SpotifySource, Surface, VisiblePage, device_eligibility, tile_demand},
    },
};

pub use router::{Binding, LiveCaps, Report, Router, StreamKey, bindings, stream_source};

use crate::clock::Clock;
use crate::devices::{DeviceManager, LinkState};
use crate::integrations::{Controls, Service};
use crate::layouts::LayoutAuthority;
use crate::link::Links;
use covers::CoverCache;
use router::{CoverJob, Prepared};

/// How often the router looks for new samples when nothing wakes it. A polled sample reaches its Devices within one
/// round.
const ROUND: Duration = Duration::from_millis(250);
/// How long a round waits for a Device whose link is busy, such as with a Layout push, before it tries next round.
const LINK_WAIT: Duration = Duration::from_millis(50);

struct Shared {
    stopped: std::sync::atomic::AtomicBool,
    /// The Companion's clock, so a test can move the live rounds past a value's TTL.
    clock: Clock,
    authority: LayoutAuthority,
    wake: Mutex<bool>,
    woken: Condvar,
    router: Mutex<Router>,
    /// The newest polled samples, kept for rounds when the Integrations are busy.
    samples: Mutex<HashMap<StreamKey, LiveSample>>,
    covers: Mutex<Prepared>,
    /// Requests each Device accepted per Integration, for the Integration's delivery status.
    sent: Mutex<HashMap<(String, String), u64>>,
    hidden: Mutex<Option<tokio::sync::watch::Receiver<bool>>>,
    #[cfg(any(test, feature = "test-hooks"))]
    injected: Mutex<HashMap<StreamKey, LiveSample>>,
    #[cfg(any(test, feature = "test-hooks"))]
    rounds: std::sync::atomic::AtomicU64,
}

impl Shared {
    fn new(authority: LayoutAuthority, clock: Clock) -> Self {
        Self {
            stopped: Default::default(),
            clock,
            authority,
            wake: Mutex::default(),
            woken: Condvar::new(),
            router: Mutex::default(),
            samples: Mutex::default(),
            covers: Mutex::default(),
            sent: Mutex::default(),
            hidden: Mutex::default(),
            #[cfg(any(test, feature = "test-hooks"))]
            injected: Mutex::default(),
            #[cfg(any(test, feature = "test-hooks"))]
            rounds: Default::default(),
        }
    }
    fn wake(&self) {
        *self.wake.lock() = true;
        self.woken.notify_one();
    }
}

#[derive(Clone)]
pub struct Live(Arc<Shared>);

impl Live {
    pub(crate) fn wake(&self) {
        self.0.wake();
    }

    /// Tracks whether the Virtual Device is hidden so Spotify drops its Page demand while hidden.
    pub(crate) fn observe_hidden(&self, hidden: tokio::sync::watch::Receiver<bool>) {
        *self.0.hidden.lock() = Some(hidden);
        self.0.wake();
    }

    pub(crate) fn stop(&self) {
        self.0
            .stopped
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.0.wake();
    }

    pub(crate) fn cover_assets(&self, device: &str) -> BTreeSet<String> {
        self.0.router.lock().cover_assets(device)
    }

    pub(crate) fn forget_cover(&self, device: &str, id: &str) {
        self.0.router.lock().forget_cover(device, id);
    }

    pub(crate) fn start(
        devices: DeviceManager,
        links: Links,
        integrations: Service,
        authority: LayoutAuthority,
        clock: Clock,
    ) -> Live {
        let live = Live(Arc::new(Shared::new(authority, clock)));
        let shared = Arc::downgrade(&live.0);
        live.0.authority.on_change(Arc::new(move || {
            if let Some(shared) = shared.upgrade() {
                shared.wake();
            }
        }));
        live.0
            .router
            .lock()
            .set_controls(integrations.controls.clone());
        for control in integrations.controls.values() {
            let shared = Arc::downgrade(&live.0);
            control.subscribe(Arc::new(move || {
                if let Some(shared) = shared.upgrade() {
                    shared.wake();
                }
            }));
        }
        let (jobs, queue) = sync_channel(1);
        let shared = Arc::downgrade(&live.0);
        let controls = integrations.controls.clone();
        thread::spawn(move || make_covers(shared, controls, queue));
        let shared = Arc::downgrade(&live.0);
        thread::spawn(move || run(shared, devices, links, integrations, jobs));
        live
    }

    /// Adds a sample as if an Integration reported it, for tests without real Integration values.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn inject(&self, key: StreamKey, sample: LiveSample) {
        self.0.injected.lock().insert(key, sample);
        self.0.wake();
    }

    /// How many live rounds have finished.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn rounds(&self) -> u64 {
        self.0.rounds.load(std::sync::atomic::Ordering::SeqCst)
    }
}

fn run(
    shared: Weak<Shared>,
    devices: DeviceManager,
    links: Links,
    integrations: Service,
    jobs: SyncSender<Vec<CoverJob>>,
) {
    loop {
        let Some(shared) = shared.upgrade() else {
            break;
        };
        if shared.stopped.load(std::sync::atomic::Ordering::SeqCst) {
            break;
        }
        {
            let mut wake = shared.wake.lock();
            if !*wake {
                shared.woken.wait_for(&mut wake, ROUND);
            }
            *wake = false;
        }
        let covers = round(&shared, &devices, &links, &integrations);
        #[cfg(any(test, feature = "test-hooks"))]
        shared
            .rounds
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let _ = jobs.try_send(covers);
    }
}

fn round(
    shared: &Shared,
    devices: &DeviceManager,
    links: &Links,
    integrations: &Service,
) -> Vec<CoverJob> {
    let (generation, changed) = shared.authority.begin_round();
    let connected: Vec<(String, u64, LiveCaps)> = devices
        .summaries()
        .into_iter()
        .filter_map(|device| match device.link {
            LinkState::Connected {
                since_ms,
                protocol: 2,
                ..
            } => {
                let surface = crate::devices::spotify_surface(Some(&device));
                let caps = LiveCaps::for_device(
                    device.capabilities.as_ref()?,
                    crate::devices::virtual_orientation(&device),
                    surface,
                )?;
                Some((device.id.as_str().to_owned(), since_ms, caps))
            }
            _ => None,
        })
        .collect();
    let covers = shared.covers.lock().clone();
    let wanted = {
        let mut router = shared.router.lock();
        router.set_covers(covers);
        let summaries = integrations.summaries();
        router.set_units(
            summaries
                .iter()
                .flat_map(|summary| {
                    summary.streams.iter().filter_map(|stream| {
                        let unit = stream.unit.clone()?;
                        Some(((summary.id.clone(), stream.id.clone()), unit))
                    })
                })
                .collect(),
        );
        router.set_off(
            summaries
                .into_iter()
                .filter(|summary| !summary.enabled)
                .map(|summary| summary.id)
                .collect(),
        );
        router.retain(&connected.iter().map(|(id, ..)| id.clone()).collect());
        for device in changed {
            router.layout_changed(&device);
        }
        router.wanted()
    };
    if let Some(read) = integrations.live(&wanted) {
        *shared.samples.lock() = read;
    }
    let mut samples = shared.samples.lock().clone();
    samples.extend(integrations.control_live(&wanted));
    #[cfg(any(test, feature = "test-hooks"))]
    samples.extend(shared.injected.lock().clone());
    for (device, session, caps) in &connected {
        let delivered = links.within(device, LINK_WAIT, |link| {
            shared.router.lock().deliver(
                device,
                *session,
                link,
                *caps,
                &samples,
                shared.clock.now(),
            )
        });
        if let Some(Ok(report)) = delivered {
            record(shared, integrations, device, report);
        }
    }
    let (jobs, shown, layouts) = {
        let router = shared.router.lock();
        (
            router.cover_jobs(&samples),
            router.shown(),
            router.layouts(),
        )
    };
    if let Some(spotify) = integrations.spotify() {
        let virtual_hidden = shared.hidden.lock().as_ref().is_some_and(|rx| *rx.borrow());
        let surfaces: Vec<(String, u64, Surface)> = connected
            .iter()
            .map(|(id, session, caps)| (id.clone(), *session, caps.surface))
            .collect();
        let reported_pages = devices.reported_pages();
        let pages = spotify_visible_pages(&surfaces, &shown, &reported_pages, virtual_hidden);
        spotify.set_demand(Demand {
            pages,
            plugin_preview: false,
            queue_preview: false,
        });
    }
    let failed = connected
        .iter()
        .filter(|(id, session, ..)| shared.router.lock().read_failed(id, *session))
        .map(|(id, session, ..)| (id.clone(), *session))
        .collect();
    shared.authority.publish(generation, shown, layouts, failed);
    jobs
}

/// Drops Spotify samples for Devices that are not eligible for Spotify delivery.
pub(crate) fn samples_for_surface<'a>(
    samples: &'a HashMap<StreamKey, LiveSample>,
    surface: Surface,
) -> Cow<'a, HashMap<StreamKey, LiveSample>> {
    if device_eligibility(surface).is_ok() {
        return Cow::Borrowed(samples);
    }
    Cow::Owned(
        samples
            .iter()
            .filter(|(key, _)| key.integration != spotify::ID)
            .map(|(key, sample)| (key.clone(), sample.clone()))
            .collect(),
    )
}

/// Builds Spotify Page demand from each connected Device's active Layout and reported visible Page.
/// A hidden Virtual Device, an unmatched Page or a Page without Spotify Tiles produces no demand.
pub(crate) fn spotify_visible_pages(
    connected: &[(String, u64, Surface)],
    shown: &HashMap<String, (u64, Arc<Layout>)>,
    reported_pages: &HashMap<String, String>,
    virtual_hidden: bool,
) -> Vec<VisiblePage> {
    let mut pages = Vec::new();
    for (device_id, session, surface) in connected {
        if *surface == Surface::VirtualDevice && virtual_hidden {
            continue;
        }
        let Some((shown_session, layout)) = shown.get(device_id) else {
            continue;
        };
        if shown_session != session {
            continue;
        }
        let Some(page_id) = reported_pages.get(device_id) else {
            continue;
        };
        let Some(Page::Grid { tiles, .. }) = layout.pages.iter().find(|page| page.id() == page_id)
        else {
            continue;
        };
        let (mut now_playing, mut up_next) = (false, false);
        for tile in tiles {
            if let Some((np, un)) = tile_demand(tile) {
                now_playing |= np;
                up_next |= un;
            }
        }
        if now_playing || up_next {
            pages.push(VisiblePage {
                device_id: device_id.clone(),
                session: *session,
                page_id: page_id.clone(),
                surface: *surface,
                now_playing,
                up_next,
            });
        }
    }
    pages
}

fn make_covers(shared: Weak<Shared>, controls: Controls, queue: Receiver<Vec<CoverJob>>) {
    let mut cache = CoverCache::default();
    while let Ok(jobs) = queue.recv() {
        let mut made = Prepared::new();
        for job in jobs {
            let Some(control) = controls.get(&job.source.integration) else {
                continue;
            };
            let LiveValue::Image(Some(source)) = &job.sample.value else {
                continue;
            };
            let still_reported = || control.live().contains(&job.sample);
            let cover = match cache.get(source, job.side) {
                Some(cover) => cover.ok(),
                None if !still_reported() => continue,
                None => control
                    .picture(source)
                    .and_then(|bytes| cache.prepare(source, &bytes, job.side).ok()),
            };
            if still_reported() {
                made.insert((job.source, job.sample.sample, job.side), cover);
            }
        }
        let Some(shared) = shared.upgrade() else {
            break;
        };
        if shared.stopped.load(std::sync::atomic::Ordering::SeqCst) {
            break;
        }
        let mut covers = shared.covers.lock();
        if *covers != made {
            *covers = made;
            drop(covers);
            shared.wake();
        }
    }
}

fn record(shared: &Shared, integrations: &Service, device: &str, report: Report) {
    let touched: BTreeSet<&String> = report.sent.keys().chain(report.errors.keys()).collect();
    for integration in touched {
        let sent = {
            let mut totals = shared.sent.lock();
            let total = totals
                .entry((integration.clone(), device.to_owned()))
                .or_default();
            *total += report.sent.get(integration).copied().unwrap_or(0);
            *total
        };
        integrations.delivered(
            integration,
            Delivery {
                device: device.to_owned(),
                sent,
                error: report.errors.get(integration).cloned(),
            },
        );
    }
}

#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod tests;
