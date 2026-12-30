//! **Videos on other instances**: found with Sepia Search, and played from their own instance.
//!
//! [Sepia Search](https://sepiasearch.org) is Framasoft's search engine over every PeerTube
//! instance it indexes. Most of what it finds is not known to the instance the app browses (it
//! knows its own videos and those of the instances it follows), so a video found there is shown
//! and played the way PeerTube's own web client does it when it cannot resolve one: **from its
//! own instance**, as a visitor. The web app this one is the native sibling of does the same.
//!
//! Such a video is a [`Kind::Remote`] item. Its number is derived from its UUID
//! ([`ids::remote_number`]), and its facts (pictures, length, the negotiated file, the viewer's
//! progress) are filed under [`SERVER`], a key no instance's [`ids::server_number`] can take, so
//! nothing it remembers can be mistaken for a video of the instance in use. Where it lives (its
//! instance's address and UUID) is remembered here when a search shows it: like a channel's
//! handle, it is learned from the listing, so after a restart a remote video in Continue watching
//! is found again only once a search has shown it.
//!
//! What a remote video has, and what it has not:
//!
//! * it plays, at the largest resolution the quality limit allows, from its own instance's files;
//! * its progress is kept for this run, as a visitor's is, and its own instance counts the view
//!   (anonymously, `POST /api/v1/videos/{uuid}/views`);
//! * it has no channel link (its channel is not this instance's channel of the same number), and
//!   it cannot be liked or put in the account's history: the account is on another instance.
//!
//! Every request here goes to an absolute URL on another host, with no credential
//! (`catalog::Client::peertube_send_elsewhere`).
use super::api::ApiError;
use super::convert::{self, text, VideoKey};
use super::ids::{self, Kind};
use super::{cache, sessions};
use crate::catalog::Client;
use crate::http::Method;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;

/// The key every fact about a remote video is filed under, in place of an instance's number.
/// [`ids::server_number`] never reaches it (it is folded into 12 hex digits).
pub(crate) const SERVER: u64 = u64::MAX;

/// Sepia Search's API.
const SEPIA: &str = "https://sepiasearch.org/api/v1";

/// Sepia Search's API, or (in a test) the local server standing in for it.
fn sepia() -> String {
    #[cfg(test)]
    if let Some(base) = SEPIA_FOR_TEST.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return base;
    }
    SEPIA.to_string()
}

#[cfg(test)]
static SEPIA_FOR_TEST: Mutex<Option<String>> = Mutex::new(None);

/// How many remote videos' places are remembered before the oldest are forgotten.
const PLACES_KEPT: usize = 2000;

/// Where a remote video lives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    /// Its instance, `https://host` (no trailing slash).
    pub(crate) base: String,
    pub(crate) uuid: String,
}

static PLACES: Mutex<Option<HashMap<u64, Place>>> = Mutex::new(None);

/// Remember where remote video `number` lives.
fn put_place(number: u64, place: Place) {
    let mut guard = PLACES.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(HashMap::new);
    if map.len() >= PLACES_KEPT && !map.contains_key(&number) {
        map.clear();
    }
    map.insert(number, place);
}

/// Where remote video `number` lives, when a search has shown it in this run.
pub(crate) fn place(number: u64) -> Option<Place> {
    PLACES.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&number).cloned()
}

/// The scheme and host of a URL (`https://videos.example.org`), or `None` for anything but an
/// http(s) URL with a host.
pub(crate) fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next().filter(|h| !h.is_empty())?;
    Some(format!("{}://{host}", scheme.to_ascii_lowercase()))
}

/// Where a video found by a search lives: its watch page's instance (`url`), else its channel's
/// or account's host.
fn place_of(v: &Value) -> Option<Place> {
    let uuid = text(v, "uuid")?.to_string();
    let base = text(v, "url").and_then(origin_of)
        .or_else(|| ["channel", "account"].iter().find_map(|a| v.get(*a).and_then(|o| text(o, "host")).map(|h| format!("https://{h}"))))?;
    Some(Place { base, uuid })
}

