use super::SpotifyError;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    time::{Duration, Instant},
};
use url::Url;

pub const REDIRECT_URI: &str = "http://127.0.0.1/spotify/callback";
const PATH: &str = "/spotify/callback";
pub(super) const ACCOUNTS: &str = "https://accounts.spotify.com";
pub(super) const SCOPES: &[&str] = &[
    "user-read-playback-state",
    "user-modify-playback-state",
    "user-library-read",
    "user-library-modify",
];
const HEADER_LIMIT: usize = 8192;
const TARGET_LIMIT: usize = 4096;
const CHECK: Duration = Duration::from_millis(25);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(180);

pub trait Browser: Send + Sync {
    fn open(&self, url: &Url) -> Result<(), SpotifyError>;
}

pub struct SystemBrowser;

impl Browser for SystemBrowser {
    fn open(&self, url: &Url) -> Result<(), SpotifyError> {
        crate::actions::open(url.as_str()).map_err(|_| SpotifyError::Browser)
    }
}

pub struct Authorization {
    pub code: String,
    pub verifier: String,
    pub redirect: String,
}

/// Accounts token response fields shared by the code and refresh grants.
/// An omitted scope or refresh token on refresh retains the previous value.
pub struct TokenGrant {
    pub access_token: super::tokens::AccessToken,
    pub refresh_token: Option<String>,
    pub expires_in: Duration,
    pub granted_scopes: Option<BTreeSet<String>>,
}

pub trait TokenEndpoint: Send + Sync {
    fn exchange(&self, client_id: &str, grant: &Authorization) -> Result<TokenGrant, SpotifyError>;
    fn refresh(&self, client_id: &str, refresh_token: &str) -> Result<TokenGrant, SpotifyError>;
}

fn random_parameter() -> Result<String, SpotifyError> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| SpotifyError::SignIn)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn authorization_url(client_id: &str, redirect: &str, state: &str, verifier: &str) -> Url {
    let mut url = Url::parse(&format!("{ACCOUNTS}/authorize")).expect("fixed Spotify URL");
    url.query_pairs_mut().extend_pairs([
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", redirect),
        ("scope", &SCOPES.join(" ")),
        ("state", state),
        ("code_challenge", &challenge(verifier)),
        ("code_challenge_method", "S256"),
    ]);
    url
}

/// Waits for consent on a worker. Keep the result in the token flow.
pub fn authorize(
    client_id: &str,
    browser: &dyn Browser,
    cancelled: impl Fn() -> bool,
) -> Result<Authorization, SpotifyError> {
    authorize_with_timeout(client_id, browser, cancelled, SIGN_IN_TIMEOUT)
}

fn authorize_with_timeout(
    client_id: &str,
    browser: &dyn Browser,
    cancelled: impl Fn() -> bool,
    timeout: Duration,
) -> Result<Authorization, SpotifyError> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| SpotifyError::SignIn)?;
    listener
        .set_nonblocking(true)
        .map_err(|_| SpotifyError::SignIn)?;
    let port = listener
        .local_addr()
        .map_err(|_| SpotifyError::SignIn)?
        .port();
    let host = format!("127.0.0.1:{port}");
    let mut redirect = Url::parse(REDIRECT_URI).expect("fixed loopback URI");
    redirect
        .set_port(Some(port))
        .map_err(|()| SpotifyError::SignIn)?;
    let redirect = redirect.to_string();
    let verifier = random_parameter()?;
    let state = random_parameter()?;
    let deadline = Instant::now() + timeout;
    if cancelled() {
        return Err(SpotifyError::Cancelled);
    }
    browser.open(&authorization_url(client_id, &redirect, &state, &verifier))?;
    loop {
        if cancelled() {
            return Err(SpotifyError::Cancelled);
        }
        if Instant::now() >= deadline {
            return Err(SpotifyError::SignInTimeout);
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let callback = read_callback(&mut stream, &host, &state, deadline, &cancelled);
                if let Some(result) = callback {
                    drop(listener);
                    respond(&mut stream, true);
                    return result.map(|code| Authorization {
                        code,
                        verifier,
                        redirect,
                    });
                }
                respond(&mut stream, false);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(CHECK),
            Err(_) => return Err(SpotifyError::SignIn),
        }
    }
}

fn read_callback(
    stream: &mut TcpStream,
    host: &str,
    state: &str,
    total: Instant,
    cancelled: &impl Fn() -> bool,
) -> Option<Result<String, SpotifyError>> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(CHECK)).ok()?;
    let deadline = total.min(Instant::now() + REQUEST_TIMEOUT);
    let mut buffer = [0; HEADER_LIMIT];
    let mut used = 0;
    while used < HEADER_LIMIT && Instant::now() < deadline && !cancelled() {
        match stream.read(&mut buffer[used..]) {
            Ok(0) => break,
            Ok(n) => {
                used += n;
                if buffer[..used].windows(4).any(|part| part == b"\r\n\r\n") {
                    return parse_callback(&buffer[..used], host, state);
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(_) => break,
        }
    }
    None
}

fn parse_callback(
    bytes: &[u8],
    expected_host: &str,
    expected_state: &str,
) -> Option<Result<String, SpotifyError>> {
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut request = httparse::Request::new(&mut headers);
    if !request.parse(bytes).ok()?.is_complete() || request.method != Some("GET") {
        return None;
    }
    let mut hosts = request
        .headers
        .iter()
        .filter(|h| h.name.eq_ignore_ascii_case("Host"));
    if hosts.next()?.value != expected_host.as_bytes() || hosts.next().is_some() {
        return None;
    }
    let target = request.path?;
    let (path, query) = target.split_once('?')?;
    if path != PATH || target.len() > TARGET_LIMIT || query.contains('#') {
        return None;
    }
    let (mut state, mut code, mut error) = (None, None, None);
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        let field = match key.as_ref() {
            "state" => &mut state,
            "code" => &mut code,
            "error" => &mut error,
            _ => continue,
        };
        if field.is_some() || value.is_empty() || value.chars().any(char::is_control) {
            return None;
        }
        *field = Some(value.into_owned());
    }
    if state.as_deref() != Some(expected_state) {
        return None;
    }
    match (code, error) {
        (Some(code), None) => Some(Ok(code)),
        (None, Some(_)) => Some(Err(SpotifyError::Denied)),
        _ => None,
    }
}

fn respond(stream: &mut TcpStream, accepted: bool) {
    let (status, body) = if accepted {
        ("200 OK", "Return to Open TouchDeck to continue.")
    } else {
        (
            "400 Bad Request",
            "Spotify sign-in could not use this request.",
        )
    };
    let _ = stream.set_write_timeout(Some(CHECK));
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nCache-Control: no-store\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len(),
    );
}
