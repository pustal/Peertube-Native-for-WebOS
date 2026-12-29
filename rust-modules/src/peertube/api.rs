//! The REST transport: one `GET`/`POST` per call to the instance's `/api/v1/…`, through the
//! client's own door ([`Client::peertube_send`]), so it takes the same transport, resolve pin and
//! send gate as every other request the app makes.
//!
//! A visitor's calls carry no credential. A signed-in account's carry `Authorization: Bearer`
//! ([`super::auth::bearer`]), refreshed when it is due; when the instance still refuses one, the
//! tokens are refreshed once more and the call is made again before the refusal is believed.
use crate::catalog::Client;
use crate::http::Method;
use serde_json::Value;

/// Why a call has no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ApiError {
    /// Nothing answered (or the client may not send to this server right now).
    Transport,
    /// The instance wants a credential, or refused the one sent (HTTP 401 or 403).
    Unauthorized,
    /// Any other HTTP status that is not a success (404 for a video that was deleted…).
    Status(i32),
    /// The answer is not the JSON the API promises.
    Malformed,
}

/// The query string for `params`: each value percent-encoded, empty values left out.
pub(crate) fn query(params: &[(&str, String)]) -> String {
    let parts: Vec<String> = params.iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| format!("{k}={}", crate::catalog::urlenc_str(v)))
        .collect();
    if parts.is_empty() { String::new() } else { format!("?{}", parts.join("&")) }
}

/// `GET /api/v1{path}{query}` and its JSON answer, as the signed-in account when there is one.
/// A request that lists videos ([`lists_videos`]) also carries the sensitive-videos choice
/// ([`nsfw`]), as the web app's every list does.
pub(crate) fn get(client: &Client, path: &str, params: &[(&str, String)]) -> Result<Value, ApiError> {
    let mut params = params.to_vec();
    if lists_videos(path) && !params.iter().any(|(k, _)| *k == "nsfw") {
        params.push(("nsfw", nsfw().into()));
    }
    let full = format!("/api/v1{path}{}", query(&params));
    call(client, &full, Method::Get, None, true)
}

/// The `nsfw` filter of a list of videos: `"both"` when sensitive videos are shown
/// (`Session::show_sensitive`, Settings), else `"false"`, which leaves them out. Sent on every
/// list, so the instance's own default for visitors, or the account's own policy, does not decide.
pub(crate) fn nsfw() -> &'static str {
    if crate::catalog::session::peek().show_sensitive { "both" } else { "false" }
}

/// Whether `path` lists videos and takes PeerTube's `nsfw` filter: all of them, a search, a
/// channel's, an account's, and the account's subscriptions. Not a playlist's, a history or
/// likes: what the viewer put there themselves.
pub(crate) fn lists_videos(path: &str) -> bool {
    let path = path.split('?').next().unwrap_or(path);
    matches!(path, "/videos" | "/search/videos" | "/users/me/subscriptions/videos")
        || ((path.starts_with("/video-channels/") || path.starts_with("/accounts/"))
            && path.ends_with("/videos")
            && path.matches('/').count() == 3)
}

/// [`get`] without the account's credential, whoever is signed in: for the few calls that must
/// not carry one (the instance's public OAuth client).
pub(crate) fn get_without_account(client: &Client, path: &str, params: &[(&str, String)]) -> Result<Value, ApiError> {
    let full = format!("/api/v1{path}{}", query(params));
    call(client, &full, Method::Get, None, false)
}

/// `POST /api/v1{path}` with a JSON body; the answer's JSON (`Null` for an empty answer, such as
/// the `204` a view report gets).
pub(crate) fn post(client: &Client, path: &str, body: &Value) -> Result<Value, ApiError> {
    send_json(client, Method::Post, path, body)
}

/// `PUT /api/v1{path}` with a JSON body (a rating).
pub(crate) fn put(client: &Client, path: &str, body: &Value) -> Result<Value, ApiError> {
    send_json(client, Method::Put, path, body)
}

/// `DELETE /api/v1{path}` (an unsubscription, a history entry).
pub(crate) fn delete(client: &Client, path: &str) -> Result<Value, ApiError> {
    call(client, &format!("/api/v1{path}"), Method::Delete, None, true)
}

