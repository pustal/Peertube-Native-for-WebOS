//! PeerTube objects → the Jellyfin-shaped JSON the rest of the app reads (`jf::models`).
//!
//! Every function takes an object exactly as the REST API returns it (a video from a list or from
//! `/videos/{id}`, a channel…) and returns a value that deserializes into `BaseItemDto` (or the
//! DTO named on the function). Absent fields stay absent rather than being sent empty: the models
//! default every field, and an empty string where a date or a number belongs would be a wrong
//! value, not a missing one.
//!
//! Converting a video or channel also records what its id alone cannot say (its pictures, its
//! handle, its length) in [`super::cache`], for the media paths to read back.
use super::cache::{self, Caption, ChannelInfo, VideoArt};
use super::ids::{self, Kind};
use super::sessions;
use serde_json::{json, Map, Value};

/// 100 ns ticks per second, Jellyfin's time unit.
pub(crate) const TICKS_PER_SECOND: f64 = 10_000_000.0;

/// Seconds → ticks.
pub(crate) fn ticks(seconds: f64) -> i64 {
    (seconds.max(0.0) * TICKS_PER_SECOND).round() as i64
}

/// Ticks → seconds.
pub(crate) fn seconds(ticks: i64) -> f64 {
    ticks.max(0) as f64 / TICKS_PER_SECOND
}

/// A string field of `v`, or `None` when absent, null or empty.
pub(crate) fn text<'a>(v: &'a Value, field: &str) -> Option<&'a str> {
    v.get(field).and_then(Value::as_str).filter(|s| !s.trim().is_empty())
}

