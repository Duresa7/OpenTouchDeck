//! Loopback listener, PKCE and Accounts transport tests. No real browser or Spotify.

use super::*;
use std::{
    net::{Shutdown, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::SystemTime,
};

pub(in crate::integrations::spotify) const CLIENT: &str = "0123456789abcdef0123456789abcdef";
const WAIT: Duration = Duration::from_secs(5);

pub(in crate::integrations::spotify) struct FakeClock {
    start: Instant,
    wall: SystemTime,
    offset: Mutex<Duration>,
}

impl FakeClock {
    pub(in crate::integrations::spotify) fn new() -> Arc<Self> {
        Arc::new(Self {
            start: Instant::now(),
            wall: SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000),
            offset: Mutex::new(Duration::ZERO),
        })
    }

    pub(in crate::integrations::spotify) fn advance(&self, by: Duration) {
        *self.offset.lock().unwrap() += by;
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Instant {
        self.start + *self.offset.lock().unwrap()
    }

    fn system(&self) -> SystemTime {
        self.wall + *self.offset.lock().unwrap()
    }
}

/// Records each authorize URL. It can fail, or jump the clock as a slow user would.
pub(in crate::integrations::spotify) struct FakeBrowser {
    opened: Mutex<Sender<Url>>,
    fail: bool,
    jump: Option<(Arc<FakeClock>, Duration)>,
}

impl FakeBrowser {
    pub(in crate::integrations::spotify) fn new() -> (Arc<Self>, Receiver<Url>) {
        Self::with(false, None)
    }

    fn with(fail: bool, jump: Option<(Arc<FakeClock>, Duration)>) -> (Arc<Self>, Receiver<Url>) {
        let (tx, rx) = mpsc::channel();
        let browser = Self {
            opened: Mutex::new(tx),
            fail,
            jump,
        };
        (Arc::new(browser), rx)
    }
}

impl Browser for FakeBrowser {
    fn open(&self, url: &Url) -> Result<(), SpotifyError> {
        let _ = self.opened.lock().unwrap().send(url.clone());
        if let Some((clock, by)) = &self.jump {
            clock.advance(*by);
        }
        if self.fail {
            Err(SpotifyError::Browser)
        } else {
            Ok(())
        }
    }
}

pub(in crate::integrations::spotify) fn challenge_of(verifier: &str) -> String {
    challenge(verifier)
}

pub(in crate::integrations::spotify) fn query(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
}

fn port(url: &Url) -> u16 {
    Url::parse(&query(url, "redirect_uri").unwrap())
        .unwrap()
        .port()
        .unwrap()
}

/// Sends raw bytes to the listener and returns its response, or the I/O failure.
fn send_raw(port: u16, request: &[u8]) -> std::io::Result<String> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(1))?;
    stream.set_read_timeout(Some(WAIT))?;
    stream.write_all(request)?;
    let mut response = String::new();
    stream.read_to_string(&mut response)?;
    Ok(response)
}

