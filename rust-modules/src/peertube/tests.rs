//! Tests of the PeerTube backend that need no instance: request parsing, the listing rules, file
//! choice, and the conversion of PeerTube objects into the item model, checked by deserializing
//! the converted JSON into the very DTOs the rest of the app reads.
use super::convert;
use super::{cache, media};
use super::gateway::test_support::*;
use super::ids::{self, Kind};
use crate::http::Method;
use crate::jf::models::{BaseItemDto, PublicSystemInfo, QueryResult};
use serde_json::{json, Value};

/// A video as `GET /api/v1/videos/{id}` returns it (shaped after a PeerTube 7 answer; trimmed).
fn video_fixture() -> Value {
    json!({
        "id": 42, "uuid": "9c9de5e8-0a1e-484a-b099-e80766180a6d", "shortUUID": "kR3xdkzH3c6ZTXYmkn2LDc",
        "name": "Mountain Trail", "description": "Up to the ridge and back.\n\nFilmed in **spring**.",
        "truncatedDescription": "Up to the ridge and back.",
        "duration": 600, "views": 1234, "likes": 50, "isLive": false, "isLocal": false, "nsfw": false,
        "thumbnailPath": "/lazy-static/thumbnails/a1.jpg", "previewPath": "/lazy-static/previews/a1.jpg",
        "publishedAt": "2025-08-30T10:00:00.000Z", "originallyPublishedAt": null,
        "category": { "id": 15, "label": "Science & Technology" },
        "language": { "id": "en", "label": "English" },
        "tags": ["hiking", "nature"],
        "channel": { "id": 7, "name": "outdoors", "displayName": "The Outdoors", "host": "tube.example",
            "url": "https://tube.example/video-channels/outdoors",
            "avatars": [{ "path": "/lazy-static/avatars/s.png", "width": 48 }, { "path": "/lazy-static/avatars/l.png", "width": 120 }] },
        "account": { "id": 3, "name": "kim", "displayName": "Kim", "host": "tube.example" },
        "files": [
            { "resolution": { "id": 360, "label": "360p" }, "size": 15_000_000, "fps": 30,
              "fileUrl": "https://tube.example/static/web-videos/a1-360.mp4" },
            { "resolution": { "id": 1080, "label": "1080p" }, "size": 150_000_000, "fps": 30,
              "fileUrl": "https://tube.example/static/web-videos/a1-1080.mp4" },
            { "resolution": { "id": 720, "label": "720p" }, "size": 60_000_000, "fps": 30,
              "fileUrl": "https://tube.example/static/web-videos/a1-720.mp4" },
        ],
        "streamingPlaylists": [],
    })
}

#[test]
fn a_video_becomes_a_movie_the_item_model_reads() {
    let v = convert::video(&video_fixture(), 1, "srv", ids::RECENT_VIEW).expect("converts");
    let it: BaseItemDto = serde_json::from_value(v).expect("deserializes as BaseItemDto");
    assert_eq!(it.kind, "Movie");
    assert_eq!(it.name, "Mountain Trail");
    assert_eq!(ids::parse(&it.id), Some((Kind::Video, 42)));
    assert_eq!(it.run_time_ticks, Some(6_000_000_000));
    assert_eq!(it.production_year, Some(2025));
    assert_eq!(it.genres, ["Science & Technology"]);
    assert_eq!(it.studios[0].name, "The Outdoors", "the channel stands where a studio would");
    assert_eq!(ids::series_of(&it.studios[0].id), Some(ids::Source::Channel(7)), "and opens the channel's series");
    assert!(it.overview.as_deref().is_some_and(|o| o.contains("spring")), "the full description, not the truncated one");
}

#[test]
fn converting_a_video_remembers_what_its_id_cannot_say() {
    convert::video(&video_fixture(), 500, "srv", ids::RECENT_VIEW).unwrap();
    let art = super::cache::video_art(500, 42).expect("pictures remembered");
    assert_eq!(art.thumbnail.as_deref(), Some("/lazy-static/thumbnails/a1.jpg"));
    assert_eq!(art.preview.as_deref(), Some("/lazy-static/previews/a1.jpg"));
    let channel = super::cache::channel(500, 7).expect("channel remembered");
    assert_eq!(channel.handle, "outdoors@tube.example");
    assert_eq!(channel.avatar.as_deref(), Some("/lazy-static/avatars/l.png"), "the largest avatar, as a path on the instance");
    assert_eq!(super::cache::duration(500, 42), Some(600.0));
}

