//! **The gateway**: answers each Jellyfin request the app makes from the PeerTube REST API.
//!
//! [`answer`] is called by `catalog::Client::jf_send` in place of a network request. It reads the
//! request (method, path and query, JSON body), makes the API calls it needs, and returns a reply
//! shaped like the one a Jellyfin server sends, so the caller cannot tell the difference. A
//! request with no PeerTube counterpart answers `404` and is logged (`peertube: no answer for …`),
//! which is how a gap shows up in the event log rather than as a wrong screen.
//!
//! What each request becomes:
//!
//! | Request                                   | From PeerTube                                           |
//! | ----------------------------------------- | ------------------------------------------------------- |
//! | `GET /System/Info/Public`                 | `/config` (the probe: is this a PeerTube instance?)     |
//! | `POST /Users/AuthenticateByName`          | the OAuth password grant ([`super::auth`]), or a        |
//! |                                           | visitor's sign-in with both fields empty                |
//! | `GET /Users/Me`                           | `/users/me`                                             |
//! | `GET /UserViews`                          | the libraries ([`convert::views`])                      |
//! | `GET /Items`                              | a library's videos (`/videos`, sorted per library), a   |
//! |                                           | search (`/search/videos`, `/search/video-channels`, and |
//! |                                           | Sepia Search when it is switched on),                   |
//! |                                           | the items named by `Ids`; channels and playlists are    |
//! |                                           | [`series`]'; signed in, the subscriptions' videos       |
//! | `GET /Items/{id}`                         | one video (`/videos/{id}`), channel, season or episode  |
//! | `GET /Items/Latest`                       | a library's newest (or trending) videos, or channels    |
//! | `GET /UserItems/Resume`                   | the videos stopped part-way: in the account's history,  |
//! |                                           | and in this run (those of other instances included)     |
//! | `GET /Shows/…`                            | a series' seasons, videos and next video ([`series`])   |
//! | `GET /Items/{id}/Similar`                 | the newest other videos of the same channel             |
//! | `GET /Items/Filters`, `/Items/Filters2`   | the instance's categories                               |
//! | `POST /Items/{id}/PlaybackInfo`           | the progressive file that fits the bitrate ceiling      |
//! | `POST /Sessions/Playing…`                 | resume point and view reports ([`super::sessions`])     |
//! | `POST`/`DELETE /UserPlayedItems/{id}`     | the watched mark; unwatched also leaves the history     |
//! | `POST`/`DELETE /UserFavoriteItems/{id}`   | a like (a video) or a subscription (a channel)          |
//! | `GET /Items?Filters=IsFavorite`            | the liked videos (`/accounts/{name}/ratings`) or the    |
//! |                                            | subscribed channels                                     |
//!
//! Requests for things PeerTube has nothing of (Live TV, Quick Connect, intros, media segments,
//! special features), or a visitor has nothing of (favourites, playlists), get the empty answer a
//! Jellyfin server without them gives.
use super::api::{self, ApiError};
use super::convert::{self, text};
use super::ids::{self, Kind};
use super::{account, auth, cache, media, playlists, remote, series, sessions};
use crate::catalog::Client;
use crate::http::{Method, Reply};
use serde_json::{json, Value};
use std::collections::HashMap;

/// The most videos one API call returns: PeerTube refuses a larger `count`.
pub(super) const PAGE_MAX: i64 = 100;

/// Answer one Jellyfin request from PeerTube. `None` when the instance could not be reached, which
/// the caller treats exactly like a network failure.
pub(crate) fn answer(client: &Client, path: &str, method: Method, body: Option<&[u8]>) -> Option<Reply> {
    let req = Request::parse(path, method, body);
    // A developer build logs what each screen asks for — the path and the names of its parameters,
    // never their values (a search) — which is how a screen's requests are mapped.
    #[cfg(feature = "devtriggers")]
    {
        let mut names: Vec<&str> = req.params.keys().map(String::as_str).collect();
        names.sort_unstable();
        nj_base::eventlog::log(&format!("peertube: {} /{} [{}]", method.as_str(), req.segments.join("/"), names.join(",")));
    }
    let server = media::server_of(client);
    let ctx = Ctx { client, server, server_id: ids::guid(Kind::Server, server) };
    let answer = match route(&ctx, &req) {
        Ok(reply) => Some(reply),
        Err(ApiError::Transport) => None,
        Err(ApiError::Unauthorized) => Some(status(401)),
        Err(ApiError::Status(code)) => Some(status(code)),
        Err(ApiError::Malformed) => Some(status(500)),
    };
    // A channel this request taught is written down, for a pin's sake after a restart.
    cache::keep_channels();
    answer
}

/// One parsed request.
pub(super) struct Request {
    pub(super) method: Method,
    /// The path's segments, without the query (`["Items", "Latest"]`).
    pub(super) segments: Vec<String>,
    /// The query parameters, keys lower-cased (Jellyfin's are case-insensitive), values decoded.
    pub(super) params: HashMap<String, String>,
    /// The JSON body, or `Null`.
    pub(super) body: Value,
}

impl Request {
    pub(super) fn parse(path: &str, method: Method, body: Option<&[u8]>) -> Self {
        let (p, q) = path.split_once('?').unwrap_or((path, ""));
        let segments = p.split('/').filter(|s| !s.is_empty()).map(str::to_string).collect();
        let params = q.split('&').filter_map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (!k.is_empty()).then(|| (k.to_ascii_lowercase(), percent_decode(v)))
        }).collect();
        let body = body.and_then(|b| serde_json::from_slice(b).ok()).unwrap_or(Value::Null);
        Self { method, segments, params, body }
    }

    pub(super) fn param(&self, key: &str) -> Option<&str> {
        self.params.get(key).map(String::as_str).filter(|v| !v.is_empty())
    }

    pub(super) fn int(&self, key: &str) -> Option<i64> {
        self.param(key)?.parse().ok()
    }

    /// A comma-separated list parameter.
    pub(super) fn list(&self, key: &str) -> Vec<String> {
        self.param(key).map(|v| v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect())
            .unwrap_or_default()
    }
}

/// What every handler needs.
pub(super) struct Ctx<'a> {
    pub(super) client: &'a Client,
    /// The instance's [`ids::server_number`], the key every remembered fact is filed under.
    pub(super) server: u64,
    /// The instance's item id.
    pub(super) server_id: String,
}