fn send_json(client: &Client, method: Method, path: &str, body: &Value) -> Result<Value, ApiError> {
    let bytes = serde_json::to_vec(body).map_err(|_| ApiError::Malformed)?;
    call(client, &format!("/api/v1{path}"), method, Some(&bytes), true)
}

/// One call, with the account's credential when `as_account` and there is one. A refused access
/// token is refreshed once and the call made again. When the instance refuses even the fresh
/// one, the sign-in is set aside for this run (`auth::give_up`) and the call made as a visitor,
/// so no later call spends a refresh on it again.
fn call(client: &Client, full: &str, method: Method, body: Option<&[u8]>, as_account: bool) -> Result<Value, ApiError> {
    let auth = if as_account { super::auth::bearer(client, false)? } else { None };
    let reply = send(client, full, method, body, auth.as_deref()).ok_or(ApiError::Transport)?;
    if reply.status == 401 && auth.is_some() {
        let fresh = super::auth::bearer(client, true)?;
        let again = send(client, full, method, body, fresh.as_deref()).ok_or(ApiError::Transport)?;
        if again.status == 401 && fresh.is_some() {
            super::auth::give_up(client);
            let visitor = send(client, full, method, body, None).ok_or(ApiError::Transport)?;
            return read(visitor.status, &visitor.body, full);
        }
        return read(again.status, &again.body, full);
    }
    read(reply.status, &reply.body, full)
}

fn send(client: &Client, full: &str, method: Method, body: Option<&[u8]>, auth: Option<&str>) -> Option<crate::http::Reply> {
    let mut headers = vec![crate::http::ACCEPT_JSON];
    if body.is_some() {
        headers.push("Content-Type: application/json");
    }
    headers.extend(auth);
    client.peertube_send(full, method, &headers, body)
}

/// An answer's JSON, or the error its status means.
fn read(status: i32, body: &[u8], path: &str) -> Result<Value, ApiError> {
    if matches!(status, 401 | 403) {
        return Err(ApiError::Unauthorized);
    }
    if !(200..300).contains(&status) {
        // The path names what was asked (an id, a sort), never anything secret: no credential is sent.
        nj_base::eventlog::log(&format!("peertube: {} answered status {status}", path.split('?').next().unwrap_or(path)));
        return Err(ApiError::Status(status));
    }
    if body.is_empty() {
        return Ok(Value::Null);
    }
    crate::http::compression::parse(body).map_err(|_| ApiError::Malformed)
}

#[cfg(test)]
mod tests {
    /// Every list of videos takes the `nsfw` filter; a single video, a playlist's entries, the
    /// history and the likes do not.
    #[test]
    fn the_sensitive_videos_filter_goes_on_every_list_of_videos() {
        for path in ["/videos", "/search/videos", "/video-channels/films@example.org/videos", "/accounts/ana/videos",
                     "/users/me/subscriptions/videos", "/videos?start=0"] {
            assert!(lists_videos(path), "{path}");
        }
        for path in ["/videos/42", "/videos/42/comment-threads", "/video-playlists/7/videos", "/users/me/history/videos",
                     "/accounts/ana/ratings", "/video-channels/films/video-playlists", "/videos/categories"] {
            assert!(!lists_videos(path), "{path}");
        }
        let _g = nj_base::testlock::serial();
        assert_eq!(nsfw(), "false", "hidden unless Settings shows them");
    }

    use super::*;

    #[test]
    fn a_query_encodes_its_values_and_drops_empty_ones() {
        assert_eq!(query(&[("search", "tom & jerry".into()), ("count", "5".into()), ("sort", String::new())]),
            "?search=tom%20%26%20jerry&count=5");
        assert_eq!(query(&[]), "");
    }

    #[test]
    fn statuses_read_as_the_error_they_mean() {
        assert_eq!(read(401, b"", "/videos"), Err(ApiError::Unauthorized));
        assert_eq!(read(404, b"{}", "/videos/9"), Err(ApiError::Status(404)));
        assert_eq!(read(204, b"", "/videos/9/views"), Ok(Value::Null));
        assert_eq!(read(200, b"not json", "/config"), Err(ApiError::Malformed));
        assert_eq!(read(200, br#"{"total":0,"data":[]}"#, "/videos").unwrap()["total"], 0);
    }
}
