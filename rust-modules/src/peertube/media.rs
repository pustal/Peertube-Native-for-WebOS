//! Artwork and stream paths: the Jellyfin path the app built → the PeerTube path or URL that
//! serves it.
//!
//! | The app asks for                          | The instance serves it at                       |
//! | ----------------------------------------- | ----------------------------------------------- |
//! | `/Items/{video}/Images/Primary`           | the video's card picture (`convert::picture`)   |
//! | `/Items/{video}/Images/Backdrop` / `Thumb`| the video's backdrop picture (`convert::picture`)|
//! | `/Items/{any}/Images/Logo` (or any other) | nothing, answered here: no title logo, disc art… |
//! | `/Items/{episode}/Images/…`               | the same, for the episode's video               |
//! | `/Items/{series, season or channel}/…`    | the channel's avatar (`Primary`) or banner, or  |
//! |                                           | a playlist's thumbnail                          |
//! | `/Videos/{video}/stream…`                 | the progressive file the playback negotiated    |
//!
//! None of these follow from the id alone ([`super::cache`] says why), so they are read from what
//! the conversions recorded. A video whose pictures were never seen in this run (a pinned item
//! after a restart) is looked up once, `GET /videos/{id}`; a channel cannot be looked up by its
//! number, so its pictures appear once a listing or page has shown it.
//!
//! Pictures are paths on the instance itself, which serves and caches every federated picture.
//! A stream is usually an absolute URL: a federated video's files live on its own instance (or
//! its object storage), not on the one the app browses. A video found on another instance with
//! Sepia Search ([`super::remote`]) has absolute URLs for its pictures too: the instance in use
//! does not know it. The client's media fetchers follow an absolute URL to its own host.
use super::cache;
use super::ids::{self, Kind};
use crate::catalog::Client;

/// The instance number of `client` (an [`ids::server_number`] of its address), the key every
/// remembered fact is filed under.
pub(crate) fn server_of(client: &Client) -> u64 {
    ids::server_number(&client.origin().server_url())
}

/// Which picture an artwork request wants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Picture {
    /// The card picture: a video's thumbnail, a channel's avatar.
    Primary,
    /// The wide picture: a video's preview, a channel's banner.
    Wide,
}

/// An artwork request's item id and picture, or `None` when the path is not artwork or asks for a
/// picture PeerTube has no counterpart of.
///
/// Only `Primary` is the card picture. A `Logo` (the title art the home hero, the video page and
/// the player ask for first) and the rest of Jellyfin's kinds (`Art`, `Disc`, `Box`, `Menu`…) are
/// nothing here: answering them with the thumbnail, as this once did, drew a thumbnail where
/// the title belongs. Unmatched, the fetch is answered "not found" without a request
/// ([`is_unmapped_artwork`]), which is how the app learns there is none and draws the title as
/// text. (Sent on to the instance, PeerTube.org answered each with its web app's page.)
fn artwork_request(jf_path: &str) -> Option<(&str, Picture)> {
    let path = jf_path.split('?').next()?;
    let rest = path.strip_prefix("/Items/")?;
    let mut parts = rest.split('/');
    let guid = parts.next()?;
    if parts.next()? != "Images" {
        return None;
    }
    let kind = parts.next()?;
    let is = |name: &str| kind.eq_ignore_ascii_case(name);
    if is("Primary") {
        Some((guid, Picture::Primary))
    } else if is("Backdrop") || is("Thumb") || is("Banner") {
        Some((guid, Picture::Wide))
    } else {
        None
    }
}

/// A video's pictures: remembered, else looked up (`GET /videos/{id}`, which records them).
/// **Blocking** when it has to look them up.
pub(crate) fn video_art(client: &Client, server: u64, video: u64) -> Option<cache::VideoArt> {
    if let Some(art) = cache::video_art(server, video) {
        return Some(art);
    }
    let details = super::api::get(client, &format!("/videos/{video}"), &[]).ok()?;
    super::convert::video(&details, server, "", ids::RECENT_VIEW)?;
    cache::video_art(server, video)
}