impl Ctx<'_> {
    pub(super) fn get(&self, path: &str, params: &[(&str, String)]) -> Result<Value, ApiError> {
        api::get(self.client, path, params)
    }

    /// A video from a list or page as a `Movie` listed under `view`.
    pub(super) fn video(&self, v: &Value, view: u64) -> Option<Value> {
        convert::video(v, self.server, &self.server_id, view)
    }
}

pub(super) type Answer = Result<Reply, ApiError>;

fn route(ctx: &Ctx<'_>, req: &Request) -> Answer {
    use Method::{Delete, Get, Post};
    let segs: Vec<&str> = req.segments.iter().map(String::as_str).collect();
    match (req.method, segs.as_slice()) {
        (Get, ["System", "Info", "Public"]) | (Get, ["System", "Info"]) => system_info(ctx),
        (Get, ["Users", "Public"]) => Ok(ok(json!([]))),
        (Post, ["Users", "AuthenticateByName"]) => authenticate(ctx, req),
        (Get, ["Users", "Me"]) => Ok(ok(user(account::me(ctx)?.as_ref(), &ctx.server_id))),
        (Post, ["Sessions", "Logout"]) => {
            auth::revoke(ctx.client);
            Ok(status(204))
        }
        (Post, ["Users", "Configuration"]) | (Post, ["Sessions", "Capabilities", ..]) => Ok(status(204)),
        (Get, ["QuickConnect", "Enabled"]) => Ok(ok(json!(false))),
        (_, ["QuickConnect", ..]) => Ok(status(401)),
        (Get, ["UserViews"]) => {
            let views = convert::views(&ctx.server_id, account::signed_in(ctx), super::follows::any(ctx.server));
            let n = views.len() as i64;
            Ok(ok(convert::query_result(views, n, 0)))
        }
        (Get, ["Items"]) => items(ctx, req),
        (Get, ["Items", "Latest"]) => latest(ctx, req),
        (Get, ["Items", "Filters"]) | (Get, ["Items", "Filters2"]) => filters(ctx, req),
        (Get, ["UserItems", "Resume"]) => resume(ctx, req),
        (Get, ["Items", id]) => item_page(ctx, id),
        (Get, ["Items", id, "Similar"]) => similar(ctx, req, id),
        (Get, ["Items", _, "SpecialFeatures"]) | (Get, ["Items", _, "LocalTrailers"]) => Ok(ok(json!([]))),
        (Get, ["Items", _, "Intros"]) | (Get, ["Items", _, "Collections"]) | (Get, ["Items", _, "ThemeMedia"]) => Ok(ok(empty())),
        (Post, ["Items", id, "PlaybackInfo"]) => playback_info(ctx, req, id),
        (Get, ["Persons"]) => Ok(ok(empty())),
        (Get, ["Shows", "NextUp"]) => series::next_up(ctx, req),
        (Get, ["Shows", id, "Seasons"]) => series::seasons(ctx, id),
        (Get, ["Shows", id, "Episodes"]) => series::episodes(ctx, req, id),
        (Get, ["Playlists", id]) => playlists::membership(ctx, id),
        (Get, ["Playlists", id, "Items"]) => playlists::entries(ctx, req, id),
        (Post, ["Playlists"]) => playlists::create(ctx, req),
        (Post, ["Playlists", id]) => playlists::update(ctx, req, id),
        (Post, ["Playlists", id, "Items"]) => playlists::add(ctx, req, id),
        (Delete, ["Playlists", id, "Items"]) => playlists::remove(ctx, req, id),
        (Post, ["Playlists", id, "Items", element, "Move", index]) => playlists::move_to(ctx, id, element, index),
        (Get, ["Shows", ..]) | (Get, ["LiveTv", ..]) | (Get, ["MediaSegments", _]) | (Get, ["Playlists", ..]) => Ok(ok(empty())),
        (Get, ["Localization", "Cultures"]) => Ok(ok(cultures())),
        (Post, ["Sessions", "Playing"]) => session(ctx, req, sessions::Report::Start),
        (Post, ["Sessions", "Playing", "Progress"]) | (Post, ["Sessions", "Playing", "Ping"]) => session(ctx, req, sessions::Report::Progress),
        (Post, ["Sessions", "Playing", "Stopped"]) => session(ctx, req, sessions::Report::Stop),
        (Delete, ["Videos", "ActiveEncodings"]) => Ok(status(204)),
        (Post, ["UserPlayedItems", id]) => played(ctx, id, true),
        (Delete, ["UserPlayedItems", id]) => played(ctx, id, false),
        (Post, ["UserFavoriteItems", id]) => favourite(ctx, id, true),
        (Delete, ["UserFavoriteItems", id]) => favourite(ctx, id, false),
        _ => {
            nj_base::eventlog::log(&format!("peertube: no answer for {} /{}", req.method.as_str(), req.segments.join("/")));
            Ok(status(404))
        }
    }
}

// ---- replies --------------------------------------------------------------------------------

pub(super) fn ok(v: Value) -> Reply {
    Reply { status: 200, body: serde_json::to_vec(&v).unwrap_or_default(), peer_pin: None }
}

pub(super) fn status(code: i32) -> Reply {
    Reply { status: code, body: Vec::new(), peer_pin: None }
}

/// `401` for an account with two-factor authentication on: `state` says whether its one-time code
/// is still to be typed or was wrong (`jf::auth::TWO_FACTOR`).
fn two_factor_refusal(state: &str) -> Reply {
    Reply { status: 401, body: json!({ crate::jf::auth::TWO_FACTOR: state }).to_string().into_bytes(), peer_pin: None }
}

/// [`two_factor_refusal`], for the sign-in tests.
#[cfg(test)]
pub(super) fn two_factor_refusal_for_test(state: &str) -> Reply {
    two_factor_refusal(state)
}

pub(super) fn empty() -> Value {
    convert::query_result(Vec::new(), 0, 0)
}

/// The languages menu (`/Localization/Cultures`), for the subtitle and audio preferences the
/// settings screen shows.
fn cultures() -> Value {
    json!([
        { "Name": "English", "DisplayName": "English", "TwoLetterISOLanguageName": "en", "ThreeLetterISOLanguageName": "eng", "ThreeLetterISOLanguageNames": ["eng"] },
    ])
}

