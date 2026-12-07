#[cfg(test)]
mod delivery_tests {
    use crate::integrations::*;

    fn sent(service: &Service) -> Vec<(String, u64)> {
        let list = service.list().unwrap();
        let this_pc = list.into_iter().find(|i| i.id == "this_pc").unwrap();
        this_pc
            .status
            .delivery
            .into_iter()
            .map(|d| (d.device, d.sent))
            .collect()
    }

    #[test]
    fn a_delivery_reported_while_the_integrations_are_busy_still_shows() {
        let events = Events::default();
        let service = Service::new(true, events.clone());
        let mut changes = events.subscribe();
        let busy = service.registry.lock().unwrap();
        for sent in 3..=4 {
            service.delivered(
                "this_pc",
                Delivery {
                    device: "mock0001".into(),
                    sent,
                    error: None,
                },
            );
        }
        drop(busy);

        // Even an unsuccessful user write reconciles delivery, refreshes the cache
        // and publishes the change before returning its error.
        assert!(service.secret_put("this_pc", "missing", "value").is_err());
        let cached = service
            .summaries()
            .into_iter()
            .find(|s| s.id == "this_pc")
            .unwrap();
        assert_eq!(cached.status.delivery[0].sent, 4);
        let mut published = false;
        while let Ok(crate::events::Change::IntegrationStatus(event)) = changes.try_recv() {
            if event.0.id == "this_pc" {
                assert_eq!(event.0.status.delivery[0].sent, 4);
                published = true;
            }
        }
        assert!(published);
        assert_eq!(sent(&service), [("mock0001".to_owned(), 4)]);
    }
}

#[cfg(test)]
mod publish_tests {
    use crate::events::Change;
    use crate::integrations::*;

    fn stop_poller(service: &Service) {
        service.stop();
        if let Some(handle) = service.runtime.handle.lock().unwrap().take() {
            handle.thread().unpark();
            handle.join().unwrap();
        }
    }

    #[test]
    fn changing_one_integration_publishes_no_unchanged_integration() {
        let events = Events::default();
        let service = Service::new(true, events.clone());
        stop_poller(&service);
        let mut changes = events.subscribe();
        let enabled = service.enabled("media");

        service.set_enabled("media", !enabled).unwrap();

        let mut published = Vec::new();
        while let Ok(Change::IntegrationStatus(event)) = changes.try_recv() {
            published.push(event.0.id);
        }
        assert!(published.iter().any(|id| id == "media"));
        assert!(!published.iter().any(|id| id == "custom"));
    }

    #[test]
    fn service_exposes_the_spotify_source_handle() {
        let events = Events::default();
        let service = Service::new(true, events);
        stop_poller(&service);
        let spotify = service.spotify().expect("Spotify is registered");
        assert!(!spotify.engine().settings().enabled);
        service.set_enabled("spotify", true).unwrap();
        assert!(spotify.engine().settings().enabled);
    }
}

#[cfg(test)]
mod control_tests {
    use crate::devices::{Config, DeviceManager, LinkState};
    use crate::integrations::*;
    use crate::link::Links;
    use crate::live::Live;
    use crate::live::fake::FakeControl;
    use std::time::{Duration, Instant};
    use td_core::live::LiveValue;

    struct Running {
        service: Service,
        fake: Arc<FakeControl>,
        deck: td_link::MockDeck,
        devices: DeviceManager,
        live: Option<Live>,
    }

    impl Drop for Running {
        fn drop(&mut self) {
            self.live.take();
            self.devices.stop();
        }
    }

