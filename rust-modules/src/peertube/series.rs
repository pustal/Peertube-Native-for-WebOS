//! **Channels and playlists, shown as series.**
//!
//! A channel holds videos in an order (newest first), and so does a playlist (its own order). The
//! app already has everything such a thing needs on its *series* page: Play (carry on where you
//! left off), Shuffle, an episode list, and playback that goes on to the next episode, with
//! Previous and Next in the player. So each is answered here as a Jellyfin `Series`
//! ([`ids::Source`]), its videos as the series' `Episode`s, cut into `Season`s of [`SEASON_SIZE`]
//! so a long one never loads more than that at once.
//!
//! | Request                                    | Answered with                                     |
//! | ------------------------------------------ | ------------------------------------------------- |
//! | `/Items?ParentId={Channels}`               | the instance's channels as series ([`listing`])   |
//! | `/Items?ParentId={Playlists}`              | the account's playlists as series                 |
//! | `/Items/{series}`, `/Items/{season}`…      | one series, season or episode ([`item`])          |
//! | `/Shows/{series}/Seasons`                  | its seasons                                       |
//! | `/Shows/{series}/Episodes?SeasonId=`       | one season's videos, in the series' order         |
//! | `/Shows/{series}/Episodes?AdjacentTo=`     | a video and the ones either side (Previous/Next)  |
//! | `/Shows/{series}/Episodes?SortBy=Random`   | a shuffle's draw                                  |
//! | `/Shows/NextUp?SeriesId=`                  | the video Play starts: a resume point, else the   |
//! |                                            | first unwatched, else the first                   |
//!
//! The API addresses a channel by its handle (`name@host`), not its number, so a channel's series
//! works once a listing, search or video page has shown the channel in this run
//! ([`super::cache`]); a channel that has not been seen answers `404`, and the event log says so.
//! A playlist is addressed by its number, so it always opens (a private one only for its owner).
use super::api::ApiError;
use super::cache;
use super::convert::{self, id_of, number, text};
use super::gateway::{self, convert_rows, empty, ok, status, Answer, Ctx, Request, PAGE_MAX};
use super::ids::{self, Kind, Source, SEASON_SIZE};
use super::sessions;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The most videos of a series whose order is read (Previous/Next, Shuffle, NextUp): five calls.
/// A series longer than that still lists every season; only those helpers stop at its first.
const ORDER_LIMIT: i64 = 500;

/// The most videos one unpaged episode request (a whole series at once) returns.
const WHOLE_SERIES_LIMIT: i64 = 200;

// ---- where a series lives -------------------------------------------------------------------

/// Where a series is read from.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Place {
    /// The object's own path (`/video-channels/{handle}`, `/video-playlists/{id}`).
    base: String,
    /// A playlist lists elements (`{position, video}`) in its own order; a channel lists videos,
    /// newest first.
    playlist: bool,
}

impl Place {
    /// The query for one page of the series' videos.
    fn page(&self, start: i64, count: i64) -> Vec<(&'static str, String)> {
        let mut q = vec![("start", start.to_string()), ("count", count.to_string())];
        if !self.playlist {
            q.push(("sort", "-publishedAt".into()));
        }
        q
    }

    /// The videos of one page, in place: a playlist element whose video was deleted (or is no
    /// longer visible) keeps its place as `None`, so positions match the playlist's own.
    fn videos(&self, page: &Value) -> Vec<Option<Value>> {
        page["data"].as_array().into_iter().flatten()
            .map(|row| if self.playlist { row.get("video").filter(|v| v.is_object()).cloned() } else { Some(row.clone()) })
            .collect()
    }
}

/// Where `source` lives on the instance, or `None` for a channel never seen (in this run, or one
/// whose channels were kept: `cache::channel`).
fn place(ctx: &Ctx<'_>, source: Source) -> Option<Place> {
    match source {
        Source::Channel(n) => {
            let Some(c) = cache::channel(ctx.server, n) else {
                nj_base::eventlog::log(&format!("peertube: channel {n} has never been listed here, so its handle is unknown"));
                return None;
            };
            Some(Place { base: format!("/video-channels/{}", crate::catalog::urlenc_str(&c.handle)), playlist: false })
        }
        Source::Playlist(n) => Some(Place { base: format!("/video-playlists/{n}"), playlist: true }),
    }
}

