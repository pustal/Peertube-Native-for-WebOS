//! **Signing in to a PeerTube account**: OAuth's password grant, and keeping its tokens fresh.
//!
//! PeerTube signs a user in the OAuth way (`docs.joinpeertube.org/api/rest-getting-started`):
//!
//! 1. `GET /api/v1/oauth-clients/local` gives the instance's own client id and secret (public: the
//!    web interface reads the same pair);
//! 2. `POST /api/v1/users/token` with `grant_type=password`, the username and the password answers
//!    an **access token** (good for a day) and a **refresh token** (good for two weeks);
//! 3. every signed-in call carries `Authorization: Bearer <access token>`;
//! 4. before the access token runs out, `grant_type=refresh_token` trades the refresh token for a
//!    new pair, and the old pair stops working.
//!
//! The password is sent once, in step 2, and never kept. What the app stores as its credential is
//! the pair and the access token's end, as one string ([`Token`]), kept where every other server's
//! credential is kept (the session store, mode 0600). Because a refresh replaces the pair, the new
//! one is written back to the store at once ([`adopt`]): a TV that restarted with the old pair
//! would find it refused.
//!
//! A visitor's credential is [`super::ANONYMOUS`]: nothing is sent and nothing is refreshed.
//!
//! The token endpoint is a credential in `crate::http`'s sense whatever its headers say (the
//! password is in its body), and so is the `Authorization` header, so over plain `http://` neither
//! leaves the TV until the viewer allowed it for that instance.
use super::api::ApiError;
use crate::catalog::Client;
use crate::http::Method;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// The prefix that marks a stored credential as a PeerTube token pair.
const PREFIX: &str = "pt1";
/// The separator between a token's parts: outside the token alphabet PeerTube uses (hex digits),
/// and safe in a URL, should the string ever end up in one.
const SEP: char = '~';
/// Refresh this long before the access token runs out, so a call never goes out with one that
/// expires on the way.
const REFRESH_MARGIN_S: u64 = 120;

/// A signed-in account's tokens, as the app stores them (`pt1~access~refresh~expires_at`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Token {
    pub(crate) access: String,
    pub(crate) refresh: String,
    /// When the access token runs out, in seconds since the Unix epoch.
    pub(crate) expires_at: u64,
}

impl Token {
    /// The stored form.
    pub(crate) fn encode(&self) -> String {
        format!("{PREFIX}{SEP}{}{SEP}{}{SEP}{}", self.access, self.refresh, self.expires_at)
    }

    /// A stored credential read back, or `None` for a visitor's (or anything else).
    pub(crate) fn parse(stored: &str) -> Option<Self> {
        let mut parts = stored.trim().split(SEP);
        if parts.next()? != PREFIX {
            return None;
        }
        let access = parts.next().filter(|s| !s.is_empty())?.to_string();
        let refresh = parts.next().filter(|s| !s.is_empty())?.to_string();
        let expires_at = parts.next()?.parse().ok()?;
        parts.next().is_none().then_some(Self { access, refresh, expires_at })
    }

    /// Whether the access token should be refreshed before use at `now` (seconds since the epoch).
    pub(crate) fn due(&self, now: u64) -> bool {
        now + REFRESH_MARGIN_S >= self.expires_at
    }

    /// The token pair an answer of the token endpoint carries, received at `now`.
    pub(crate) fn from_answer(answer: &Value, now: u64) -> Option<Self> {
        let access = answer["access_token"].as_str().filter(|s| !s.is_empty())?.to_string();
        let refresh = answer["refresh_token"].as_str().filter(|s| !s.is_empty())?.to_string();
        // PeerTube says how long the access token lives (`expires_in`, seconds; a day by default).
        let lives = answer["expires_in"].as_u64().unwrap_or(3600);
        Some(Self { access, refresh, expires_at: now + lives })
    }
}