    fn wait(what: &str, within: Duration, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + within;
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn running(integration: &str, layout: serde_json::Value) -> Running {
        let events = Events::default();
        let devices = DeviceManager::new(events.clone());
        let config = Config::mock(None);
        let ports = config.mock.as_ref().unwrap().0.clone();
        ports.plug_media_device("mock0001");
        let deck = ports.deck("mock0001").unwrap();
        devices.start(config);
        wait("the Device connects", Duration::from_secs(5), || {
            devices
                .summaries()
                .iter()
                .any(|d| matches!(d.link, LinkState::Connected { .. }))
        });
        let links = Links::new(devices.clone());
        let layout = td_core::Layout::parse(&serde_json::to_vec(&layout).unwrap()).unwrap();
        links
            .with("mock0001", |s| {
                td_link::xfer::put_layout(s, layout.orientation, &layout)
            })
            .unwrap()
            .unwrap();
        let mut service = Service::new(true, events);
        let fake = Arc::new(FakeControl::default());
        service.controls = Arc::new(BTreeMap::from([(
            integration.to_owned(),
            fake.clone() as Arc<dyn Control>,
        )]));
        let data = tempfile::tempdir().unwrap();
        let authority = crate::layouts::LayoutAuthority::new(
            crate::store::LayoutStore::new(data.path().to_owned()),
            Arc::new(|_| false),
            devices.clone(),
        );
        let live = Live::start(
            devices.clone(),
            links,
            service.clone(),
            authority,
            crate::clock::Clock::default(),
        );
        Running {
            service,
            fake,
            deck,
            devices,
            live: Some(live),
        }
    }

    fn graph() -> serde_json::Value {
        let mut layout: serde_json::Value =
            serde_json::from_slice(include_bytes!("../../../../../schema/examples/graph.json"))
                .unwrap();
        layout["pages"][0]["tiles"][0]["action"] =
            serde_json::json!({"type":"widget","source":"test","account":"","field":"level"});
        layout
    }

    fn shown(deck: &td_link::MockDeck) -> Option<serde_json::Value> {
        deck.live_sets().last().map(|set| set["value"].clone())
    }

    #[test]
    fn only_a_stream_its_integration_lists_as_settable_takes_input() {
        let service = Service::new(true, Events::default());
        let key = |integration: &str, stream: &str| StreamKey {
            integration: integration.into(),
            account: String::new(),
            stream: stream.into(),
        };
        let busy = service.registry.lock().unwrap();
        let mut summaries = service.summaries.lock().unwrap();
        let mut volume = summaries[0].clone();
        volume.id = "volume".into();
        volume.streams = vec![
            td_host::integrations::DataStream {
                id: "level".into(),
                kind: "number".into(),
                unit: None,
                settable: true,
            },
            td_host::integrations::DataStream {
                id: "muted".into(),
                kind: "number".into(),
                unit: None,
                settable: false,
            },
        ];
        summaries.push(volume);
        drop(summaries);
        assert!(service.settable(&key("volume", "level")));
        assert!(!service.settable(&key("volume", "muted")));
        assert!(!service.settable(&key("volume", "other")));
        assert!(!service.settable(&key("media", "level")));
        assert!(!service.settable(&key("this_pc", "cpu")));
        drop(busy);
    }

    #[test]
    fn control_samples_are_read_while_the_registry_is_busy() {
        let mut service = Service::new(true, Events::default());
        let fake = Arc::new(FakeControl::default());
        service.controls = Arc::new(BTreeMap::from([(
            "test".to_owned(),
            fake.clone() as Arc<dyn Control>,
        )]));
        let key = StreamKey {
            integration: "test".into(),
            account: String::new(),
            stream: "level".into(),
        };
        let busy = service.registry.lock().unwrap();
        fake.number(0.4);
        assert_eq!(service.live(&BTreeSet::from([key.clone()])), None);
        assert_eq!(
            service.control_live(&BTreeSet::from([key.clone()]))[&key].value,
            LiveValue::Number(0.4)
        );
        drop(busy);
    }

    #[test]
    fn a_woken_sample_reaches_the_device_before_the_poll_releases_the_registry() {
        let run = running("test", graph());
        run.fake.number(0.1);
        wait("the first value arrives", Duration::from_secs(5), || {
            shown(&run.deck) == Some(serde_json::json!(0.1))
        });
        let registry = run.service.registry.lock().unwrap();
        for value in [0.7, 0.3, 0.9] {
            run.fake.number(value);
            wait(
                "the woken value arrives while the registry is held",
                Duration::from_secs(5),
                || shown(&run.deck) == Some(serde_json::json!(value)),
            );
        }
        drop(registry);
    }

    #[test]
    fn a_track_reaches_the_device_with_its_cover_made_off_the_link() {
        let run = running(
            "media",
            serde_json::json!({
                "schema": 2, "name": "Media", "orientation": "landscape",
                "pages": [{"kind": "grid", "id": "main", "title": "Media", "rows": 1, "cols": 1, "tiles": [{
                    "id": "player", "icon": null, "label": "Player", "row": 0, "col": 0, "rowSpan": 1,
                    "colSpan": 1, "render": "now-playing",
                    "streams": {"title": "text", "artist": "text", "cover": "image", "state": "number"},
                    "action": {"type": "widget", "source": "media", "account": "", "field": "title"}
                }]}]
            }),
        );
        run.fake.add_picture(
            "sha256:art",
            crate::photos::encode::tests::noise_png(640, 480, 5),
        );
        run.fake.publish(&[
            ("title", LiveValue::Text("Ło\u{301}dź".into())),
            ("artist", LiveValue::Text("Artist".into())),
            ("state", LiveValue::Number(2.0)),
            ("cover", LiveValue::Image(Some("sha256:art".into()))),
        ]);
        let value = |stream: &str| run.deck.live("main", "player", stream).map(|l| l.value);
        wait("the cover arrives", Duration::from_secs(5), || {
            value("cover").is_some_and(|v| v.is_string())
        });
        assert_eq!(value("title"), Some(serde_json::json!("Lódz")));
        let cover = value("cover").unwrap();
        let id = cover.as_str().unwrap().strip_prefix("sha256:").unwrap();
        let picture = image::load_from_memory(&run.deck.assets()[id]).unwrap();
        assert_eq!((picture.width(), picture.height()), (256, 256));
    }
}

#[cfg(test)]
mod poll_isolation_tests {
    use crate::integrations::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    const TEST_TIMEOUT: Duration = Duration::from_secs(30);

