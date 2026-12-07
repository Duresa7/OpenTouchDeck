use super::*;
use crate::live::fake::FakeControl;
use crate::photos::encode::tests::noise_png;
use std::collections::BTreeMap;

#[test]
fn the_cover_thread_makes_only_covers_for_current_samples_then_wakes_a_round() {
    let shared = Arc::new(Shared::new(test_authority(), Clock::default()));
    let fake = Arc::new(FakeControl::default());
    fake.add_picture("sha256:old", noise_png(100, 100, 1));
    fake.add_picture("sha256:new", noise_png(100, 100, 2));
    fake.publish(&[("cover", LiveValue::Image(Some("sha256:old".into())))]);
    let old = fake.samples().remove(0);
    fake.publish(&[("cover", LiveValue::Image(Some("sha256:new".into())))]);
    let new = fake.samples().remove(0);
    let source = StreamKey {
        integration: "media".into(),
        account: String::new(),
        stream: "cover".into(),
    };
    let job = |sample: &LiveSample| CoverJob {
        source: source.clone(),
        sample: sample.clone(),
        side: 64,
    };
    let controls: Controls = Arc::new(BTreeMap::from([(
        "media".to_owned(),
        fake.clone() as Arc<dyn td_host::integrations::Control>,
    )]));
    let (jobs, queue) = sync_channel(1);
    jobs.send(vec![job(&old), job(&new)]).unwrap();
    drop(jobs);
    make_covers(Arc::downgrade(&shared), controls, queue);
    let covers = shared.covers.lock().clone();
    assert_eq!(covers.len(), 1);
    let made = covers[&(source, new.sample, 64)].as_ref().unwrap();
    assert_eq!(image::load_from_memory(&made.bytes).unwrap().width(), 64);
    assert!(*shared.wake.lock());
}

#[test]
fn review_corrupt_picture_is_requested_once_across_rounds() {
    let shared = Arc::new(Shared::new(test_authority(), Clock::default()));
    let fake = Arc::new(FakeControl::default());
    fake.add_picture("bad", b"broken".to_vec());
    fake.publish(&[("cover", LiveValue::Image(Some("bad".into())))]);
    let job = CoverJob {
        source: StreamKey {
            integration: "media".into(),
            account: String::new(),
            stream: "cover".into(),
        },
        sample: fake.samples().remove(0),
        side: 64,
    };
    let controls: Controls = Arc::new(BTreeMap::from([(
        "media".into(),
        fake.clone() as Arc<dyn td_host::integrations::Control>,
    )]));
    let (jobs, queue) = sync_channel(20);
    for _ in 0..20 {
        jobs.send(vec![job.clone()]).unwrap();
    }
    drop(jobs);
    make_covers(Arc::downgrade(&shared), controls, queue);
    assert_eq!(*fake.picture_calls.lock(), 1);
}

fn test_authority() -> LayoutAuthority {
    LayoutAuthority::new(
        crate::store::LayoutStore::new(tempfile::tempdir().unwrap().path().to_owned()),
        Arc::new(|_| false),
        DeviceManager::new(crate::api::Events::default()),
    )
}

