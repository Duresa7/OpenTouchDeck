//! Token lifecycle tests with a fake clock, browser and endpoint and a memory secret store.

use super::*;
use crate::integrations::spotify::{
    model::{PlaybackState, SpotifyPageIntent},
    source::{Spotify, SpotifySource, SystemClock, copy, fake::Rig},
};
use crate::integrations::{
    secrets::MemorySecrets,
    spotify::oauth::{
        Authorization,
        tests::{CLIENT, FakeBrowser, FakeClock, ok, query, send_callback},
    },
};
use std::{collections::VecDeque, sync::mpsc::Receiver, thread};
use url::Url;

const OTHER_CLIENT: &str = "fedcba9876543210fedcba9876543210";
const WAIT: Duration = Duration::from_secs(5);
const HOUR: Duration = Duration::from_secs(3600);
const DAY: Duration = Duration::from_secs(24 * 3600);

/// Holds callers inside the endpoint until opened.
#[derive(Default)]
struct Gate {
    closed: Mutex<bool>,
    opened: Condvar,
    entered: Mutex<usize>,
    arrived: Condvar,
}

impl Gate {
    fn close(&self) {
        *self.closed.lock().unwrap() = true;
    }

    fn pass(&self) {
        *self.entered.lock().unwrap() += 1;
        self.arrived.notify_all();
        let closed = self.closed.lock().unwrap();
        drop(self.opened.wait_while(closed, |closed| *closed).unwrap());
    }

    fn wait_entered(&self, count: usize) {
        let entered = self.entered.lock().unwrap();
        let (_entered, timeout) = self
            .arrived
            .wait_timeout_while(entered, WAIT, |n| *n < count)
            .unwrap();
        assert!(!timeout.timed_out(), "endpoint not reached");
    }

    fn open(&self) {
        *self.closed.lock().unwrap() = false;
        self.opened.notify_all();
    }
}

fn grant(access: &str, refresh: Option<&str>, scopes: Option<&[&str]>) -> TokenGrant {
    TokenGrant {
        access_token: AccessToken::new(access.into()),
        refresh_token: refresh.map(str::to_owned),
        expires_in: HOUR,
        granted_scopes: scopes.map(|s| s.iter().map(|&s| s.to_owned()).collect()),
    }
}

#[derive(Default)]
struct FakeEndpoint {
    exchanges: Mutex<Vec<(String, String, String, String)>>,
    exchange_results: Mutex<VecDeque<Result<TokenGrant, SpotifyError>>>,
    refreshes: Mutex<Vec<(String, String)>>,
    refresh_results: Mutex<VecDeque<Result<TokenGrant, SpotifyError>>>,
    exchange_gate: Gate,
    refresh_gate: Gate,
}

impl FakeEndpoint {
    fn refresh_count(&self) -> usize {
        self.refreshes.lock().unwrap().len()
    }

    fn refreshed_with(&self) -> Vec<String> {
        let calls = self.refreshes.lock().unwrap();
        calls.iter().map(|(_, token)| token.clone()).collect()
    }

    fn next_refresh(&self, result: Result<TokenGrant, SpotifyError>) {
        self.refresh_results.lock().unwrap().push_back(result);
    }
}

impl TokenEndpoint for FakeEndpoint {
    fn exchange(
        &self,
        client_id: &str,
        grant_: &Authorization,
    ) -> Result<TokenGrant, SpotifyError> {
        self.exchanges.lock().unwrap().push((
            client_id.into(),
            grant_.code.clone(),
            grant_.verifier.clone(),
            grant_.redirect.clone(),
        ));
        self.exchange_gate.pass();
        self.exchange_results
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| {
                Ok(grant(
                    "access-0",
                    Some("refresh-0"),
                    Some(&["user-read-playback-state"]),
                ))
            })
    }

    fn refresh(&self, client_id: &str, refresh_token: &str) -> Result<TokenGrant, SpotifyError> {
        let n = {
            let mut calls = self.refreshes.lock().unwrap();
            calls.push((client_id.into(), refresh_token.into()));
            calls.len()
        };
        self.refresh_gate.pass();
        self.refresh_results
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Ok(grant(&format!("access-{n}"), None, None)))
    }
}