fn get(port: u16, target: &str, host: &str) -> std::io::Result<String> {
    send_raw(
        port,
        format!("GET {target} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes(),
    )
}

/// The browser's redirect to the runtime callback URI with `query`.
pub(in crate::integrations::spotify) fn send_callback(url: &Url, query: &str) -> String {
    let port = port(url);
    get(
        port,
        &format!("{PATH}?{query}"),
        &format!("127.0.0.1:{port}"),
    )
    .unwrap_or_else(|e| format!("I/O error: {e}"))
}

pub(in crate::integrations::spotify) fn ok(response: &str) -> bool {
    response.starts_with("HTTP/1.1 200 ")
}

fn rejected(response: &str) -> bool {
    response.starts_with("HTTP/1.1 400 ")
}

fn refused(port: u16) -> bool {
    get(port, PATH, &format!("127.0.0.1:{port}")).is_err()
}

struct Flow {
    urls: Receiver<Url>,
    result: Receiver<Result<Authorization, SpotifyError>>,
    cancel: Arc<AtomicBool>,
    clock: Arc<FakeClock>,
}

impl Flow {
    /// An attempt on any free port, so tests running in parallel never share a listener.
    fn start() -> Self {
        Self::on(0)
    }

    /// An attempt that tries `preferred` first, as sign-in tries the registered port.
    fn on(preferred: u16) -> Self {
        let clock = FakeClock::new();
        let (browser, urls) = FakeBrowser::new();
        Self::run_on(preferred, browser, urls, clock)
    }

    fn run(browser: Arc<FakeBrowser>, urls: Receiver<Url>, clock: Arc<FakeClock>) -> Self {
        Self::run_on(0, browser, urls, clock)
    }

    fn run_on(
        preferred: u16,
        browser: Arc<FakeBrowser>,
        urls: Receiver<Url>,
        clock: Arc<FakeClock>,
    ) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, result) = mpsc::channel();
        let (flag, time) = (cancel.clone(), clock.clone());
        thread::spawn(move || {
            let cancelled = || flag.load(Ordering::SeqCst);
            let _ = tx.send(authorize_on(
                preferred,
                CLIENT,
                browser.as_ref(),
                time.as_ref(),
                &cancelled,
            ));
        });
        Self {
            urls,
            result,
            cancel,
            clock,
        }
    }

    fn url(&self) -> Url {
        self.urls.recv_timeout(WAIT).expect("browser opened")
    }

    fn pending(&self) -> bool {
        matches!(self.result.try_recv(), Err(mpsc::TryRecvError::Empty))
    }

    fn finish(&self) -> Result<Authorization, SpotifyError> {
        self.result.recv_timeout(WAIT).expect("sign-in finished")
    }
}

fn valid(url: &Url) -> String {
    format!("code=fixture-code&state={}", query(url, "state").unwrap())
}