/// The instance path (or URL) of the picture an artwork request names, or `None` when the path is
/// not artwork or names nothing with a picture. **Blocking** for a video seen in no listing yet.
pub(crate) fn image_path(client: &Client, jf_path: &str) -> Option<String> {
    let (guid, picture) = artwork_request(jf_path)?;
    let server = server_of(client);
    let (kind, n) = ids::parse(guid)?;
    let source = |s: ids::Source| match s {
        ids::Source::Channel(id) => {
            let info = cache::channel(server, id)?;
            match picture {
                Picture::Primary => info.avatar,
                Picture::Wide => info.banner.or(info.avatar),
            }
        }
        ids::Source::Playlist(id) => cache::playlist_art(server, id),
    };
    match kind {
        Kind::Video | Kind::Episode => {
            let art = video_art(client, server, ids::video_of(guid)?)?;
            match picture {
                Picture::Primary => art.thumbnail.or(art.preview),
                Picture::Wide => art.preview.or(art.thumbnail),
            }
        }
        Kind::Remote => {
            let art = super::remote::art(client, n)?;
            match picture {
                Picture::Primary => art.thumbnail.or(art.preview),
                Picture::Wide => art.preview.or(art.thumbnail),
            }
        }
        Kind::Channel => source(ids::Source::Channel(n)),
        Kind::Playlist => source(ids::Source::Playlist(n)),
        Kind::Series => source(ids::series_of(guid)?),
        Kind::Season => source(ids::season_of(guid)?.0),
        Kind::Category | Kind::View | Kind::User | Kind::Server => None,
    }
}

/// The file a direct-play stream request (`/Videos/{video}/stream…`) names: the one the playback
/// negotiated, as its absolute URL.
pub(crate) fn stream_url(client_server: u64, jf_path: &str) -> Option<String> {
    let path = jf_path.split('?').next()?;
    let rest = path.strip_prefix("/Videos/")?;
    let (guid, tail) = rest.split_once('/')?;
    if !tail.to_ascii_lowercase().starts_with("stream") {
        return None;
    }
    let (server, video) = super::remote::key_of(guid, client_server)?;
    cache::stream(server, video)
}

/// Whether `jf_path` is a Jellyfin artwork request (`/Items/{id}/Images/…`) and `rewritten`
/// ([`rewrite`]'s answer for it) found no picture for it: a fetch of it is answered "not found"
/// without a request.
pub(crate) fn is_unmapped_artwork(jf_path: &str, rewritten: &str) -> bool {
    let path = jf_path.split('?').next().unwrap_or(jf_path);
    let is_artwork = path.strip_prefix("/Items/")
        .and_then(|rest| rest.split('/').nth(1))
        .is_some_and(|part| part == "Images");
    is_artwork && rewritten == jf_path
}

/// Any path the app may hand a media fetcher, rewritten for PeerTube: artwork and direct streams
/// to what serves them, everything else unchanged. The query of a Jellyfin path is dropped with it:
/// its parameters (`maxWidth`, `tag`, `MediaSourceId`) mean nothing to PeerTube.
pub(crate) fn rewrite(client: &Client, jf_path: &str) -> String {
    image_path(client, jf_path)
        .or_else(|| stream_url(server_of(client), jf_path))
        .or_else(|| caption_url(server_of(client), jf_path))
        .unwrap_or_else(|| jf_path.to_string())
}

/// The caption file behind a subtitle stream's path (`/Videos/{id}/{source}/Subtitles/{index}/…`,
/// [`super::convert::subtitle_path`]; the player asks for `Stream.srt` whatever the format), from
/// the captions the playback was negotiated with. An absolute URL, or a path on the instance.
pub(crate) fn caption_url(client_server: u64, jf_path: &str) -> Option<String> {
    let path = jf_path.split('?').next().unwrap_or(jf_path);
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let ["Videos", guid, _source, "Subtitles", index, ..] = parts.as_slice() else { return None };
    let index: usize = index.parse().ok()?;
    let (server, video) = super::remote::key_of(guid, client_server)?;
    let k = index.checked_sub(super::convert::FIRST_SUBTITLE)?;
    super::cache::captions(server, video).get(k).map(|c| c.url.clone())
}