/// Wraps the memory store and can fail saves or deletes.
#[derive(Default)]
struct Secrets {
    memory: MemorySecrets,
    fail_put: AtomicBool,
    fail_delete: AtomicBool,
}

impl SecretStore for Secrets {
    fn get(&self, integration: &str, field: &str) -> Result<Option<Secret>, String> {
        self.memory.get(integration, field)
    }

    fn put(&self, integration: &str, field: &str, secret: Secret) -> Result<(), String> {
        if self.fail_put.load(Ordering::SeqCst) {
            return Err("fixture vault failure".into());
        }
        self.memory.put(integration, field, secret)
    }

    fn delete(&self, integration: &str, field: &str) -> Result<(), String> {
        if self.fail_delete.load(Ordering::SeqCst) {
            return Err("fixture vault failure".into());
        }
        self.memory.delete(integration, field)
    }
}

struct Harness {
    tokens: Arc<SpotifyTokens>,
    endpoint: Arc<FakeEndpoint>,
    secrets: Arc<Secrets>,
    clock: Arc<FakeClock>,
    urls: Receiver<Url>,
}

impl Harness {
    fn new(seed: Option<RefreshRecord>) -> Self {
        Self::build(seed, Arc::new(Secrets::default()), Some(CLIENT))
    }

    fn build(seed: Option<RefreshRecord>, secrets: Arc<Secrets>, client: Option<&str>) -> Self {
        let clock = FakeClock::new();
        let endpoint = Arc::new(FakeEndpoint::default());
        let (browser, urls) = FakeBrowser::new();
        if let Some(record) = seed {
            SecretTokenStore(secrets.clone()).save(&record).unwrap();
        }
        let tokens = SpotifyTokens::new(
            TokenDeps {
                endpoint: endpoint.clone(),
                store: Arc::new(SecretTokenStore(secrets.clone())),
                browser,
                clock: clock.clone(),
            },
            true,
            client,
        );
        Self {
            tokens: Arc::new(tokens),
            endpoint,
            secrets,
            clock,
            urls,
        }
    }

    fn start_source(&self, rig: &Rig) -> Spotify {
        let mut deps = rig.deps();
        deps.tokens = self.tokens.clone();
        deps.clock = Arc::new(SystemClock);
        Spotify::start(deps)
    }

    /// A saved grant authorized at the fake clock's start.
    fn seeded() -> Self {
        Self::new(Some(record(CLIENT, "refresh-1")))
    }

    fn stored(&self) -> Option<RefreshRecord> {
        SecretTokenStore(self.secrets.clone()).load().unwrap()
    }

    /// Starts Connect and returns the authorize URL the browser received.
    fn begin(&self) -> Url {
        self.tokens.connect(CLIENT).unwrap();
        self.urls.recv_timeout(WAIT).expect("browser opened")
    }

    fn approve(&self, url: &Url) -> String {
        send_callback(
            url,
            &format!("code=fixture-code&state={}", query(url, "state").unwrap()),
        )
    }

    fn connect(&self) {
        let url = self.begin();
        assert!(ok(&self.approve(&url)));
        wait_for(|| self.tokens.phase() == ConnectionPhase::Connected);
    }
}

fn record(client: &str, refresh: &str) -> RefreshRecord {
    RefreshRecord {
        version: REFRESH_RECORD_VERSION,
        client_id: client.into(),
        refresh_token: refresh.into(),
        authorized_at: FakeClock::new().system(),
        granted_scopes: BTreeSet::from(["user-read-playback-state".to_owned()]),
    }
}

fn wait_for(done: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "condition not reached");
        thread::sleep(Duration::from_millis(10));
    }
}

/// Lets a cancelled or discarded sign-in worker run to its end.
fn settle() {
    thread::sleep(Duration::from_millis(300));
}