/// A number field of `v` (accepted as a JSON number or a numeric string).
pub(crate) fn number(v: &Value, field: &str) -> Option<f64> {
    match v.get(field)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// An id field of `v` as an unsigned number (`id`, `channel.id`…).
pub(crate) fn id_of(v: &Value) -> Option<u64> {
    v.get("id")?.as_u64()
}

/// A short, stable image tag for a picture: changes when the picture's path does, so a new
/// thumbnail is fetched again and an unchanged one comes from the TV's image cache.
pub(crate) fn image_tag(path: &str) -> String {
    format!("{:012x}", ids::server_number(path))
}

/// The item list `{Items, TotalRecordCount, StartIndex}` (`QueryResult`).
pub(crate) fn query_result(items: Vec<Value>, total: i64, start: i64) -> Value {
    json!({ "Items": items, "TotalRecordCount": total.max(0), "StartIndex": start.max(0) })
}

/// A PeerTube timestamp (`2025-03-14T10:00:00.000Z`) as a Jellyfin date, and its year.
fn insert_date(obj: &mut Map<String, Value>, when: &str) {
    obj.insert("PremiereDate".into(), json!(when));
    if let Some(y) = when.get(..4).and_then(|y| y.parse::<i64>().ok()) {
        obj.insert("ProductionYear".into(), json!(y));
    }
}

/// The library views. *Recent*, *Trending* and *Local* are movie libraries (each video is a
/// title); *Channels* is a series library, because each channel is a series of videos
/// ([`super::series`]). Signed in (`account`), *Subscriptions* (a movie library, first) and
/// *Playlists* (a series library) join them; a visitor who follows channels on this TV
/// (`following`) has *Subscriptions* too.
pub(crate) fn views(server_id: &str, account: bool, following: bool) -> Vec<Value> {
    let view = |n: u64, name: &str, kind: &str| json!({
        "Id": ids::guid(Kind::View, n), "Name": name, "ServerId": server_id,
        "Type": "CollectionFolder", "CollectionType": kind, "IsFolder": true,
    });
    let mut list = Vec::new();
    if account || following {
        list.push(view(ids::SUBSCRIPTIONS_VIEW, "Subscriptions", "movies"));
    }
    list.extend([
        view(ids::RECENT_VIEW, "Recent", "movies"),
        view(ids::TRENDING_VIEW, "Trending", "movies"),
        view(ids::LOCAL_VIEW, "Local", "movies"),
        view(ids::LIVE_VIEW, "Live", "movies"),
        view(ids::CHANNELS_VIEW, "Channels", "tvshows"),
    ]);
    if account {
        list.push(view(ids::PLAYLISTS_VIEW, "Playlists", "tvshows"));
    }
    list
}

// ---- pictures -------------------------------------------------------------------------------

/// The largest of an actor's images (`avatars`, `banners`), as its path on the instance that
/// answered, else its absolute URL (`fileUrl`, recent versions). The path comes first: the
/// instance serves (and caches) every federated picture itself, so artwork stays on the one server
/// the app is talking to. Older instances had a single `avatar`.
pub(crate) fn largest_image(v: &Value, list: &str, single: &str) -> Option<String> {
    let best = v.get(list).and_then(Value::as_array).into_iter().flatten()
        .max_by_key(|i| i.get("width").and_then(Value::as_u64).unwrap_or(0))
        .or_else(|| v.get(single).filter(|i| i.is_object()))?;
    text(best, "path").or_else(|| text(best, "fileUrl")).map(str::to_string)
}

/// Record what a channel's id cannot say: its handle and pictures.
pub(crate) fn remember_channel(server: u64, c: &Value) -> Option<ChannelInfo> {
    let id = id_of(c)?;
    let name = text(c, "name")?;
    let handle = match text(c, "host") {
        Some(host) => format!("{name}@{host}"),
        None => name.to_string(),
    };
    let info = ChannelInfo { handle, avatar: largest_image(c, "avatars", "avatar"), banner: largest_image(c, "banners", "banner") };
    cache::put_channel(server, id, info.clone());
    Some(info)
}

// ---- videos ---------------------------------------------------------------------------------

/// A video's description: the full text from `/videos/{id}`, else the list's truncated one.
fn description(v: &Value) -> Option<&str> {
    text(v, "description").or_else(|| text(v, "truncatedDescription"))
}

/// The viewer's progress in a video (kept for this run, [`sessions::progress`]).
pub(crate) fn user_data(server: u64, video: u64, duration: f64) -> Value {
    let p = sessions::progress(server, video);
    let mut data = json!({
        "PlaybackPositionTicks": ticks(p.position),
        "PlayCount": i64::from(p.played),
        "Played": p.played,
        "IsFavorite": false,
    });
    if duration > 0.0 && p.position > 0.0 {
        data["PlayedPercentage"] = json!((p.position / duration * 100.0).clamp(0.0, 100.0));
    }
    data
}

/// A video as a `Movie` item, listed under library view `view`. `server` is the instance's
/// [`ids::server_number`], `server_id` its item id.
pub(crate) fn video(v: &Value, server: u64, server_id: &str, view: u64) -> Option<Value> {
    let video_id = id_of(v)?;
    video_as(v, VideoKey { server, video: video_id, id: ids::guid(Kind::Video, video_id), own: true }, server_id, view)
}

/// How a converted video is known: what its facts are filed under, and its item id.
pub(crate) struct VideoKey {
    /// The key its facts (pictures, progress, the negotiated file) are filed under: the
    /// instance's [`ids::server_number`], or [`super::remote::SERVER`] for a video on another
    /// instance.
    pub(crate) server: u64,
    /// Its number under that key.
    pub(crate) video: u64,
    /// Its item id.
    pub(crate) id: String,
    /// It is a video of the instance the app browses (its own or one federated to it), so its
    /// channel opens there and the account's history speaks for it. A video found on another
    /// instance ([`super::remote`]) is neither: its channel is not this instance's channel of
    /// the same number.
    pub(crate) own: bool,
}

/// Which of a video's (or playlist's) pictures to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Picture {
    /// A card's: small.
    Card,
    /// A backdrop's: the size of a large part of the screen, dimmed behind text.
    Backdrop,
}