/// Seconds since the Unix epoch.
pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Why a sign-in did not work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SignInError {
    /// The instance refused the username and password.
    Refused,
    /// The account has two-factor authentication on: the password was right, and a one-time code
    /// from the account's authenticator app is needed with it.
    NeedsCode,
    /// The one-time code sent was wrong (or already out of date).
    BadCode,
    /// The instance could not be reached, or answered something else.
    Api(ApiError),
}

impl From<ApiError> for SignInError {
    fn from(e: ApiError) -> Self {
        Self::Api(e)
    }
}

/// The instance's OAuth client (id and secret), per instance, read once per run.
fn oauth_client(client: &Client) -> Result<(String, String), ApiError> {
    static KNOWN: Mutex<Option<HashMap<String, (String, String)>>> = Mutex::new(None);
    let key = client.origin().server_url();
    if let Some(found) = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&key).cloned()) {
        return Ok(found);
    }
    let answer = super::api::get_without_account(client, "/oauth-clients/local", &[])?;
    let id = answer["client_id"].as_str().filter(|s| !s.is_empty()).ok_or(ApiError::Malformed)?.to_string();
    let secret = answer["client_secret"].as_str().filter(|s| !s.is_empty()).ok_or(ApiError::Malformed)?.to_string();
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(key, (id.clone(), secret.clone()));
    Ok((id, secret))
}

/// A form body (`application/x-www-form-urlencoded`) for `fields`.
pub(crate) fn form(fields: &[(&str, &str)]) -> String {
    fields.iter().map(|(k, v)| format!("{k}={}", crate::catalog::urlenc_str(v))).collect::<Vec<_>>().join("&")
}

/// The header a one-time code travels in (PeerTube's `OTP.HEADER_NAME`).
const OTP_HEADER: &str = "x-peertube-otp";

/// What a refused token call says about two-factor authentication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TwoFactor {
    /// Nothing: a refusal for another reason, or no refusal.
    None,
    /// `missing_two_factor`: the account needs a code and none was sent.
    Missing,
    /// `invalid_two_factor`: the code sent was wrong.
    Invalid,
}

/// Read a token answer's error for [`TwoFactor`]. PeerTube names it in the error's `code` (and,
/// in some versions, `type` or `name`), so the whole answer is searched.
pub(crate) fn two_factor_of(answer: &Value) -> TwoFactor {
    let text = answer.to_string();
    if text.contains("missing_two_factor") {
        TwoFactor::Missing
    } else if text.contains("invalid_two_factor") {
        TwoFactor::Invalid
    } else {
        TwoFactor::None
    }
}

/// One call to the token endpoint, with `grant` (the grant's own fields) and, for an account
/// with two-factor authentication, its one-time `code`.
fn token_call(client: &Client, grant: &[(&str, &str)], code: Option<&str>) -> Result<(i32, Value), ApiError> {
    let (id, secret) = oauth_client(client)?;
    let mut fields = vec![("client_id", id.as_str()), ("client_secret", secret.as_str())];
    fields.extend_from_slice(grant);
    let body = form(&fields);
    let otp = code.map(|c| format!("{OTP_HEADER}: {c}"));
    let mut headers = vec![crate::http::ACCEPT_JSON, "Content-Type: application/x-www-form-urlencoded"];
    headers.extend(otp.as_deref());
    let reply = client.peertube_send("/api/v1/users/token", Method::Post, &headers, Some(body.as_bytes()))
        .ok_or(ApiError::Transport)?;
    let answer: Value = crate::http::compression::parse(&reply.body).unwrap_or(Value::Null);
    Ok((reply.status, answer))
}

/// A one-time code as typed, or `None` when there is none to send: spaces (authenticator apps
/// show `123 456`) are dropped, and it must then be digits.
pub(crate) fn clean_code(typed: &str) -> Option<String> {
    let code: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
    (!code.is_empty() && code.chars().all(|c| c.is_ascii_digit())).then_some(code)
}