/// A video as its own instance (or Sepia) sent it, with its picture paths made absolute against
/// `base`: everything else in the app reads a relative path as one on the instance in use. Sepia
/// adds absolute (proxied) URLs of its own (`thumbnailUrl`, `previewUrl`), which come first.
pub(crate) fn rebased(v: &Value, base: &str) -> Value {
    let mut out = v.clone();
    for (path, url) in [("thumbnailPath", "thumbnailUrl"), ("previewPath", "previewUrl")] {
        let absolute = text(v, url).map(str::to_string)
            .or_else(|| text(v, path).map(|p| if super::media::is_absolute(p) { p.to_string() } else { format!("{base}{p}") }));
        if let Some(a) = absolute {
            out[path] = json!(a);
        }
    }
    // Sepia's own pictures are fetched through its image proxy, so the video's instance never
    // sees this TV: its answer's `thumbnails` list (the instance's files) is then left unread,
    // as `convert::picture` would prefer it for a backdrop.
    if ["thumbnailUrl", "previewUrl"].iter().any(|u| text(v, u).is_some()) {
        if let Some(o) = out.as_object_mut() {
            o.remove("thumbnails");
        }
    }
    out
}

/// A remote video as a `Movie` item, filed under [`SERVER`]. `v` is its own instance's (or
/// Sepia's) answer; its place is remembered.
pub(crate) fn item(v: &Value, server_id: &str) -> Option<Value> {
    let place = place_of(v)?;
    let number = ids::remote_number(&place.uuid);
    let v = rebased(v, &place.base);
    put_place(number, place);
    convert::video_as(&v, VideoKey { server: SERVER, video: number, id: ids::guid(Kind::Remote, number), own: false }, server_id, ids::RECENT_VIEW)
}

/// The captions of remote video `number`, from its own instance, their paths made absolute
/// there. None when it has none or they cannot be read: captions never stop a playback.
/// **Blocking.**
pub(crate) fn captions(client: &Client, number: u64) -> Vec<cache::Caption> {
    let Some(place) = place(number) else { return Vec::new() };
    get_json(client, &format!("{}/api/v1/videos/{}/captions", place.base, crate::catalog::urlenc_str(&place.uuid)))
        .map(|list| convert::captions(&list, Some(&place.base)))
        .unwrap_or_default()
}

/// The newest comment threads of remote video `number`, from its own instance. **Blocking.**
pub(crate) fn comment_threads(client: &Client, number: u64) -> Result<Value, ApiError> {
    let place = place(number).ok_or(ApiError::Status(404))?;
    let query = super::api::query(&[("start", "0".into()), ("count", super::comments::PAGE.to_string()), ("sort", "-createdAt".into())]);
    get_json(client, &format!("{}/api/v1/videos/{}/comment-threads{query}", place.base, crate::catalog::urlenc_str(&place.uuid)))
}

/// Thread `thread` of remote video `number`, its replies with it, from its own instance.
/// **Blocking.**
pub(crate) fn comment_thread(client: &Client, number: u64, thread: u64) -> Result<Value, ApiError> {
    let place = place(number).ok_or(ApiError::Status(404))?;
    get_json(client, &format!("{}/api/v1/videos/{}/comment-threads/{thread}", place.base, crate::catalog::urlenc_str(&place.uuid)))
}

/// One `GET` of an absolute URL and its JSON answer. **Blocking.**
fn get_json(client: &Client, url: &str) -> Result<Value, ApiError> {
    let reply = client.peertube_send_elsewhere(url, Method::Get, &[crate::http::ACCEPT_JSON], None).ok_or(ApiError::Transport)?;
    if !reply.ok() {
        // The URL names a host and a UUID, or a search's words; log neither the words nor the query.
        nj_base::eventlog::log(&format!("peertube: {} answered status {}", origin_of(url).unwrap_or_default(), reply.status));
        return Err(ApiError::Status(reply.status));
    }
    crate::http::compression::parse(&reply.body).map_err(|_| ApiError::Malformed)
}

