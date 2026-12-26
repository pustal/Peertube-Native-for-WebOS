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
    /// The account has two-factor authentication on, which this app does not ask for yet.
    TwoFactor,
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

/// One call to the token endpoint, with `grant` (the grant's own fields).
fn token_call(client: &Client, grant: &[(&str, &str)]) -> Result<(i32, Value, bool), ApiError> {
    let (id, secret) = oauth_client(client)?;
    let mut fields = vec![("client_id", id.as_str()), ("client_secret", secret.as_str())];
    fields.extend_from_slice(grant);
    let body = form(&fields);
    let headers = [crate::http::ACCEPT_JSON, "Content-Type: application/x-www-form-urlencoded"];
    let reply = client.peertube_send("/api/v1/users/token", Method::Post, &headers, Some(body.as_bytes()))
        .ok_or(ApiError::Transport)?;
    let answer: Value = crate::http::compression::parse(&reply.body).unwrap_or(Value::Null);
    // PeerTube answers a two-factor account's password grant with 401 and a body naming the
    // missing one-time code (`missing_two_factor`), recent versions also with an
    // `x-peertube-otp: required` header the reply does not keep.
    let two_factor = answer.to_string().contains("two_factor");
    Ok((reply.status, answer, two_factor))
}

/// Sign `username` in with `password`. **Blocking.** The password is sent once and not kept.
pub(crate) fn sign_in(client: &Client, username: &str, password: &str) -> Result<Token, SignInError> {
    let (status, answer, two_factor) = token_call(client, &[("grant_type", "password"), ("username", username), ("password", password)])?;
    if (200..300).contains(&status) {
        return Token::from_answer(&answer, now()).ok_or(SignInError::Api(ApiError::Malformed));
    }
    if two_factor {
        nj_base::eventlog::log("peertube: the account has two-factor authentication on, which this version cannot sign in with");
        return Err(SignInError::TwoFactor);
    }
    nj_base::eventlog::log(&format!("peertube: the instance refused the username and password (status {status})"));
    if matches!(status, 400 | 401 | 403) { Err(SignInError::Refused) } else { Err(SignInError::Api(ApiError::Status(status))) }
}

/// Trade `token`'s refresh token for a new pair. **Blocking.**
fn refresh(client: &Client, token: &Token) -> Result<Token, ApiError> {
    let (status, answer, _) = token_call(client, &[("grant_type", "refresh_token"), ("refresh_token", token.refresh.as_str())])?;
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

/// The `Authorization` header for `client`'s next call, refreshing the tokens first when they are
/// due; `None` for a visitor. `force` refreshes whatever the clock says (the instance refused the
/// access token). **Blocking** when it refreshes.
pub(crate) fn bearer(client: &Client, force: bool) -> Result<Option<String>, ApiError> {
    let stored = client.current_token();
    let Some(token) = Token::parse(&stored) else { return Ok(None) };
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
    let fresh = refresh(client, &token).inspect_err(|e| {
        nj_base::eventlog::log(&format!("peertube: could not refresh the sign-in ({e:?}); signing in again will be needed"));
    })?;
    adopt(client, &stored, &fresh);
    nj_base::eventlog::log("peertube: the sign-in was refreshed");
    Ok(Some(format!("Authorization: Bearer {}", fresh.access)))
}

/// Whether `client` is signed in to an account (not a visitor).
pub(crate) fn signed_in(client: &Client) -> bool {
    Token::parse(&client.current_token()).is_some()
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
}
