//! The Device page's Bluetooth session, against mock Devices and without a window.
use std::{sync::mpsc, thread, time::Duration};
use td_companion::{
    checkpoints::Checkpoint,
    devices::{
        BluetoothCommand, BluetoothPairingWindow, BluetoothProblem, BluetoothSession,
        BluetoothStack, BluetoothView, Carrier,
    },
    testing::TestCompanion,
};
use td_link::{MockDeck, ble::PAIRING_MS};
use tokio::{sync::watch, time};

// Documentation-only addresses from RFC 7042.
const PHONE: &str = "00:00:5e:00:53:01";
const LAPTOP: &str = "00:00:5e:00:53:02";
const TABLET: &str = "00:00:5e:00:53:05";
const RADIO: &str = "mockradio";
/// Paused time that passes the worker's next poll. Timer deadlines round up to the next millisecond.
const POLL: Duration = Duration::from_millis(1010);

async fn until(
    view: &mut watch::Receiver<BluetoothView>,
    ready: impl Fn(&BluetoothView) -> bool,
) -> BluetoothView {
    time::timeout(Duration::from_secs(5), view.wait_for(ready))
        .await
        .expect("the session updated in time")
        .expect("the session is still open")
        .clone()
}

/// Waits in real time for `ready` while paused time stands still. A running blocking task keeps paused time from
/// auto-advancing, so a reply from the mock Device's thread can't race a timer.
async fn settled(
    view: &watch::Receiver<BluetoothView>,
    ready: impl Fn(&BluetoothView) -> bool,
) -> BluetoothView {
    eventually(|| ready(&view.borrow()), "the session updated in time").await;
    view.borrow().clone()
}

async fn eventually(ready: impl Fn() -> bool, what: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(std::time::Instant::now() < deadline, "{what}");
        nap().await;
    }
}

/// Awaits `work` while paused time stands still.
async fn still<T>(work: impl std::future::Future<Output = T>) -> T {
    let mut work = std::pin::pin!(work);
    loop {
        tokio::select! {
            biased;
            done = &mut work => return done,
            () = nap() => {}
        }
    }
}

async fn nap() {
    tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(5)))
        .await
        .expect("the nap finished");
}

fn reads(deck: &MockDeck) -> usize {
    deck.received()
        .iter()
        .filter(|r| r["m"] == "ble.state")
        .count()
}

async fn turn_on(session: &BluetoothSession, view: &mut watch::Receiver<BluetoothView>) {
    assert!(session.load().await);
    assert_eq!(session.view().stack, Some(BluetoothStack::Off));
    assert!(session.set_enabled(true).await);
    assert!(
        until(view, |view| view.stack == Some(BluetoothStack::On))
            .await
            .enabled
    );
}

#[tokio::test]
async fn an_unanswered_first_read_retries_with_backoff_on_the_same_usb_link() {
    let td = TestCompanion::start().await;
    let id = td.plug_radio_device(RADIO).await;
    let deck = td.deck(RADIO);
    let handle = td.handle();
    let link = td.device(&id).unwrap().link;
    let session = handle.bluetooth_session(&id);
    let view = session.subscribe();

    // Leave the first read unanswered and make the first retry's reply invalid. A lost reply, unlike a delayed one,
    // doesn't hold the heartbeat's ping past its timeout, which would close the link.
    deck.lose_ble_state_replies(1);
    assert!(!session.load().await);
    assert_eq!(session.view().problem, Some(BluetoothProblem::ReadFailed));
    assert_eq!(session.view().stack, None);
    deck.set_ble_capability(Some(0));
    time::pause();
    time::advance(Duration::from_millis(500)).await;
    nap().await;
    assert_eq!(reads(&deck), 1, "the first retry waits");
    time::advance(Duration::from_millis(510)).await;
    eventually(|| reads(&deck) == 2, "the worker retried the read").await;
    // Wait for the Device actor to finish the invalid reply before restoring valid replies.
    still(handle.devices().call(&id, |_| ())).await.unwrap();
    // Let the worker take the failed read before time moves on.
    tokio::task::yield_now().await;
    assert_eq!(session.view().problem, Some(BluetoothProblem::ReadFailed));
    deck.set_ble_capability(Some(4));
    time::advance(Duration::from_millis(1250)).await;
    nap().await;
    assert_eq!(reads(&deck), 2, "the second retry waits longer");

    time::advance(Duration::from_millis(760)).await;
    let ready = settled(&view, |view| view.stack == Some(BluetoothStack::Off)).await;
    time::resume();
    assert_eq!(reads(&deck), 3);
    assert_eq!(ready.problem, None);
    assert_eq!(td.device(&id).unwrap().link, link);
}