// ---- instance and account -------------------------------------------------------------------

/// The probe: is this a PeerTube instance, and which version? `/config` is public on every
/// version, and only PeerTube answers it with a `serverVersion` and an `instance`.
fn system_info(ctx: &Ctx<'_>) -> Answer {
    let config = match ctx.get("/config", &[]) {
        Ok(c) => c,
        // A web server that is not PeerTube answers 404 (or a page that is not JSON).
        Err(ApiError::Status(_)) | Err(ApiError::Malformed) => return Ok(status(404)),
        Err(e) => return Err(e),
    };
    let Some(version) = text(&config, "serverVersion") else { return Ok(status(404)) };
    let name = config.get("instance").and_then(|i| text(i, "name")).unwrap_or("PeerTube");
    Ok(ok(json!({
        "ServerName": name,
        "Version": version,
        "ProductName": super::PRODUCT,
        "Id": ctx.server_id,
        "StartupWizardCompleted": true,
    })))
}

/// The viewer as Jellyfin's `UserDto`: the signed-in user (`me`, from `/users/me`), else a
/// visitor, who may watch everything public.
fn user(me: Option<&Value>, server_id: &str) -> Value {
    let (number, name) = match me {
        Some(m) => (m["id"].as_u64().unwrap_or(1), m["username"].as_str().unwrap_or("PeerTube")),
        None => (1, "Visitor"),
    };
    json!({
        "Id": ids::guid(Kind::User, number),
        "Name": name,
        "ServerId": server_id,
        "HasPassword": me.is_some(),
        "Configuration": {
            "SubtitleMode": "Default", "PlayDefaultAudioTrack": true, "EnableNextEpisodeAutoPlay": true,
        },
        "Policy": {
            "IsAdministrator": false, "EnableMediaPlayback": true, "EnableVideoPlaybackTranscoding": true,
            "EnablePlaybackRemuxing": true, "EnableSubtitleManagement": false,
        },
    })
}

/// Sign-in, in either of the two ways the sign-in screen offers:
///
/// * **a username and password**: traded once for the account's OAuth tokens ([`super::auth`]),
///   which become the stored credential; the password is not kept;
/// * **both empty**: a visitor ([`super::ANONYMOUS`] is the stored credential, and nothing is ever
///   sent for it).
///
/// A refused sign-in answers `401`. An account with two-factor authentication on also answers
/// `401`, with `jf::auth::TWO_FACTOR` in its body ([`two_factor_refusal`]) saying whether its one-time code (the body's
/// `OneTimeCode`, which Jellyfin has no use for) is still to be typed or was wrong; the sign-in
/// screen asks for it (`jf::auth::AuthError::NeedsCode`).
///
/// A right password is only adopted once the account it opens can be read with the new token
/// (`/users/me`, asked again once after a short pause): a sign-in the app cannot name would look
/// signed out while every signed-in request failed. Otherwise it answers `502` with
/// `jf::auth::ACCOUNT_UNREAD` and the account request's status in its body
/// ([`account_unread_refusal`]), which the sign-in screen shows; the tokens are not kept.
fn authenticate(ctx: &Ctx<'_>, req: &Request) -> Answer {
    let username = req.body["Username"].as_str().unwrap_or("").trim();
    let password = req.body["Pw"].as_str().unwrap_or("");
    if username.is_empty() && password.is_empty() {
        return Ok(ok(json!({ "User": user(None, &ctx.server_id), "AccessToken": super::ANONYMOUS, "ServerId": ctx.server_id })));
    }
    let code = req.body["OneTimeCode"].as_str().and_then(auth::clean_code);
    let token = match auth::sign_in(ctx.client, username, password, code.as_deref()) {
        Ok(t) => t,
        Err(auth::SignInError::Refused) => return Ok(status(401)),
        Err(auth::SignInError::NeedsCode) => return Ok(two_factor_refusal(crate::jf::auth::TWO_FACTOR_REQUIRED)),
        Err(auth::SignInError::BadCode) => return Ok(two_factor_refusal(crate::jf::auth::TWO_FACTOR_INVALID)),
        Err(auth::SignInError::Api(e)) => return Err(e),
    };
    match account_of(ctx, &token) {
        Ok(me) => Ok(ok(json!({ "User": user(Some(&me), &ctx.server_id), "AccessToken": token.encode(), "ServerId": ctx.server_id }))),
        Err(status) => {
            nj_base::eventlog::log(&format!(
                "peertube: the password was accepted, but the account could not be read (status {status}); not signing in"
            ));
            Ok(account_unread_refusal(status))
        }
    }
}

/// How long [`account_of`] waits before asking for the account a second time.
const ACCOUNT_RETRY: std::time::Duration = std::time::Duration::from_secs(1);

/// The account `token` opens (`/users/me`), read with it directly: the client still holds the old
/// credential until the sign-in screen adopts the answer. Asked a second time, after
/// [`ACCOUNT_RETRY`], when the first answer is not the account. The last status when neither
/// is (`0`: no answer at all).
fn account_of(ctx: &Ctx<'_>, token: &auth::Token) -> Result<Value, i32> {
    let header = format!("Authorization: Bearer {}", token.access);
    let mut last = 0;
    for attempt in 0..2 {
        if attempt > 0 {
            std::thread::sleep(ACCOUNT_RETRY);
        }
        let Some(reply) = ctx.client.peertube_send("/api/v1/users/me", Method::Get, &[crate::http::ACCEPT_JSON, header.as_str()], None) else {
            continue;
        };
        last = reply.status;
        let me = reply.ok().then(|| crate::http::compression::parse::<Value>(&reply.body).ok()).flatten();
        if let Some(me) = me.filter(|m| m["username"].is_string() || m["account"]["name"].is_string()) {
            return Ok(me);
        }
    }
    Err(last)
}

/// A sign-in refused because the account could not be read: `502`, and the account request's
/// `status` under `jf::auth::ACCOUNT_UNREAD` (see [`authenticate`]).
fn account_unread_refusal(status: i32) -> Reply {
    Reply { status: 502, body: json!({ crate::jf::auth::ACCOUNT_UNREAD: status }).to_string().into_bytes(), peer_pin: None }
}

// ---- listings -------------------------------------------------------------------------------