/// The width PeerTube's own card picture has (`thumbnailPath`, 280×157).
const CARD_PICTURE_W: u64 = 280;
/// The width of the backdrop wanted: plenty for a dimmed picture behind text, and about a third
/// of the bytes of the 1920-wide one, which a TV takes long to fetch and to decode.
const BACKDROP_PICTURE_W: u64 = 1280;

/// The path (or, from the `thumbnails` list, the absolute URL) of `v`'s `which` picture.
///
/// PeerTube 8 lists every size of a picture in `thumbnails` (`fileUrl`, `width`, `aspectRatio`);
/// an instance whose files live on object storage (PeerTube.org) may then leave the older
/// `thumbnailPath` and `previewPath` empty, and its cards had no picture. A card keeps
/// `thumbnailPath` when it is there (the same 280-wide file); a backdrop takes the listed size
/// nearest [`BACKDROP_PICTURE_W`] before `previewPath`, which is the 1920-wide one.
pub(crate) fn picture(v: &Value, which: Picture) -> Option<String> {
    match which {
        Picture::Card => text(v, "thumbnailPath").map(str::to_string)
            .or_else(|| sized_picture(v, CARD_PICTURE_W)),
        Picture::Backdrop => sized_picture(v, BACKDROP_PICTURE_W)
            .or_else(|| text(v, "previewPath").map(str::to_string)),
    }
}

/// From `v`'s `thumbnails` list, the smallest landscape picture at least `width` wide, else the
/// widest one there is.
fn sized_picture(v: &Value, width: u64) -> Option<String> {
    let listed: Vec<(u64, &str)> = v["thumbnails"].as_array().into_iter().flatten()
        .filter_map(|t| {
            let (w, h) = (t["width"].as_u64()?, t["height"].as_u64()?);
            let url = text(t, "fileUrl").filter(|u| super::media::is_absolute(u))?;
            (w > h).then_some((w, url))
        })
        .collect();
    let fits = listed.iter().filter(|(w, _)| *w >= width).min_by_key(|(w, _)| *w);
    fits.or_else(|| listed.iter().max_by_key(|(w, _)| *w)).map(|(_, url)| url.to_string())
}

/// [`video`] under any [`VideoKey`].
pub(crate) fn video_as(v: &Value, key: VideoKey, server_id: &str, view: u64) -> Option<Value> {
    let VideoKey { server, video: video_id, id, own } = key;
    let name = text(v, "name")?.to_string();
    let duration = number_of_seconds(v);
    // Signed in, the instance says where the account stopped (on any device): it is where this
    // run's progress starts, unless this run already has its own.
    if let Some(at) = v.get("userHistory").and_then(|h| number(h, "currentTime")).filter(|_| own) {
        sessions::seed(server, video_id, at, duration);
    }
    let art = VideoArt { thumbnail: picture(v, Picture::Card), preview: picture(v, Picture::Backdrop) };
    cache::put_video_art(server, video_id, art.clone());
    if duration > 0.0 {
        cache::put_duration(server, video_id, duration);
    }
    let mut item = json!({
        "Id": id,
        "Name": name,
        "SortName": name.to_lowercase(),
        "ServerId": server_id,
        "Type": "Movie",
        "MediaType": "Video",
        "IsFolder": false,
        "ParentId": ids::guid(Kind::View, view),
        // PeerTube's thumbnails are 16:9.
        "PrimaryImageAspectRatio": 16.0 / 9.0,
        "UserData": user_data(server, video_id, duration),
    });
    let obj = item.as_object_mut()?;
    if let Some(thumb) = art.thumbnail.as_deref().or(art.preview.as_deref()) {
        obj.insert("ImageTags".into(), json!({ "Primary": image_tag(thumb) }));
    }
    if let Some(preview) = art.preview.as_deref().or(art.thumbnail.as_deref()) {
        obj.insert("BackdropImageTags".into(), json!([image_tag(preview)]));
    }
    if let Some(d) = description(v) {
        obj.insert("Overview".into(), json!(d));
    }
    if let Some(when) = text(v, "originallyPublishedAt").or_else(|| text(v, "publishedAt")) {
        insert_date(obj, when);
    }
    if let Some(when) = text(v, "publishedAt") {
        obj.insert("DateCreated".into(), json!(when));
    }
    if duration > 0.0 {
        obj.insert("RunTimeTicks".into(), json!(ticks(duration)));
    }
    // The instance's category is the app's genre (its filter menu); the video's own tags its tags.
    let category: Vec<&str> = v.get("category").and_then(|c| text(c, "label")).filter(|_| v["category"]["id"].is_number()).into_iter().collect();
    obj.insert("Genres".into(), json!(category));
    let tags: Vec<&str> = v.get("tags").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    obj.insert("Tags".into(), json!(tags));
    // The channel is shown where a studio would be, and opens the channel's page.
    if let Some(channel) = v.get("channel").filter(|c| c.is_object() && own) {
        remember_channel(server, channel);
        if let (Some(cname), Some(cid)) = (text(channel, "displayName").or_else(|| text(channel, "name")), id_of(channel)) {
            let studio = ids::series_guid(ids::Source::Channel(cid)).unwrap_or_else(|| ids::guid(Kind::Channel, cid));
            obj.insert("Studios".into(), json!([{ "Name": cname, "Id": studio }]));
        }
    }
    let mut sources = media_sources(v, &id);
    // A live stream has no files; while it streams, its playlist is its one source (the video
    // page offers Play from it).
    if sources.is_empty() && v["isLive"].as_bool() == Some(true) {
        sources.extend(super::gateway::live_source(v, &id).map(|(source, _)| source));
    }
    if let Some(source) = sources.first() {
        if let Some(h) = source["MediaStreams"][0]["Height"].as_i64() {
            obj.insert("Height".into(), json!(h));
            obj.insert("Width".into(), json!(h * 16 / 9));
        }
        obj.insert("MediaStreams".into(), source["MediaStreams"].clone());
        obj.insert("MediaSources".into(), json!(sources));
    }
    Some(item)
}