/// Sign `username` in with `password`, and for an account with two-factor authentication on, the
/// one-time `code` from its authenticator app. **Blocking.** The password and code are sent once
/// and not kept.
pub(crate) fn sign_in(client: &Client, username: &str, password: &str, code: Option<&str>) -> Result<Token, SignInError> {
    let grant = [("grant_type", "password"), ("username", username), ("password", password)];
    let (status, answer) = token_call(client, &grant, code)?;
    decide(status, &answer)
}

/// What a password grant's answer means: the account's tokens, or why not. A two-factor refusal
/// is told apart only when the answer's body arrives, which an https instance's does; over plain
/// http the transport keeps no body of a refusal, and it reads as a wrong password.
fn decide(status: i32, answer: &Value) -> Result<Token, SignInError> {
    if (200..300).contains(&status) {
        return Token::from_answer(answer, now()).ok_or(SignInError::Api(ApiError::Malformed));
    }
    match two_factor_of(answer) {
        TwoFactor::Missing => {
            nj_base::eventlog::log("peertube: the account has two-factor authentication on; asking for its code");
            return Err(SignInError::NeedsCode);
        }
        TwoFactor::Invalid => {
            nj_base::eventlog::log("peertube: the instance refused the one-time code");
            return Err(SignInError::BadCode);
        }
        TwoFactor::None => {}
    }
    nj_base::eventlog::log(&format!("peertube: the instance refused the username and password (status {status})"));
    if matches!(status, 400 | 401 | 403) { Err(SignInError::Refused) } else { Err(SignInError::Api(ApiError::Status(status))) }
}

/// Trade `token`'s refresh token for a new pair. **Blocking.**
fn refresh(client: &Client, token: &Token) -> Result<Token, ApiError> {
    let (status, answer) = token_call(client, &[("grant_type", "refresh_token"), ("refresh_token", token.refresh.as_str())], None)?;
    match status {
        200..=299 => Token::from_answer(&answer, now()).ok_or(ApiError::Malformed),
        // The refresh token ran out (two weeks unused) or was revoked: signing in again is the way.
        400 | 401 | 403 => Err(ApiError::Unauthorized),
        s => Err(ApiError::Status(s)),
    }
}

/// Go on with `token`: `client` sends it from the next call, and the kept sign-in that held `old`
/// is updated and written, so the next start signs in with it too.
pub(crate) fn adopt(client: &Client, old: &str, token: &Token) {
    let encoded = token.encode();
    client.set_token(&encoded);
    if let Some(mut stored) = crate::jf::store::current().filter(|s| s.token == old) {
        stored.token = encoded;
        crate::jf::store::set_live(Some(stored));
        let roster = crate::jf::store::roster();
        let _ = nj_base::storage_worker::submit_retained(move || crate::jf::store::persist(&roster));
    }
}

/// Only one refresh at a time: two calls that find the token due together must not both spend the
/// same refresh token (the second would be refused, and sign the viewer out).
static REFRESHING: Mutex<()> = Mutex::new(());

/// The stored credentials whose refresh the instance refused in this run. Such a sign-in is over:
/// asking again on every request would only fail again, each time a round trip slower (a screen
/// waiting on its answers looks hung). The app browses as a visitor instead until someone signs in
/// again, which stores a different credential. Kept in memory only: after a restart the kept
/// sign-in is tried once more.
static REFUSED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Whether the instance refused the refresh of `stored` in this run.
fn refused(stored: &str) -> bool {
    REFUSED.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|r| r == stored)
}

/// Set `stored` aside: its refresh was refused. Logged once.
fn set_refused(stored: &str) {
    let mut list = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
    if !list.iter().any(|r| r == stored) {
        list.push(stored.to_owned());
        nj_base::eventlog::log("peertube: the instance refused the sign-in; browsing as a visitor until you sign in again");
    }
}