/// The `/videos` sort and scope of a movie library, and the sort the app's menu asked for.
///
/// Each library has its own order (*Recent* newest first, *Trending* PeerTube's trending score,
/// *Local* newest first but only the instance's own videos, *Live* newest first but only live
/// streams); a sort picked in the app's menu
/// replaces it, mapped to the nearest one PeerTube has.
pub(super) fn sort_of(req: &Request, view: u64) -> (String, bool) {
    let local = view == ids::LOCAL_VIEW;
    let default = if view == ids::TRENDING_VIEW { "-trending" } else { "-publishedAt" };
    let Some(first) = req.list("sortby").into_iter().next() else { return (default.into(), local) };
    let descending = !req.param("sortorder").is_some_and(|o| o.to_ascii_lowercase().starts_with("asc"));
    let field = match first.as_str() {
        "SortName" | "Name" => "name",
        "DateCreated" | "PremiereDate" | "ProductionYear" => "publishedAt",
        "PlayCount" | "CommunityRating" | "CriticRating" => "views",
        "Runtime" => "duration",
        "Random" => "random",
        _ => return (default.into(), local),
    };
    // Names read A→Z when the menu says ascending; every other order is biggest or newest first.
    let sort = match (field, descending) {
        ("random", _) => "random".to_string(),
        (f, true) => format!("-{f}"),
        (f, false) => f.to_string(),
    };
    (sort, local)
}

/// A listing request's `StartIndex` and `Limit`, capped at what one API call returns.
pub(super) fn paging(req: &Request) -> (i64, i64) {
    let start = req.int("startindex").unwrap_or(0).max(0);
    let limit = req.int("limit").unwrap_or(PAGE_MAX).clamp(1, PAGE_MAX);
    (start, limit)
}

/// The library view an `/Items` request is for, when its parent is one.
fn view_of(req: &Request) -> Option<u64> {
    match req.param("parentid").and_then(ids::parse) {
        Some((Kind::View, v)) => Some(v),
        _ => None,
    }
}

/// The `categoryOneOf` filter from the app's genre menu (`GenreIds`, or `Genres` by name).
fn category_filter(req: &Request) -> Vec<(&'static str, String)> {
    req.list("genreids").iter().filter_map(|g| ids::number_of(g, Kind::Category))
        .map(|n| ("categoryOneOf", n.to_string())).collect()
}

/// A page of a `{total, data}` list, converted row by row, with its total.
pub(super) fn convert_rows(page: &Value, f: impl Fn(&Value) -> Option<Value>) -> (Vec<Value>, i64) {
    let rows = page["data"].as_array().into_iter().flatten().filter_map(f).collect();
    (rows, page["total"].as_i64().unwrap_or(0))
}

fn items(ctx: &Ctx<'_>, req: &Request) -> Answer {
    let asked = req.list("ids");
    if !asked.is_empty() {
        return by_ids(ctx, &asked);
    }
    if let Some(parent) = req.param("parentid") {
        match view_of(req) {
            Some(ids::CHANNELS_VIEW) => return series::listing(ctx, req),
            Some(ids::PLAYLISTS_VIEW) => return series::playlists(ctx, req),
            Some(ids::SUBSCRIPTIONS_VIEW) => return subscriptions(ctx, req),
            _ => {}
        }
        if let Some(answer) = series::children(ctx, req, parent) {
            return answer;
        }
    }
    let types = req.list("includeitemtypes");
    let has = |t: &str| types.iter().any(|x| x.eq_ignore_ascii_case(t));
    // The playlist editor's list of the account's playlists (`jf::playlists`).
    if has("Playlist") && types.len() == 1 {
        return playlists::list(ctx, req);
    }
    if req.list("filters").iter().any(|f| f == "IsFavorite") {
        return favourites(ctx, req, has("Series"), types.is_empty() || has("Movie") || has("Video"));
    }
    if let Some(q) = req.param("searchterm") {
        return search(ctx, req, q, has("Series") && !has("Movie"));
    }
    if !types.is_empty() && !has("Movie") && !has("Video") {
        // Shows, episodes, collections, people…: nothing of the kind outside a channel.
        return Ok(ok(empty()));
    }
    let view = view_of(req).unwrap_or(ids::RECENT_VIEW);
    let (start, limit) = paging(req);
    let (sort, local) = sort_of(req, view);
    let mut params = vec![("start", start.to_string()), ("count", limit.to_string()), ("sort", sort)];
    if local {
        params.push(("isLocal", "true".into()));
    }
    params.extend(live_filter(view));
    params.extend(category_filter(req));
    let page = ctx.get("/videos", &params)?;
    let (rows, total) = convert_rows(&page, |v| ctx.video(v, view));
    Ok(ok(convert::query_result(rows, total, start)))
}

/// A search on the instance: videos whose title or description matches, and (for the series half
/// of the search page) the channels named like it. With *Search all of PeerTube* on, the videos
/// Sepia Search finds across every instance follow ([`remote::search`]), which the search page
/// shows on a shelf of their own (`jf::Jf::search_results`). Sepia failing costs only its shelf.
fn search(ctx: &Ctx<'_>, req: &Request, q: &str, channels_only: bool) -> Answer {
    let limit = req.int("limit").unwrap_or(20).clamp(1, PAGE_MAX);
    let mut rows = Vec::new();
    if !channels_only {
        let page = ctx.get("/search/videos", &[("search", q.to_string()), ("count", limit.to_string()), ("sort", "-match".into())])?;
        rows.extend(convert_rows(&page, |v| ctx.video(v, ids::RECENT_VIEW)).0);
    }
    rows.extend(series::search(ctx, q, (limit / 4).max(5))?);
    if !channels_only && crate::catalog::session::peek().sepia_search {
        match remote::search(ctx.client, q, (limit / 2).clamp(10, 30), &ctx.server_id) {
            Ok(found) => rows.extend(found),
            Err(e) => nj_base::eventlog::log(&format!("peertube: Sepia Search did not answer ({e:?})")),
        }
    }
    let n = rows.len() as i64;
    Ok(ok(convert::query_result(rows, n, 0)))
}