    struct FirstPoll {
        started: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    #[derive(Default)]
    struct Calls {
        started: AtomicUsize,
        finished: AtomicUsize,
        most_in_flight: AtomicUsize,
    }
    impl Calls {
        fn started(&self) -> usize {
            self.started.load(Ordering::SeqCst)
        }
        fn finished(&self) -> usize {
            self.finished.load(Ordering::SeqCst)
        }
        fn most_in_flight(&self) -> usize {
            self.most_in_flight.load(Ordering::SeqCst)
        }
    }
    struct Fetch {
        calls: Arc<Calls>,
        panic_first: bool,
        held: Option<Arc<FirstPoll>>,
    }
    impl td_host::sources::Fetch for Fetch {
        fn post_json(&self, _: &str, _: &str, _: &Value) -> Result<String, String> {
            Ok("[]".into())
        }
        fn get(&self, _: &str, _: &str) -> Result<String, String> {
            Ok("[]".into())
        }
        fn request(
            &self,
            request: &td_host::sources::network::GetRequest<'_>,
        ) -> Result<String, td_host::sources::network::FetchError> {
            let call = self.calls.started.fetch_add(1, Ordering::SeqCst);
            let in_flight = call + 1 - self.calls.finished();
            self.calls
                .most_in_flight
                .fetch_max(in_flight, Ordering::SeqCst);
            assert!(
                !(self.panic_first && call == 0),
                "upstream fixture fails its first call"
            );
            if let Some(first) = &self.held
                && call == 0
            {
                let _ = first.started.send(());
                let _ = first.release.lock().unwrap().recv();
            }
            self.calls.finished.fetch_add(1, Ordering::SeqCst);
            Ok(if request.url.ends_with("/old") {
                "1"
            } else {
                "2"
            }
            .into())
        }
    }
    struct Counter;
    impl td_host::integrations::this_pc::CounterSource for Counter {
        fn collect(&mut self) -> td_host::integrations::this_pc::CounterSample {
            td_host::integrations::this_pc::CounterSample {
                values: BTreeMap::from([("cpu_pct".into(), 42.0)]),
                ..Default::default()
            }
        }
    }
    fn config(enabled: bool, path: &str) -> Value {
        serde_json::json!({"enabled": enabled, "sources": [{"id":"value", "name":"Value", "interval_s":3600, "kind":"number", "input":{"type":"http", "url":format!("https://example.invalid/{path}"), "value_path":"$"}}]})
    }
    fn start_service(panic_first: bool, held: Option<Arc<FirstPoll>>) -> (Service, Arc<Calls>) {
        let calls = Arc::new(Calls::default());
        let fetch = calls.clone();
        let mut registry = Registry::new(Environment {
            media_provider: Some(Arc::new(
                td_host::integrations::media::fake::FakeMedia::default(),
            )),
            volume: Some(td_host::integrations::volume::fake::FakeVolume::default().factory()),
            secrets: Arc::new(MemorySecrets::default()),
            config_file: None,
            fetch: Arc::new(move || {
                Box::new(Fetch {
                    calls: fetch.clone(),
                    panic_first,
                    held: held.clone(),
                })
            }),
            spotify: td_host::integrations::spotify::source::SpotifyTransport::offline(),
        })
        .unwrap();
        registry
            .get("custom")
            .unwrap()
            .configure(config(true, "old"))
            .unwrap();
        *registry.get("this_pc").unwrap() = Box::new(td_host::integrations::this_pc::ThisPc::new(
            Box::new(Counter),
        ));
        let service = Service::new(true, Events::default());
        *service.registry.lock().unwrap() = Ok(registry);
        (service, calls)
    }