/// How many seasons `videos` videos make.
pub(super) fn seasons_for(videos: i64) -> i64 {
    (videos.max(0) + SEASON_SIZE as i64 - 1) / SEASON_SIZE as i64
}

/// The name of season `number` of a series of `videos` videos: the range of videos it holds
/// (`1–100`, `101–163`), which needs no translation.
pub(super) fn season_name(number: i64, videos: i64) -> String {
    let first = (number - 1) * SEASON_SIZE as i64 + 1;
    let last = (number * SEASON_SIZE as i64).min(videos.max(first));
    format!("{first}–{last}")
}

// ---- where a video sits ---------------------------------------------------------------------

/// The ids of a series' videos in its order, kept for a short while: Previous/Next and the episode
/// page both need to know where a video sits, and reading the order each time would be a waste. A
/// handful of series are kept; a new answer replaces the oldest. A playlist place whose video is
/// gone holds `0`, which no video has, so positions stay the playlist's own.
struct Order {
    source: Source,
    server: u64,
    at: Instant,
    ids: Arc<Vec<u64>>,
}

static ORDERS: Mutex<Vec<Order>> = Mutex::new(Vec::new());

/// How long a series' order is trusted before it is read again.
const ORDER_FRESH: Duration = Duration::from_secs(120);
/// How many series' orders (and opened series) are kept.
const KEPT: usize = 4;

/// The ids of up to [`ORDER_LIMIT`] of the series' first videos, in its order.
fn order(ctx: &Ctx<'_>, source: Source, place: &Place) -> Result<Arc<Vec<u64>>, ApiError> {
    {
        let kept = ORDERS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(o) = kept.iter().find(|o| o.source == source && o.server == ctx.server && o.at.elapsed() < ORDER_FRESH) {
            return Ok(o.ids.clone());
        }
    }
    let mut found = Vec::new();
    let mut start = 0;
    while start < ORDER_LIMIT {
        let page = ctx.get(&format!("{}/videos", place.base), &place.page(start, PAGE_MAX))?;
        let rows = place.videos(&page);
        for v in &rows {
            // Every row is converted for what it teaches the cache (pictures, length).
            if let Some(v) = v {
                ctx.video(v, ids::CHANNELS_VIEW);
            }
            found.push(v.as_ref().and_then(id_of).unwrap_or(0));
        }
        let total = page["total"].as_i64().unwrap_or(0);
        start += PAGE_MAX;
        if rows.is_empty() || start >= total {
            break;
        }
    }
    let found = Arc::new(found);
    let mut kept = ORDERS.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|o| o.source != source || o.server != ctx.server);
    if kept.len() >= KEPT {
        kept.remove(0);
    }
    kept.push(Order { source, server: ctx.server, at: Instant::now(), ids: found.clone() });
    Ok(found)
}

