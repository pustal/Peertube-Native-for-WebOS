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
/// for the whole list. A visitor's are those followed on this TV ([`super::follows`]).
pub(super) fn subscribed_set(ctx: &Ctx<'_>, list: &Value) -> Result<HashSet<u64>, ApiError> {
    if !signed_in(ctx) {
        return Ok(list.as_array().into_iter().flatten().filter_map(id_of)
            .filter(|&n| super::follows::is_followed(ctx.server, n)).collect());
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
/// A visitor follows it on this TV instead ([`super::follows`]), the channel read once to keep
/// how it is listed. `false` when the channel is not known, or a visitor's limit is reached.
pub(super) fn subscribe(ctx: &Ctx<'_>, n: u64, on: bool) -> Result<bool, ApiError> {
    let Some(handle) = cache::channel(ctx.server, n).map(|c| c.handle) else { return Ok(false) };
    if !signed_in(ctx) {
        if on && !super::follows::is_followed(ctx.server, n) {
            let channel = ctx.get(&format!("/video-channels/{}", crate::catalog::urlenc_str(&handle)), &[])?;
            if !super::follows::set(ctx.server, n, Some(&channel)) {
                return Ok(false);
            }
        } else if !on {
            super::follows::set(ctx.server, n, None);
        }
        super::series::forget();
        return Ok(true);
    }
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

/// A page of the videos the account likes, the most recently liked first
/// (`/accounts/{name}/ratings?rating=like`, which only the account itself may read): `{total,
/// data: [{rating, video, createdAt}]}`. A visitor has none: `None`.
pub(super) fn liked_videos(ctx: &Ctx<'_>, start: i64, count: i64) -> Result<Option<Value>, ApiError> {
    let Some(account) = name(ctx)? else { return Ok(None) };
    let path = format!("/accounts/{}/ratings", crate::catalog::urlenc_str(&account));
    let params = [("rating", "like".to_string()), ("sort", "-createdAt".into()), ("start", start.to_string()), ("count", count.to_string())];
    Ok(Some(ctx.get(&path, &params)?))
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// *Favourites*' movies are the liked videos, the most recently liked first, each a favourite;
    /// a video deleted since is left out, episodes are none, and a visitor has none.
    #[test]
    fn favourite_movies_are_the_liked_videos() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = asked.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut c) = conn else { return };
                let mut req = Vec::new();
                let mut b = [0u8; 2048];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match c.read(&mut b) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => req.extend_from_slice(&b[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&req).to_string();
                let path = head.split(' ').nth(1).unwrap_or("").to_string();
                seen.lock().unwrap().push(path.clone());
                let answer = if path.starts_with("/api/v1/users/me") {
                    json!({ "id": 5, "username": "ana", "account": { "name": "ana" } })
                } else if path.starts_with("/api/v1/accounts/ana/ratings") {
                    json!({ "total": 3, "data": [
                        { "rating": "like", "createdAt": "2026-12-20T10:00:00Z", "video": { "id": 41, "uuid": "u41", "name": "Newest like", "duration": 60 } },
                        { "rating": "like", "createdAt": "2026-12-01T10:00:00Z", "video": null },
                        { "rating": "like", "createdAt": "2026-11-01T10:00:00Z", "video": { "id": 7, "uuid": "u7", "name": "Older like", "duration": 90 } },
                    ] })
                } else {
                    json!({ "total": 0, "data": [] })
                };
                let text = answer.to_string();
                let _ = c.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len()).as_bytes());
            }
        });
        let _serial = nj_base::testlock::serial();
        super::super::set_active_for_test(true);
        let origin = crate::catalog::Origin::parse(&format!("http://127.0.0.1:{port}")).unwrap();
        let token = super::super::auth::Token { access: "a".into(), refresh: "r".into(), expires_at: u64::MAX / 2 }.encode();
        let account = crate::catalog::Client::for_test(origin.clone(), &token);
        let visitor = crate::catalog::Client::for_test(origin, "");
        let ask = |client: &crate::catalog::Client, kind: &str| {
            let path = format!("/Items?userId=u&Recursive=true&Filters=IsFavorite&IncludeItemTypes={kind}&SortBy=SortName&SortOrder=Ascending&Limit=50");
            let reply = super::super::gateway::answer(client, &path, crate::http::Method::Get, None).expect("answered");
            serde_json::from_slice::<Value>(&reply.body).unwrap()
        };
        let movies = ask(&account, "Movie");
        let episodes = ask(&account, "Episode");
        let as_visitor = ask(&visitor, "Movie");
        super::super::set_active_for_test(false);
        let names: Vec<&str> = movies["Items"].as_array().unwrap().iter().filter_map(|i| i["Name"].as_str()).collect();
        assert_eq!(names, ["Newest like", "Older like"], "most recently liked first, the deleted one left out");
        assert!(movies["Items"].as_array().unwrap().iter().all(|i| i["UserData"]["IsFavorite"] == json!(true)));
        assert_eq!(movies["TotalRecordCount"], json!(3), "the instance's count");
        assert_eq!(episodes["Items"], json!([]), "not listed twice");
        assert_eq!(as_visitor["Items"], json!([]));
        let ratings: Vec<String> = asked.lock().unwrap().iter().filter(|p| p.contains("/ratings")).cloned().collect();
        assert_eq!(ratings.len(), 1, "only the signed-in movies ask: {ratings:?}");
        assert!(ratings[0].contains("rating=like") && ratings[0].contains("sort=-createdAt"), "{ratings:?}");
    }

    /// A visitor subscribes to a channel on this TV: the channel is read once and kept, shows as
    /// a favourite channel, adds *Subscriptions*, whose videos are its newest; unsubscribing
    /// undoes all of it. A like still needs an account.
    #[test]
    fn a_visitor_subscribes_on_this_tv() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = asked.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut c) = conn else { return };
                let mut req = Vec::new();
                let mut b = [0u8; 2048];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match c.read(&mut b) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => req.extend_from_slice(&b[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&req).to_string();
                let path = head.split(' ').nth(1).unwrap_or("").to_string();
                seen.lock().unwrap().push(path.clone());
                let answer = if path.starts_with("/api/v1/video-channels/films/videos") {
                    json!({ "total": 1, "data": [{ "id": 31, "uuid": "u31", "name": "Newest film", "duration": 60,
                        "publishedAt": "2026-12-20T10:00:00.000Z" }] })
                } else if path.starts_with("/api/v1/video-channels/films") {
                    json!({ "id": 12, "name": "films", "displayName": "Films", "followersCount": 4 })
                } else {
                    json!({ "total": 0, "data": [] })
                };
                let text = answer.to_string();
                let _ = c.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len()).as_bytes());
            }
        });
        let _serial = nj_base::testlock::serial();
        super::super::set_active_for_test(true);
        super::super::follows::reset_for_test();
        let origin = crate::catalog::Origin::parse(&format!("http://127.0.0.1:{port}")).unwrap();
        let visitor = crate::catalog::Client::for_test(origin, "");
        let server = super::super::media::server_of(&visitor);
        cache::put_channel(server, 12, cache::ChannelInfo { handle: "films".into(), avatar: None, banner: None });
        let channel = super::super::ids::series_guid(super::super::ids::Source::Channel(12)).unwrap();
        let send = |method: crate::http::Method, path: &str| {
            let reply = super::super::gateway::answer(&visitor, path, method, None).expect("answered");
            (reply.status, serde_json::from_slice::<Value>(&reply.body).unwrap_or(Value::Null))
        };
        let names = |v: &Value| -> Vec<String> { v["Items"].as_array().into_iter().flatten()
            .filter_map(|i| i["Name"].as_str().map(str::to_string)).collect() };
        let subscriptions = super::super::ids::guid(super::super::ids::Kind::View, super::super::ids::SUBSCRIPTIONS_VIEW);

        let (status, _) = send(crate::http::Method::Post, &format!("/UserFavoriteItems/{channel}"));
        assert_eq!(status, 200);
        let (_, favourites) = send(crate::http::Method::Get, "/Items?Filters=IsFavorite&IncludeItemTypes=Series&Recursive=true");
        assert_eq!(names(&favourites), ["Films"]);
        let (_, views) = send(crate::http::Method::Get, "/UserViews?userId=u");
        assert!(names(&views).contains(&"Subscriptions".to_string()), "{views}");
        let (_, feed) = send(crate::http::Method::Get, &format!("/Items?ParentId={subscriptions}&Recursive=true&Limit=20"));
        assert_eq!(names(&feed), ["Newest film"]);
        let video = super::super::ids::guid(super::super::ids::Kind::Video, 31);
        let (status, _) = send(crate::http::Method::Post, &format!("/UserFavoriteItems/{video}"));
        assert_eq!(status, 401, "a like needs an account");

        let (status, _) = send(crate::http::Method::Delete, &format!("/UserFavoriteItems/{channel}"));
        assert_eq!(status, 200);
        let (_, favourites) = send(crate::http::Method::Get, "/Items?Filters=IsFavorite&IncludeItemTypes=Series&Recursive=true");
        assert!(names(&favourites).is_empty());
        let (_, views) = send(crate::http::Method::Get, "/UserViews?userId=u");
        assert!(!names(&views).contains(&"Subscriptions".to_string()));
        super::super::follows::reset_for_test();
        super::super::set_active_for_test(false);
        let reads = asked.lock().unwrap().iter().filter(|p| p.starts_with("/api/v1/video-channels/films?") || *p == "/api/v1/video-channels/films").count();
        assert_eq!(reads, 1, "the channel is read once, to keep it: {:?}", asked.lock().unwrap());
    }
}