#[test]
fn s256_challenge_matches_the_rfc_7636_vector() {
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    assert_eq!(
        challenge(verifier),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
    assert!(!challenge("a").contains('='));
}

#[test]
fn verifier_and_state_are_independent_32_byte_base64url_values() {
    let first = random_parameter().unwrap();
    let second = random_parameter().unwrap();
    for value in [&first, &second] {
        assert_eq!(value.len(), 43);
        assert!(
            value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
    }
    assert_ne!(first, second);
}

#[test]
fn authorize_url_sends_runtime_redirect_and_challenge_but_never_the_verifier() {
    let flow = Flow::start();
    let url = flow.url();
    let port = port(&url);
    assert_eq!(url.origin().ascii_serialization(), ACCOUNTS);
    assert_eq!(url.path(), "/authorize");
    let names: Vec<_> = url
        .query_pairs()
        .map(|(name, _)| name.into_owned())
        .collect();
    assert_eq!(
        names,
        [
            "response_type",
            "client_id",
            "redirect_uri",
            "scope",
            "state",
            "code_challenge",
            "code_challenge_method"
        ]
    );
    assert_eq!(query(&url, "response_type").unwrap(), "code");
    assert_eq!(query(&url, "client_id").unwrap(), CLIENT);
    assert_eq!(
        query(&url, "redirect_uri").unwrap(),
        format!("http://127.0.0.1:{port}/spotify/callback")
    );
    assert_ne!(port, 0);
    assert_eq!(query(&url, "scope").unwrap(), SCOPES.join(" "));
    assert_eq!(query(&url, "code_challenge_method").unwrap(), "S256");

    assert!(ok(&send_callback(&url, &valid(&url))));
    let authorization = flow.finish().unwrap();
    assert_eq!(authorization.code, "fixture-code");
    assert_eq!(authorization.redirect, query(&url, "redirect_uri").unwrap());
    assert_eq!(
        query(&url, "code_challenge").unwrap(),
        challenge(&authorization.verifier)
    );
    assert!(!url.as_str().contains(&authorization.verifier));
    assert_ne!(query(&url, "state").unwrap(), authorization.verifier);
}

#[test]
fn the_redirect_uri_is_the_one_the_setup_steps_show() {
    assert_eq!(REDIRECT_URI, "http://127.0.0.1:43827/spotify/callback");
    let registered = Url::parse(REDIRECT_URI).unwrap();
    assert_eq!(registered.port(), Some(REDIRECT_PORT));
    assert_eq!(registered.path(), PATH);
    assert!(is_runtime_redirect(REDIRECT_URI));
    let copy = include_str!("../../../../../../../docs/copy.md");
    assert!(
        copy.contains(&format!("add `{REDIRECT_URI}` as a Redirect URI")),
        "docs/copy.md setup step 3 shows another URI"
    );
}

#[test]
fn a_free_preferred_port_is_the_one_sign_in_uses() {
    let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let flow = Flow::on(free);
    let url = flow.url();
    assert_eq!(port(&url), free);
    assert!(ok(&send_callback(&url, &valid(&url))));
    assert_eq!(
        flow.finish().unwrap().redirect,
        format!("http://127.0.0.1:{free}/spotify/callback")
    );
}

#[test]
fn a_taken_port_falls_back_to_a_free_one_that_the_redirect_names() {
    // Another program holds the preferred port for the whole attempt.
    let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let taken = held.local_addr().unwrap().port();
    let flow = Flow::on(taken);
    let url = flow.url();
    let bound = port(&url);
    assert_ne!(bound, taken);
    assert_ne!(bound, 0);
    assert_eq!(
        query(&url, "redirect_uri").unwrap(),
        format!("http://127.0.0.1:{bound}/spotify/callback")
    );
    // The Host check follows the bound port, not the one that was taken.
    let target = format!("{PATH}?{}", valid(&url));
    assert!(rejected(
        &get(bound, &target, &format!("127.0.0.1:{taken}")).unwrap()
    ));
    assert!(flow.pending());
    assert!(ok(&send_callback(&url, &valid(&url))));
    let authorization = flow.finish().unwrap();
    assert_eq!(authorization.redirect, query(&url, "redirect_uri").unwrap());
    drop(held);
}

#[test]
fn sign_in_still_listens_while_the_registered_port_is_held() {
    // Held here, or already by another test or program. Either way it's busy.
    let held = TcpListener::bind((Ipv4Addr::LOCALHOST, REDIRECT_PORT));
    let flow = Flow::on(REDIRECT_PORT);
    let url = flow.url();
    let bound = port(&url);
    if held.is_ok() {
        assert_ne!(bound, REDIRECT_PORT);
    }
    assert_eq!(
        query(&url, "redirect_uri").unwrap(),
        format!("http://127.0.0.1:{bound}/spotify/callback")
    );
    assert!(ok(&send_callback(&url, &valid(&url))));
    assert_eq!(
        flow.finish().unwrap().redirect,
        query(&url, "redirect_uri").unwrap()
    );
    drop(held);
}

#[test]
fn callback_page_is_fixed_and_not_cached() {
    let flow = Flow::start();
    let url = flow.url();
    let response = send_callback(&url, &valid(&url));
    assert!(ok(&response));
    let lower = response.to_ascii_lowercase();
    assert!(lower.contains("\r\ncache-control: no-store\r\n"));
    assert!(lower.contains("\r\ncontent-security-policy: default-src 'none'\r\n"));
    assert!(lower.contains("\r\nreferrer-policy: no-referrer\r\n"));
    assert!(!response.contains("fixture-code"));
    assert!(!response.contains(&query(&url, "state").unwrap()));
    assert!(!lower.contains("http://") && !lower.contains("https://") && !lower.contains("src="));
    flow.finish().unwrap();
}

#[test]
fn wrong_missing_or_duplicate_state_is_rejected_and_the_attempt_keeps_waiting() {
    let flow = Flow::start();
    let url = flow.url();
    let state = query(&url, "state").unwrap();
    for bad in [
        "code=fixture-code&state=wrong".to_owned(),
        "code=fixture-code".to_owned(),
        format!("code=fixture-code&state={state}&state={state}"),
        format!("code=fixture-code&state={state}&state=wrong"),
        format!("code=fixture-code&state={state}x"),
        "code=fixture-code&state=".to_owned(),
    ] {
        assert!(rejected(&send_callback(&url, &bad)), "{bad}");
        assert!(flow.pending(), "{bad}");
    }
    assert!(ok(&send_callback(&url, &valid(&url))));
    assert_eq!(flow.finish().unwrap().code, "fixture-code");
}

#[test]
fn callback_needs_exactly_one_of_code_or_error() {
    let flow = Flow::start();
    let url = flow.url();
    let state = query(&url, "state").unwrap();
    for bad in [
        format!("state={state}"),
        format!("code=fixture-code&error=access_denied&state={state}"),
        format!("code=fixture-code&code=fixture-other&state={state}"),
        format!("code=&state={state}"),
    ] {
        assert!(rejected(&send_callback(&url, &bad)), "{bad}");
        assert!(flow.pending(), "{bad}");
    }
    assert!(ok(&send_callback(
        &url,
        &format!("error=access_denied&state={state}")
    )));
    assert_eq!(flow.finish().unwrap_err(), SpotifyError::Denied);
}

#[test]
fn wrong_method_path_or_host_is_rejected() {
    let flow = Flow::start();
    let url = flow.url();
    let port = port(&url);
    let host = format!("127.0.0.1:{port}");
    let target = format!("{PATH}?{}", valid(&url));
    let requests = [
        format!("POST {target} HTTP/1.1\r\nHost: {host}\r\nContent-Length: 0\r\n\r\n"),
        format!("HEAD {target} HTTP/1.1\r\nHost: {host}\r\n\r\n"),
        format!(
            "GET {PATH}/?{} HTTP/1.1\r\nHost: {host}\r\n\r\n",
            valid(&url)
        ),
        format!(
            "GET /other?{} HTTP/1.1\r\nHost: {host}\r\n\r\n",
            valid(&url)
        ),
        format!("GET http://{host}{target} HTTP/1.1\r\nHost: {host}\r\n\r\n"),
        format!("GET {target} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"),
        format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:1\r\n\r\n"),
        format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
        format!("GET {target} HTTP/1.1\r\nHost: evil.example\r\n\r\n"),
        format!("GET {target} HTTP/1.1\r\n\r\n"),
        format!("GET {target} HTTP/1.1\r\nHost: {host}\r\nHost: {host}\r\n\r\n"),
    ];
    for request in &requests {
        let response = send_raw(port, request.as_bytes()).unwrap();
        assert!(rejected(&response), "{request}");
        assert!(flow.pending(), "{request}");
    }
    assert!(ok(&send_callback(&url, &valid(&url))));
    flow.finish().unwrap();
}

#[test]
fn oversized_target_and_headers_are_rejected() {
    let flow = Flow::start();
    let url = flow.url();
    let port = port(&url);
    let host = format!("127.0.0.1:{port}");
    let long = format!("{}&pad={}", valid(&url), "a".repeat(TARGET_LIMIT));
    assert!(rejected(
        &get(port, &format!("{PATH}?{long}"), &host).unwrap()
    ));
    assert!(flow.pending());

    let padding = "a".repeat(HEADER_LIMIT);
    let request = format!(
        "GET {PATH}?{} HTTP/1.1\r\nHost: {host}\r\nX-Pad: {padding}\r\n\r\n",
        valid(&url)
    );
    // The listener stops reading at the cap, so the client may see a reset instead.
    if let Ok(response) = send_raw(port, request.as_bytes()) {
        assert!(!ok(&response));
    }
    assert!(flow.pending());
    assert!(ok(&send_callback(&url, &valid(&url))));
    flow.finish().unwrap();
}

#[test]
fn sign_in_times_out_after_180_seconds() {
    let clock = FakeClock::new();
    let (browser, urls) = FakeBrowser::with(false, Some((clock.clone(), SIGN_IN_TIMEOUT)));
    let flow = Flow::run(browser, urls, clock);
    let url = flow.url();
    assert_eq!(flow.finish().unwrap_err(), SpotifyError::SignInTimeout);
    assert!(refused(port(&url)));
}

#[test]
fn a_stalled_request_is_dropped_after_two_seconds() {
    let flow = Flow::start();
    let url = flow.url();
    let port = port(&url);
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stalled = TcpStream::connect(address).unwrap();
    stalled.write_all(b"GET /spotify/callback?").unwrap();
    thread::sleep(Duration::from_millis(200));
    flow.clock
        .advance(REQUEST_TIMEOUT + Duration::from_millis(1));
    assert!(ok(&send_callback(&url, &valid(&url))));
    flow.finish().unwrap();
    let _ = stalled.shutdown(Shutdown::Both);
}

#[test]
fn cancel_ends_the_attempt_and_closes_the_listener() {
    let flow = Flow::start();
    let url = flow.url();
    flow.cancel.store(true, Ordering::SeqCst);
    assert_eq!(flow.finish().unwrap_err(), SpotifyError::Cancelled);
    assert!(refused(port(&url)));
}

#[test]
fn a_duplicate_callback_finds_the_listener_closed() {
    let flow = Flow::start();
    let url = flow.url();
    assert!(ok(&send_callback(&url, &valid(&url))));
    flow.finish().unwrap();
    assert!(refused(port(&url)));
}

#[test]
fn browser_failure_closes_the_listener() {
    let (browser, urls) = FakeBrowser::with(true, None);
    let flow = Flow::run(browser, urls, FakeClock::new());
    let url = flow.url();
    assert_eq!(flow.finish().unwrap_err(), SpotifyError::Browser);
    assert!(refused(port(&url)));
}

#[test]
fn credential_types_print_redacted() {
    let authorization = Authorization {
        code: "fixture-code".into(),
        verifier: "fixture-verifier".into(),
        redirect: "http://127.0.0.1:1234/spotify/callback".into(),
    };
    let grant = TokenGrant {
        access_token: AccessToken::new("fixture-access".into()),
        refresh_token: Some("fixture-refresh".into()),
        expires_in: Duration::from_secs(3600),
        granted_scopes: None,
    };
    let printed = format!("{authorization:?} {grant:?}");
    for secret in [
        "fixture-code",
        "fixture-verifier",
        "fixture-access",
        "fixture-refresh",
    ] {
        assert!(!printed.contains(secret), "{printed}");
    }
}

struct Captured {
    head: String,
    body: String,
}

/// One-shot local stand-in for the Accounts token endpoint.
fn token_server(response: String) -> (String, Receiver<Captured>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let mut bytes = Vec::new();
        let mut chunk = [0; 1024];
        let end = loop {
            let n = stream.read(&mut chunk).unwrap();
            bytes.extend_from_slice(&chunk[..n]);
            if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                break end + 4;
            }
        };
        let head = String::from_utf8(bytes[..end].to_vec()).unwrap();
        let length = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().unwrap())
            })
            .unwrap_or(0);
        while bytes.len() < end + length {
            let n = stream.read(&mut chunk).unwrap();
            bytes.extend_from_slice(&chunk[..n]);
        }
        let body = String::from_utf8(bytes[end..end + length].to_vec()).unwrap();
        stream.write_all(response.as_bytes()).unwrap();
        let _ = tx.send(Captured { head, body });
    });
    (origin, rx)
}