    struct HeldPoll {
        // Drop the sender before the Service joins the poll worker, including on assertion failure.
        release: mpsc::Sender<()>,
        service: Service,
        calls: Arc<Calls>,
    }
    impl HeldPoll {
        fn start() -> Self {
            let (release, held) = mpsc::channel();
            let (started, first_poll) = mpsc::channel();
            let (service, calls) = start_service(
                false,
                Some(Arc::new(FirstPoll {
                    started,
                    release: Mutex::new(held),
                })),
            );
            let poll = Self {
                release,
                service,
                calls,
            };
            first_poll
                .recv_timeout(TEST_TIMEOUT)
                .expect("the first Custom poll never started");
            poll
        }

        fn operation<T: Send + 'static>(
            &self,
            operation: impl FnOnce(&Service) -> T + Send + 'static,
        ) -> T {
            let (done, completed) = mpsc::channel();
            let service = self.service.clone();
            let worker = std::thread::spawn(move || {
                let _ = done.send(operation(&service));
            });
            let result = completed.recv_timeout(TEST_TIMEOUT);
            assert_ne!(
                result.as_ref().err(),
                Some(&mpsc::RecvTimeoutError::Timeout),
                "the user operation blocked while the Custom poll was held"
            );
            worker.join().unwrap();
            result.unwrap()
        }

        /// The newest This PC sample, once it is newer than `after`. A newer sample means the
        /// scheduler ran a whole pass after the caller's last step. Polls: the counter collects
        /// while the scheduler still holds the registry, so a wakeup from it finds `live` busy.
        fn next_sample(&self, after: Option<u64>) -> u64 {
            let mut seen = None;
            assert!(
                wait_until(TEST_TIMEOUT, || {
                    seen = this_pc_sample(&self.service)
                        .filter(|sample| after.is_none_or(|after| *sample > after));
                    seen.is_some()
                }),
                "This PC samples stopped advancing while the Custom poll was held"
            );
            seen.unwrap()
        }

        /// Two whole scheduler passes, both started after the caller's last step.
        fn two_passes(&self) {
            let before = self.next_sample(None);
            let first = self.next_sample(Some(before));
            self.next_sample(Some(first));
        }