#[test]
fn the_largest_file_is_played_unless_a_ceiling_asks_for_less() {
    let v = video_fixture();
    let files = convert::web_files(&v);
    assert_eq!(files.iter().map(|f| f.height).collect::<Vec<_>>(), [1080, 720, 360], "largest first");
    assert_eq!(convert::pick_file(&files, 600.0, None).unwrap().height, 1080);
    // 720p is 60 MB over 600 s: 800 kbit/s. 1080p needs 2 Mbit/s.
    assert_eq!(convert::pick_file(&files, 600.0, Some(1_000_000)).unwrap().height, 720);
    assert_eq!(convert::pick_file(&files, 600.0, Some(10_000)).unwrap().height, 360, "nothing fits: the smallest");
}

#[test]
fn the_media_source_states_the_files_container_codecs_and_url() {
    let it: BaseItemDto = serde_json::from_value(convert::video(&video_fixture(), 1, "s", ids::RECENT_VIEW).unwrap()).unwrap();
    let src = &it.media_sources[0];
    assert_eq!(src.container.as_deref(), Some("mp4"));
    assert!(src.supports_direct_play && !src.supports_transcoding, "PeerTube converts nothing on request");
    let codecs: Vec<(&str, &str)> = src.media_streams.iter()
        .map(|s| (s.kind.as_str(), s.codec.as_deref().unwrap_or(""))).collect();
    assert_eq!(codecs, [("Video", "h264"), ("Audio", "aac")]);
    assert_eq!(src.media_streams[0].height, Some(1080));
    assert_eq!(src.default_audio_stream_index, Some(1));
}

#[test]
fn files_that_cannot_play_alone_are_left_out_and_webm_is_vp9() {
    let mut v = video_fixture();
    v["files"] = json!([
        { "resolution": { "id": 720 }, "size": 1, "fileUrl": "https://x.example/v-720.mp4", "hasAudio": false, "hasVideo": true },
        { "resolution": { "id": 0 }, "size": 1, "fileUrl": "https://x.example/a.mp4", "hasAudio": true, "hasVideo": false },
        { "resolution": { "id": 480 }, "size": 1, "fileUrl": "https://x.example/v-480.webm" },
    ]);
    let files = convert::web_files(&v);
    assert_eq!(files.len(), 1, "a video-only and an audio-only file are not playable alone");
    let src = convert::media_source(&v, "v", None).unwrap();
    assert_eq!(src["Container"], "webm");
    assert_eq!(src["MediaStreams"][0]["Codec"], "vp9");
}

#[test]
fn an_hls_only_video_plays_its_renditions_files() {
    let mut v = video_fixture();
    v["files"] = json!([]);
    v["streamingPlaylists"] = json!([{ "id": 1, "type": 1, "playlistUrl": "https://x.example/static/hls/a/master.m3u8", "files": [
        { "resolution": { "id": 360 }, "size": 15_000_000, "fileUrl": "https://x.example/static/hls/a/a-360-fragmented.mp4" },
        { "resolution": { "id": 720 }, "size": 60_000_000, "fileUrl": "https://x.example/static/hls/a/a-720-fragmented.mp4" },
        { "resolution": { "id": 1080 }, "size": 1, "fileUrl": "https://x.example/static/hls/a/a-1080-fragmented.mp4", "hasAudio": false },
    ] }]);
    let files = convert::web_files(&v);
    assert_eq!(files.iter().map(|f| f.height).collect::<Vec<_>>(), [720, 360], "a split rendition is left out");
    assert!(files.iter().all(|f| f.hls_master.as_deref() == Some("https://x.example/static/hls/a/master.m3u8")));
    let src = convert::media_source(&v, "v", None).unwrap();
    assert_eq!(src["Container"], "mp4");
    assert_eq!(src["MediaStreams"][0]["Codec"], "h264");
}