/// A video's media sources, as the video page lists its *Versions*: first the *Automatic* one
/// (the item's own id; the quality limit picks its file when it plays), then, when there is more
/// than one resolution to choose from, one per resolution, largest first, each under its
/// [`ids::file_source_id`]. A listing that carries no files (PeerTube's lists do not) has none.
pub(crate) fn media_sources(v: &Value, id: &str) -> Vec<Value> {
    let Some(mut automatic) = media_source(v, id, None) else { return Vec::new() };
    automatic["Name"] = json!(nj_platform::i18n::msg::browse_detail_version_automatic());
    let files: Vec<WebFile> = web_files(v).into_iter().filter(|f| f.height > 0).collect();
    let mut sources = vec![automatic];
    if files.len() > 1 {
        sources.extend(files.iter().filter_map(|f| {
            let mut source = media_source_for(v, id, f, &[])?;
            source["Id"] = json!(ids::file_source_id(id, f.height)?);
            source["Name"] = json!(format!("{}p", f.height));
            Some(source)
        }));
    }
    sources
}

/// A video's length in seconds (0 for a live stream, or when the answer does not say).
pub(crate) fn number_of_seconds(v: &Value) -> f64 {
    number(v, "duration").filter(|d| *d > 0.0).unwrap_or(0.0)
}

// ---- playable files -------------------------------------------------------------------------

/// One progressive file of a video (a "web video"): what playing it needs to know.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WebFile {
    /// The resolution's height (1080, 720…; 0 for an audio-only file with a still picture).
    pub(crate) height: i64,
    pub(crate) url: String,
    pub(crate) size: i64,
    pub(crate) fps: Option<f64>,
    /// For an HLS rendition's fragmented file, its master playlist: the file plays once
    /// [`super::hls::prepare`] has built its fragment index from it.
    pub(crate) hls_master: Option<String>,
    /// A video-only HLS file whose audio is the playlist's audio-only file (PeerTube 7.1's split
    /// audio): it plays laid out with that audio as one virtual file ([`super::hls::Layout`]).
    pub(crate) split_audio: bool,
}