#[test]
fn connect_exchanges_with_the_runtime_redirect_and_stores_the_grant() {
    let h = Harness::new(None);
    assert_eq!(h.tokens.phase(), ConnectionPhase::Setup);
    let url = h.begin();
    assert_eq!(h.tokens.phase(), ConnectionPhase::Authorizing);
    assert!(ok(&h.approve(&url)));
    wait_for(|| h.tokens.phase() == ConnectionPhase::Connected);

    let exchanges = h.endpoint.exchanges.lock().unwrap().clone();
    let [(client, code, verifier, redirect)] = exchanges.as_slice() else {
        panic!("one exchange expected");
    };
    assert_eq!(client, CLIENT);
    assert_eq!(code, "fixture-code");
    assert_eq!(redirect, &query(&url, "redirect_uri").unwrap());
    assert_ne!(Url::parse(redirect).unwrap().port().unwrap_or(0), 0);
    assert_eq!(
        query(&url, "code_challenge").unwrap(),
        super::super::oauth::tests::challenge_of(verifier)
    );

    let stored = h.stored().unwrap();
    assert_eq!(stored.version, REFRESH_RECORD_VERSION);
    assert_eq!(stored.client_id, CLIENT);
    assert_eq!(stored.refresh_token, "refresh-0");
    assert_eq!(stored.authorized_at, h.clock.system());
    assert_eq!(
        stored.granted_scopes,
        BTreeSet::from(["user-read-playback-state".to_owned()])
    );
    assert_eq!(h.tokens.granted_scopes(), stored.granted_scopes);
    // The access token lives in memory only.
    let saved = h.secrets.memory.get(ID, REFRESH_FIELD).unwrap().unwrap();
    assert!(!saved.value.contains("access-0"));
    assert_eq!(h.tokens.access_token().unwrap().expose(), "access-0");
    assert_eq!(h.endpoint.refresh_count(), 0);
}

#[test]
fn the_exchange_uses_the_port_sign_in_bound_when_the_registered_one_is_held() {
    // Held here, or already by another test or program. Either way it's busy.
    let held = std::net::TcpListener::bind(("127.0.0.1", oauth::REDIRECT_PORT));
    let h = Harness::new(None);
    let url = h.begin();
    let redirect = query(&url, "redirect_uri").unwrap();
    let port = Url::parse(&redirect).unwrap().port().unwrap();
    if held.is_ok() {
        assert_ne!(port, oauth::REDIRECT_PORT);
    }
    assert!(ok(&h.approve(&url)));
    wait_for(|| h.tokens.phase() == ConnectionPhase::Connected);
    let exchanges = h.endpoint.exchanges.lock().unwrap().clone();
    let [(_, _, _, exchanged)] = exchanges.as_slice() else {
        panic!("one exchange expected");
    };
    assert_eq!(exchanged, &redirect);
    drop(held);
}

#[test]
fn denied_or_incomplete_sign_in_leaves_setup() {
    let h = Harness::new(None);
    let url = h.begin();
    let denied = format!(
        "error=access_denied&state={}",
        query(&url, "state").unwrap()
    );
    assert!(ok(&send_callback(&url, &denied)));
    wait_for(|| h.tokens.phase() == ConnectionPhase::Setup);
    assert_eq!(h.tokens.last_error(), Some(SpotifyError::Denied));
    assert!(h.endpoint.exchanges.lock().unwrap().is_empty());

    h.endpoint
        .exchange_results
        .lock()
        .unwrap()
        .push_back(Ok(grant("access-0", None, None)));
    let url = h.begin();
    assert!(ok(&h.approve(&url)));
    wait_for(|| h.tokens.phase() == ConnectionPhase::Setup);
    assert_eq!(h.tokens.last_error(), Some(SpotifyError::InvalidResponse));
    assert!(h.stored().is_none());
}

#[test]
fn rejected_browser_sign_in_publishes_the_error_on_the_plugin_page() {
    let h = Harness::new(None);
    let rig = Rig::default();
    let spotify = Arc::new(h.start_source(&rig));
    let (send, notices) = std::sync::mpsc::channel();
    let source = Arc::downgrade(&spotify);
    spotify.engine().subscribe(Arc::new(move || {
        if let Some(source) = source.upgrade() {
            let page = source.page();
            let _ = send.send((page.pending, page.status));
        }
    }));

    spotify.dispatch(SpotifyPageIntent::Connect).unwrap();
    let url = h.urls.recv_timeout(WAIT).expect("browser opened");
    assert_eq!(
        notices.recv_timeout(WAIT).unwrap(),
        (true, copy::AUTHORIZING.into())
    );
    let denied = format!(
        "error=access_denied&state={}",
        query(&url, "state").unwrap()
    );
    assert!(ok(&send_callback(&url, &denied)));
    // Updates that still say "Waiting" may come first; the one that ends sign-in names the refusal.
    let finished = loop {
        let notice = notices
            .recv_timeout(WAIT)
            .expect("sign-in completion published");
        if !notice.0 {
            break notice;
        }
        assert_eq!(
            notice.1,
            copy::AUTHORIZING,
            "only waiting updates come first"
        );
    };
    assert_eq!(finished, (false, copy::DENIED.into()));
    assert!(spotify.page().can_connect);
}

