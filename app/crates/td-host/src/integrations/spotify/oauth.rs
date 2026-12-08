//! Authorization Code with PKCE over a loopback listener, and the Accounts token transport.
//!
//! The verifier, code, state and tokens never reach logs, IPC or disk. Types that hold
//! them print redacted in `Debug`, and errors are typed values without service text.

use super::{
    SpotifyError,
    tokens::{AccessToken, Clock},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fmt,
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    time::{Duration, Instant},
};
use url::Url;

/// The Redirect URI the user registers in the Spotify Developer Dashboard, which refuses a
/// loopback URI without a port.
pub const REDIRECT_URI: &str = "http://127.0.0.1:43827/spotify/callback";
/// The port in [`REDIRECT_URI`]. Sign-in listens there first and takes any free port when
/// another program holds it; the authorize request and token exchange name the port it got.
pub const REDIRECT_PORT: u16 = 43827;
const PATH: &str = "/spotify/callback";
pub(super) const ACCOUNTS: &str = "https://accounts.spotify.com";
const TOKEN_PATH: &str = "/api/token";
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
pub(super) const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(180);
const TOKEN_TIMEOUT: Duration = Duration::from_secs(15);
const TOKEN_BODY_LIMIT: u64 = 64 * 1024;
/// Spotify issues one-hour tokens. A longer claim is treated as this bound.
const MAX_TOKEN_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);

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

impl fmt::Debug for Authorization {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Authorization")
            .field("redirect", &self.redirect)
            .finish_non_exhaustive()
    }
}

/// Accounts token response fields shared by the code and refresh grants.
/// An omitted scope or refresh token on refresh retains the previous value.
pub struct TokenGrant {
    pub access_token: AccessToken,
    pub refresh_token: Option<String>,
    pub expires_in: Duration,
    pub granted_scopes: Option<BTreeSet<String>>,
}

impl fmt::Debug for TokenGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenGrant")
            .field("refresh_token", &self.refresh_token.as_ref().map(|_| "…"))
            .field("expires_in", &self.expires_in)
            .field("granted_scopes", &self.granted_scopes)
            .finish_non_exhaustive()
    }
}

pub trait TokenEndpoint: Send + Sync {
    fn exchange(&self, client_id: &str, grant: &Authorization) -> Result<TokenGrant, SpotifyError>;
    fn refresh(&self, client_id: &str, refresh_token: &str) -> Result<TokenGrant, SpotifyError>;
}

/// Form posts to the fixed Accounts origin. PKCE sends no client secret or Basic credentials.
pub struct HttpTokenEndpoint {
    agent: ureq::Agent,
    url: String,
}

impl HttpTokenEndpoint {
    pub fn new() -> Self {
        Self::at(ACCOUNTS)
    }

    fn at(origin: &str) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(TOKEN_TIMEOUT))
            .max_redirects(0)
            .http_status_as_error(false)
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .build()
            .into();
        Self {
            agent,
            url: format!("{origin}{TOKEN_PATH}"),
        }
    }

    /// A local fixture origin. Production code can only reach `ACCOUNTS`.
    #[cfg(test)]
    pub(super) fn with_origin(origin: &str) -> Self {
        Self::at(origin)
    }

    fn post(&self, form: &[(&str, &str)]) -> Result<TokenGrant, SpotifyError> {
        let response = self
            .agent
            .post(&self.url)
            .header("Accept", "application/json")
            .send_form(form.iter().copied())
            .map_err(|_| SpotifyError::Transport)?;
        let status = response.status().as_u16();
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        let body = response
            .into_body()
            .into_with_config()
            .limit(TOKEN_BODY_LIMIT)
            .read_to_string()
            .map_err(|_| SpotifyError::Transport)?;
        parse_token_response(status, retry_after, &body)
    }
}

impl Default for HttpTokenEndpoint {
    fn default() -> Self {
        Self::new()
    }
}

impl TokenEndpoint for HttpTokenEndpoint {
    fn exchange(&self, client_id: &str, grant: &Authorization) -> Result<TokenGrant, SpotifyError> {
        if !is_runtime_redirect(&grant.redirect) {
            return Err(SpotifyError::SignIn);
        }
        self.post(&[
            ("grant_type", "authorization_code"),
            ("code", &grant.code),
            ("redirect_uri", &grant.redirect),
            ("client_id", client_id),
            ("code_verifier", &grant.verifier),
        ])
    }

    fn refresh(&self, client_id: &str, refresh_token: &str) -> Result<TokenGrant, SpotifyError> {
        self.post(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", client_id),
        ])
    }
}

#[derive(Deserialize)]
struct TokenBody {
    access_token: String,
    token_type: String,
    expires_in: u64,
    refresh_token: Option<String>,
    scope: Option<String>,
}

#[derive(Deserialize)]
struct ErrorBody {
    error: String,
}

fn token_text(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_graphic())
}