impl WebFile {
    /// The container, from the file's extension: PeerTube writes MP4 (H.264 and AAC) unless the
    /// instance keeps originals, which can be WebM.
    pub(crate) fn container(&self) -> &'static str {
        let path = self.url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
        if path.ends_with(".webm") {
            "webm"
        } else if path.ends_with(".mkv") {
            "mkv"
        } else if path.ends_with(".ogv") || path.ends_with(".ogg") {
            "ogg"
        } else {
            "mp4"
        }
    }

    /// The bitrate the file needs, in bits per second, from its size and the video's length.
    pub(crate) fn bitrate(&self, duration: f64) -> Option<i64> {
        (duration > 0.0 && self.size > 0).then(|| (self.size as f64 * 8.0 / duration) as i64)
    }
}

/// The playable files of a list of `files` objects (`master`: the HLS master playlist they belong
/// to, if any), the largest resolution first. A file that carries only audio or only video plays
/// only as a split HLS rendition: a video-only file of an HLS playlist that also has an audio-only
/// file ([`WebFile::split_audio`]). The audio-only file itself is that audio, not a choice, and
/// anywhere else (a web video) neither kind can play alone.
fn files_of(list: Option<&Value>, master: Option<&str>) -> Vec<WebFile> {
    let all: Vec<&Value> = list.and_then(Value::as_array).into_iter().flatten().collect();
    let flag = |f: &Value, k: &str| f.get(k).and_then(Value::as_bool);
    let has_split_audio = master.is_some() && all.iter().any(|f| flag(f, "hasVideo") == Some(false) && flag(f, "hasAudio") != Some(false));
    let mut files: Vec<WebFile> = all.into_iter()
        .filter(|f| flag(f, "hasVideo") != Some(false))
        .filter_map(|f| {
            let video_only = flag(f, "hasAudio") == Some(false) && f["resolution"]["id"].as_i64() != Some(0);
            if video_only && !has_split_audio {
                return None;
            }
            Some(WebFile {
                height: f["resolution"]["id"].as_i64().unwrap_or(0),
                url: text(f, "fileUrl")?.to_string(),
                size: number(f, "size").unwrap_or(0.0) as i64,
                fps: number(f, "fps").filter(|n| *n > 0.0),
                hls_master: master.map(str::to_string),
                split_audio: video_only,
            })
        })
        .collect();
    files.sort_by(|a, b| b.height.cmp(&a.height));
    files
}

/// A video's playable files, the largest resolution first: its web videos (progressive MP4s)
/// when it has any, else its HLS renditions' fragmented files ([`super::hls`]).
pub(crate) fn web_files(v: &Value) -> Vec<WebFile> {
    let web = files_of(v.get("files"), None);
    if !web.is_empty() {
        return web;
    }
    // The HLS playlist (type 1) and its master; a live stream's grows, and has no files to list.
    v.get("streamingPlaylists").and_then(Value::as_array).into_iter().flatten()
        .filter(|p| p["type"].as_i64() == Some(1))
        .find_map(|p| {
            let files = files_of(p.get("files"), Some(text(p, "playlistUrl")?));
            (!files.is_empty()).then_some(files)
        })
        .unwrap_or_default()
}

/// The file to play under a bitrate ceiling: the largest that fits it, else the smallest there is.
/// Without a ceiling, the largest.
pub(crate) fn pick_file(files: &[WebFile], duration: f64, max_bitrate: Option<i64>) -> Option<&WebFile> {
    let fits = |f: &&WebFile| match (max_bitrate, f.bitrate(duration)) {
        (Some(max), Some(need)) => need <= max,
        _ => true,
    };
    files.iter().find(fits).or_else(|| files.last())
}

/// The media source of a video (item id `id`): the file [`pick_file`] chooses under
/// `max_bitrate`, as a file the TV plays itself. `None` when the video has no playable file (a
/// live stream, or HLS renditions that are not one file each).
pub(crate) fn media_source(v: &Value, id: &str, max_bitrate: Option<i64>) -> Option<Value> {
    let files = web_files(v);
    let f = pick_file(&files, number_of_seconds(v), max_bitrate)?;
    media_source_for(v, id, f, &[])
}