/// PeerTube 7.1's split audio: each resolution's HLS file is video only, and the playlist has one
/// audio-only file. The video files are offered, marked to play laid out with that audio; the
/// audio-only file is not a choice of its own.
#[test]
fn a_split_audio_videos_renditions_are_offered_with_their_audio() {
    let mut v = video_fixture();
    v["files"] = json!([]);
    v["streamingPlaylists"] = json!([{ "id": 1, "type": 1, "playlistUrl": "https://x.example/static/hls/a/master.m3u8", "files": [
        { "resolution": { "id": 0, "label": "Audio only" }, "size": 5_000_000, "fileUrl": "https://x.example/static/hls/a/a-0-fragmented.mp4", "hasAudio": true, "hasVideo": false },
        { "resolution": { "id": 360 }, "size": 15_000_000, "fileUrl": "https://x.example/static/hls/a/a-360-fragmented.mp4", "hasAudio": false, "hasVideo": true },
        { "resolution": { "id": 720 }, "size": 60_000_000, "fileUrl": "https://x.example/static/hls/a/a-720-fragmented.mp4", "hasAudio": false, "hasVideo": true },
    ] }]);
    let files = convert::web_files(&v);
    assert_eq!(files.iter().map(|f| (f.height, f.split_audio)).collect::<Vec<_>>(), [(720, true), (360, true)]);
    let src = convert::media_source(&v, "v", None).unwrap();
    let kinds: Vec<&str> = src["MediaStreams"].as_array().unwrap().iter().filter_map(|s| s["Type"].as_str()).collect();
    assert!(kinds.starts_with(&["Video", "Audio"]), "the audio is the rendition's: {kinds:?}");
    // A web video that is video only still has no audio to play with.
    let mut web = video_fixture();
    web["files"] = json!([{ "resolution": { "id": 720 }, "size": 1, "fileUrl": "https://x.example/v-720.mp4", "hasAudio": false, "hasVideo": true },
        { "resolution": { "id": 0 }, "size": 1, "fileUrl": "https://x.example/a.mp4", "hasAudio": true, "hasVideo": false }]);
    web["streamingPlaylists"] = json!([]);
    assert!(convert::web_files(&web).is_empty());
}

#[test]
fn web_videos_are_preferred_to_hls_and_a_live_stream_has_nothing_to_play() {
    let mut v = video_fixture();
    v["streamingPlaylists"] = json!([{ "id": 1, "type": 1, "playlistUrl": "https://x.example/master.m3u8", "files": [
        { "resolution": { "id": 2160 }, "size": 1, "fileUrl": "https://x.example/a-2160-fragmented.mp4" } ] }]);
    let files = convert::web_files(&v);
    assert_eq!(files[0].height, 1080, "the web videos, not the HLS file");
    assert!(files.iter().all(|f| f.hls_master.is_none()));
    v["files"] = json!([]);
    v["isLive"] = json!(true);
    v["streamingPlaylists"] = json!([{ "id": 1, "type": 1, "playlistUrl": "https://x.example/live/master.m3u8", "files": [] }]);
    assert!(convert::media_source(&v, "v", None).is_none());
    let it: BaseItemDto = serde_json::from_value(convert::video(&v, 1, "s", ids::RECENT_VIEW).unwrap()).unwrap();
    assert!(it.media_sources.is_empty(), "still listed, just not playable in this version");
}

#[test]
fn a_list_video_without_files_or_description_still_converts() {
    let v = json!({ "id": 5, "name": "Short", "duration": 30, "thumbnailPath": "/lazy-static/thumbnails/b.jpg",
        "previewPath": "/lazy-static/previews/b.jpg", "publishedAt": "2026-01-02T03:04:05.000Z",
        "category": { "id": null, "label": "Unknown" },
        "channel": { "id": 9, "name": "c", "displayName": "C", "host": "x.example" } });
    let it: BaseItemDto = serde_json::from_value(convert::video(&v, 1, "s", ids::TRENDING_VIEW).unwrap()).unwrap();
    assert!(it.genres.is_empty(), "an unset category is no genre");
    assert!(it.image_tags.contains_key("Primary"));
    assert!(it.media_sources.is_empty());
}