/// Whether a rewritten path is an absolute URL (a file on another host) rather than a path on the
/// instance.
pub(crate) fn is_absolute(path: &str) -> bool {
    let lower = path.get(..8).unwrap_or(path).to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// An absolute file URL as a stream target: its origin and the path under it.
///
/// Not `StreamUrl::parse`: that one reads a URL without a port as a Plex server's (port 32400),
/// while a file URL without a port means its scheme's own (443, or 80). `None` for a URL with no
/// host, an unknown scheme or a garbage port.
pub(crate) fn stream_target(url: &str) -> Option<crate::catalog::StreamUrl> {
    let tls = url.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://"));
    let origin = crate::catalog::origin::Origin::parse_connection(url, if tls { 443 } else { 80 })?;
    let after_scheme = url.split_once("://")?.1;
    let path = after_scheme.find(['/', '?']).map_or("/", |i| &after_scheme[i..]);
    let path = if path.starts_with('?') { format!("/{path}") } else { path.to_string() };
    Some(crate::catalog::StreamUrl { origin, path })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An artwork request nothing answers is not sent on; any other path, and artwork that found
    /// its picture, is.
    #[test]
    fn unmapped_artwork_is_answered_here() {
        let video = ids::guid(Kind::Video, 4);
        let logo = format!("/Items/{video}/Images/Logo?maxWidth=600&format=Png");
        assert!(is_unmapped_artwork(&logo, &logo));
        let primary = format!("/Items/{video}/Images/Primary");
        assert!(!is_unmapped_artwork(&primary, "/lazy-static/thumbnails/a.jpg"));
        let stream = format!("/Videos/{video}/stream.mp4");
        assert!(!is_unmapped_artwork(&stream, &stream));
    }

    #[test]
    fn artwork_requests_name_their_item_and_picture() {
        let video = ids::guid(Kind::Video, 4);
        assert_eq!(artwork_request(&format!("/Items/{video}/Images/Primary?maxWidth=400&tag=x")), Some((video.as_str(), Picture::Primary)));
        assert_eq!(artwork_request(&format!("/Items/{video}/Images/Backdrop/0?tag=x")), Some((video.as_str(), Picture::Wide)));
        // No title logo, nor any other Jellyfin kind: the title is drawn as text instead.
        for kind in ["Logo", "Art", "Disc", "Box", "Menu", "Chapter/0"] {
            assert_eq!(artwork_request(&format!("/Items/{video}/Images/{kind}?format=Png")), None, "{kind}");
        }
        assert_eq!(artwork_request(&format!("/Items/{video}")), None);
        assert_eq!(artwork_request("/Videos/x/stream"), None);
    }

    #[test]
    fn a_direct_stream_is_the_negotiated_file() {
        let episode = ids::episode_guid(ids::Source::Channel(3), 41).unwrap();
        cache::put_stream(77, 41, "https://media.example/videos/a-720.mp4".into());
        assert_eq!(stream_url(77, &format!("/Videos/{episode}/stream.mp4?static=true")).as_deref(), Some("https://media.example/videos/a-720.mp4"));
        assert_eq!(stream_url(78, &format!("/Videos/{episode}/stream.mp4?static=true")), None, "another instance's video");
        assert_eq!(stream_url(77, &format!("/Videos/{episode}/Subtitles/1/0/Stream.srt")), None);
    }

    #[test]
    fn a_file_url_without_a_port_means_its_schemes_port() {
        let t = stream_target("https://media.example/static/web-videos/a-720.mp4").unwrap();
        assert_eq!(t.to_url(), "https://media.example:443/static/web-videos/a-720.mp4");
        let t = stream_target("http://media.example:8080/a.mp4?x=1").unwrap();
        assert_eq!(t.to_url(), "http://media.example:8080/a.mp4?x=1");
        assert!(stream_target("ftp://media.example/a.mp4").is_none());
    }

    #[test]
    fn absolute_urls_are_told_from_paths() {
        assert!(is_absolute("https://media.example/a.mp4"));
        assert!(is_absolute("HTTP://media.example/a.mp4"));
        assert!(!is_absolute("/lazy-static/thumbnails/a.jpg"));
    }
}