/// The first subtitle stream's index: 0 is the video, 1 the audio.
pub(crate) const FIRST_SUBTITLE: usize = 2;

/// The path a subtitle stream of item `id` is delivered at, `index` its stream index: the shape
/// the player fetches an external subtitle by (`jf::playback`), which [`super::media::rewrite`]
/// reads back to the caption file.
pub(crate) fn subtitle_path(id: &str, index: usize) -> String {
    format!("/Videos/{id}/{id}/Subtitles/{index}/0/Stream.vtt")
}

/// A video's captions, from `GET /api/v1/videos/{id}/captions` (`{"total", "data": [...]}`).
/// `base` is the instance a remote video lives on: its relative caption paths are made absolute
/// against it, as its pictures are ([`super::remote::rebased`]). A caption without a file is
/// left out.
pub(crate) fn captions(list: &Value, base: Option<&str>) -> Vec<Caption> {
    list["data"].as_array().into_iter().flatten()
        .filter_map(|c| {
            let url = match (text(c, "fileUrl"), text(c, "captionPath")) {
                (Some(u), _) => u.to_string(),
                (None, Some(p)) if super::media::is_absolute(p) => p.to_string(),
                (None, Some(p)) => base.map_or_else(|| p.to_string(), |b| format!("{b}{p}")),
                (None, None) => return None,
            };
            Some(Caption {
                url,
                language: c["language"]["id"].as_str().unwrap_or("").to_string(),
                label: c["language"]["label"].as_str().unwrap_or("").to_string(),
                automatic: c["automaticallyGenerated"].as_bool() == Some(true),
            })
        })
        .collect()
}

/// The media source of video `v` (item id `id`) playing file `f`, with `captions` as external
/// WebVTT subtitle streams the player fetches by itself.
///
/// PeerTube reports no codecs, so they follow from the container: PeerTube's own transcodes are
/// H.264 and AAC in MP4 (its HLS files too); a WebM is VP9 (or VP8) and Opus. The route planner
/// decides from these whether the TV can play it.
pub(crate) fn media_source_for(v: &Value, id: &str, f: &WebFile, captions: &[Caption]) -> Option<Value> {
    let duration = number_of_seconds(v);
    let (vcodec, acodec) = match f.container() {
        "webm" => ("vp9", "opus"),
        "ogg" => ("theora", "vorbis"),
        _ => ("h264", "aac"),
    };
    let mut video = json!({ "Type": "Video", "Index": 0, "Codec": vcodec, "IsDefault": true, "VideoRange": "SDR", "VideoRangeType": "SDR" });
    if f.height > 0 {
        video["Height"] = json!(f.height);
        video["Width"] = json!(f.height * 16 / 9);
    }
    if let Some(fps) = f.fps {
        video["AverageFrameRate"] = json!(fps);
        video["RealFrameRate"] = json!(fps);
    }
    if let Some(b) = f.bitrate(duration) {
        video["BitRate"] = json!(b);
    }
    let audio = json!({ "Type": "Audio", "Index": 1, "Codec": acodec, "IsDefault": true });
    let mut streams = vec![video, audio];
    for (k, c) in captions.iter().enumerate() {
        let index = FIRST_SUBTITLE + k;
        let name = if c.label.is_empty() { c.language.clone() } else { c.label.clone() };
        // Made by speech recognition: said so, as PeerTube's own player does.
        let title = if c.automatic { format!("{name} (auto)") } else { name };
        streams.push(json!({
            "Type": "Subtitle", "Index": index, "Codec": "webvtt", "Language": c.language,
            "Title": title, "DisplayTitle": title, "IsExternal": true, "IsTextSubtitleStream": true,
            "SupportsExternalStream": true, "DeliveryMethod": "External",
            "DeliveryUrl": subtitle_path(id, index), "IsDefault": false, "IsForced": false,
        }));
    }
    let mut source = json!({
        "Id": id,
        "Name": text(v, "name").unwrap_or(""),
        "Protocol": "File",
        "Container": f.container(),
        "Path": f.url,
        "SupportsDirectPlay": true,
        "SupportsDirectStream": true,
        // PeerTube converts nothing on request; a smaller file is the only alternative.
        "SupportsTranscoding": false,
        "MediaStreams": streams,
        "DefaultAudioStreamIndex": 1,
    });
    if f.size > 0 {
        source["Size"] = json!(f.size);
    }
    if let Some(b) = f.bitrate(duration) {
        source["Bitrate"] = json!(b);
    }
    if duration > 0.0 {
        source["RunTimeTicks"] = json!(ticks(duration));
    }
    Some(source)
}

