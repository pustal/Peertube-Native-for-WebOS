//! **What a signed-in account adds**: subscriptions, likes, watch history and its own playlists.
//!
//! Every function here is a no-op for a visitor (it answers "not subscribed", "not liked", "no
//! history"), so the rest of the adapter can ask without checking who is signed in.
//!
//! | The app's idea                  | PeerTube's                                                  |
//! | ------------------------------- | ----------------------------------------------------------- |
//! | a series' *Favourite* (a channel) | a subscription (`/users/me/subscriptions`)                |
//! | a video's *Favourite*           | a like (`PUT /videos/{id}/rate`)                            |
//! | the resume point                | the watch history (`userHistory.currentTime`), which the   |
//! |                                 | view reports keep ([`super::sessions`])                    |
//! | *Continue watching*             | `/users/me/history/videos`, stopped part-way               |
//! | marking a video unwatched       | removing it from the history                                |
//! | the *Subscriptions* library     | `/users/me/subscriptions/videos`                           |
//! | the *Playlists* library         | the account's own playlists (`/accounts/{name}/video-playlists`) |
use super::api::ApiError;
use super::auth;
use super::cache;
use super::convert::{id_of, text};
use super::gateway::Ctx;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Mutex;

/// Whether the viewer is signed in to an account on this instance.
pub(super) fn signed_in(ctx: &Ctx<'_>) -> bool {
    auth::signed_in(ctx.client)
}

/// The signed-in user (`/users/me`), read once per sign-in; `None` for a visitor.
pub(super) fn me(ctx: &Ctx<'_>) -> Result<Option<Value>, ApiError> {
    static KNOWN: Mutex<Option<(String, Value)>> = Mutex::new(None);
    let Some(token) = auth::Token::parse(&ctx.client.current_token()) else { return Ok(None) };
    // Keyed by the refresh token, which outlives the access token it is refreshed with: a
    // refresh does not make the account a different one.
    if let Some((key, v)) = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if *key == token.refresh {
            return Ok(Some(v.clone()));
        }
    }
    let v = ctx.get("/users/me", &[])?;
    // A refresh may have happened during the call; the newest pair keys the answer.
    let key = auth::Token::parse(&ctx.client.current_token()).map(|t| t.refresh).unwrap_or(token.refresh);
    *KNOWN.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, v.clone()));
    Ok(Some(v))
}

/// The signed-in account's name (its handle on this instance, as `/accounts/{name}` takes it).
pub(super) fn name(ctx: &Ctx<'_>) -> Result<Option<String>, ApiError> {
    Ok(me(ctx)?.and_then(|m| m["account"]["name"].as_str().or_else(|| m["username"].as_str()).map(str::to_string)))
}

/// A video in full (`/videos/{id}`). Signed in, the answer carries the account's watch history for
/// it, which [`super::convert::video`] turns into the resume point.
pub(super) fn video_details(ctx: &Ctx<'_>, video: u64) -> Result<Value, ApiError> {
    ctx.get(&format!("/videos/{video}"), &[])
}

// ---- subscriptions --------------------------------------------------------------------------

/// The handle of channel object `c` (`name@host`).
fn handle_of(c: &Value) -> Option<String> {
    let name = text(c, "name")?;
    Some(match text(c, "host") {
        Some(host) => format!("{name}@{host}"),
        None => name.to_string(),
    })
}

/// The channels among `list` (channel objects) the account is subscribed to, by number: one call
/// for the whole list. Empty for a visitor.
pub(super) fn subscribed_set(ctx: &Ctx<'_>, list: &Value) -> Result<HashSet<u64>, ApiError> {
    if !signed_in(ctx) {
        return Ok(HashSet::new());
    }
    let channels: Vec<(u64, String)> = list.as_array().into_iter().flatten()
        .filter_map(|c| Some((id_of(c)?, handle_of(c)?))).collect();
    if channels.is_empty() {
        return Ok(HashSet::new());
    }
    let params: Vec<(&str, String)> = channels.iter().map(|(_, h)| ("uris", h.clone())).collect();
    let answer = ctx.get("/users/me/subscriptions/exist", &params)?;
    Ok(channels.into_iter().filter(|(_, h)| answer[h.as_str()].as_bool() == Some(true)).map(|(n, _)| n).collect())
}