#[tokio::test]
async fn in_progress_view_identifies_the_command_and_its_target() {
    let td = TestCompanion::start().await;
    let id = td.plug_radio_device(RADIO).await;
    let deck = td.deck(RADIO);
    let session = td.handle().bluetooth_session(&id);
    let mut view = session.subscribe();
    turn_on(&session, &mut view).await;
    deck.add_ble_bond(PHONE, false, false);
    deck.add_ble_bond(LAPTOP, false, false);
    deck.delay_replies(Duration::from_millis(250));

    let (forgot, busy) = tokio::join!(session.forget(PHONE), until(&mut view, |v| v.busy));
    assert!(forgot);
    assert_eq!(busy.running, Some(BluetoothCommand::Forget(PHONE.into())));
    assert_eq!(session.view().running, None);

    let (forgot, busy) = tokio::join!(session.forget_all(), until(&mut view, |v| v.busy));
    assert!(forgot);
    assert_eq!(busy.running, Some(BluetoothCommand::ForgetAll));
    assert_eq!(session.view().running, None);
}

#[tokio::test(flavor = "current_thread")]
async fn a_held_bluetooth_write_leaves_the_runtime_free_to_show_progress() {
    let td = TestCompanion::start().await;
    let id = td.plug_radio_device(RADIO).await;
    let deck = td.deck(RADIO);
    let session = td.handle().bluetooth_session(&id);
    assert!(session.load().await);
    let mut view = session.subscribe();

    let checkpoints = td.checkpoints().clone();
    checkpoints.hold(Checkpoint::BeforeBluetoothWrite);
    let (observed, release) = mpsc::channel();
    // Release even when the only runtime thread is stuck inside the checkpoint.
    let guard = thread::spawn(move || {
        let observed = release.recv_timeout(Duration::from_secs(5)).is_ok();
        checkpoints.release(Checkpoint::BeforeBluetoothWrite, false);
        observed
    });
    let (enabled, (busy, enabled_before_release)) =
        tokio::join!(session.set_enabled(true), async {
            let busy = view.wait_for(|view| view.busy).await.unwrap().clone();
            let writing = deck.ble_enabled();
            let _ = observed.send(());
            (busy, writing)
        });
    assert!(
        guard.join().unwrap(),
        "the runtime did not observe progress while the write was held"
    );
    assert_eq!(busy.running, Some(BluetoothCommand::SetEnabled(true)));
    assert!(
        !enabled_before_release,
        "the write reached the Device before release"
    );
    assert!(enabled);
}