/// The items `Ids` names, in the order it names them, whatever kinds they are. Each video is read
/// on its own (`/videos/{id}`): an `Ids` list is a handful (a pin, a shuffle's neighbours), never a
/// library.
fn by_ids(ctx: &Ctx<'_>, asked: &[String]) -> Answer {
    let mut rows = Vec::new();
    for g in asked {
        let reply = item(ctx, g)?;
        if reply.ok() {
            if let Ok(v) = serde_json::from_slice::<Value>(&reply.body) {
                rows.push(v);
            }
        }
    }
    let n = rows.len() as i64;
    Ok(ok(convert::query_result(rows, n, 0)))
}

/// `GET /Items/Latest`: a library's newest videos (or its trending ones), as a bare list; for the
/// *Channels* library, the newest channels.
fn latest(ctx: &Ctx<'_>, req: &Request) -> Answer {
    let limit = req.int("limit").unwrap_or(16).clamp(1, PAGE_MAX);
    let view = view_of(req).unwrap_or(ids::RECENT_VIEW);
    match view {
        ids::CHANNELS_VIEW => return Ok(ok(json!(series::latest(ctx, limit)?))),
        ids::PLAYLISTS_VIEW => {
            let reply = series::playlists(ctx, &Request::parse(&format!("/Items?Limit={limit}"), Method::Get, None))?;
            let list: Value = serde_json::from_slice(&reply.body).unwrap_or(Value::Null);
            return Ok(ok(list["Items"].clone()));
        }
        ids::SUBSCRIPTIONS_VIEW if !account::signed_in(ctx) => {
            let feed = visitor_feed(ctx);
            return Ok(ok(json!(feed.iter().take(limit as usize).filter_map(|v| ctx.video(v, view)).collect::<Vec<_>>())));
        }
        ids::SUBSCRIPTIONS_VIEW => {
            let page = account::subscription_videos(ctx, 0, limit, "-publishedAt")?;
            return Ok(ok(json!(convert_rows(&page, |v| ctx.video(v, view)).0)));
        }
        _ => {}
    }
    let sort = if view == ids::TRENDING_VIEW { "-trending" } else { "-publishedAt" };
    let mut params = vec![("start", "0".to_string()), ("count", limit.to_string()), ("sort", sort.to_string())];
    if view == ids::LOCAL_VIEW {
        params.push(("isLocal", "true".into()));
    }
    params.extend(live_filter(view));
    // Some instances take many seconds over a list (trending most of all): the last answer is
    // drawn while the instance is asked again (`super::shelves`).
    let page = super::shelves::get(ctx, "/videos", params)?;
    Ok(ok(json!(convert_rows(&page, |v| ctx.video(v, view)).0)))
}

/// The `/videos` filter of library `view`'s kind of video: the *Live* library lists only live
/// streams (PeerTube lists those streaming now; one that waits or has ended is not published).
fn live_filter(view: u64) -> Option<(&'static str, String)> {
    (view == ids::LIVE_VIEW).then(|| ("isLive", "true".to_string()))
}

/// `GET /UserItems/Resume`: the videos stopped part-way, the most recent first — those watched in
/// this run, then (signed in) the rest of the account's watch history that stopped part-way. Only
/// the first library (or none) has the row, so it is not repeated under every library.
fn resume(ctx: &Ctx<'_>, req: &Request) -> Answer {
    if view_of(req).is_some_and(|v| v != ids::RECENT_VIEW) {
        return Ok(ok(empty()));
    }
    let limit = req.int("limit").unwrap_or(16).clamp(1, PAGE_MAX) as usize;
    let mut seen = std::collections::HashSet::new();
    let mut watched = Vec::new();
    for (at, video) in sessions::resumable_at(ctx.server, limit) {
        // A video deleted since is simply not listed.
        if let Ok(v) = account::video_details(ctx, video) {
            watched.extend(ctx.video(&v, ids::RECENT_VIEW).map(|row| (at, row)));
            seen.insert(video);
        }
    }
    // Videos played from other instances (found with Sepia Search) join them in the order they
    // were watched.
    watched.extend(remote::resumable(ctx.client, limit, &ctx.server_id));
    watched.sort_by(|a, b| b.0.cmp(&a.0));
    let mut rows: Vec<Value> = watched.into_iter().take(limit).map(|(_, row)| row).collect();
    // The history lists videos with where they stopped; converting them seeds the resume point.
    for v in account::history(ctx, (limit * 2) as i64)? {
        if rows.len() >= limit {
            break;
        }
        let Some(n) = convert::id_of(&v) else { continue };
        if seen.contains(&n) {
            continue;
        }
        if let Some(row) = ctx.video(&v, ids::RECENT_VIEW) {
            if row["UserData"]["PlaybackPositionTicks"].as_i64().unwrap_or(0) > 0 {
                rows.push(row);
                seen.insert(n);
            }
        }
    }
    let n = rows.len() as i64;
    Ok(ok(convert::query_result(rows, n, 0)))
}

/// `GET /Items?Filters=IsFavorite`: the account's favourites, as *Favourites* asks for them by
/// kind. Favourite channels (`series`) are the subscribed ones; favourite videos (`videos`, which
/// the app shows as movies) the liked ones, the most recently liked first, whatever order was asked
/// for: the ratings list has no other that the app could use. Episodes are none: a liked video is
/// already a favourite movie, and is not listed twice. A visitor has neither. A request for both
/// kinds gets the channels.
fn favourites(ctx: &Ctx<'_>, req: &Request, series: bool, videos: bool) -> Answer {
    let (start, limit) = paging(req);
    if !account::signed_in(ctx) {
        // A visitor's favourite channels are those followed on this TV; likes need an account.
        if !series {
            return Ok(ok(empty()));
        }
        let followed = super::follows::channels(ctx.server);
        let total = followed.len() as i64;
        let rows = followed.iter().skip(start as usize).take(limit as usize)
            .filter_map(|c| series::channel_series(ctx, c, None, true)).collect();
        return Ok(ok(convert::query_result(rows, total, start)));
    }
    if series {
        let page = account::subscriptions(ctx, start, limit)?;
        let (rows, total) = convert_rows(&page, |c| series::channel_series(ctx, c, None, true));
        return Ok(ok(convert::query_result(rows, total, start)));
    }
    if !videos {
        return Ok(ok(empty()));
    }
    let Some(page) = account::liked_videos(ctx, start, limit)? else { return Ok(ok(empty())) };
    let (rows, total) = convert_rows(&page, |rating| {
        // A video deleted (or hidden) since it was liked has no video to show.
        let mut row = ctx.video(rating.get("video").filter(|v| v.is_object())?, ids::RECENT_VIEW)?;
        row["UserData"]["IsFavorite"] = json!(true);
        Some(row)
    });
    Ok(ok(convert::query_result(rows, total, start)))
}