#[test]
fn approved_browser_sign_in_starts_playback_for_existing_preview_demand() {
    let h = Harness::new(None);
    h.endpoint
        .exchange_results
        .lock()
        .unwrap()
        .push_back(Ok(grant("fixture-token-1", Some("fixture-refresh"), None)));
    let rig = Rig::default();
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    let spotify = h.start_source(&rig);
    spotify
        .dispatch(SpotifyPageIntent::PreviewVisible(true))
        .unwrap();
    spotify.dispatch(SpotifyPageIntent::Connect).unwrap();
    let url = h.urls.recv_timeout(WAIT).expect("browser opened");
    assert!(ok(&h.approve(&url)));
    wait_for(|| spotify.page().playback.title == "Track A");
    assert_eq!(spotify.page().phase, ConnectionPhase::Connected);
}

/// The real worker and sign-in listener: the first read reaches the Web API once the browser
/// sign-in finishes, with no PreviewVisible from the page and nothing toggled.
#[test]
fn approved_sign_in_reads_playback_without_a_toggle() {
    let h = Harness::new(None);
    h.endpoint
        .exchange_results
        .lock()
        .unwrap()
        .push_back(Ok(grant("fixture-token-1", Some("fixture-refresh"), None)));
    let rig = Rig::default();
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    let spotify = h.start_source(&rig);
    spotify.dispatch(SpotifyPageIntent::Connect).unwrap();
    let url = h.urls.recv_timeout(WAIT).expect("browser opened");
    assert!(ok(&h.approve(&url)));
    wait_for(|| rig.api.count("playback") > 0);
    wait_for(|| spotify.page().playback.title == "Track A");
    assert_eq!(spotify.page().phase, ConnectionPhase::Connected);
}

/// The app starts with a stored grant and the Plugin page open: the worker refreshes the bearer
/// and reads playback on its own.
#[test]
fn a_stored_grant_reads_playback_at_startup_without_a_toggle() {
    let h = Harness::seeded();
    h.endpoint
        .next_refresh(Ok(grant("fixture-token-1", None, None)));
    let rig = Rig::default();
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    let spotify = h.start_source(&rig);
    spotify
        .dispatch(SpotifyPageIntent::PreviewVisible(true))
        .unwrap();
    wait_for(|| spotify.page().playback.title == "Track A");
    assert_eq!(rig.api.count("playback"), 1);
    assert_eq!(h.endpoint.refresh_count(), 1);
    // No sign-in was needed.
    assert!(h.endpoint.exchanges.lock().unwrap().is_empty());
}

#[test]
fn the_plugin_page_explains_which_keychain_needs_attention() {
    let h = Harness::new(None);
    h.secrets.fail_delete.store(true, Ordering::SeqCst);
    assert_eq!(h.tokens.disconnect(), Err(SpotifyError::Credentials));

    let rig = Rig::default();
    let spotify = h.start_source(&rig);
    let page = spotify.page();
    assert_eq!(page.phase, ConnectionPhase::Error);
    assert_eq!(page.details.as_deref(), Some("Credentials"));
    #[cfg(windows)]
    assert!(page.status.contains("Windows Credential Manager"));
    #[cfg(target_os = "linux")]
    assert!(page.status.contains("GNOME Keyring or KWallet"));
    #[cfg(not(any(windows, target_os = "linux")))]
    assert!(page.status.contains("system keychain"));
}

#[test]
fn one_attempt_at_a_time_and_cancel_closes_it() {
    let h = Harness::new(None);
    let url = h.begin();
    assert_eq!(h.tokens.connect(CLIENT).unwrap_err(), SpotifyError::Busy);
    h.tokens.cancel();
    assert_eq!(h.tokens.phase(), ConnectionPhase::Setup);
    settle();
    assert!(!ok(&h.approve(&url)));
    settle();
    assert!(h.endpoint.exchanges.lock().unwrap().is_empty());
    assert_eq!(h.tokens.phase(), ConnectionPhase::Setup);
    // A new attempt can start.
    h.connect();
}