#[test]
fn spotify_visible_pages_tracks_visible_tiles_and_hides_virtual_device() {
    let layout: Arc<Layout> = Arc::new(
        serde_json::from_value(serde_json::json!({
            "schema": 2,
            "name": "Spotify",
            "orientation": "landscape",
            "fullScreen": false,
            "pages": [
                {
                    "kind": "grid", "id": "p_now", "title": "Now", "rows": 2, "cols": 2,
                    "tiles": [{
                        "id": "t1", "label": "Spotify", "row": 0, "col": 0, "rowSpan": 1, "colSpan": 2,
                        "icon": null, "render": "now-playing",
                        "streams": {"title": "text", "artist": "text", "cover": "image", "state": "number"},
                        "action": {"type": "widget", "source": "spotify", "account": "", "field": "title"}
                    }]
                },
                {
                    "kind": "grid", "id": "p_next", "title": "Next", "rows": 2, "cols": 2,
                    "tiles": [{
                        "id": "t2", "label": "Up next", "row": 0, "col": 0, "rowSpan": 1, "colSpan": 1,
                        "icon": null,
                        "action": {"type": "widget", "source": "spotify", "account": "", "field": "up_next"}
                    }]
                },
                {
                    "kind": "grid", "id": "p_other", "title": "Other", "rows": 2, "cols": 2,
                    "tiles": [{
                        "id": "t3", "label": "Media", "row": 0, "col": 0, "rowSpan": 1, "colSpan": 1,
                        "icon": null, "render": "now-playing",
                        "streams": {"title": "text", "artist": "text", "cover": "image", "state": "number"},
                        "action": {"type": "widget", "source": "media", "account": "", "field": "title"}
                    }]
                }
            ]
        }))
        .unwrap(),
    );
    let shown = HashMap::from([
        ("virt0001".to_owned(), (10u64, layout.clone())),
        ("phys0001".to_owned(), (20u64, layout.clone())),
    ]);
    let connected = vec![
        ("virt0001".to_owned(), 10u64, Surface::VirtualDevice),
        ("phys0001".to_owned(), 20u64, Surface::PhysicalDevice),
    ];

    // Visible Now playing page on Virtual Device creates playback demand; Physical Device does not.
    let reported = HashMap::from([
        ("virt0001".to_owned(), "p_now".to_owned()),
        ("phys0001".to_owned(), "p_now".to_owned()),
    ]);
    let pages = spotify_visible_pages(&connected, &shown, &reported, false);
    assert_eq!(pages.len(), 2);
    assert!(pages[0].now_playing && !pages[0].up_next);
    let demand = Demand {
        pages,
        plugin_preview: false,
        queue_preview: false,
    };
    assert!(demand.needs_playback());
    assert!(!demand.needs_queue());

    // Hiding the Virtual Device drops its Page demand; only the physical entry remains (zero demand).
    let hidden_pages = spotify_visible_pages(&connected, &shown, &reported, true);
    assert_eq!(hidden_pages.len(), 1);
    assert_eq!(hidden_pages[0].device_id, "phys0001");
    let hidden_demand = Demand {
        pages: hidden_pages,
        plugin_preview: false,
        queue_preview: false,
    };
    assert!(!hidden_demand.needs_playback());
    assert!(!hidden_demand.needs_queue());

    // Switching to the Up next page asks for queue as well as playback.
    let reported_next = HashMap::from([("virt0001".to_owned(), "p_next".to_owned())]);
    let next_pages = spotify_visible_pages(&connected, &shown, &reported_next, false);
    assert_eq!(next_pages.len(), 1);
    assert!(!next_pages[0].now_playing && next_pages[0].up_next);
    let next_demand = Demand {
        pages: next_pages,
        plugin_preview: false,
        queue_preview: false,
    };
    assert!(next_demand.needs_playback());
    assert!(next_demand.needs_queue());

    // Switching to a page with no Spotify tiles, a missing page or a stale session produces no demand.
    for (reported, session) in [
        (
            HashMap::from([("virt0001".to_owned(), "p_other".to_owned())]),
            10,
        ),
        (
            HashMap::from([("virt0001".to_owned(), "gone".to_owned())]),
            10,
        ),
        (HashMap::new(), 10),
        (
            HashMap::from([("virt0001".to_owned(), "p_now".to_owned())]),
            99,
        ),
    ] {
        let pages = spotify_visible_pages(
            &[("virt0001".to_owned(), session, Surface::VirtualDevice)],
            &shown,
            &reported,
            false,
        );
        assert!(pages.is_empty(), "{reported:?} session={session}");
    }
}

#[test]
fn spotify_samples_are_dropped_for_physical_devices_and_kept_for_virtual() {
    let spotify_key = StreamKey {
        integration: spotify::ID.into(),
        account: String::new(),
        stream: "title".into(),
    };
    let media_key = StreamKey {
        integration: "media".into(),
        account: String::new(),
        stream: "title".into(),
    };
    let sample = |stream: &str, text: &str| LiveSample {
        account: String::new(),
        stream: stream.into(),
        sample: 1,
        ttl_ms: 60_000,
        value: LiveValue::Text(text.into()),
    };
    let samples = HashMap::from([
        (spotify_key.clone(), sample("title", "Spotify Track")),
        (media_key.clone(), sample("title", "Local Track")),
    ]);

    let physical = samples_for_surface(&samples, Surface::PhysicalDevice);
    assert!(!physical.contains_key(&spotify_key));
    assert!(physical.contains_key(&media_key));

    let virtual_dev = samples_for_surface(&samples, Surface::VirtualDevice);
    assert!(virtual_dev.contains_key(&spotify_key));
    assert!(virtual_dev.contains_key(&media_key));
}

#[test]
fn spotify_tile_numbers_never_reach_a_physical_device() {
    let streams = [
        "shuffle", "repeat", "volume", "progress", "duration", "liked",
    ];
    let samples: HashMap<StreamKey, LiveSample> = streams
        .into_iter()
        .map(|stream| {
            let key = StreamKey {
                integration: spotify::ID.into(),
                account: String::new(),
                stream: stream.into(),
            };
            let sample = LiveSample {
                account: String::new(),
                stream: stream.into(),
                sample: 1,
                ttl_ms: 60_000,
                value: LiveValue::Number(1.0),
            };
            (key, sample)
        })
        .collect();
    let physical = samples_for_surface(&samples, Surface::PhysicalDevice);
    assert!(physical.is_empty());
    let virtual_dev = samples_for_surface(&samples, Surface::VirtualDevice);
    assert_eq!(virtual_dev.len(), streams.len());
}