/// The *Subscriptions* library: the newest videos of the channels the account follows (empty for
/// a visitor, who has none).
fn subscriptions(ctx: &Ctx<'_>, req: &Request) -> Answer {
    let (start, limit) = paging(req);
    if !account::signed_in(ctx) {
        // Built on the TV from the channels followed here, newest first whatever was asked.
        let feed = visitor_feed(ctx);
        let total = feed.len() as i64;
        let rows = feed.iter().skip(start as usize).take(limit as usize)
            .filter_map(|v| ctx.video(v, ids::SUBSCRIPTIONS_VIEW)).collect();
        return Ok(ok(convert::query_result(rows, total, start)));
    }
    let (sort, _) = sort_of(req, ids::SUBSCRIPTIONS_VIEW);
    let page = account::subscription_videos(ctx, start, limit, &sort)?;
    let (rows, total) = convert_rows(&page, |v| ctx.video(v, ids::SUBSCRIPTIONS_VIEW));
    Ok(ok(convert::query_result(rows, total, start)))
}

/// A visitor's *Subscriptions*: the newest videos of the channels followed on this TV
/// ([`super::follows::feed`]). **Blocking**: a request per followed channel, unless the feed was
/// built in the last few minutes.
fn visitor_feed(ctx: &Ctx<'_>) -> Vec<Value> {
    let fetch = |handle: &str, count: i64| {
        let path = format!("/video-channels/{}/videos", crate::catalog::urlenc_str(handle));
        ctx.get(&path, &[("start", "0".to_string()), ("count", count.to_string()), ("sort", "-publishedAt".to_string())]).ok()
    };
    super::follows::feed(ctx.server, &fetch)
}

/// `GET /Items/Filters{,2}`: the filter menus. The first (*Genre*) lists the instance's
/// categories; the second (*Tags*) is empty, since PeerTube cannot filter a listing by tag. The
/// *Channels* library has no filters.
fn filters(ctx: &Ctx<'_>, req: &Request) -> Answer {
    if view_of(req) == Some(ids::CHANNELS_VIEW) {
        return Ok(ok(json!({ "Genres": [], "Tags": [] })));
    }
    let map = ctx.get("/videos/categories", &[])?;
    Ok(ok(json!({ "Genres": convert::categories(&map), "Tags": [] })))
}

/// `GET /Items/{id}`: one video, channel, season or episode, or a library view, in full.
pub(super) fn item(ctx: &Ctx<'_>, guid: &str) -> Answer {
    item_with(ctx, guid, false)
}

/// `GET /Items/{id}`, the one item a page shows: [`item`], and for a video (or a channel's video)
/// its newest comments too, kept for the video page's Comments column ([`super::comments`]).
/// Comments that cannot be read cost only the column.
fn item_page(ctx: &Ctx<'_>, guid: &str) -> Answer {
    item_with(ctx, guid, true)
}

fn item_with(ctx: &Ctx<'_>, guid: &str, with_comments: bool) -> Answer {
    let Some((kind, n)) = ids::parse(guid) else { return Ok(status(404)) };
    match kind {
        Kind::Series | Kind::Season | Kind::Channel => series::item(ctx, guid),
        Kind::Episode => {
            let answer = series::item(ctx, guid)?;
            if with_comments && answer.ok() {
                read_comments(ctx, guid, None);
            }
            Ok(answer)
        }
        Kind::Video => {
            let v = account::video_details(ctx, n)?;
            let Some(mut row) = ctx.video(&v, ids::RECENT_VIEW) else { return Ok(status(404)) };
            row["UserData"]["IsFavorite"] = json!(account::liked(ctx, n)?);
            if with_comments {
                read_comments(ctx, guid, Some(&v));
            }
            Ok(ok(row))
        }
        Kind::Remote => {
            let v = remote::details(ctx.client, n)?;
            let row = remote::item(&v, &ctx.server_id);
            if with_comments && row.is_some() {
                read_comments(ctx, guid, Some(&v));
            }
            Ok(row.map(ok).unwrap_or_else(|| status(404)))
        }
        Kind::View => Ok(convert::views(&ctx.server_id, true, true).into_iter().find(|v| v["Id"].as_str() == Some(guid)).map(ok).unwrap_or_else(|| status(404))),
        Kind::Category | Kind::Playlist | Kind::User | Kind::Server => Ok(status(404)),
    }
}

/// Read and keep the newest comment threads of the video item `guid` plays, from the instance it
/// lives on. `details` (the video in full, when the caller has it) says whether it takes comments;
/// without it, it is taken to. A failure is logged and keeps nothing. **Blocking.**
fn read_comments(ctx: &Ctx<'_>, guid: &str, details: Option<&Value>) {
    let Some((key, video)) = remote::key_of(guid, ctx.server) else { return };
    let enabled = details.is_none_or(super::comments::enabled);
    if !enabled {
        super::comments::put(key, video, super::comments::Comments { enabled, ..Default::default() });
        return;
    }
    let page = if key == remote::SERVER {
        remote::comment_threads(ctx.client, video)
    } else {
        ctx.get(&format!("/videos/{video}/comment-threads"), &[
            ("start", "0".into()), ("count", super::comments::PAGE.to_string()), ("sort", "-createdAt".into()),
        ])
    };
    let mut comments = match page {
        Ok(page) => super::comments::parse(&page, enabled),
        Err(e) => {
            nj_base::eventlog::log(&format!("peertube: the comments of video {video} could not be read ({e:?})"));
            return;
        }
    };
    // The replies of the newest threads that have any, all at once: one round trip more.
    let threads = super::comments::to_open(&comments);
    let read: Vec<(u64, Vec<super::comments::Comment>)> = std::thread::scope(|s| {
        let asks: Vec<_> = threads.iter().map(|&thread| {
            let client = ctx.client;
            s.spawn(move || {
                let tree = if key == remote::SERVER {
                    remote::comment_thread(client, video, thread)
                } else {
                    api::get(client, &format!("/videos/{video}/comment-threads/{thread}"), &[])
                };
                tree.ok().map(|t| (thread, super::comments::thread_answers(&t)))
            })
        }).collect();
        asks.into_iter().filter_map(|a| a.join().ok().flatten()).collect()
    });
    if read.len() < threads.len() {
        nj_base::eventlog::log(&format!("peertube: {} of {} comment threads' replies could not be read", threads.len() - read.len(), threads.len()));
    }
    super::comments::attach(&mut comments, read);
    super::comments::put(key, video, comments);
}