#[tokio::test]
async fn a_host_added_on_the_device_appears_and_can_be_forgotten() {
    let td = TestCompanion::start().await;
    let handle = td.handle();
    handle.firmware().set_bundles(None, None);
    let id = td.plug_radio_device(RADIO).await;
    let deck = td.deck(RADIO);
    let session = handle.bluetooth_session(&id);
    assert!(session.view().shown, "the Device runs radio Firmware");
    let mut view = session.subscribe();
    turn_on(&session, &mut view).await;

    deck.add_ble_bond(LAPTOP, true, false);
    assert!(session.open_pairing().await);
    let open = session.view();
    assert_eq!(open.pairing_window, BluetoothPairingWindow::Open);
    assert_eq!(open.hosts_max, 4);
    assert!((1..=PAIRING_MS.div_ceil(1000)).contains(&open.seconds_left));
    deck.ble_show_passkey(true);
    time::pause();
    let open_seconds_left = open.seconds_left;
    let mut ticking_view = view.clone();
    let ticking = tokio::spawn(async move {
        until(&mut ticking_view, |view| {
            view.seconds_left < open_seconds_left && view.showing_passkey
        })
        .await
    });
    tokio::task::yield_now().await;
    time::advance(Duration::from_secs(1)).await;
    time::resume();
    let ticking = ticking.await.expect("the countdown observer finished");
    assert_eq!(ticking.pairing_window, BluetoothPairingWindow::Open);

    assert!(deck.ble_host_pairs(PHONE, false));
    let paired = until(&mut view, |view| view.hosts.len() == 2).await;
    assert_eq!(
        paired.pairing_window,
        BluetoothPairingWindow::Closed,
        "the Device closed the window after adding the host"
    );
    assert_eq!(paired.seconds_left, 0);
    assert!(!paired.showing_passkey);
    assert!(
        paired
            .hosts
            .iter()
            .any(|host| host.address == PHONE && host.connected)
    );

    assert!(session.forget(PHONE).await);
    assert_eq!(session.view().hosts[0].address, LAPTOP);
    assert!(session.forget_all().await);
    assert!(session.view().hosts.is_empty());
    assert!(deck.ble_bonds().is_empty());
    assert!(session.set_enabled(false).await);
    assert!(!session.view().enabled);
    assert_eq!(session.view().stack, Some(BluetoothStack::Off));
}

#[tokio::test]
async fn polling_stops_after_close_timeout_and_last_clone_drop() {
    let td = TestCompanion::start().await;
    let id = td.plug_radio_device(RADIO).await;
    let deck = td.deck(RADIO);
    let session = td.handle().bluetooth_session(&id);
    let mut view = session.subscribe();
    turn_on(&session, &mut view).await;

    assert!(session.open_pairing().await);
    assert!(session.close_pairing().await);
    assert_eq!(
        session.view().pairing_window,
        BluetoothPairingWindow::Closed
    );
    time::pause();
    let before = reads(&deck);
    time::advance(Duration::from_secs(3)).await;
    assert_eq!(reads(&deck), before, "explicit close stopped polling");
    time::resume();

    assert!(session.open_pairing().await);
    time::pause();
    nap().await;
    let before = reads(&deck);
    // The Device's window runs out and the Session's timer expires, though the last report said open.
    deck.ble_window_expires();
    time::advance(Duration::from_millis(PAIRING_MS.into())).await;
    let expired = settled(&view, |view| {
        view.pairing_window == BluetoothPairingWindow::Expired
    })
    .await;
    assert_eq!(expired.seconds_left, 0);
    eventually(|| reads(&deck) == before + 1, "the expiry read ran").await;
    for _ in 0..3 {
        time::advance(POLL).await;
        nap().await;
    }
    assert_eq!(reads(&deck), before + 1, "timeout stopped polling");
    assert_eq!(
        session.view().pairing_window,
        BluetoothPairingWindow::Expired
    );
    time::resume();

    assert!(session.open_pairing().await);
    view.borrow_and_update();
    let clone = session.clone();
    drop(session);
    assert_eq!(clone.view().pairing_window, BluetoothPairingWindow::Open);
    drop(clone);
    let closed = time::timeout(Duration::from_secs(1), view.changed()).await;
    assert!(
        closed
            .expect("the polling worker released the view")
            .is_err()
    );
}

