//! The REST transport: one `GET`/`POST` per call to the instance's `/api/v1/…`, through the
//! client's own door ([`Client::peertube_send`]), so it takes the same transport, resolve pin and
//! send gate as every other request the app makes.
//!
//! Browsing needs no account, so nothing here carries a credential yet.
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

/// `GET /api/v1{path}{query}` and its JSON answer.
pub(crate) fn get(client: &Client, path: &str, params: &[(&str, String)]) -> Result<Value, ApiError> {
    let full = format!("/api/v1{path}{}", query(params));
    let reply = client.peertube_send(&full, Method::Get, &[crate::http::ACCEPT_JSON], None).ok_or(ApiError::Transport)?;
    read(reply.status, &reply.body, &full)
}

/// `POST /api/v1{path}` with a JSON body; the answer's JSON (`Null` for an empty answer, such as
/// the `204` a view report gets).
pub(crate) fn post(client: &Client, path: &str, body: &Value) -> Result<Value, ApiError> {
    let full = format!("/api/v1{path}");
    let bytes = serde_json::to_vec(body).map_err(|_| ApiError::Malformed)?;
    let headers = [crate::http::ACCEPT_JSON, "Content-Type: application/json"];
    let reply = client.peertube_send(&full, Method::Post, &headers, Some(&bytes)).ok_or(ApiError::Transport)?;
    read(reply.status, &reply.body, &full)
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