/// `GET /Items/{id}/Similar`: the newest other videos of the same channel.
fn similar(ctx: &Ctx<'_>, req: &Request, guid: &str) -> Answer {
    let Some(video) = ids::video_of(guid) else { return Ok(ok(empty())) };
    let limit = req.int("limit").unwrap_or(12).clamp(1, 50);
    let this = ctx.get(&format!("/videos/{video}"), &[])?;
    let Some(handle) = this.get("channel").and_then(|c| convert::remember_channel(ctx.server, c)).map(|c| c.handle) else {
        return Ok(ok(empty()));
    };
    let page = ctx.get(&format!("/video-channels/{}/videos", crate::catalog::urlenc_str(&handle)),
        &[("count", (limit + 1).to_string()), ("sort", "-publishedAt".into())])?;
    let rows: Vec<Value> = page["data"].as_array().into_iter().flatten()
        .filter(|v| convert::id_of(v) != Some(video))
        .filter_map(|v| ctx.video(v, ids::RECENT_VIEW))
        .take(limit as usize).collect();
    let n = rows.len() as i64;
    Ok(ok(convert::query_result(rows, n, 0)))
}

// ---- playback -------------------------------------------------------------------------------

/// `POST /Items/{id}/PlaybackInfo`: how to play a video.
///
/// PeerTube converts nothing on request; each video comes in a few resolutions, already made. So
/// the source is the largest progressive file that fits the bitrate ceiling, played as it is. When
/// the route planner says the TV cannot play it directly (`EnableDirectPlay: false`), the same
/// choice is offered as a progressive "conversion" (`TranscodingUrl`), which is the nearest thing
/// PeerTube has: a smaller file of the same video.
///
/// The file usually lives on another host (the video's own instance, or object storage), so its
/// URL is remembered for the stream path ([`super::media::stream_url`]) rather than derived.
///
/// A video on another instance ([`super::remote`]) is read from, and played from, that instance.
/// A live stream is played from its HLS playlist ([`live_source`]).
///
/// Every URL the answer names is a path of this app's own shape (`/Videos/{id}/stream…`), read
/// back to the real file by [`super::media::stream_url`]: the app adds its credential to a
/// stream path's query before it is rewritten, and a real URL there would carry it to the file's
/// host.
fn playback_info(ctx: &Ctx<'_>, req: &Request, guid: &str) -> Answer {
    let Some((key, video)) = remote::key_of(guid, ctx.server) else { return Ok(status(404)) };
    let details = if key == remote::SERVER { remote::details(ctx.client, video)? } else { account::video_details(ctx, video)? };
    if details["isLive"].as_bool() == Some(true) {
        let Some((source, master)) = live_source(&details, guid) else {
            let state = details["state"]["id"].as_i64().unwrap_or(0);
            nj_base::eventlog::log(&format!("peertube: live video {video} is not streaming (state {state})"));
            return Ok(ok(json!({ "MediaSources": [], "ErrorCode": "NoCompatibleStream" })));
        };
        cache::put_stream(key, video, master);
        return Ok(ok(json!({ "MediaSources": [source], "PlaySessionId": play_session_id() })));
    }
    let captions = if key == remote::SERVER { remote::captions(ctx.client, video) } else { captions(ctx, video) };
    let max_bitrate = req.body["MaxStreamingBitrate"].as_i64().filter(|b| *b > 0);
    // A *Version* the viewer picked on the video page names its resolution; else the quality
    // limit picks.
    let picked = req.body["MediaSourceId"].as_str().or_else(|| req.param("MediaSourceId")).and_then(|s| ids::file_height(guid, s));
    let Some(mut source) = playable_source(&details, guid, max_bitrate, picked, &captions) else {
        nj_base::eventlog::log(&format!("peertube: video {video} has no file that plays on its own"));
        return Ok(ok(json!({ "MediaSources": [], "ErrorCode": "NoCompatibleStream" })));
    };
    let url = source["Path"].as_str().unwrap_or_default().to_string();
    cache::put_stream(key, video, url.clone());
    cache::put_captions(key, video, captions);
    // An episode plays its video, under its own id: the app matches the source to the item it
    // asked about, or to the *Version* it asked for when the viewer picked one.
    let asked = picked.and_then(|h| ids::file_source_id(guid, h)).filter(|_| source["MediaStreams"][0]["Height"].as_i64() == picked);
    source["Id"] = json!(asked.unwrap_or_else(|| crate::jf::ids::normalize(guid)));
    let direct = req.body["EnableDirectPlay"].as_bool().unwrap_or(true);
    source["SupportsDirectPlay"] = json!(direct);
    source["SupportsDirectStream"] = json!(direct);
    if !direct {
        let container = source["Container"].as_str().unwrap_or("mp4").to_string();
        source["SupportsTranscoding"] = json!(true);
        source["TranscodingUrl"] = json!(format!("/Videos/{}/stream.{container}?static=true", crate::jf::ids::normalize(guid)));
        source["TranscodingSubProtocol"] = json!("http");
        source["TranscodingContainer"] = json!(container);
    }
    Ok(ok(json!({ "MediaSources": [source], "PlaySessionId": play_session_id() })))
}

/// PeerTube's `VideoState`: published, which for a live video means it is streaming now.
const STATE_PUBLISHED: i64 = 1;