#[test]
fn the_libraries_are_three_movie_libraries_and_the_channels() {
    let all = convert::views("s", false, false);
    let views: QueryResult<BaseItemDto> = serde_json::from_value(convert::query_result(all, 4, 0)).unwrap();
    let kinds: Vec<_> = views.items.iter().map(|v| (v.name.as_str(), v.collection_type.as_deref().unwrap_or(""))).collect();
    assert_eq!(kinds, [("Recent", "movies"), ("Trending", "movies"), ("Local", "movies"), ("Live", "movies"), ("Channels", "tvshows")]);
    assert!(views.items.iter().all(|v| crate::jf::convert::section(v).is_some()), "the app accepts every view as a library");
    let signed_in: Vec<String> = convert::views("s", true, false).iter().filter_map(|v| v["Name"].as_str().map(str::to_string)).collect();
    assert_eq!(signed_in, ["Subscriptions", "Recent", "Trending", "Local", "Live", "Channels", "Playlists"], "an account adds its own two");
    let following: Vec<String> = convert::views("s", false, true).iter().filter_map(|v| v["Name"].as_str().map(str::to_string)).collect();
    assert_eq!(following, ["Subscriptions", "Recent", "Trending", "Local", "Live", "Channels"], "a visitor who follows channels has Subscriptions");
}

#[test]
fn categories_become_the_genre_menu_sorted_by_name() {
    let list = convert::categories(&json!({ "1": "Music", "2": "Films", "15": "Science & Technology" }));
    let names: Vec<&str> = list.iter().filter_map(|g| g["Name"].as_str()).collect();
    assert_eq!(names, ["Films", "Music", "Science & Technology"]);
    assert_eq!(ids::parse(list[0]["Id"].as_str().unwrap()), Some((Kind::Category, 2)));
}

#[test]
fn requests_parse_case_insensitively_and_decode_their_values() {
    let r = Request::parse("/Items?IncludeItemTypes=Movie&searchTerm=tom%20%26%20jerry&Limit=5", Method::Get, None);
    assert_eq!(r.params.get("searchterm").map(String::as_str), Some("tom & jerry"));
    assert_eq!(r.params.get("limit").map(String::as_str), Some("5"));
    assert_eq!(percent_decode("a+b%2Cc%zz"), "a b,c%zz");
}

#[test]
fn each_library_has_its_order_and_the_menu_can_replace_it() {
    let s = |q: &str, view: u64| sort_of(&Request::parse(&format!("/Items?{q}"), Method::Get, None), view);
    assert_eq!(s("Limit=5", ids::RECENT_VIEW), ("-publishedAt".into(), false));
    assert_eq!(s("Limit=5", ids::TRENDING_VIEW), ("-trending".into(), false));
    assert_eq!(s("Limit=5", ids::LOCAL_VIEW), ("-publishedAt".into(), true), "only the instance's own videos");
    assert_eq!(s("SortBy=SortName&SortOrder=Ascending", ids::RECENT_VIEW), ("name".into(), false));
    assert_eq!(s("SortBy=PlayCount&SortOrder=Descending", ids::TRENDING_VIEW), ("-views".into(), false));
    assert_eq!(s("SortBy=Nonsense", ids::TRENDING_VIEW), ("-trending".into(), false), "an unknown sort keeps the library's");
}

#[test]
fn paging_never_asks_for_more_than_one_call_returns() {
    let p = |q: &str| paging(&Request::parse(&format!("/Items?{q}"), Method::Get, None));
    assert_eq!(p("StartIndex=40&Limit=20"), (40, 20));
    assert_eq!(p("Limit=500"), (0, 100));
    assert_eq!(p(""), (0, 100));
}

#[test]
fn the_probe_answer_is_one_the_sign_in_accepts() {
    let _serial = nj_base::testlock::serial();
    super::set_active_for_test(true);
    let info: PublicSystemInfo = serde_json::from_value(json!({
        "ServerName": "Framatube", "Version": "7.1.0", "ProductName": super::PRODUCT,
        "Id": ids::guid(Kind::Server, 1), "StartupWizardCompleted": true,
    })).unwrap();
    let accepted = crate::jf::auth::is_supported_product(&info.product_name);
    let jellyfin_refused = !crate::jf::auth::is_supported_product("Jellyfin Server");
    super::set_active_for_test(false);
    assert!(accepted, "a PeerTube instance is accepted");
    assert!(jellyfin_refused, "and a Jellyfin server is not, in Native PeerTube");
}