#[tokio::test]
async fn a_host_added_just_before_expiry_appears() {
    let td = TestCompanion::start().await;
    let id = td.plug_radio_device(RADIO).await;
    let deck = td.deck(RADIO);
    let session = td.handle().bluetooth_session(&id);
    let mut view = session.subscribe();
    turn_on(&session, &mut view).await;

    assert!(session.open_pairing().await);
    time::pause();
    nap().await;
    deck.add_ble_bond(TABLET, true, false);
    assert!(
        deck.ble_host_pairs(TABLET, true),
        "the mock Device closes its real-time window"
    );
    // One jump to the deadline wakes the worker once, so only the expiry read can see the new host.
    time::advance(Duration::from_millis(PAIRING_MS.into())).await;
    let expired = settled(&view, |view| {
        view.pairing_window == BluetoothPairingWindow::Expired
            && view.hosts.iter().any(|host| host.address == TABLET)
    })
    .await;
    assert_eq!(expired.seconds_left, 0);
    time::resume();
}

#[tokio::test]
async fn a_full_host_list_blocks_adding_until_a_host_is_forgotten() {
    let td = TestCompanion::start().await;
    let id = td.plug_radio_device(RADIO).await;
    let deck = td.deck(RADIO);
    for address in [PHONE, LAPTOP, "00:00:5e:00:53:03", "00:00:5e:00:53:04"] {
        deck.add_ble_bond(address, false, false);
    }
    let session = td.handle().bluetooth_session(&id);
    assert_eq!(session.view().hosts_max, 4, "the Firmware fallback");
    assert!(session.set_enabled(true).await);
    assert!(session.load().await);
    let full = session.view();
    assert_eq!(full.hosts.len(), full.hosts_max as usize);
    assert!(full.hosts_full);

    assert!(!session.open_pairing().await);
    assert_eq!(
        session.view().pairing_window,
        BluetoothPairingWindow::Closed
    );
    assert!(matches!(
        session.view().problem,
        Some(BluetoothProblem::Other(_))
    ));
    assert_eq!(session.view().hosts, full.hosts);

    assert!(session.forget(PHONE).await);
    assert!(!session.view().hosts_full);
    assert!(session.open_pairing().await);
    assert_eq!(session.view().pairing_window, BluetoothPairingWindow::Open);
    assert!(session.close_pairing().await);

    deck.set_ble_capability(Some(3));
    assert!(session.load().await);
    assert_eq!(
        session.view().hosts_max,
        3,
        "the reported limit takes precedence"
    );
    assert!(session.view().hosts_full);
}

#[tokio::test]
async fn a_wifi_device_shows_usb_only_without_a_keyboard_request() {
    let td = TestCompanion::start().await;
    let fake = td.wifi_radio_device("020000000001", false);
    let id = td.pair_wifi(&fake).await;
    assert_eq!(td.device(&id).unwrap().carrier, Some(Carrier::Wifi));
    let handle = td.handle();
    handle.firmware().set_bundles(None, None);
    let session = handle.bluetooth_session(&id);
    let deck = td.deck(&id);
    let before = deck.received().len();
    assert!(session.view().shown);
    assert!(!session.load().await);
    assert_eq!(session.view().problem, Some(BluetoothProblem::UsbOnly));
    assert!(!session.set_enabled(true).await);
    assert!(
        !deck.received()[before..]
            .iter()
            .any(|r| { r["m"].as_str().is_some_and(|m| m.starts_with("ble.")) })
    );
}

#[tokio::test]
async fn a_normal_device_needs_firmware_if_the_bundle_makes_the_block_visible() {
    let td = TestCompanion::start().await;
    let id = td.plug_device("mocknormal").await;
    let handle = td.handle();
    let shown = handle.bluetooth_session(&id);
    assert!(shown.view().shown, "the Companion carries a radio bundle");
    assert!(!shown.load().await);
    assert_eq!(shown.view().problem, Some(BluetoothProblem::NeedsFirmware));

    handle.firmware().set_bundles(None, None);
    let hidden = handle.bluetooth_session(&id);
    assert!(!hidden.view().shown);
    assert!(!hidden.load().await);
    assert_eq!(hidden.view(), BluetoothView::default());
    assert_eq!(reads(&td.deck(&id)), 0);
}