/// The media source of live video `details` (item id `guid`) while it streams, and its HLS master
/// playlist's URL. A live stream is MPEG-TS segments in a sliding playlist, which the player's own
/// HLS reader plays (`crate::hls`), so it is offered as Jellyfin offers a live conversion: no
/// direct play, a `TranscodingUrl` ending in `.m3u8`, and an endless stream (no length, no
/// seeking). `None` before it starts and after it ends (no playlist to read).
pub(crate) fn live_source(details: &Value, guid: &str) -> Option<(Value, String)> {
    if details["state"]["id"].as_i64() != Some(STATE_PUBLISHED) {
        return None;
    }
    let master = details["streamingPlaylists"].as_array().into_iter().flatten()
        .filter(|p| p["type"].as_i64() == Some(1))
        .find_map(|p| p["playlistUrl"].as_str().filter(|u| media::is_absolute(u)))?
        .to_string();
    let id = crate::jf::ids::normalize(guid);
    let source = json!({
        "Id": id, "Name": convert::text(details, "name").unwrap_or(""), "Protocol": "Http", "Container": "ts",
        "IsInfiniteStream": true, "IsRemote": true,
        "SupportsDirectPlay": false, "SupportsDirectStream": false, "SupportsTranscoding": true,
        // PeerTube's live encoder writes H.264 and AAC; the lanes are read from these.
        "TranscodingUrl": format!("/Videos/{id}/stream.m3u8?VideoCodec=h264&AudioCodec=aac"),
        "TranscodingSubProtocol": "hls", "TranscodingContainer": "ts",
        "MediaStreams": [
            { "Type": "Video", "Index": 0, "Codec": "h264", "IsDefault": true },
            { "Type": "Audio", "Index": 1, "Codec": "aac", "IsDefault": true },
        ],
    });
    Some((source, master))
}

/// The captions of video `video` on the instance (`/videos/{id}/captions`). A video without
/// any, or an instance that cannot list them, plays without: captions never stop a playback.
/// **Blocking.**
fn captions(ctx: &Ctx<'_>, video: u64) -> Vec<cache::Caption> {
    match ctx.get(&format!("/videos/{video}/captions"), &[]) {
        Ok(list) => convert::captions(&list, None),
        Err(e) => {
            nj_base::eventlog::log(&format!("peertube: the captions of video {video} could not be read ({e:?})"));
            Vec::new()
        }
    }
}

/// The media source to play: the resolution the viewer `picked` (a *Version*), else the file
/// [`convert::pick_file`] chooses under `max_bitrate`. An HLS
/// rendition's file plays only once its fragment index is built ([`super::hls::prepare`]); when
/// that fails for the chosen resolution, the next smaller one is tried. **Blocking.**
fn playable_source(details: &Value, guid: &str, max_bitrate: Option<i64>, picked: Option<i64>, captions: &[cache::Caption]) -> Option<Value> {
    let files = convert::web_files(details);
    let first = match picked.and_then(|h| files.iter().find(|f| f.height == h)) {
        Some(f) => f,
        None => convert::pick_file(&files, convert::number_of_seconds(details), max_bitrate)?,
    };
    let from = files.iter().position(|f| f == first).unwrap_or(0);
    files[from..].iter().find_map(|f| {
        let ready = match &f.hls_master {
            Some(master) => super::hls::prepare(&f.url, master, f.height, f.split_audio),
            None => true,
        };
        ready.then(|| convert::media_source_for(details, guid, f, captions)).flatten()
    })
}

/// A number that differs between runs and calls: a playback handle's front half.
pub(super) fn random_seed() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
    nanos ^ (std::process::id() as u64).rotate_left(32)
}

/// A fresh playback handle: 32 hex digits, unique within this run.
fn play_session_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("{:016x}{:016x}", random_seed(), n)
}

/// `/Sessions/Playing…`: a playback report.
fn session(ctx: &Ctx<'_>, req: &Request, kind: sessions::Report) -> Answer {
    sessions::report(ctx.client, ctx.server, kind, &req.body);
    Ok(status(204))
}

/// `/UserPlayedItems/{id}`: mark a video (or every video of a channel or season) watched or
/// unwatched, for this run.
fn played(ctx: &Ctx<'_>, guid: &str, watched: bool) -> Answer {
    if let Some((remote::SERVER, video)) = remote::key_of(guid, ctx.server) {
        // A video on another instance: there is no history of the account's to change there.
        sessions::set_played(remote::SERVER, video, watched);
        return Ok(ok(json!({ "Played": watched, "PlayCount": i64::from(watched), "PlaybackPositionTicks": 0 })));
    }
    let videos: Vec<u64> = match ids::video_of(guid) {
        Some(v) => vec![v],
        None => match series::videos_of_folder(ctx, guid)? {
            Some(list) => list,
            None => return Ok(status(404)),
        },
    };
    for v in videos {
        sessions::set_played(ctx.server, v, watched);
        if !watched {
            account::forget_history(ctx, v);
        }
    }
    Ok(ok(json!({ "Played": watched, "PlayCount": i64::from(watched), "PlaybackPositionTicks": 0 })))
}

/// `/UserFavoriteItems/{id}`: like a video (or stop liking it), or subscribe to a channel (or
/// unsubscribe). A visitor subscribes on this TV ([`super::follows`]); a like needs an account,
/// so a visitor's answers `401`, the app's "sign in to do that".
fn favourite(ctx: &Ctx<'_>, guid: &str, on: bool) -> Answer {
    if ids::number_of(guid, Kind::Remote).is_some() {
        // The account is on this instance, not on the one the video lives on.
        return Ok(status(404));
    }
    if let Some(video) = ids::video_of(guid) {
        if !account::signed_in(ctx) {
            return Ok(status(401));
        }
        account::rate(ctx, video, on)?;
        return Ok(ok(json!({ "IsFavorite": on })));
    }
    let channel = ids::series_of(guid).and_then(|s| match s {
        ids::Source::Channel(n) => Some(n),
        ids::Source::Playlist(_) => None,
    }).or_else(|| ids::number_of(guid, Kind::Channel));
    match channel {
        Some(n) if account::subscribe(ctx, n, on)? => Ok(ok(json!({ "IsFavorite": on }))),
        _ => Ok(status(404)),
    }
}

// ---- helpers --------------------------------------------------------------------------------

/// Percent-decoding of one query value (`+` is a space, as in a form). A `%` not followed by two
/// hex digits is kept as it is.
pub(super) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped = (bytes[i] == b'%')
            .then(|| bytes.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (escaped, bytes[i]) {
            (Some(b), _) => {
                out.push(b);
                i += 3;
            }
            (None, b'+') => {
                out.push(b' ');
                i += 1;
            }
            (None, b) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
pub(super) mod test_support {
    //! Request parsing for the module's tests.
    pub(in crate::peertube) use super::{paging, percent_decode, sort_of, Request};
}