/// The `Authorization` header for `client`'s next call, refreshing the tokens first when they are
/// due; `None` for a visitor. `force` refreshes whatever the clock says (the instance refused the
/// access token). **Blocking** when it refreshes.
///
/// A sign-in whose refresh the instance refused ([`set_refused`]) sends nothing from then on, as
/// a visitor's does.
pub(crate) fn bearer(client: &Client, force: bool) -> Result<Option<String>, ApiError> {
    let stored = client.current_token();
    let Some(token) = Token::parse(&stored) else { return Ok(None) };
    if refused(&stored) {
        return Ok(None);
    }
    if !force && !token.due(now()) {
        return Ok(Some(format!("Authorization: Bearer {}", token.access)));
    }
    let _one = REFRESHING.lock().unwrap_or_else(|e| e.into_inner());
    // Another call may have refreshed while this one waited.
    let latest = client.current_token();
    if latest != stored {
        if let Some(t) = Token::parse(&latest) {
            return Ok(Some(format!("Authorization: Bearer {}", t.access)));
        }
    }
    let fresh = match refresh(client, &token) {
        Ok(fresh) => fresh,
        // Refused outright: the sign-in is over for this run.
        Err(ApiError::Unauthorized) => {
            set_refused(&stored);
            return Ok(None);
        }
        Err(e) => {
            nj_base::eventlog::log(&format!("peertube: could not refresh the sign-in ({e:?}); trying again on a later request"));
            return Err(e);
        }
    };
    adopt(client, &stored, &fresh);
    nj_base::eventlog::log("peertube: the sign-in was refreshed");
    Ok(Some(format!("Authorization: Bearer {}", fresh.access)))
}

/// Set `client`'s sign-in aside for this run: the instance refused even a freshly refreshed access
/// token, so it will refuse the next one too ([`set_refused`]).
pub(crate) fn give_up(client: &Client) {
    let stored = client.current_token();
    if Token::parse(&stored).is_some() {
        set_refused(&stored);
    }
}

/// Whether `client` is signed in to an account (not a visitor): it holds an account's tokens, and
/// the instance has not refused them in this run.
pub(crate) fn signed_in(client: &Client) -> bool {
    let stored = client.current_token();
    Token::parse(&stored).is_some() && !refused(&stored)
}