fn parse_token_response(
    status: u16,
    retry_after: Option<Duration>,
    body: &str,
) -> Result<TokenGrant, SpotifyError> {
    match status {
        200 => {}
        429 => return Err(SpotifyError::RateLimited { retry_after }),
        400 | 401 => {
            let error = serde_json::from_str::<ErrorBody>(body).map(|body| body.error);
            return Err(match error.as_deref() {
                Ok("invalid_grant") => SpotifyError::InvalidGrant,
                Ok("invalid_client" | "unauthorized_client") => SpotifyError::InvalidClientId,
                _ => SpotifyError::InvalidResponse,
            });
        }
        500..=599 => return Err(SpotifyError::Transport),
        _ => return Err(SpotifyError::InvalidResponse),
    }
    let body: TokenBody = serde_json::from_str(body).map_err(|_| SpotifyError::InvalidResponse)?;
    if !token_text(&body.access_token)
        || !body.token_type.eq_ignore_ascii_case("bearer")
        || body.expires_in == 0
    {
        return Err(SpotifyError::InvalidResponse);
    }
    let refresh_token = match body.refresh_token {
        Some(token) if token_text(&token) => Some(token),
        Some(token) if token.is_empty() => None,
        Some(_) => return Err(SpotifyError::InvalidResponse),
        None => None,
    };
    Ok(TokenGrant {
        access_token: AccessToken::new(body.access_token),
        refresh_token,
        expires_in: Duration::from_secs(body.expires_in).min(MAX_TOKEN_LIFETIME),
        granted_scopes: body
            .scope
            .map(|scope| scope.split_ascii_whitespace().map(str::to_owned).collect()),
    })
}

/// `http://127.0.0.1:<port>/spotify/callback`, the registered URI with the listener's port.
fn is_runtime_redirect(redirect: &str) -> bool {
    Url::parse(redirect).is_ok_and(|url| {
        url.scheme() == "http"
            && url.host_str() == Some("127.0.0.1")
            && url.port().is_some_and(|port| port != 0)
            && url.path() == PATH
            && url.query().is_none()
            && url.fragment().is_none()
            && url.username().is_empty()
            && url.password().is_none()
    })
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

/// Waits for consent on the caller's worker. The listener binds before the browser opens
/// and closes after the first valid terminal callback, cancellation, timeout or browser failure.
pub fn authorize(
    client_id: &str,
    browser: &dyn Browser,
    clock: &dyn Clock,
    cancelled: &dyn Fn() -> bool,
) -> Result<Authorization, SpotifyError> {
    authorize_on(REDIRECT_PORT, client_id, browser, clock, cancelled)
}

/// The loopback listener on `preferred`, or on any free port when that one is taken or refused.
fn bind(preferred: u16) -> Result<TcpListener, SpotifyError> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, preferred))
        .or_else(|_| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))
        .map_err(|_| SpotifyError::SignIn)
}

/// [`authorize`] with the port to try first. The redirect URI carries the port actually bound.
fn authorize_on(
    preferred: u16,
    client_id: &str,
    browser: &dyn Browser,
    clock: &dyn Clock,
    cancelled: &dyn Fn() -> bool,
) -> Result<Authorization, SpotifyError> {
    let listener = bind(preferred)?;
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
    let deadline = clock.now() + SIGN_IN_TIMEOUT;
    if cancelled() {
        return Err(SpotifyError::Cancelled);
    }
    browser.open(&authorization_url(client_id, &redirect, &state, &verifier))?;
    loop {
        if cancelled() {
            return Err(SpotifyError::Cancelled);
        }
        if clock.now() >= deadline {
            return Err(SpotifyError::SignInTimeout);
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let callback =
                    read_callback(&mut stream, &host, &state, deadline, clock, cancelled);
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
    clock: &dyn Clock,
    cancelled: &dyn Fn() -> bool,
) -> Option<Result<String, SpotifyError>> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(CHECK)).ok()?;
    let deadline = total.min(clock.now() + REQUEST_TIMEOUT);
    let mut buffer = [0; HEADER_LIMIT];
    let mut used = 0;
    while used < HEADER_LIMIT && clock.now() < deadline && !cancelled() {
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

/// `None` rejects the request and keeps listening. `Some` is a terminal callback.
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
    if target.len() > TARGET_LIMIT {
        return None;
    }
    let (path, query) = target.split_once('?')?;
    if path != PATH || query.contains('#') {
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

/// A fixed page: no external resources, no reflected input and nothing cached.
fn respond(stream: &mut TcpStream, accepted: bool) {
    let (status, text) = if accepted {
        ("200 OK", "Return to Open TouchDeck to finish.")
    } else {
        (
            "400 Bad Request",
            "Couldn't use this sign-in link. Return to Open TouchDeck and connect again.",
        )
    };
    let body = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>Open TouchDeck</title><p>{text}</p></html>"
    );
    let _ = stream.set_write_timeout(Some(CHECK));
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\n\
         Cache-Control: no-store\r\n\
         Pragma: no-cache\r\n\
         Content-Type: text/html; charset=utf-8\r\n\
         Content-Security-Policy: default-src 'none'\r\n\
         Referrer-Policy: no-referrer\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Connection: close\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len(),
    );
}

/// Also holds the fake clock and browser the token tests share.
#[cfg(test)]
pub(super) mod tests;