#[test]
fn refresh_happens_within_60_seconds_of_expiry() {
    let h = Harness::seeded();
    assert_eq!(h.tokens.phase(), ConnectionPhase::Connected);
    assert_eq!(h.tokens.access_token().unwrap().expose(), "access-1");
    assert_eq!(h.endpoint.refresh_count(), 1);

    h.clock
        .advance(HOUR - REFRESH_SKEW - Duration::from_secs(1));
    assert_eq!(h.tokens.access_token().unwrap().expose(), "access-1");
    assert_eq!(h.endpoint.refresh_count(), 1);

    h.clock.advance(Duration::from_secs(2));
    assert_eq!(h.tokens.access_token().unwrap().expose(), "access-2");
    assert_eq!(h.endpoint.refresh_count(), 2);
}

#[test]
fn a_rotated_refresh_token_replaces_the_old_one_and_keeps_the_authorization_time() {
    let h = Harness::seeded();
    let authorized_at = h.stored().unwrap().authorized_at;
    h.clock.advance(30 * DAY);
    h.endpoint.next_refresh(Ok(grant(
        "access-1",
        Some("refresh-2"),
        Some(&["user-read-playback-state", "user-library-read"]),
    )));
    h.tokens.access_token().unwrap();

    let stored = h.stored().unwrap();
    assert_eq!(stored.refresh_token, "refresh-2");
    assert_eq!(stored.authorized_at, authorized_at);
    assert_eq!(stored.client_id, CLIENT);
    assert_eq!(stored.granted_scopes.len(), 2);

    h.clock.advance(HOUR);
    h.tokens.access_token().unwrap();
    assert_eq!(h.endpoint.refreshed_with(), ["refresh-1", "refresh-2"]);
    assert_eq!(
        h.tokens.authorization_expires_at(),
        Some(authorized_at + AUTHORIZATION_LIFETIME)
    );
}

#[test]
fn an_omitted_refresh_token_keeps_the_old_one() {
    let h = Harness::seeded();
    let before = h.stored().unwrap();
    h.tokens.access_token().unwrap();
    assert_eq!(h.stored().unwrap(), before);
    h.clock.advance(HOUR);
    h.tokens.access_token().unwrap();
    assert_eq!(h.endpoint.refreshed_with(), ["refresh-1", "refresh-1"]);
}

#[test]
fn invalid_grant_clears_the_record_and_asks_to_reconnect() {
    let h = Harness::seeded();
    h.endpoint.next_refresh(Err(SpotifyError::InvalidGrant));
    assert_eq!(
        h.tokens.access_token().unwrap_err(),
        SpotifyError::Reconnect
    );
    assert_eq!(h.tokens.phase(), ConnectionPhase::Reconnect);
    assert!(h.stored().is_none());
    assert!(h.tokens.granted_scopes().is_empty());
    assert_eq!(
        h.tokens.access_token().unwrap_err(),
        SpotifyError::Reconnect
    );
    assert_eq!(h.endpoint.refresh_count(), 1);
    // Reconnect starts a new six-month grant.
    h.clock.advance(DAY);
    h.connect();
    assert_eq!(h.stored().unwrap().authorized_at, h.clock.system());
}

#[test]
fn other_refresh_failures_keep_the_grant() {
    let h = Harness::seeded();
    h.endpoint.next_refresh(Err(SpotifyError::Transport));
    assert_eq!(
        h.tokens.access_token().unwrap_err(),
        SpotifyError::Transport
    );
    assert_eq!(h.tokens.phase(), ConnectionPhase::Connected);
    assert!(h.stored().is_some());
    assert_eq!(h.tokens.access_token().unwrap().expose(), "access-2");
}