/// Tell the instance to forget the access token (sign-out). Best effort: a failure is logged.
pub(crate) fn revoke(client: &Client) {
    if !signed_in(client) {
        return;
    }
    if let Err(e) = super::api::post(client, "/users/revoke-token", &serde_json::json!({})) {
        nj_base::eventlog::log(&format!("peertube: the instance did not revoke the sign-in ({e:?})"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_token_pair_round_trips_through_its_stored_form() {
        let t = Token { access: "a1b2".into(), refresh: "c3d4".into(), expires_at: 1_800_000_000 };
        assert_eq!(t.encode(), "pt1~a1b2~c3d4~1800000000");
        assert_eq!(Token::parse(&t.encode()), Some(t));
    }

    #[test]
    fn a_visitor_and_malformed_credentials_are_no_token() {
        assert_eq!(Token::parse(super::super::ANONYMOUS), None);
        assert_eq!(Token::parse(""), None);
        assert_eq!(Token::parse("pt1~a~~5"), None, "an empty refresh token");
        assert_eq!(Token::parse("pt1~a~b~soon"), None);
        assert_eq!(Token::parse("pt1~a~b~5~extra"), None);
    }

    #[test]
    fn a_token_is_refreshed_a_little_before_it_runs_out() {
        let t = Token { access: "a".into(), refresh: "b".into(), expires_at: 10_000 };
        assert!(!t.due(10_000 - REFRESH_MARGIN_S - 1));
        assert!(t.due(10_000 - REFRESH_MARGIN_S));
        assert!(t.due(20_000));
    }

    #[test]
    fn the_token_answer_gives_the_pair_and_its_end() {
        let answer = json!({ "token_type": "Bearer", "access_token": "x", "refresh_token": "y", "expires_in": 86400, "refresh_token_expires_in": 1209600 });
        assert_eq!(Token::from_answer(&answer, 100), Some(Token { access: "x".into(), refresh: "y".into(), expires_at: 86500 }));
        assert_eq!(Token::from_answer(&json!({ "error": "invalid_grant" }), 100), None);
    }

    #[test]
    fn the_form_encodes_every_value() {
        assert_eq!(form(&[("grant_type", "password"), ("password", "p&ss w=rd")]), "grant_type=password&password=p%26ss%20w%3Drd");
    }

    /// PeerTube names the two-factor refusal in its error: no code, or a wrong one.
    #[test]
    fn a_two_factor_refusal_says_which() {
        let missing = serde_json::json!({ "code": "missing_two_factor", "error": "Missing two factor header", "status": 401 });
        let invalid = serde_json::json!({ "type": "invalid_two_factor", "detail": "Invalid two factor header" });
        assert_eq!(two_factor_of(&missing), TwoFactor::Missing);
        assert_eq!(two_factor_of(&invalid), TwoFactor::Invalid);
        assert_eq!(two_factor_of(&serde_json::json!({ "code": "invalid_grant" })), TwoFactor::None);
    }

    /// Each two-factor refusal of the token endpoint (as an https instance's answer carries it)
    /// becomes the sign-in error that reaches the gateway, and the gateway's refusal reads back on
    /// the Jellyfin side as the error the sign-in screen acts on.
    #[test]
    fn the_screen_hears_which_two_factor_refusal_it_was() {
        use crate::jf::auth::{two_factor_error_for_test, AuthError};
        let refusal = |code: &str| decide(401, &json!({ "code": code, "status": 401 }));
        assert_eq!(refusal("missing_two_factor").unwrap_err(), SignInError::NeedsCode);
        assert_eq!(refusal("invalid_two_factor").unwrap_err(), SignInError::BadCode);
        assert_eq!(refusal("invalid_grant").unwrap_err(), SignInError::Refused);
        let needs = super::super::gateway::two_factor_refusal_for_test(crate::jf::auth::TWO_FACTOR_REQUIRED);
        let bad = super::super::gateway::two_factor_refusal_for_test(crate::jf::auth::TWO_FACTOR_INVALID);
        assert_eq!((needs.status, two_factor_error_for_test(&needs.body)), (401, Some(AuthError::NeedsCode)));
        assert_eq!((bad.status, two_factor_error_for_test(&bad.body)), (401, Some(AuthError::BadCode)));
        assert_eq!(two_factor_error_for_test(b""), None, "a plain refusal is the wrong password");
    }

    /// An authenticator app shows `123 456`: the spaces go, and only digits are sent.
    #[test]
    fn a_typed_code_is_its_digits() {
        assert_eq!(clean_code(" 123 456 ").as_deref(), Some("123456"));
        assert_eq!(clean_code(""), None);
        assert_eq!(clean_code("12a456"), None, "not a code: nothing is sent");
    }

    /// The sign-in screen's request (`POST /Users/AuthenticateByName`), answered through the
    /// gateway by a local server standing in for an instance with a two-factor account: the code
    /// travels in `x-peertube-otp` (spaces dropped) and the right one signs in; without one, or
    /// with a wrong one, the sign-in is refused. The stand-in is plain http, whose transport keeps
    /// no body of a refusal, so which refusal it was is pinned by
    /// [`the_screen_hears_which_two_factor_refusal_it_was`] instead.
    #[test]
    fn a_two_factor_account_signs_in_with_its_code() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let otps = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = otps.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut c) = conn else { return };
                let mut req = Vec::new();
                let mut b = [0u8; 4096];
                let head_end = loop {
                    let Ok(n) = c.read(&mut b) else { break None };
                    if n == 0 { break None; }
                    req.extend_from_slice(&b[..n]);
                    if let Some(i) = req.windows(4).position(|w| w == b"\r\n\r\n") { break Some(i + 4); }
                };
                let Some(head_end) = head_end else { continue };
                let head = String::from_utf8_lossy(&req[..head_end]).to_string();
                let length: usize = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0))).unwrap_or(0);
                while req.len() < head_end + length {
                    let Ok(n) = c.read(&mut b) else { break };
                    if n == 0 { break; }
                    req.extend_from_slice(&b[..n]);
                }
                let path = head.split(' ').nth(1).unwrap_or("").to_string();
                let otp = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("x-peertube-otp:").map(|v| v.trim().to_string()));
                let (status, answer) = if path.starts_with("/api/v1/oauth-clients/local") {
                    ("200 OK", serde_json::json!({ "client_id": "cid", "client_secret": "cs" }))
                } else if path.starts_with("/api/v1/users/token") {
                    seen.lock().unwrap().push(otp.clone().unwrap_or_default());
                    match otp.as_deref() {
                        None => ("401 Unauthorized", serde_json::json!({ "code": "missing_two_factor", "status": 401 })),
                        Some("123456") => ("200 OK", serde_json::json!({ "access_token": "a", "refresh_token": "r", "expires_in": 86400 })),
                        Some(_) => ("401 Unauthorized", serde_json::json!({ "code": "invalid_two_factor", "status": 401 })),
                    }
                } else if path.starts_with("/api/v1/users/me") {
                    ("200 OK", serde_json::json!({ "id": 5, "username": "ana", "account": { "name": "ana", "displayName": "Ana" } }))
                } else {
                    ("404 Not Found", serde_json::json!({}))
                };
                let text = answer.to_string();
                let _ = c.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len()).as_bytes());
            }
        });
        let _serial = nj_base::testlock::serial();
        super::super::set_active_for_test(true);
        let origin = crate::catalog::Origin::parse(&format!("http://127.0.0.1:{port}")).unwrap();
        let client = crate::catalog::Client::for_test(origin, "");
        let sign_in = |code: Option<&str>| {
            let mut body = serde_json::json!({ "Username": "ana", "Pw": "secret" });
            if let Some(code) = code {
                body["OneTimeCode"] = serde_json::json!(code);
            }
            let body = body.to_string();
            super::super::gateway::answer(&client, "/Users/AuthenticateByName", Method::Post, Some(body.as_bytes())).expect("answered")
        };
        let missing = sign_in(None);
        let wrong = sign_in(Some("111111"));
        let right = sign_in(Some("123 456"));
        super::super::set_active_for_test(false);
        assert_eq!((missing.status, wrong.status), (401, 401));
        assert_eq!(right.status, 200, "{}", String::from_utf8_lossy(&right.body));
        let answer: Value = serde_json::from_slice(&right.body).unwrap();
        assert!(Token::parse(answer["AccessToken"].as_str().unwrap()).is_some(), "the account's tokens: {answer}");
        assert_eq!(*otps.lock().unwrap(), ["", "111111", "123456"], "the code goes in its header, spaces dropped");
    }

    /// A local server standing in for an instance, answering each request by its path with
    /// `answer(path) -> (status line, JSON)`. Its port, and a count of the token requests it saw.
    fn stand_in(answer: fn(&str) -> (&'static str, Value)) -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let tokens = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = tokens.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut c) = conn else { return };
                let mut req = Vec::new();
                let mut b = [0u8; 4096];
                let head_end = loop {
                    let Ok(n) = c.read(&mut b) else { break None };
                    if n == 0 { break None; }
                    req.extend_from_slice(&b[..n]);
                    if let Some(i) = req.windows(4).position(|w| w == b"\r\n\r\n") { break Some(i + 4); }
                };
                let Some(head_end) = head_end else { continue };
                let head = String::from_utf8_lossy(&req[..head_end]).to_string();
                let length: usize = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0))).unwrap_or(0);
                while req.len() < head_end + length {
                    let Ok(n) = c.read(&mut b) else { break };
                    if n == 0 { break; }
                    req.extend_from_slice(&b[..n]);
                }
                let path = head.split(' ').nth(1).unwrap_or("").to_string();
                if path.starts_with("/api/v1/users/token") {
                    seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                let (status, body) = answer(&path);
                let text = body.to_string();
                let _ = c.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len()).as_bytes());
            }
        });
        (port, tokens)
    }

    /// An instance that grants tokens for the right password and refuses every signed-in request
    /// with them, refreshes included (`401` / `400`).
    fn refusing_instance(path: &str) -> (&'static str, Value) {
        if path.starts_with("/api/v1/oauth-clients/local") {
            ("200 OK", json!({ "client_id": "cid", "client_secret": "cs" }))
        } else if path.starts_with("/api/v1/users/token") {
            // The password grant is granted; a refresh is refused (the request body says which,
            // but a refused refresh is all a later call can get).
            ("200 OK", json!({ "access_token": "a", "refresh_token": "r", "expires_in": 86400 }))
        } else if path.starts_with("/api/v1/users/me") {
            ("401 Unauthorized", json!({ "code": "unauthorized_request", "status": 401 }))
        } else if path.starts_with("/api/v1/videos") {
            ("200 OK", json!({ "total": 0, "data": [] }))
        } else {
            ("404 Not Found", json!({}))
        }
    }

    /// **A sign-in the app cannot name is not adopted**: the password is accepted, but the account
    /// cannot then be read with the new token (asked twice); the sign-in screen hears so, with the
    /// account request's status, rather than opening Home as someone who looks signed out.
    #[test]
    fn a_password_whose_account_cannot_be_read_is_refused_with_its_status() {
        let (port, tokens) = stand_in(refusing_instance);
        let _serial = nj_base::testlock::serial();
        super::super::set_active_for_test(true);
        let origin = crate::catalog::Origin::parse(&format!("http://127.0.0.1:{port}")).unwrap();
        let client = crate::catalog::Client::for_test(origin, "");
        let body = json!({ "Username": "ana", "Pw": "secret" }).to_string();
        let reply = super::super::gateway::answer(&client, "/Users/AuthenticateByName", Method::Post, Some(body.as_bytes())).expect("answered");
        super::super::set_active_for_test(false);
        assert_eq!(reply.status, 502);
        assert_eq!(crate::jf::auth::account_unread_error_for_test(&reply.body), Some(crate::jf::auth::AuthError::AccountUnread(401)));
        assert_eq!(tokens.load(std::sync::atomic::Ordering::SeqCst), 1, "one password grant, no refresh");
        assert_eq!(crate::jf::auth::account_unread_error_for_test(b"{}"), None);
    }

    /// **A refused sign-in is tried once, not on every call**: an instance that refuses the
    /// account's token and then its refresh ends the sign-in for this run. The call goes on as a
    /// visitor's, later calls send no token and spend no refresh, and the app no longer counts
    /// itself signed in; a new sign-in is a new credential, and is tried.
    #[test]
    fn a_refused_sign_in_is_set_aside_for_the_run() {
        fn refuses_refreshes(path: &str) -> (&'static str, Value) {
            if path.starts_with("/api/v1/users/token") {
                ("400 Bad Request", json!({ "code": "invalid_grant" }))
            } else {
                refusing_instance(path)
            }
        }
        let (port, tokens) = stand_in(refuses_refreshes);
        let _serial = nj_base::testlock::serial();
        let origin = crate::catalog::Origin::parse(&format!("http://127.0.0.1:{port}")).unwrap();
        let held = Token { access: "a".into(), refresh: format!("r-{port}"), expires_at: now() + 86400 }.encode();
        let client = crate::catalog::Client::for_test(origin, &held);
        assert!(signed_in(&client));
        let first = super::super::api::get(&client, "/users/me/history/videos", &[]);
        assert!(first.is_err(), "the account's own list is not a visitor's");
        assert!(!signed_in(&client), "set aside");
        assert_eq!(bearer(&client, true).unwrap(), None, "no token is sent any more, even when asked to refresh");
        let videos = super::super::api::get(&client, "/videos", &[]);
        assert!(videos.is_ok(), "browsing goes on as a visitor: {videos:?}");
        assert_eq!(tokens.load(std::sync::atomic::Ordering::SeqCst), 1, "one refresh in all");
        let again = Token { access: "b".into(), refresh: format!("s-{port}"), expires_at: now() + 86400 }.encode();
        client.set_token(&again);
        assert!(signed_in(&client), "a new sign-in is tried afresh");
    }
}