#[test]
fn a_signed_in_answer_resumes_where_the_account_stopped() {
    let _serial = nj_base::testlock::serial();
    let mut v = video_fixture();
    v["id"] = json!(4201);
    v["userHistory"] = json!({ "currentTime": 125 });
    let it: BaseItemDto = serde_json::from_value(convert::video(&v, 610, "s", ids::RECENT_VIEW).unwrap()).unwrap();
    let ud = it.user_data.expect("user data");
    assert_eq!(ud.playback_position_ticks, 1_250_000_000, "the account's history is the resume point");
    assert!(!ud.played);
    let mut done = video_fixture();
    done["id"] = json!(4202);
    done["userHistory"] = json!({ "currentTime": 595 });
    let it: BaseItemDto = serde_json::from_value(convert::video(&done, 610, "s", ids::RECENT_VIEW).unwrap()).unwrap();
    let ud = it.user_data.unwrap();
    assert!(ud.played && ud.playback_position_ticks == 0, "stopped in the last 30 seconds: watched");
}

#[test]
fn playlist_and_subscription_ids_are_series_and_views_the_app_reads() {
    let playlist = ids::series_guid(ids::Source::Playlist(12)).unwrap();
    assert_eq!(ids::series_of(&playlist), Some(ids::Source::Playlist(12)));
    let views: Vec<BaseItemDto> = convert::views("s", true, false).into_iter().map(|v| serde_json::from_value(v).unwrap()).collect();
    assert!(views.iter().all(|v| crate::jf::convert::section(v).is_some()), "the account's libraries are libraries too");
}

#[test]
fn captions_become_external_webvtt_subtitle_streams() {
    let list = json!({ "total": 3, "data": [
        { "language": { "id": "en", "label": "English" }, "captionPath": "/lazy-static/video-captions/a-en.vtt" },
        { "language": { "id": "pt-BR", "label": "Portuguese (Brazil)" }, "fileUrl": "https://cdn.example/a-pt.vtt", "automaticallyGenerated": true },
        { "language": { "id": "fr", "label": "French" } },
    ] });
    let local = convert::captions(&list, None);
    assert_eq!(local.len(), 2, "a caption without a file is left out");
    assert_eq!(local[0].url, "/lazy-static/video-captions/a-en.vtt", "a path on the instance");
    assert_eq!(local[1].url, "https://cdn.example/a-pt.vtt");
    assert!(local[1].automatic);
    assert_eq!(convert::captions(&list, Some("https://other.example"))[0].url, "https://other.example/lazy-static/video-captions/a-en.vtt",
        "a remote video's relative path is made absolute against its instance");

    let v = video_fixture();
    let files = convert::web_files(&v);
    let src = convert::media_source_for(&v, "vid", &files[0], &local).unwrap();
    let streams = src["MediaStreams"].as_array().unwrap();
    assert_eq!(streams.len(), 4);
    assert_eq!(streams[3]["DisplayTitle"], "Portuguese (Brazil) (auto)", "speech recognition says so");
    assert_eq!(streams[2]["DeliveryUrl"], "/Videos/vid/vid/Subtitles/2/0/Stream.vtt");
    assert_eq!((streams[2]["Index"].as_i64(), streams[2]["IsExternal"].as_bool()), (Some(2), Some(true)));
}

#[test]
fn a_subtitle_path_reads_back_to_its_caption_file() {
    let _serial = nj_base::testlock::serial();
    let guid = ids::guid(Kind::Video, 77);
    cache::put_captions(903, 77, vec![
        cache::Caption { url: "/lazy-static/video-captions/a-en.vtt".into(), ..Default::default() },
        cache::Caption { url: "https://cdn.example/a-pt.vtt".into(), ..Default::default() },
    ]);
    let path = |i: usize| format!("/Videos/{guid}/{guid}/Subtitles/{i}/0/Stream.srt?api_key=x");
    assert_eq!(media::caption_url(903, &path(2)).as_deref(), Some("/lazy-static/video-captions/a-en.vtt"));
    assert_eq!(media::caption_url(903, &path(3)).as_deref(), Some("https://cdn.example/a-pt.vtt"));
    assert_eq!(media::caption_url(903, &path(4)), None, "no such caption");
    assert_eq!(media::caption_url(903, &path(1)), None, "the audio is not a caption");
    assert_eq!(media::caption_url(904, &path(2)), None, "another instance's video of that number");
    assert_eq!(media::caption_url(903, &format!("/Videos/{guid}/stream.mp4")), None);
}