#[test]
fn concurrent_callers_share_one_refresh() {
    let h = Harness::seeded();
    h.endpoint.refresh_gate.close();
    let tokens = thread::scope(|scope| {
        let callers: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| h.tokens.access_token()))
            .collect();
        h.endpoint.refresh_gate.wait_entered(1);
        thread::sleep(Duration::from_millis(200));
        h.endpoint.refresh_gate.open();
        callers
            .into_iter()
            .map(|caller| caller.join().unwrap().unwrap().expose().to_owned())
            .collect::<Vec<_>>()
    });
    assert_eq!(h.endpoint.refresh_count(), 1);
    assert!(tokens.iter().all(|token| token == "access-1"));
}

#[test]
fn concurrent_callers_share_a_failed_refresh() {
    let h = Harness::seeded();
    h.endpoint.next_refresh(Err(SpotifyError::Transport));
    h.endpoint.refresh_gate.close();
    let results = thread::scope(|scope| {
        let callers: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| h.tokens.access_token().map(|_| ())))
            .collect();
        h.endpoint.refresh_gate.wait_entered(1);
        thread::sleep(Duration::from_millis(200));
        h.endpoint.refresh_gate.open();
        callers
            .into_iter()
            .map(|caller| caller.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(h.endpoint.refresh_count(), 1);
    assert!(results.iter().all(|r| *r == Err(SpotifyError::Transport)));
}

#[test]
fn unauthorized_refreshes_once_and_reuses_a_replacement() {
    let h = Harness::seeded();
    let first = h.tokens.access_token().unwrap();
    let second = h.tokens.on_unauthorized(&first).unwrap();
    assert_eq!(second.expose(), "access-2");
    assert_eq!(h.endpoint.refresh_count(), 2);
    // A second request rejected with the old bearer reuses the replacement.
    let again = h.tokens.on_unauthorized(&first).unwrap();
    assert_eq!(again.expose(), "access-2");
    assert_eq!(h.endpoint.refresh_count(), 2);
}

#[test]
fn disconnect_purges_the_grant_and_blocks_requests() {
    let h = Harness::new(None);
    h.connect();
    h.tokens.disconnect().unwrap();
    assert!(h.stored().is_none());
    assert!(h.secrets.memory.get(ID, REFRESH_FIELD).unwrap().is_none());
    assert_eq!(h.tokens.phase(), ConnectionPhase::Setup);
    assert!(h.tokens.granted_scopes().is_empty());
    assert_eq!(
        h.tokens.access_token().unwrap_err(),
        SpotifyError::Unauthorized
    );
    assert_eq!(h.endpoint.refresh_count(), 0);
}

#[test]
fn a_failed_delete_keeps_requests_blocked_until_disconnect_succeeds() {
    let h = Harness::seeded();
    h.secrets.fail_delete.store(true, Ordering::SeqCst);
    assert_eq!(
        h.tokens.disconnect().unwrap_err(),
        SpotifyError::Credentials
    );
    assert_eq!(h.tokens.phase(), ConnectionPhase::Error);
    assert_eq!(
        h.tokens.access_token().unwrap_err(),
        SpotifyError::Credentials
    );
    assert_eq!(
        h.tokens.connect(CLIENT).unwrap_err(),
        SpotifyError::Credentials
    );
    assert_eq!(h.endpoint.refresh_count(), 0);

    h.secrets.fail_delete.store(false, Ordering::SeqCst);
    h.tokens.disconnect().unwrap();
    assert_eq!(h.tokens.phase(), ConnectionPhase::Setup);
    assert!(h.stored().is_none());
}

#[test]
fn disconnect_during_a_refresh_discards_its_result() {
    let h = Harness::seeded();
    h.endpoint
        .next_refresh(Ok(grant("access-1", Some("refresh-2"), None)));
    h.endpoint.refresh_gate.close();
    let result = thread::scope(|scope| {
        let caller = scope.spawn(|| h.tokens.access_token().map(|_| ()));
        h.endpoint.refresh_gate.wait_entered(1);
        h.tokens.disconnect().unwrap();
        h.endpoint.refresh_gate.open();
        caller.join().unwrap()
    });
    assert_eq!(result.unwrap_err(), SpotifyError::Unauthorized);
    assert!(h.stored().is_none());
    assert_eq!(h.tokens.phase(), ConnectionPhase::Setup);
}

#[test]
fn off_during_a_refresh_keeps_the_rotated_grant_but_not_the_bearer() {
    let h = Harness::seeded();
    h.endpoint
        .next_refresh(Ok(grant("access-1", Some("refresh-2"), None)));
    h.endpoint.refresh_gate.close();
    let result = thread::scope(|scope| {
        let caller = scope.spawn(|| h.tokens.access_token().map(|_| ()));
        h.endpoint.refresh_gate.wait_entered(1);
        h.tokens.set_enabled(false);
        h.endpoint.refresh_gate.open();
        caller.join().unwrap()
    });
    assert_eq!(result.unwrap_err(), SpotifyError::Disabled);
    assert_eq!(h.stored().unwrap().refresh_token, "refresh-2");
    h.tokens.set_enabled(true);
    assert_eq!(h.tokens.access_token().unwrap().expose(), "access-2");
    assert_eq!(h.endpoint.refreshed_with(), ["refresh-1", "refresh-2"]);
}

#[test]
fn off_keeps_credentials_and_stops_requests() {
    let h = Harness::new(None);
    h.connect();
    h.tokens.set_enabled(false);
    assert_eq!(h.tokens.phase(), ConnectionPhase::Off);
    assert_eq!(h.tokens.access_token().unwrap_err(), SpotifyError::Disabled);
    assert_eq!(
        h.tokens.connect(CLIENT).unwrap_err(),
        SpotifyError::Disabled
    );
    assert!(h.stored().is_some());
    h.tokens.set_enabled(true);
    assert_eq!(h.tokens.phase(), ConnectionPhase::Connected);
    // The in-memory bearer was dropped while off.
    assert_eq!(h.tokens.access_token().unwrap().expose(), "access-1");
    assert_eq!(h.endpoint.refresh_count(), 1);
}

#[test]
fn a_late_callback_after_off_disconnect_or_id_change_is_discarded() {
    let stops: [fn(&SpotifyTokens); 3] = [
        |tokens| tokens.set_enabled(false),
        |tokens| tokens.disconnect().unwrap(),
        |tokens| tokens.set_client_id(OTHER_CLIENT).unwrap(),
    ];
    for stop in stops {
        let h = Harness::new(None);
        let url = h.begin();
        stop(&h.tokens);
        settle();
        h.approve(&url);
        settle();
        assert!(h.endpoint.exchanges.lock().unwrap().is_empty());
        assert!(h.stored().is_none());
        assert_ne!(h.tokens.phase(), ConnectionPhase::Connected);
    }
}

#[test]
fn a_late_exchange_after_off_disconnect_or_id_change_is_discarded() {
    let stops: [fn(&SpotifyTokens); 3] = [
        |tokens| tokens.set_enabled(false),
        |tokens| tokens.disconnect().unwrap(),
        |tokens| tokens.set_client_id(OTHER_CLIENT).unwrap(),
    ];
    for stop in stops {
        let h = Harness::new(None);
        h.endpoint.exchange_gate.close();
        let url = h.begin();
        assert!(ok(&h.approve(&url)));
        h.endpoint.exchange_gate.wait_entered(1);
        stop(&h.tokens);
        h.endpoint.exchange_gate.open();
        settle();
        assert!(h.stored().is_none());
        assert_ne!(h.tokens.phase(), ConnectionPhase::Connected);
        h.tokens.set_enabled(true);
        assert_ne!(h.tokens.phase(), ConnectionPhase::Connected);
    }
}

/// Unreadable Plugin settings: the stored grant is kept, unused, until a Client ID is saved.
#[test]
fn an_unknown_client_id_keeps_the_grant_until_one_is_saved() {
    let unknown = |id: Option<&str>| {
        let secrets = Arc::new(Secrets::default());
        SecretTokenStore(secrets.clone())
            .save(&record(CLIENT, "refresh-1"))
            .unwrap();
        let clock = FakeClock::new();
        let (browser, _urls) = FakeBrowser::new();
        let tokens = SpotifyTokens::with_unknown_client(
            TokenDeps {
                endpoint: Arc::new(FakeEndpoint::default()),
                store: Arc::new(SecretTokenStore(secrets.clone())),
                browser,
                clock,
            },
            true,
        );
        assert_eq!(tokens.phase(), ConnectionPhase::Setup);
        assert!(SecretTokenStore(secrets.clone()).load().unwrap().is_some());
        if let Some(id) = id {
            let _ = tokens.set_client_id(id);
        }
        (tokens, SecretTokenStore(secrets).load().unwrap())
    };
    let (tokens, stored) = unknown(Some(CLIENT));
    assert!(stored.is_some());
    assert_eq!(tokens.phase(), ConnectionPhase::Connected);
    let (tokens, stored) = unknown(Some(OTHER_CLIENT));
    assert!(stored.is_none());
    assert_eq!(tokens.phase(), ConnectionPhase::Setup);
    let (_, stored) = unknown(None);
    assert!(stored.is_some());
}

#[test]
fn a_client_id_change_deletes_the_grant() {
    let h = Harness::seeded();
    h.tokens.set_client_id(CLIENT).unwrap();
    assert!(h.stored().is_some());
    h.tokens.set_client_id(OTHER_CLIENT).unwrap();
    assert!(h.stored().is_none());
    assert_eq!(h.tokens.phase(), ConnectionPhase::Setup);
    assert_eq!(
        h.tokens.access_token().unwrap_err(),
        SpotifyError::Unauthorized
    );
    assert_eq!(h.endpoint.refresh_count(), 0);

    // Connect with another ID also replaces the binding.
    let h = Harness::seeded();
    h.tokens.connect(OTHER_CLIENT).unwrap();
    assert!(h.stored().is_none());
    h.tokens.cancel();

    // A grant saved for another ID is deleted at load.
    let secrets = Arc::new(Secrets::default());
    let h = Harness::build(
        Some(record(OTHER_CLIENT, "refresh-1")),
        secrets,
        Some(CLIENT),
    );
    assert!(h.stored().is_none());
    assert_eq!(h.tokens.phase(), ConnectionPhase::Setup);
}

#[test]
fn an_invalid_client_id_is_refused() {
    let h = Harness::new(None);
    for id in ["", "not-a-client-id", "0123456789abcdef0123456789abcdeg"] {
        assert_eq!(
            h.tokens.connect(id).unwrap_err(),
            SpotifyError::InvalidClientId
        );
    }
    assert!(h.urls.try_recv().is_err());
}

#[test]
fn the_grant_ends_six_months_after_authorization() {
    let h = Harness::seeded();
    h.tokens.access_token().unwrap();
    h.clock.advance(AUTHORIZATION_LIFETIME - HOUR);
    h.tokens.access_token().unwrap();
    assert_eq!(h.endpoint.refresh_count(), 2);
    h.clock.advance(HOUR);
    assert_eq!(
        h.tokens.access_token().unwrap_err(),
        SpotifyError::Reconnect
    );
    assert_eq!(h.endpoint.refresh_count(), 2);
    assert_eq!(h.tokens.phase(), ConnectionPhase::Reconnect);
    assert!(h.stored().is_none());
}

#[test]
fn a_rotated_token_that_cannot_be_saved_asks_to_reconnect() {
    let h = Harness::seeded();
    h.secrets.fail_put.store(true, Ordering::SeqCst);
    h.endpoint
        .next_refresh(Ok(grant("access-1", Some("refresh-2"), None)));
    assert_eq!(
        h.tokens.access_token().unwrap_err(),
        SpotifyError::Reconnect
    );
    assert_eq!(h.tokens.phase(), ConnectionPhase::Reconnect);
    assert!(h.stored().is_none());
}

#[test]
fn an_unknown_record_version_asks_to_reconnect() {
    let secrets = Arc::new(Secrets::default());
    let mut old = record(CLIENT, "refresh-1");
    old.version = REFRESH_RECORD_VERSION + 1;
    SecretTokenStore(secrets.clone()).save(&old).unwrap();
    let h = Harness::build(None, secrets, Some(CLIENT));
    assert_eq!(h.tokens.phase(), ConnectionPhase::Reconnect);
    assert!(h.secrets.memory.get(ID, REFRESH_FIELD).unwrap().is_none());
    assert_eq!(
        h.tokens.access_token().unwrap_err(),
        SpotifyError::Reconnect
    );
}

#[test]
fn credential_values_print_redacted() {
    let printed = format!(
        "{:?} {:?}",
        record(CLIENT, "fixture-refresh"),
        AccessToken::new("fixture-access".into())
    );
    assert!(!printed.contains("fixture-refresh"), "{printed}");
    assert!(!printed.contains("fixture-access"), "{printed}");
}