#[tokio::test]
async fn an_open_session_follows_a_bundle_change() {
    let td = TestCompanion::start().await;
    let id = td.plug_device("mocknormal").await;
    let handle = td.handle();
    let session = handle.bluetooth_session(&id);
    assert!(!session.load().await);
    assert_eq!(
        session.view().problem,
        Some(BluetoothProblem::NeedsFirmware)
    );

    handle.firmware().set_bundles(None, None);
    assert!(!session.load().await);
    assert_eq!(
        session.view(),
        BluetoothView::default(),
        "the session asked for the bundle again"
    );
}

#[tokio::test]
async fn queued_writes_publish_in_order_and_failures_show_the_device_state() {
    let td = TestCompanion::start().await;
    let id = td.plug_radio_device(RADIO).await;
    let deck = td.deck(RADIO);
    let session = td.handle().bluetooth_session(&id);
    let results = tokio::join!(biased; session.set_enabled(true), session.set_enabled(false));
    assert_eq!(results, (true, true));
    assert!(!deck.ble_enabled());
    assert_eq!(session.view().stack, Some(BluetoothStack::Off));

    deck.fail_ble_start(true);
    assert!(!session.set_enabled(true).await);
    let failed = session.view();
    assert!(failed.enabled);
    assert!(!failed.busy);
    assert_eq!(failed.stack, Some(BluetoothStack::Failed));
    assert!(matches!(failed.problem, Some(BluetoothProblem::Other(_))));
}

#[tokio::test]
async fn polling_a_starting_stack_stops_after_three_failed_reads() {
    let td = TestCompanion::start().await;
    let id = td.plug_radio_device(RADIO).await;
    let deck = td.deck(RADIO);
    let session = td.handle().bluetooth_session(&id);
    deck.ble_hold_start(true);
    assert!(session.set_enabled(true).await);
    assert_eq!(session.view().stack, Some(BluetoothStack::Starting));

    time::pause();
    nap().await;
    let before = reads(&deck);
    // An invalid reply fails each read but leaves the stack Starting.
    deck.set_ble_capability(Some(0));
    for _ in 0..40 {
        time::advance(POLL).await;
        nap().await;
    }
    assert_eq!(reads(&deck), before + 3, "polling gave up");
    let stopped = session.view();
    assert_eq!(stopped.stack, Some(BluetoothStack::Starting));
    assert_eq!(stopped.problem, Some(BluetoothProblem::ReadFailed));
    time::resume();
}

#[tokio::test]
async fn a_recovered_stack_clears_its_problem() {
    let td = TestCompanion::start().await;
    let id = td.plug_radio_device(RADIO).await;
    let deck = td.deck(RADIO);
    let session = td.handle().bluetooth_session(&id);
    let mut view = session.subscribe();
    turn_on(&session, &mut view).await;
    // The open window keeps the worker polling while the stack fails and recovers.
    assert!(session.open_pairing().await);
    let sent = deck.received().len();

    time::pause();
    // Let the worker arm its next poll before time moves.
    nap().await;
    deck.set_ble_failed(true);
    time::advance(POLL).await;
    let failed = settled(&view, |view| view.stack == Some(BluetoothStack::Failed)).await;
    assert!(matches!(failed.problem, Some(BluetoothProblem::Other(_))));
    assert_eq!(failed.pairing_window, BluetoothPairingWindow::Open);

    deck.set_ble_failed(false);
    time::advance(POLL).await;
    let recovered = settled(&view, |view| view.stack == Some(BluetoothStack::On)).await;
    assert_eq!(recovered.problem, None, "a poll cleared the problem");
    assert_eq!(recovered.pairing_window, BluetoothPairingWindow::Open);
    // The heartbeat's `ping` and `link.state` aren't commands.
    assert!(
        deck.received()[sent..]
            .iter()
            .filter(|request| !matches!(request["m"].as_str(), Some("ping" | "link.state")))
            .all(|request| request["m"] == "ble.state"),
        "no command was sent"
    );
    time::resume();
}