/// Remote video `number` in full, from its own instance (`GET /api/v1/videos/{uuid}`), its
/// pictures rebased. `Status(404)` when no search has shown it in this run. **Blocking.**
pub(crate) fn details(client: &Client, number: u64) -> Result<Value, ApiError> {
    let place = place(number).ok_or(ApiError::Status(404))?;
    let v = get_json(client, &format!("{}/api/v1/videos/{}", place.base, crate::catalog::urlenc_str(&place.uuid)))?;
    // Recording its pictures and length again keeps them as fresh as the page that asked.
    let row = item(&v, "");
    if row.is_none() {
        return Err(ApiError::Malformed);
    }
    Ok(rebased(&v, &place.base))
}

/// The videos Sepia Search finds for `q`, best match first, as items. Sensitive videos are left
/// out unless Settings shows them (`api::nsfw`), as on the instance in use: across every instance,
/// that instance's own policy cannot apply. **Blocking.**
pub(crate) fn search(client: &Client, q: &str, count: i64, server_id: &str) -> Result<Vec<Value>, ApiError> {
    let query = super::api::query(&[("search", q.to_string()), ("count", count.to_string()), ("sort", "-match".into()), ("nsfw", super::api::nsfw().into())]);
    let page = get_json(client, &format!("{}/search/videos{query}", sepia()))?;
    Ok(page["data"].as_array().into_iter().flatten()
        .filter(|v| v["isLive"].as_bool() != Some(true))
        .filter_map(|v| item(v, server_id))
        .collect())
}

/// Tell remote video `number`'s own instance it is being watched, at `position` seconds: what
/// counts a view there, as PeerTube's player does it. Anonymous. **Blocking.**
pub(crate) fn report_view(client: &Client, number: u64, position: f64) {
    let Some(place) = place(number) else { return };
    let body = json!({ "currentTime": position.max(0.0).floor() as i64 }).to_string();
    let url = format!("{}/api/v1/videos/{}/views", place.base, crate::catalog::urlenc_str(&place.uuid));
    let sent = client.peertube_send_elsewhere(&url, Method::Post, &["Content-Type: application/json"], Some(body.as_bytes()));
    if !sent.is_some_and(|r| r.ok()) {
        nj_base::eventlog::log(&format!("peertube: could not report watching a video on {}", origin_of(&place.base).unwrap_or_default()));
    }
}

/// Whether item id `id` is a video on another instance: the search page's shelf for them
/// (`jf::Jf::search_results` files these under its *Episodes* group, which Native PeerTube's
/// search has no other use for, headed *Across PeerTube*).
pub(crate) fn is_remote(id: &str) -> bool {
    ids::number_of(id, Kind::Remote).is_some()
}

/// The key (an instance's number, or [`SERVER`]) and number a video's facts are filed under, for
/// an item id of any kind that plays a video: a video, an episode, or a remote video.
pub(crate) fn key_of(guid: &str, server: u64) -> Option<(u64, u64)> {
    match ids::parse(guid)? {
        (Kind::Remote, n) => Some((SERVER, n)),
        _ => ids::video_of(guid).map(|v| (server, v)),
    }
}

/// The remote videos with a resume point in this run, the most recently watched first, as items
/// read again from their own instances (one that cannot be read is left out). **Blocking.**
pub(crate) fn resumable(client: &Client, limit: usize, server_id: &str) -> Vec<(std::time::Instant, Value)> {
    sessions::resumable_at(SERVER, limit).into_iter()
        .filter_map(|(at, n)| Some((at, item(&details(client, n).ok()?, server_id)?)))
        .collect()
}

/// The pictures of remote video `number`: remembered, else read from its own instance.
/// **Blocking** when they have to be read.
pub(crate) fn art(client: &Client, number: u64) -> Option<cache::VideoArt> {
    cache::video_art(SERVER, number).or_else(|| {
        details(client, number).ok()?;
        cache::video_art(SERVER, number)
    })
}