/// Whether the account is subscribed to channel object `c`.
pub(super) fn subscribed(ctx: &Ctx<'_>, c: &Value) -> Result<bool, ApiError> {
    let Some(n) = id_of(c) else { return Ok(false) };
    Ok(subscribed_set(ctx, &json!([c]))?.contains(&n))
}

/// Subscribe to (or unsubscribe from) channel `n`, whose handle must be known (`cache::channel`).
pub(super) fn subscribe(ctx: &Ctx<'_>, n: u64, on: bool) -> Result<bool, ApiError> {
    let Some(handle) = cache::channel(ctx.server, n).map(|c| c.handle) else { return Ok(false) };
    if on {
        super::api::post(ctx.client, "/users/me/subscriptions", &json!({ "uri": handle }))?;
    } else {
        super::api::delete(ctx.client, &format!("/users/me/subscriptions/{}", crate::catalog::urlenc_str(&handle)))?;
    }
    super::series::forget();
    Ok(true)
}

/// A page of the subscribed channels (`/users/me/subscriptions`, newest first).
pub(super) fn subscriptions(ctx: &Ctx<'_>, start: i64, count: i64) -> Result<Value, ApiError> {
    ctx.get("/users/me/subscriptions", &[("start", start.to_string()), ("count", count.to_string()), ("sort", "-createdAt".into())])
}

/// A page of the subscriptions' videos (`/users/me/subscriptions/videos`) in `sort`.
pub(super) fn subscription_videos(ctx: &Ctx<'_>, start: i64, count: i64, sort: &str) -> Result<Value, ApiError> {
    ctx.get("/users/me/subscriptions/videos", &[("start", start.to_string()), ("count", count.to_string()), ("sort", sort.to_string())])
}

// ---- likes ----------------------------------------------------------------------------------

/// Whether the account likes video `video`. `false` for a visitor.
pub(super) fn liked(ctx: &Ctx<'_>, video: u64) -> Result<bool, ApiError> {
    if !signed_in(ctx) {
        return Ok(false);
    }
    Ok(ctx.get(&format!("/users/me/videos/{video}/rating"), &[])?["rating"].as_str() == Some("like"))
}

/// Like (or stop liking) video `video`.
pub(super) fn rate(ctx: &Ctx<'_>, video: u64, like: bool) -> Result<(), ApiError> {
    super::api::put(ctx.client, &format!("/videos/{video}/rate"), &json!({ "rating": if like { "like" } else { "none" } }))?;
    Ok(())
}

// ---- watch history --------------------------------------------------------------------------

/// The account's most recently watched videos (`/users/me/history/videos`), each with its
/// `userHistory`. Empty for a visitor.
pub(super) fn history(ctx: &Ctx<'_>, count: i64) -> Result<Vec<Value>, ApiError> {
    if !signed_in(ctx) {
        return Ok(Vec::new());
    }
    let page = ctx.get("/users/me/history/videos", &[("count", count.to_string())])?;
    Ok(page["data"].as_array().cloned().unwrap_or_default())
}

/// Remove video `video` from the account's watch history (marking it unwatched). Best effort:
/// instances before PeerTube 6 have no such call, and the mark kept for this run still applies.
pub(super) fn forget_history(ctx: &Ctx<'_>, video: u64) {
    if !signed_in(ctx) {
        return;
    }
    if let Err(e) = super::api::delete(ctx.client, &format!("/users/me/history/videos/{video}")) {
        nj_base::eventlog::log(&format!("peertube: could not remove video {video} from the watch history ({e:?})"));
    }
}