fn json_response(status: &str, extra: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

const GRANTED: &str = r#"{"access_token":"fixture-access","token_type":"Bearer","expires_in":3600,"refresh_token":"fixture-refresh","scope":"user-read-playback-state user-modify-playback-state"}"#;

fn form(body: &str) -> Vec<(String, String)> {
    url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect()
}

#[test]
fn exchange_posts_the_pkce_form_with_the_runtime_redirect() {
    let (origin, captured) = token_server(json_response("200 OK", "", GRANTED));
    let endpoint = HttpTokenEndpoint::with_origin(&origin);
    let redirect = "http://127.0.0.1:49152/spotify/callback";
    let grant = endpoint
        .exchange(
            CLIENT,
            &Authorization {
                code: "fixture-code".into(),
                verifier: "fixture-verifier".into(),
                redirect: redirect.into(),
            },
        )
        .unwrap();
    let request = captured.recv_timeout(WAIT).unwrap();
    assert!(request.head.starts_with("POST /api/token HTTP/1.1\r\n"));
    let head = request.head.to_ascii_lowercase();
    assert!(head.contains("\r\ncontent-type: application/x-www-form-urlencoded"));
    assert!(!head.contains("\r\nauthorization:"));
    assert_eq!(
        form(&request.body),
        [
            ("grant_type", "authorization_code"),
            ("code", "fixture-code"),
            ("redirect_uri", redirect),
            ("client_id", CLIENT),
            ("code_verifier", "fixture-verifier"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
    );
    assert_eq!(grant.access_token.expose(), "fixture-access");
    assert_eq!(grant.refresh_token.as_deref(), Some("fixture-refresh"));
    assert_eq!(grant.expires_in, Duration::from_secs(3600));
    assert_eq!(
        grant.granted_scopes.unwrap(),
        BTreeSet::from([
            "user-read-playback-state".to_owned(),
            "user-modify-playback-state".to_owned()
        ])
    );
}

#[test]
fn exchange_refuses_a_redirect_other_than_the_runtime_uri() {
    let endpoint = HttpTokenEndpoint::with_origin("http://127.0.0.1:9");
    for redirect in [
        "http://127.0.0.1/spotify/callback",
        "http://127.0.0.1:0/spotify/callback",
        "http://localhost:49152/spotify/callback",
        "http://127.0.0.1:49152/other",
        "https://127.0.0.1:49152/spotify/callback",
        "http://127.0.0.1:49152/spotify/callback?x=1",
    ] {
        let result = endpoint.exchange(
            CLIENT,
            &Authorization {
                code: "fixture-code".into(),
                verifier: "fixture-verifier".into(),
                redirect: redirect.into(),
            },
        );
        assert_eq!(result.unwrap_err(), SpotifyError::SignIn, "{redirect}");
    }
}

#[test]
fn refresh_posts_the_refresh_form_without_a_secret() {
    let body = r#"{"access_token":"fixture-access-2","token_type":"bearer","expires_in":3600}"#;
    let (origin, captured) = token_server(json_response("200 OK", "", body));
    let grant = HttpTokenEndpoint::with_origin(&origin)
        .refresh(CLIENT, "fixture-refresh")
        .unwrap();
    let request = captured.recv_timeout(WAIT).unwrap();
    assert!(request.head.starts_with("POST /api/token HTTP/1.1\r\n"));
    assert!(
        !request
            .head
            .to_ascii_lowercase()
            .contains("\r\nauthorization:")
    );
    assert_eq!(
        form(&request.body),
        [
            ("grant_type", "refresh_token"),
            ("refresh_token", "fixture-refresh"),
            ("client_id", CLIENT),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
    );
    assert_eq!(grant.access_token.expose(), "fixture-access-2");
    assert!(grant.refresh_token.is_none());
    assert!(grant.granted_scopes.is_none());
}

#[test]
fn token_errors_map_to_typed_values() {
    let (origin, _captured) = token_server(json_response(
        "400 Bad Request",
        "",
        r#"{"error":"invalid_grant","error_description":"fixture-refresh revoked"}"#,
    ));
    assert_eq!(
        HttpTokenEndpoint::with_origin(&origin)
            .refresh(CLIENT, "fixture-refresh")
            .unwrap_err(),
        SpotifyError::InvalidGrant
    );
    let (origin, _captured) = token_server(json_response(
        "429 Too Many Requests",
        "Retry-After: 7\r\n",
        "{}",
    ));
    assert_eq!(
        HttpTokenEndpoint::with_origin(&origin)
            .refresh(CLIENT, "fixture-refresh")
            .unwrap_err(),
        SpotifyError::RateLimited {
            retry_after: Some(Duration::from_secs(7))
        }
    );

    let parse = |status, body: &str| parse_token_response(status, None, body).unwrap_err();
    assert_eq!(
        parse(400, r#"{"error":"invalid_client"}"#),
        SpotifyError::InvalidClientId
    );
    assert_eq!(
        parse(400, r#"{"error":"invalid_request"}"#),
        SpotifyError::InvalidResponse
    );
    assert_eq!(parse(503, ""), SpotifyError::Transport);
    assert_eq!(parse(200, "not json"), SpotifyError::InvalidResponse);
    assert_eq!(
        parse(
            200,
            r#"{"access_token":"fixture-access","token_type":"mac","expires_in":3600}"#
        ),
        SpotifyError::InvalidResponse
    );
    assert_eq!(
        parse(
            200,
            r#"{"access_token":"","token_type":"Bearer","expires_in":3600}"#
        ),
        SpotifyError::InvalidResponse
    );
    assert_eq!(
        parse(
            200,
            r#"{"access_token":"fixture-access","token_type":"Bearer","expires_in":0}"#
        ),
        SpotifyError::InvalidResponse
    );
    let long = parse_token_response(
        200,
        None,
        r#"{"access_token":"fixture-access","token_type":"Bearer","expires_in":999999999}"#,
    )
    .unwrap();
    assert_eq!(long.expires_in, MAX_TOKEN_LIFETIME);
}