#[cfg(test)]
pub(crate) fn forget_places() {
    *PLACES.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::Arc;

    /// A plain-HTTP server answering each request whose path starts with one of `routes`' prefixes
    /// with that route's status and JSON, anything else 404; `{BASE}` in an answer becomes the
    /// server's own base URL. Returns that URL and a log of `METHOD path body` lines. Serves until
    /// the test process ends.
    fn serve(routes: Vec<(&'static str, i32, Value)>) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        let own = base.clone();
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
                let line = head.lines().next().unwrap_or("").to_string();
                let mut parts = line.split(' ');
                let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                let body = String::from_utf8_lossy(&req[head_end..]).to_string();
                seen.lock().unwrap().push(format!("{method} {path} {body}").trim_end().to_string());
                let (status, answer) = routes.iter().find(|(prefix, _, _)| path.starts_with(prefix))
                    .map_or((404, Value::Null), |(_, st, v)| (*st, v.clone()));
                let text = if answer.is_null() { String::new() } else { answer.to_string().replace("{BASE}", &own) };
                let reason = if status == 200 { "OK" } else { "Other" };
                let _ = c.write_all(format!("HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len()).as_bytes());
            }
        });
        (base, log)
    }

    fn client() -> Client {
        let origin = crate::catalog::Origin::parse("https://videos.example.org:443").unwrap();
        Client::for_test(origin, super::super::ANONYMOUS)
    }

    /// A result shaped as Sepia Search sends it: the video's own instance in `url`, the
    /// instance-relative picture paths, and Sepia's own absolute picture URLs beside them.
    pub(crate) fn sepia_video() -> Value {
        json!({
            "id": 7101, "uuid": "9c9de5e8-0a1e-484a-b099-e80766180a6d", "name": "Sintel",
            "url": "https://videos.example.net/w/kkGMgK9ZtnKfYAgnEtQxbv",
            "duration": 888, "publishedAt": "2024-02-01T10:00:00.000Z",
            "thumbnailPath": "/lazy-static/thumbnails/s.jpg", "previewPath": "/lazy-static/previews/s.jpg",
            "thumbnailUrl": "https://sepiasearch.org/lazy-static/thumbnails/s.jpg",
            "channel": { "id": 3, "name": "films", "displayName": "Films", "host": "videos.example.net" },
            "account": { "id": 2, "name": "studio", "host": "videos.example.net" },
            "isLive": false,
        })
    }


    /// A Sepia result keeps Sepia's proxied pictures: the instance's own `thumbnails` list is
    /// dropped, so no picture is fetched from the video's instance directly.
    #[test]
    fn a_sepia_result_keeps_its_proxied_pictures() {
        let v = json!({ "thumbnailUrl": "https://sepia.example/proxy/t", "previewUrl": "https://sepia.example/proxy/p",
            "thumbnails": [{ "width": 1280, "height": 720, "fileUrl": "https://tube.example/big.jpg" }] });
        let out = rebased(&v, "https://tube.example");
        assert!(out.get("thumbnails").is_none());
        assert_eq!(super::super::convert::picture(&out, super::super::convert::Picture::Backdrop).as_deref(),
            Some("https://sepia.example/proxy/p"));
        // From the instance itself (no Sepia URLs), the list stays.
        let own = json!({ "thumbnails": [{ "width": 1280, "height": 720, "fileUrl": "https://tube.example/big.jpg" }] });
        assert!(rebased(&own, "https://tube.example").get("thumbnails").is_some());
    }

    #[test]
    fn a_found_video_is_known_by_its_uuid_and_lives_on_its_own_instance() {
        let _serial = nj_base::testlock::serial();
        forget_places();
        let row = item(&sepia_video(), "srv").expect("converts");
        let n = ids::remote_number("9c9de5e8-0a1e-484a-b099-e80766180a6d");
        assert_eq!(row["Id"], ids::guid(Kind::Remote, n));
        assert_eq!(place(n), Some(Place { base: "https://videos.example.net".into(), uuid: "9c9de5e8-0a1e-484a-b099-e80766180a6d".into() }));
        assert!(row.get("Studios").is_none(), "its channel is not this instance's channel of the same number");
        let art = cache::video_art(SERVER, n).unwrap();
        assert_eq!(art.thumbnail.as_deref(), Some("https://sepiasearch.org/lazy-static/thumbnails/s.jpg"), "Sepia's own URL first");
        assert_eq!(art.preview.as_deref(), Some("https://videos.example.net/lazy-static/previews/s.jpg"), "else the path on its instance");
        assert_eq!(cache::duration(SERVER, n), Some(888.0));
        assert_eq!(key_of(row["Id"].as_str().unwrap(), 42), Some((SERVER, n)));
        assert_eq!(key_of(&ids::guid(Kind::Video, 5), 42), Some((42, 5)));
        forget_places();
    }

    #[test]
    fn a_result_without_a_watch_page_is_placed_by_its_channel() {
        let _serial = nj_base::testlock::serial();
        let mut v = sepia_video();
        v.as_object_mut().unwrap().remove("url");
        assert_eq!(place_of(&v).map(|p| p.base).as_deref(), Some("https://videos.example.net"));
        v.as_object_mut().unwrap().remove("uuid");
        assert_eq!(place_of(&v), None, "no UUID: nothing to ask its instance for");
    }

    #[test]
    fn origins_are_scheme_and_host_only() {
        assert_eq!(origin_of("https://Videos.example.net/w/abc?x=1").as_deref(), Some("https://Videos.example.net"));
        assert_eq!(origin_of("HTTP://h.example:8080").as_deref(), Some("http://h.example:8080"));
        assert_eq!(origin_of("ftp://h.example/x"), None);
        assert_eq!(origin_of("https:///nohost"), None);
    }

    /// The whole way of a video found across PeerTube: Sepia Search finds it (sensitive videos
    /// and live streams left out), its page and its playback are read from its own instance, its
    /// pictures and stream are absolute URLs there, and its view is reported there, with no
    /// credential anywhere. One local server stands in for Sepia and the video's instance.
    #[test]
    fn a_video_found_with_sepia_is_read_and_played_from_its_own_instance() {
        let _serial = nj_base::testlock::serial();
        forget_places();
        super::super::set_active_for_test(true);
        let uuid = "9c9de5e8-0a1e-484a-b099-e80766180a6d";
        let mut live = sepia_video();
        live["uuid"] = json!("00000000-0000-4000-8000-000000000001");
        live["isLive"] = json!(true);
        let file = "https://videos.example.net/static/web-videos/s-720.mp4";
        // Its own instance's answer names its watch page there: the local server.
        let mut full = sepia_video();
        full["url"] = json!("{BASE}/w/kkGMgK9ZtnKfYAgnEtQxbv");
        full["files"] = json!([{ "resolution": { "id": 720 }, "size": 60_000_000, "fileUrl": file },
            { "resolution": { "id": 360 }, "size": 15_000_000, "fileUrl": "https://videos.example.net/static/web-videos/s-360.mp4" }]);
        full["description"] = json!("An open movie.");
        let (base, log) = serve(vec![
            ("/search/videos", 200, json!({ "total": 2, "data": [sepia_video(), live] })),
            ("/api/v1/videos/9c9de5e8-0a1e-484a-b099-e80766180a6d/views", 204, Value::Null),
            ("/api/v1/videos/9c9de5e8-0a1e-484a-b099-e80766180a6d/captions", 200, json!({ "total": 1, "data": [
                { "language": { "id": "en", "label": "English" }, "captionPath": "/lazy-static/video-captions/s-en.vtt" } ] })),
            ("/lazy-static/video-captions/s-en.vtt", 200, json!("WEBVTT")),
            // A thread's replies first: the thread list's path is a prefix of it.
            ("/api/v1/videos/9c9de5e8-0a1e-484a-b099-e80766180a6d/comment-threads/1", 200, json!({
                "comment": { "id": 1, "text": "<p>Lovely film</p>" },
                "children": [{ "comment": { "id": 2, "text": "<p>Agreed!</p>", "createdAt": "2026-12-02T10:00:00.000Z", "account": { "name": "bo" } }, "children": [] }] })),
            ("/api/v1/videos/9c9de5e8-0a1e-484a-b099-e80766180a6d/comment-threads", 200, json!({ "total": 1, "data": [
                { "id": 1, "text": "<p>Lovely film</p>", "createdAt": "2026-12-01T10:00:00.000Z", "account": { "displayName": "Ana" }, "totalReplies": 1 } ] })),
            ("/api/v1/videos/9c9de5e8-0a1e-484a-b099-e80766180a6d", 200, full),
        ]);
        *SEPIA_FOR_TEST.lock().unwrap() = Some(base.clone());
        let c = client();

        let rows = search(&c, "sintel", 20, "srv").expect("Sepia answers");
        assert_eq!(rows.len(), 1, "the live stream is left out");
        assert!(log.lock().unwrap()[0].contains("nsfw=false"), "{:?}", log.lock().unwrap());
        let n = ids::remote_number(uuid);
        let guid = ids::guid(Kind::Remote, n);
        assert_eq!(rows[0]["Id"].as_str(), Some(guid.as_str()));
        assert_eq!(place(n).map(|p| p.base).as_deref(), Some("https://videos.example.net"), "placed by its watch page");
        // Its own instance is the local server here.
        put_place(n, Place { base: base.clone(), uuid: uuid.into() });

        let reply = super::super::gateway::answer(&c, &format!("/Items/{guid}"), Method::Get, None).expect("answered");
        let page: Value = serde_json::from_slice(&reply.body).unwrap();
        assert_eq!((page["Id"].as_str(), page["Overview"].as_str()), (Some(guid.as_str()), Some("An open movie.")));
        // The page read its comments, from its own instance, for the video page's Comments column.
        let comments = crate::peertube::comments::get(SERVER, n).expect("read with the page");
        assert_eq!((comments.total, comments.list[0].author.as_str(), comments.list[0].text.as_str()), (1, "Ana", "Lovely film"));
        // Its reply, read from its own instance too, under it.
        let answers: Vec<(&str, &str)> = comments.list[0].answers.iter().map(|a| (a.author.as_str(), a.text.as_str())).collect();
        assert_eq!(answers, [("bo", "Agreed!")]);

        let reply = super::super::gateway::answer(&c, &format!("/Items/{guid}/PlaybackInfo"), Method::Post, Some(b"{}")).expect("answered");
        let info: Value = serde_json::from_slice(&reply.body).unwrap();
        assert_eq!(info["MediaSources"][0]["Path"].as_str(), Some(file));
        assert_eq!(info["MediaSources"][0]["Id"].as_str(), Some(crate::jf::ids::normalize(&guid).as_str()));
        // Its captions are its own instance's, and the player fetches them from there: the
        // subtitle stream's path (asked for as SubRip, as the player does) reaches the VTT file.
        let sub = &info["MediaSources"][0]["MediaStreams"][2];
        assert_eq!((sub["Type"].as_str(), sub["Language"].as_str(), sub["DeliveryMethod"].as_str()), (Some("Subtitle"), Some("en"), Some("External")));
        let asked = sub["DeliveryUrl"].as_str().unwrap().replace("Stream.vtt", "Stream.srt");
        let fetched = c.jf_get_file(&asked, &["X-Emby-Token: never-sent"]).expect("fetched");
        assert_eq!(fetched.body, b"\"WEBVTT\"");
        assert_eq!(super::super::media::stream_url(42, &format!("/Videos/{guid}/stream.mp4?static=true")).as_deref(), Some(file),
            "whichever instance is in use");
        assert_eq!(super::super::media::image_path(&c, &format!("/Items/{guid}/Images/Primary")).as_deref(),
            Some("https://sepiasearch.org/lazy-static/thumbnails/s.jpg"));

        // The video page's *Versions*: Automatic, then each resolution; picking 360p plays it,
        // answered under the id that was asked for.
        let sources = page["MediaSources"].as_array().unwrap();
        assert_eq!(sources.iter().map(|s| s["Name"].as_str().unwrap_or("")).collect::<Vec<_>>()[1..], ["720p", "360p"]);
        let low = sources[2]["Id"].as_str().unwrap().to_string();
        let body = json!({ "MediaSourceId": low }).to_string();
        let reply = super::super::gateway::answer(&c, &format!("/Items/{guid}/PlaybackInfo"), Method::Post, Some(body.as_bytes())).expect("answered");
        let info: Value = serde_json::from_slice(&reply.body).unwrap();
        assert_eq!(info["MediaSources"][0]["Path"].as_str(), Some("https://videos.example.net/static/web-videos/s-360.mp4"));
        assert_eq!(info["MediaSources"][0]["Id"].as_str(), Some(low.as_str()));

        // With direct play refused, the "conversion" is the same file, named by a path of the
        // app's own shape: the credential the app adds to a stream path's query must not reach
        // the file's host. It reads back to the file.
        let body = json!({ "EnableDirectPlay": false }).to_string();
        let reply = super::super::gateway::answer(&c, &format!("/Items/{guid}/PlaybackInfo"), Method::Post, Some(body.as_bytes())).expect("answered");
        let info: Value = serde_json::from_slice(&reply.body).unwrap();
        let conversion = info["MediaSources"][0]["TranscodingUrl"].as_str().unwrap().to_string();
        assert!(conversion.starts_with("/Videos/") && !conversion.contains("://"), "{conversion}");
        assert_eq!(super::super::media::stream_url(42, &format!("{conversion}&api_key=pt1~secret")).as_deref(), Some(file));

        report_view(&c, n, 12.7);
        let lines = log.lock().unwrap().clone();
        assert_eq!(lines.last().map(String::as_str), Some(format!("POST /api/v1/videos/{uuid}/views {{\"currentTime\":12}}").as_str()));
        assert_eq!(lines.len(), 12, "a search, the page, its comments and a thread's replies, three playbacks' details and captions, the caption, the view: {lines:?}");
        assert!(lines.iter().any(|l| l.contains("/comment-threads/1 ") || l.ends_with("/comment-threads/1")), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("/comment-threads?") && l.contains("sort=-createdAt")), "{lines:?}");
        assert!(lines.iter().any(|l| l == "GET /lazy-static/video-captions/s-en.vtt"), "{lines:?}");

        *SEPIA_FOR_TEST.lock().unwrap() = None;
        super::super::set_active_for_test(false);
        forget_places();
    }

    /// A picture that is an absolute URL on another host is fetched from that host by the
    /// client's media fetchers, never from the instance in use under that path.
    #[test]
    fn a_picture_on_another_host_is_fetched_from_that_host() {
        let _serial = nj_base::testlock::serial();
        super::super::set_active_for_test(true);
        let (base, log) = serve(vec![("/lazy-static/thumbnails/s.jpg", 200, json!("picture"))]);
        let n = ids::remote_number("5e1f0b8a-0000-4000-8000-00000000abcd");
        cache::put_video_art(SERVER, n, cache::VideoArt { thumbnail: Some(format!("{base}/lazy-static/thumbnails/s.jpg")), preview: None });
        let fetched = client().jf_file_get(&format!("/Items/{}/Images/Primary", ids::guid(Kind::Remote, n)), &[], 1 << 16, 3);
        super::super::set_active_for_test(false);
        assert!(matches!(&fetched, crate::catalog::ArtFetch::Bytes(b) if b.as_slice() == b"\"picture\""));
        assert_eq!(log.lock().unwrap().as_slice(), ["GET /lazy-static/thumbnails/s.jpg"]);
    }

    /// A remote video that no search has shown in this run (after a restart) is not looked for on
    /// the instance in use, where its number means nothing.
    #[test]
    fn an_unknown_remote_video_is_not_found_rather_than_guessed() {
        let _serial = nj_base::testlock::serial();
        forget_places();
        assert_eq!(details(&client(), 12345), Err(ApiError::Status(404)));
    }
}