/// Forget every kept order and opened series: something the account changed (a subscription)
/// shows on the next answer.
pub(super) fn forget() {
    ORDERS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    OPENED.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

// ---- the series, season and episode items ---------------------------------------------------

/// The fields every series item shares.
fn series_item(ctx: &Ctx<'_>, source: Source, name: &str, view: u64, videos: i64) -> Option<Value> {
    Some(json!({
        "Id": ids::series_guid(source)?, "Name": name, "SortName": name.to_lowercase(), "ServerId": ctx.server_id,
        "Type": "Series", "IsFolder": true, "MediaType": "Video", "Status": "Continuing",
        "ParentId": ids::guid(Kind::View, view),
        "ChildCount": seasons_for(videos), "RecursiveItemCount": videos,
        "UserData": { "IsFavorite": false, "Played": false },
    }))
}

/// A channel as a `Series`, from the channel object a listing or `/video-channels/{handle}`
/// returned, holding `videos` videos. `subscribed` is the account's subscription to it.
pub(super) fn channel_series(ctx: &Ctx<'_>, c: &Value, videos: Option<i64>, subscribed: bool) -> Option<Value> {
    let source = Source::Channel(id_of(c)?);
    let info = convert::remember_channel(ctx.server, c)?;
    let name = text(c, "displayName").or_else(|| text(c, "name"))?.to_string();
    let videos = videos.or_else(|| number(c, "videosCount").map(|v| v as i64)).unwrap_or(0);
    let mut item = series_item(ctx, source, &name, ids::CHANNELS_VIEW, videos)?;
    item["UserData"]["IsFavorite"] = json!(subscribed);
    let obj = item.as_object_mut()?;
    if let Some(d) = text(c, "description") {
        obj.insert("Overview".into(), json!(d));
    }
    if let Some(avatar) = info.avatar.as_deref() {
        obj.insert("ImageTags".into(), json!({ "Primary": convert::image_tag(avatar) }));
    }
    if let Some(wide) = info.banner.as_deref().or(info.avatar.as_deref()) {
        obj.insert("BackdropImageTags".into(), json!([convert::image_tag(wide)]));
    }
    if let Some(when) = text(c, "createdAt") {
        obj.insert("DateCreated".into(), json!(when));
    }
    Some(item)
}

/// A playlist as a `Series`, from the playlist object a listing or `/video-playlists/{id}`
/// returned, holding `videos` videos.
pub(super) fn playlist_series(ctx: &Ctx<'_>, p: &Value, videos: Option<i64>) -> Option<Value> {
    let n = id_of(p)?;
    let name = text(p, "displayName")?.to_string();
    let videos = videos.or_else(|| number(p, "videosLength").map(|v| v as i64)).unwrap_or(0);
    let mut item = series_item(ctx, Source::Playlist(n), &name, ids::PLAYLISTS_VIEW, videos)?;
    let thumb = super::convert::picture(p, super::convert::Picture::Card);
    cache::put_playlist_art(ctx.server, n, thumb.clone());
    let obj = item.as_object_mut()?;
    if let Some(d) = text(p, "description") {
        obj.insert("Overview".into(), json!(d));
    }
    if let Some(t) = thumb.as_deref() {
        obj.insert("ImageTags".into(), json!({ "Primary": convert::image_tag(t) }));
        obj.insert("BackdropImageTags".into(), json!([convert::image_tag(t)]));
    }
    if let Some(when) = text(p, "updatedAt") {
        obj.insert("DateCreated".into(), json!(when));
    }
    Some(item)
}

/// Season `number` of `series_item` (which holds `videos` videos).
fn season(source: Source, number: i64, videos: i64, series_item: &Value, server_id: &str) -> Option<Value> {
    let id = ids::season_guid(source, number as u64)?;
    let in_season = (videos - (number - 1) * SEASON_SIZE as i64).clamp(0, SEASON_SIZE as i64);
    let mut item = json!({
        "Id": id, "Name": season_name(number, videos), "ServerId": server_id,
        "Type": "Season", "IsFolder": true, "IndexNumber": number,
        "SeriesId": series_item["Id"], "SeriesName": series_item["Name"], "ParentId": series_item["Id"],
        "ChildCount": in_season, "RecursiveItemCount": in_season,
        "UserData": { "Played": false, "IsFavorite": false },
    });
    if let Some(tag) = series_item["ImageTags"]["Primary"].as_str() {
        item["ImageTags"] = json!({ "Primary": tag });
        item["SeriesPrimaryImageTag"] = json!(tag);
    }
    Some(item)
}

/// A video as episode `position` (0-based, in the series' order) of `series_item`.
fn episode(ctx: &Ctx<'_>, source: Source, v: &Value, position: i64, videos: i64, series_item: &Value) -> Option<Value> {
    let video = id_of(v)?;
    let id = ids::episode_guid(source, video)?;
    let mut item = ctx.video(v, ids::CHANNELS_VIEW)?;
    let number = position / SEASON_SIZE as i64 + 1;
    let season_id = ids::season_guid(source, number as u64)?;
    let obj = item.as_object_mut()?;
    obj.insert("Id".into(), json!(id));
    obj.insert("Type".into(), json!("Episode"));
    obj.insert("SeriesId".into(), series_item["Id"].clone());
    obj.insert("SeriesName".into(), series_item["Name"].clone());
    obj.insert("SeasonId".into(), json!(season_id));
    obj.insert("SeasonName".into(), json!(season_name(number, videos)));
    obj.insert("ParentId".into(), json!(season_id));
    obj.insert("IndexNumber".into(), json!(position + 1));
    obj.insert("ParentIndexNumber".into(), json!(number));
    if let Some(tag) = series_item["ImageTags"]["Primary"].as_str() {
        obj.insert("SeriesPrimaryImageTag".into(), json!(tag));
    }
    if let Some(sources) = obj.get_mut("MediaSources").and_then(Value::as_array_mut) {
        for s in sources {
            s["Id"] = json!(id);
        }
    }
    Some(item)
}

/// A series' item, where it lives and how many videos it holds: what every series, season and
/// episode answer starts from.
#[derive(Clone)]
struct Opened {
    item: Value,
    place: Place,
    videos: i64,
}

/// Series opened in the last [`OPENED_FRESH`], so the burst of requests one series page makes (the
/// series, its seasons, a season's videos, Play's next video) reads the series once. The instance
/// allows 50 API calls in 10 seconds; this keeps a page well under that.
static OPENED: Mutex<Vec<(u64, Source, Instant, Opened)>> = Mutex::new(Vec::new());
/// How long an opened series is reused.
const OPENED_FRESH: Duration = Duration::from_secs(30);

fn open(ctx: &Ctx<'_>, source: Source) -> Result<Option<Opened>, ApiError> {
    {
        let kept = OPENED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, _, _, o)) = kept.iter().find(|(s, src, at, _)| *s == ctx.server && *src == source && at.elapsed() < OPENED_FRESH) {
            return Ok(Some(o.clone()));
        }
    }
    let opened = open_fresh(ctx, source)?;
    if let Some(o) = &opened {
        let mut kept = OPENED.lock().unwrap_or_else(|e| e.into_inner());
        kept.retain(|(s, src, _, _)| *s != ctx.server || *src != source);
        if kept.len() >= KEPT {
            kept.remove(0);
        }
        kept.push((ctx.server, source, Instant::now(), o.clone()));
    }
    Ok(opened)
}