        /// Lets Custom's first poll end, then waits until the scheduler has had two whole passes
        /// to take its result. The worker sends the result just after the fetch returns.
        fn finish_first_poll(&self) {
            self.release.send(()).unwrap();
            assert!(
                wait_until(TEST_TIMEOUT, || self.calls.finished() > 0),
                "the released Custom poll never finished"
            );
            self.two_passes();
        }
    }
    fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + limit;
        loop {
            if done() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    fn this_pc_sample(service: &Service) -> Option<u64> {
        let key = StreamKey {
            integration: "this_pc".into(),
            account: String::new(),
            stream: "cpu_pct".into(),
        };
        let values = service.live(&BTreeSet::from([key.clone()]))?;
        Some(values.get(&key)?.sample)
    }
    fn custom_values(service: &Service) -> Vec<td_core::live::LiveValue> {
        service
            .with_registry(|r| Ok(r.get("custom")?.live()))
            .unwrap()
            .into_iter()
            .map(|sample| sample.value)
            .collect()
    }
    fn refresh_custom(service: &Service) {
        service.refresh("custom").unwrap();
    }
    #[test]
    fn slow_poll_does_not_block_user_changes() {
        let poll = HeldPoll::start();
        type Operation = fn(&Service) -> Result<(), Error>;
        let operations: [Operation; 7] = [
            |s| s.list().map(|_| ()),
            |s| s.view("custom").map(|_| ()),
            |s| s.refresh("custom"),
            |s| s.secret_put("cliproxyapi", "management_key", "fixture-private-value"),
            |s| s.secret_delete("cliproxyapi", "management_key"),
            |s| s.configure("custom", config(true, "new")).map(|_| ()),
            |s| s.set_enabled("custom", false).map(|_| ()),
        ];
        for operation in operations {
            poll.operation(move |service| operation(service).unwrap());
        }
        assert_eq!(poll.calls.finished(), 0);
    }
    #[test]
    fn setup_cancel_and_save_then_enable_do_not_wait_for_another_integrations_poll() {
        let poll = HeldPoll::start();
        poll.operation(|service| {
            service.setup("cliproxyapi", true).unwrap().cancel();
            let mut setup = service.setup("cliproxyapi", false).unwrap();
            let settings = serde_json::json!({"url":"https://hub.example","interval_s":120});
            let secrets =
                BTreeMap::from([("management_key".into(), "fixture-private-value".into())]);
            assert!(!setup.save(settings, secrets).unwrap().summary.enabled);
            assert!(
                service
                    .set_enabled("cliproxyapi", true)
                    .unwrap()
                    .summary
                    .enabled
            );
        });
        assert_eq!(poll.calls.finished(), 0);
        poll.two_passes();
        assert_eq!(poll.calls.finished(), 0);
        poll.operation(|service| {
            assert!(service.view("cliproxyapi").unwrap().summary.enabled);
        });
    }

    #[test]
    fn stale_form_save_while_polling_keeps_the_switch_and_discards_the_old_result() {
        let poll = HeldPoll::start();
        let saved = poll.operation(|service| {
            let mut form = service.view("custom").unwrap().config;
            form.as_object_mut().unwrap().remove("enabled");
            service.set_enabled("custom", false).unwrap();
            service.configure("custom", form).unwrap()
        });
        assert!(!saved.summary.enabled);
        assert_eq!(poll.calls.finished(), 0, "the save ran after the poll");
        poll.finish_first_poll();
        assert!(!poll.service.view("custom").unwrap().summary.enabled);
        assert!(custom_values(&poll.service).is_empty());
    }

    #[test]
    fn setup_save_then_enable_discards_that_integrations_in_flight_result() {
        let poll = HeldPoll::start();
        let view = poll.operation(|service| {
            service.set_enabled("custom", false).unwrap();
            let mut setup = service.setup("custom", true).unwrap();
            setup.save(config(false, "new"), BTreeMap::new()).unwrap()
        });
        assert!(view.summary.enabled);
        assert_eq!(poll.calls.finished(), 0, "the save ran after the poll");
        poll.finish_first_poll();
        assert!(poll.service.view("custom").unwrap().summary.enabled);
        assert!(!custom_values(&poll.service).contains(&td_core::live::LiveValue::Number(1.0)));
    }

    #[test]
    fn dropping_service_joins_in_flight_workers() {
        let HeldPoll {
            release,
            service,
            calls,
        } = HeldPoll::start();
        let stop = service.runtime.stop.clone();
        let (done, dropped) = mpsc::channel();
        let dropper = std::thread::spawn(move || {
            drop(service);
            let _ = done.send(());
        });
        assert!(
            wait_until(TEST_TIMEOUT, || stop.load(Ordering::Acquire)),
            "dropping the service never asked the scheduler to stop"
        );
        assert!(
            !dropper.is_finished(),
            "dropping the service returned while a poll was still in flight"
        );
        assert_eq!(calls.finished(), 0);
        release.send(()).unwrap();
        dropped
            .recv_timeout(TEST_TIMEOUT)
            .expect("dropping the service never returned after the poll ended");
        dropper.join().unwrap();
        assert_eq!(
            calls.finished(),
            1,
            "dropping the service returned before its poll worker ended"
        );
    }
    #[test]
    fn slow_poll_does_not_delay_other_live_values() {
        let poll = HeldPoll::start();
        poll.two_passes();
        assert_eq!(
            poll.calls.finished(),
            0,
            "the held poll ended before This PC advanced twice"
        );
        assert_eq!(poll.calls.started(), 1);
    }
    fn change_during_poll(enabled: bool) {
        let poll = HeldPoll::start();
        let view = poll
            .operation(move |service| service.configure("custom", config(enabled, "new")).unwrap());
        assert_eq!(view.summary.enabled, enabled);
        assert_eq!(
            poll.calls.finished(),
            0,
            "the config change ran after the poll"
        );
        poll.finish_first_poll();
        // The loop keeps ticking after the old poll ended.
        poll.two_passes();
        let summary = poll.service.view("custom").unwrap().summary;
        assert_eq!(summary.enabled, enabled);
        assert_eq!(
            summary.revision, view.summary.revision,
            "an old poll result rewound the summary"
        );
        assert!(
            !custom_values(&poll.service).contains(&td_core::live::LiveValue::Number(1.0)),
            "an old poll result became a live value"
        );
    }
    #[test]
    fn disable_drops_in_flight_result() {
        change_during_poll(false);
    }
    #[test]
    fn config_edit_drops_in_flight_result() {
        change_during_poll(true);
    }
    #[test]
    fn only_one_poll_is_in_flight() {
        let poll = HeldPoll::start();
        for _ in 0..4 {
            poll.operation(refresh_custom);
            // Let the scheduler process the refresh with Custom's first poll still held.
            poll.next_sample(Some(poll.next_sample(None)));
            assert_eq!(poll.calls.started(), 1);
            assert_eq!(poll.calls.finished(), 0);
        }
    }
    #[test]
    fn refresh_during_poll_polls_again_when_it_ends() {
        let poll = HeldPoll::start();
        poll.operation(refresh_custom);
        poll.two_passes();
        assert_eq!(poll.calls.started(), 1, "a refresh started a second poll");
        poll.release.send(()).unwrap();
        assert!(
            wait_until(TEST_TIMEOUT, || poll.calls.started() > 1),
            "a refresh sent during a poll was lost"
        );
        assert_eq!(
            poll.calls.most_in_flight(),
            1,
            "the second poll overlapped the first"
        );
    }
    #[test]
    fn a_panicking_poll_is_retried() {
        let (service, _) = start_service(true, None);
        assert!(
            wait_until(TEST_TIMEOUT, || !custom_values(&service).is_empty()),
            "polling stopped after one poll panicked"
        );
    }
}