/// A category as a genre entry of the filter menu (`NameIdPair`), from `/videos/categories`
/// (`{"1": "Music", …}`).
pub(crate) fn categories(map: &Value) -> Vec<Value> {
    let mut list: Vec<(u64, &str)> = map.as_object().into_iter().flatten()
        .filter_map(|(k, v)| Some((k.parse().ok()?, v.as_str()?)))
        .collect();
    list.sort_by(|a, b| a.1.cmp(b.1));
    list.into_iter().map(|(n, name)| json!({ "Name": name, "Id": ids::guid(Kind::Category, n) })).collect()
}

#[cfg(test)]
mod picture_tests {
    use super::*;

    /// PeerTube.org's shape: every size listed under `thumbnails`, the older paths empty.
    fn listed() -> Value {
        let size = |w: u64, h: u64, name: &str| json!({ "width": w, "height": h, "aspectRatio": "16:9",
            "fileUrl": format!("https://files.example/thumbnails/{name}.jpg") });
        json!({ "thumbnailPath": null, "previewPath": null, "thumbnails": [
            size(1920, 1080, "big"), size(1400, 1400, "square"), size(1280, 720, "large"),
            size(850, 480, "medium"), size(280, 157, "small"),
        ]})
    }

    /// With only the `thumbnails` list, a card takes the 280-wide picture and a backdrop the
    /// 1280-wide one; the square one is never chosen.
    #[test]
    fn the_thumbnails_list_gives_a_card_and_a_backdrop_their_sizes() {
        let v = listed();
        assert_eq!(picture(&v, Picture::Card).as_deref(), Some("https://files.example/thumbnails/small.jpg"));
        assert_eq!(picture(&v, Picture::Backdrop).as_deref(), Some("https://files.example/thumbnails/large.jpg"));
    }

    /// An instance with the older paths keeps its card picture; its backdrop is the smaller listed
    /// one when there is a list, `previewPath` when there is none.
    #[test]
    fn the_older_paths_still_serve_and_lists_without_the_size_fall_back() {
        let mut v = listed();
        v["thumbnailPath"] = json!("/lazy-static/thumbnails/t.jpg");
        v["previewPath"] = json!("/lazy-static/thumbnails/p.jpg");
        assert_eq!(picture(&v, Picture::Card).as_deref(), Some("/lazy-static/thumbnails/t.jpg"));
        assert_eq!(picture(&v, Picture::Backdrop).as_deref(), Some("https://files.example/thumbnails/large.jpg"));
        let old = json!({ "thumbnailPath": "/t.jpg", "previewPath": "/p.jpg" });
        assert_eq!(picture(&old, Picture::Backdrop).as_deref(), Some("/p.jpg"));
        // Only smaller pictures than wanted: the widest of them. Nothing listed: nothing.
        let small = json!({ "thumbnails": [{ "width": 280, "height": 157, "fileUrl": "https://f.example/s.jpg" },
            { "width": 850, "height": 480, "fileUrl": "https://f.example/m.jpg" }] });
        assert_eq!(picture(&small, Picture::Backdrop).as_deref(), Some("https://f.example/m.jpg"));
        assert_eq!(picture(&json!({}), Picture::Card), None);
    }
}