/// [`open`], read from the instance: the object and the size of its video list.
fn open_fresh(ctx: &Ctx<'_>, source: Source) -> Result<Option<Opened>, ApiError> {
    let Some(place) = place(ctx, source) else { return Ok(None) };
    let object = ctx.get(&place.base, &[])?;
    // The listing's own count is the one the seasons are cut by (a channel's `videosCount`, where
    // present, can count videos a visitor cannot list).
    let first = ctx.get(&format!("{}/videos", place.base), &place.page(0, 1))?;
    let videos = first["total"].as_i64().unwrap_or(0);
    let item = match source {
        Source::Channel(_) => {
            let subscribed = super::account::subscribed(ctx, &object)?;
            channel_series(ctx, &object, Some(videos), subscribed)
        }
        Source::Playlist(_) => playlist_series(ctx, &object, Some(videos)),
    };
    Ok(item.map(|item| Opened { item, place, videos }))
}

// ---- requests -------------------------------------------------------------------------------

/// `GET /Items/{id}` for a series, season, episode or channel id.
pub(super) fn item(ctx: &Ctx<'_>, guid: &str) -> Answer {
    let source = ids::series_of(guid)
        .or_else(|| ids::number_of(guid, Kind::Channel).map(Source::Channel));
    if let Some(source) = source {
        let Some(mut o) = open(ctx, source)? else { return Ok(status(404)) };
        let order = order(ctx, source, &o.place)?;
        let unwatched = order.iter().filter(|v| **v != 0 && !sessions::progress(ctx.server, **v).played).count();
        o.item["UserData"]["UnplayedItemCount"] = json!(unwatched);
        return Ok(ok(o.item));
    }
    if let Some((source, number)) = ids::season_of(guid) {
        let Some(o) = open(ctx, source)? else { return Ok(status(404)) };
        if number == 0 || number as i64 > seasons_for(o.videos) {
            return Ok(status(404));
        }
        return Ok(season(source, number as i64, o.videos, &o.item, &ctx.server_id).map(ok).unwrap_or_else(|| status(404)));
    }
    if let Some((source, video)) = ids::episode_of(guid) {
        return Ok(episodes_by_id(ctx, source, &[video])?.into_iter().next().map(ok).unwrap_or_else(|| status(404)));
    }
    Ok(status(404))
}