#[test]
fn each_resolution_is_a_version_after_automatic() {
    let v = video_fixture();
    let id = ids::guid(Kind::Video, 42);
    let sources = convert::media_sources(&v, &id);
    let names: Vec<&str> = sources.iter().map(|s| s["Name"].as_str().unwrap_or("")).collect();
    assert_eq!(names[1..], ["1080p", "720p", "360p"]);
    assert_eq!(sources[0]["Id"].as_str(), Some(id.as_str()), "Automatic is the item itself");
    for (s, h) in sources[1..].iter().zip([1080, 720, 360]) {
        assert_eq!(ids::file_height(&id, s["Id"].as_str().unwrap()), Some(h));
        assert_eq!(s["MediaStreams"][0]["Height"].as_i64(), Some(h));
    }
    let mut one = video_fixture();
    one["files"] = json!([one["files"][0].clone()]);
    assert_eq!(convert::media_sources(&one, &id).len(), 1, "one file: nothing to choose");
}

#[test]
fn a_file_source_id_is_never_an_item_id_and_belongs_to_its_video() {
    let id = ids::guid(Kind::Video, 42);
    let source = ids::file_source_id(&id, 720).unwrap();
    assert_eq!(source.len(), 32);
    assert!(ids::parse(&source).is_none());
    assert_eq!(ids::file_height(&id, &source.to_uppercase()), Some(720));
    assert_eq!(ids::file_height(&ids::guid(Kind::Video, 43), &source), None, "another video's version");
    assert_eq!(ids::file_height(&id, &id), None, "the item itself is Automatic");
    assert_eq!(ids::file_source_id("not an id", 720), None);
    let remote = ids::guid(Kind::Remote, ids::remote_number("9c9de5e8-0a1e-484a-b099-e80766180a6d"));
    assert_eq!(ids::file_height(&remote, &ids::file_source_id(&remote, 0).unwrap()), Some(0));
}

/// A live video while it streams: no files, a running state, and its HLS master playlist.
fn live_fixture() -> Value {
    let mut v = video_fixture();
    v["isLive"] = json!(true);
    v["files"] = json!([]);
    v["duration"] = json!(0);
    v["state"] = json!({ "id": 1, "label": "Published" });
    v["streamingPlaylists"] = json!([{ "id": 9, "type": 1, "playlistUrl": "https://live.example/static/streaming-playlists/hls/live/u/master.m3u8", "files": [] }]);
    v
}

#[test]
fn a_streaming_live_is_offered_as_an_endless_hls_conversion() {
    let _serial = nj_base::testlock::serial();
    let guid = ids::guid(Kind::Video, 4242);
    let (source, master) = super::gateway::live_source(&live_fixture(), &guid).expect("streaming");
    assert_eq!(master, "https://live.example/static/streaming-playlists/hls/live/u/master.m3u8");
    assert_eq!((source["IsInfiniteStream"].as_bool(), source["SupportsDirectPlay"].as_bool()), (Some(true), Some(false)));
    let url = source["TranscodingUrl"].as_str().unwrap();
    assert!(url.starts_with("/Videos/") && url.split('?').next().unwrap().ends_with("stream.m3u8"), "the app's own shape, read as HLS: {url}");
    // The stream path reads back to the playlist, without the query the app adds.
    cache::put_stream(903, 4242, master.clone());
    assert_eq!(media::stream_url(903, &format!("{url}&api_key=pt1~secret")).as_deref(), Some(master.as_str()));
    // Listed while it streams, it has that source, so the video page offers Play.
    let item = convert::video(&live_fixture(), 1, "srv", ids::RECENT_VIEW).unwrap();
    assert_eq!(item["MediaSources"][0]["IsInfiniteStream"].as_bool(), Some(true));
}

#[test]
fn a_live_that_waits_or_has_ended_has_nothing_to_play() {
    let guid = ids::guid(Kind::Video, 4242);
    for state in [4, 5] {
        let mut v = live_fixture();
        v["state"] = json!({ "id": state });
        assert!(super::gateway::live_source(&v, &guid).is_none(), "state {state}");
        assert!(convert::video(&v, 1, "srv", ids::RECENT_VIEW).unwrap().get("MediaSources").is_none());
    }
    let mut v = live_fixture();
    v["streamingPlaylists"] = json!([]);
    assert!(super::gateway::live_source(&v, &guid).is_none(), "no playlist yet");
}