/// The episodes of `source` for these video ids, in the order asked, each at its place in the
/// series. A video that is no longer in it (or beyond its first [`ORDER_LIMIT`]) is left out.
pub(super) fn episodes_by_id(ctx: &Ctx<'_>, source: Source, videos: &[u64]) -> Result<Vec<Value>, ApiError> {
    let Some(o) = open(ctx, source)? else { return Ok(Vec::new()) };
    let order = order(ctx, source, &o.place)?;
    let mut rows = Vec::new();
    for want in videos.iter().filter(|v| **v != 0) {
        let Some(position) = order.iter().position(|id| id == want) else { continue };
        let v = super::account::video_details(ctx, *want)?;
        rows.extend(episode(ctx, source, &v, position as i64, o.videos, &o.item));
    }
    Ok(rows)
}

/// `GET /Shows/{series}/Seasons`.
pub(super) fn seasons(ctx: &Ctx<'_>, guid: &str) -> Answer {
    let Some(source) = ids::series_of(guid) else { return Ok(ok(empty())) };
    let Some(o) = open(ctx, source)? else { return Ok(status(404)) };
    let rows: Vec<Value> = (1..=seasons_for(o.videos))
        .filter_map(|n| season(source, n, o.videos, &o.item, &ctx.server_id)).collect();
    let n = rows.len() as i64;
    Ok(ok(convert::query_result(rows, n, 0)))
}

/// `GET /Shows/{series}/Episodes`: one season (`SeasonId`), a video and its neighbours
/// (`AdjacentTo`), a shuffle's draw (`SortBy=Random`), or a run of the whole series.
pub(super) fn episodes(ctx: &Ctx<'_>, req: &Request, guid: &str) -> Answer {
    let Some(source) = ids::series_of(guid) else { return Ok(ok(empty())) };
    let Some(o) = open(ctx, source)? else { return Ok(status(404)) };
    if req.list("sortby").iter().any(|s| s.eq_ignore_ascii_case("Random")) {
        return shuffle_draw(ctx, source, &o, guid, req);
    }
    if let Some(adjacent) = req.param("adjacentto").and_then(ids::episode_of).filter(|(s, _)| *s == source) {
        let order = order(ctx, source, &o.place)?;
        let Some(at) = order.iter().position(|id| *id == adjacent.1) else { return Ok(ok(empty())) };
        // The nearest playable neighbour each side (a playlist's deleted videos are skipped).
        let before = order[..at].iter().rev().find(|v| **v != 0).copied();
        let after = order[at + 1..].iter().find(|v| **v != 0).copied();
        let near: Vec<u64> = before.into_iter().chain([adjacent.1]).chain(after).collect();
        let rows = episodes_by_id(ctx, source, &near)?;
        let n = rows.len() as i64;
        return Ok(ok(convert::query_result(rows, n, 0)));
    }
    let (first, limit) = match req.param("seasonid").and_then(ids::season_of) {
        Some((s, number)) if s == source && number > 0 => ((number as i64 - 1) * SEASON_SIZE as i64, SEASON_SIZE as i64),
        Some(_) => return Ok(ok(empty())),
        None => (
            req.int("startindex").unwrap_or(0).max(0),
            req.int("limit").unwrap_or(WHOLE_SERIES_LIMIT).clamp(1, WHOLE_SERIES_LIMIT),
        ),
    };
    let rows = run(ctx, source, &o, first, limit)?;
    Ok(ok(convert::query_result(rows, o.videos, first)))
}

/// The episodes at positions `first..first + limit` of an opened series, read a page of at most
/// [`PAGE_MAX`] at a time.
fn run(ctx: &Ctx<'_>, source: Source, o: &Opened, first: i64, limit: i64) -> Result<Vec<Value>, ApiError> {
    let mut rows = Vec::new();
    let mut start = first;
    while start < first + limit {
        let count = (first + limit - start).min(PAGE_MAX);
        let page = ctx.get(&format!("{}/videos", o.place.base), &o.place.page(start, count))?;
        let list = o.place.videos(&page);
        if list.is_empty() {
            break;
        }
        for (i, v) in list.iter().enumerate() {
            if let Some(v) = v {
                rows.extend(episode(ctx, source, v, start + i as i64, o.videos, &o.item));
            }
        }
        start += list.len() as i64;
    }
    Ok(rows)
}

/// A shuffle's draw: the series' first videos (up to [`ORDER_LIMIT`]) in a random order, as bare
/// episode ids (the draw is only an order; each video is read in full when it plays).
fn shuffle_draw(ctx: &Ctx<'_>, source: Source, o: &Opened, series_guid: &str, req: &Request) -> Answer {
    let order = order(ctx, source, &o.place)?;
    let limit = req.int("limit").unwrap_or(ORDER_LIMIT).clamp(1, ORDER_LIMIT) as usize;
    let mut draw: Vec<u64> = order.iter().copied().filter(|v| *v != 0).collect();
    shuffle(&mut draw, gateway::random_seed());
    let rows: Vec<Value> = draw.into_iter().take(limit)
        .filter_map(|v| ids::episode_guid(source, v))
        .map(|id| json!({ "Id": id, "Type": "Episode", "SeriesId": series_guid, "IsFolder": false }))
        .collect();
    let n = rows.len() as i64;
    Ok(ok(convert::query_result(rows, n, 0)))
}

/// Shuffle `list` in place (Fisher–Yates, driven by a small xorshift generator seeded with `seed`).
/// Not cryptographic: it only has to differ from one draw to the next.
fn shuffle(list: &mut [u64], seed: u64) {
    let mut state = seed | 1;
    for i in (1..list.len()).rev() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        list.swap(i, (state % (i as u64 + 1)) as usize);
    }
}

/// `GET /Shows/NextUp`: for one series (`SeriesId`), the video its Play button starts — the first
/// with a resume point, else the first not yet watched, else the first — in the series' order.
/// Without a series there is nothing to carry on with.
pub(super) fn next_up(ctx: &Ctx<'_>, req: &Request) -> Answer {
    let Some(source) = req.param("seriesid").and_then(ids::series_of) else { return Ok(ok(empty())) };
    let Some(o) = open(ctx, source)? else { return Ok(ok(empty())) };
    let order = order(ctx, source, &o.place)?;
    let playable: Vec<u64> = order.iter().copied().filter(|v| *v != 0).collect();
    let progress = |v: &&u64| sessions::progress(ctx.server, **v);
    let pick = playable.iter().find(|v| progress(v).position > 0.0)
        .or_else(|| playable.iter().find(|v| !progress(v).played))
        .or_else(|| playable.first());
    let rows = match pick {
        Some(v) => episodes_by_id(ctx, source, &[*v])?,
        None => Vec::new(),
    };
    let n = rows.len() as i64;
    Ok(ok(convert::query_result(rows, n, 0)))
}

/// The series' seasons, or a season's episodes, for `/Items?ParentId={series or season}`.
pub(super) fn children(ctx: &Ctx<'_>, req: &Request, parent: &str) -> Option<Answer> {
    if ids::series_of(parent).is_some() {
        return Some(seasons(ctx, parent));
    }
    let (source, _) = ids::season_of(parent)?;
    let series = ids::series_guid(source)?;
    let mut season_req = Request::parse(&format!("/Shows/{series}/Episodes?SeasonId={parent}"), req.method, None);
    season_req.params.extend(req.params.iter().filter(|(k, _)| k.as_str() != "parentid").map(|(k, v)| (k.clone(), v.clone())));
    Some(episodes(ctx, &season_req, &series))
}

/// Every video of a series (or one season of it), to mark watched or unwatched; up to
/// [`WHOLE_SERIES_LIMIT`] videos, which covers a season and any series short enough to mean it.
pub(super) fn videos_of_folder(ctx: &Ctx<'_>, guid: &str) -> Result<Option<Vec<u64>>, ApiError> {
    let (source, range) = match (ids::series_of(guid), ids::season_of(guid)) {
        (Some(s), _) => (s, (0, WHOLE_SERIES_LIMIT)),
        (_, Some((s, n))) if n > 0 => (s, ((n as i64 - 1) * SEASON_SIZE as i64, SEASON_SIZE as i64)),
        _ => return Ok(None),
    };
    let Some(place) = place(ctx, source) else { return Ok(None) };
    let order = order(ctx, source, &place)?;
    let (from, len) = (range.0.max(0) as usize, range.1.max(0) as usize);
    Ok(Some(order.iter().skip(from).take(len).copied().filter(|v| *v != 0).collect()))
}

// ---- listings -------------------------------------------------------------------------------

/// The `/video-channels` sort from the app's `SortBy`: names A→Z, else the newest first.
fn listing_sort(req: &Request) -> &'static str {
    match req.list("sortby").first().map(String::as_str) {
        Some("SortName" | "Name") if !req.param("sortorder").is_some_and(|o| o.to_ascii_lowercase().starts_with("desc")) => "name",
        Some("SortName" | "Name") => "-name",
        _ => "-createdAt",
    }
}

/// `/Items?ParentId={Channels}`: the channels the instance knows (its own and those it follows),
/// a page at a time.
pub(super) fn listing(ctx: &Ctx<'_>, req: &Request) -> Answer {
    let (start, limit) = gateway::paging(req);
    let page = ctx.get("/video-channels", &[("start", start.to_string()), ("count", limit.to_string()), ("sort", listing_sort(req).into())])?;
    let subscribed = super::account::subscribed_set(ctx, &page["data"])?;
    let (rows, total) = convert_rows(&page, |c| channel_series(ctx, c, None, subscribed.contains(&id_of(c).unwrap_or(0))));
    Ok(ok(convert::query_result(rows, total, start)))
}

/// `/Items?ParentId={Playlists}`: the account's own playlists (Watch later included), recently
/// changed first. Empty for a visitor.
pub(super) fn playlists(ctx: &Ctx<'_>, req: &Request) -> Answer {
    let Some(account) = super::account::name(ctx)? else { return Ok(ok(empty())) };
    let (start, limit) = gateway::paging(req);
    let page = ctx.get(&format!("/accounts/{}/video-playlists", crate::catalog::urlenc_str(&account)),
        &[("start", start.to_string()), ("count", limit.to_string()), ("sort", "-updatedAt".into())])?;
    let (rows, total) = convert_rows(&page, |p| playlist_series(ctx, p, None));
    Ok(ok(convert::query_result(rows, total, start)))
}

/// The newest channels, for the *Channels* library's row on Home.
pub(super) fn latest(ctx: &Ctx<'_>, limit: i64) -> Result<Vec<Value>, ApiError> {
    let page = ctx.get("/video-channels", &[("count", limit.to_string()), ("sort", "-createdAt".into())])?;
    let subscribed = super::account::subscribed_set(ctx, &page["data"])?;
    Ok(convert_rows(&page, |c| channel_series(ctx, c, None, subscribed.contains(&id_of(c).unwrap_or(0)))).0)
}

/// Channels named like `q`, as series, for the search page.
pub(super) fn search(ctx: &Ctx<'_>, q: &str, limit: i64) -> Result<Vec<Value>, ApiError> {
    let page = ctx.get("/search/video-channels", &[("search", q.to_string()), ("count", limit.to_string())])?;
    let subscribed = super::account::subscribed_set(ctx, &page["data"])?;
    Ok(convert_rows(&page, |c| channel_series(ctx, c, None, subscribed.contains(&id_of(c).unwrap_or(0)))).0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seasons_are_runs_of_a_hundred_named_by_their_range() {
        assert_eq!(seasons_for(0), 0);
        assert_eq!(seasons_for(100), 1);
        assert_eq!(seasons_for(163), 2);
        assert_eq!(season_name(1, 163), "1–100");
        assert_eq!(season_name(2, 163), "101–163");
    }

    #[test]
    fn a_shuffle_keeps_every_video_and_differs_between_seeds() {
        let mut a: Vec<u64> = (1..=50).collect();
        let mut b = a.clone();
        shuffle(&mut a, 1);
        shuffle(&mut b, 2);
        assert_ne!(a, b);
        let mut sorted = a.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (1..=50).collect::<Vec<_>>());
    }

    #[test]
    fn a_playlist_keeps_the_places_of_its_deleted_videos() {
        let place = Place { base: "/video-playlists/3".into(), playlist: true };
        let page = json!({ "total": 3, "data": [
            { "position": 1, "video": { "id": 10 } }, { "position": 2, "video": null }, { "position": 3, "video": { "id": 12 } },
        ] });
        let ids: Vec<Option<u64>> = place.videos(&page).iter().map(|v| v.as_ref().and_then(id_of)).collect();
        assert_eq!(ids, [Some(10), None, Some(12)]);
        assert!(!place.page(0, 10).iter().any(|(k, _)| *k == "sort"), "a playlist keeps its own order");
        let channel = Place { base: "/video-channels/c%40x".into(), playlist: false };
        assert!(channel.page(0, 10).contains(&("sort", "-publishedAt".to_string())), "a channel is newest first");
    }
}
