//! **What an id alone cannot say**, remembered from the answers it came in.
//!
//! The app asks for artwork and streams by item id (`/Items/{id}/Images/Primary`,
//! `/Videos/{id}/stream`), and a Stash server could answer those from the id alone. A PeerTube
//! instance cannot: a thumbnail's file name is not derived from the video's number, a channel is
//! addressed by its handle (`name@host`) rather than its number, and the file a playback plays was
//! chosen when it was negotiated. So every conversion records those facts here, keyed by the
//! instance and the object, and the media paths ([`super::media`]) read them back.
//!
//! Nothing is kept on disk: after a restart the facts are learned again from the first listing or
//! page that shows the object, and a video's artwork can always be looked up again
//! ([`super::media::video_art`]). The maps are bounded; past [`LIMIT`] entries one is simply
//! cleared and refilled as screens are shown.
use std::collections::HashMap;
use std::sync::Mutex;

/// The most entries one map holds before it is cleared.
const LIMIT: usize = 4000;

/// A video's pictures, as paths on the instance that listed it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct VideoArt {
    /// The small card picture (`thumbnailPath`).
    pub(crate) thumbnail: Option<String>,
    /// The large picture (`previewPath`), for backdrops.
    pub(crate) preview: Option<String>,
}

/// One caption (subtitle) file of a video, from `GET /api/v1/videos/{id}/captions`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Caption {
    /// The WebVTT file: an absolute URL (recent versions' `fileUrl`, or a remote video's), else a
    /// path on the instance that listed it (`captionPath`).
    pub(crate) url: String,
    /// Its language code, as PeerTube spells it (`en`, `pt-BR`…).
    pub(crate) language: String,
    /// Its language's name, in the instance's own language (`English`).
    pub(crate) label: String,
    /// Made by the instance's speech recognition (PeerTube 6.2 and later), not by a person.
    pub(crate) automatic: bool,
}

/// A channel's handle and pictures.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ChannelInfo {
    /// `name@host`, the way the API addresses a channel.
    pub(crate) handle: String,
    /// The largest avatar, as a path or URL.
    pub(crate) avatar: Option<String>,
    /// The largest banner, as a path or URL.
    pub(crate) banner: Option<String>,
}

/// One map from (instance, PeerTube number) to a fact.
struct Map<T> {
    entries: Mutex<Option<HashMap<(u64, u64), T>>>,
}

impl<T: Clone> Map<T> {
    const fn new() -> Self {
        Self { entries: Mutex::new(None) }
    }

    fn put(&self, server: u64, id: u64, value: T) {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let map = guard.get_or_insert_with(HashMap::new);
        if map.len() >= LIMIT && !map.contains_key(&(server, id)) {
            map.clear();
        }
        map.insert((server, id), value);
    }

    fn get(&self, server: u64, id: u64) -> Option<T> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&(server, id)).cloned()
    }
}

static VIDEO_ART: Map<VideoArt> = Map::new();
static CHANNELS: Map<ChannelInfo> = Map::new();
static STREAMS: Map<String> = Map::new();
static DURATIONS: Map<f64> = Map::new();
static PLAYLIST_ART: Map<Option<String>> = Map::new();
static CAPTIONS: Map<Vec<Caption>> = Map::new();

/// Remember video `id`'s pictures on instance `server` (an [`super::ids::server_number`]).
pub(crate) fn put_video_art(server: u64, id: u64, art: VideoArt) {
    VIDEO_ART.put(server, id, art);
}

/// Video `id`'s pictures, when a listing or page has shown them.
pub(crate) fn video_art(server: u64, id: u64) -> Option<VideoArt> {
    VIDEO_ART.get(server, id)
}

/// Remember channel `id`'s handle and pictures.
pub(crate) fn put_channel(server: u64, id: u64, info: ChannelInfo) {
    CHANNELS.put(server, id, info);
}

/// Channel `id`'s handle and pictures, when a listing or page has shown the channel.
pub(crate) fn channel(server: u64, id: u64) -> Option<ChannelInfo> {
    CHANNELS.get(server, id)
}

/// Remember video `id`'s length in seconds (for the playback reports' end-of-video rule).
pub(crate) fn put_duration(server: u64, id: u64, seconds: f64) {
    DURATIONS.put(server, id, seconds);
}

/// Video `id`'s length in seconds, when a listing or page has shown it.
pub(crate) fn duration(server: u64, id: u64) -> Option<f64> {
    DURATIONS.get(server, id)
}

/// Remember playlist `id`'s picture (its `thumbnailPath`; `None` for a playlist without one).
pub(crate) fn put_playlist_art(server: u64, id: u64, thumbnail: Option<String>) {
    PLAYLIST_ART.put(server, id, thumbnail);
}

/// Playlist `id`'s picture, when a listing or page has shown the playlist.
pub(crate) fn playlist_art(server: u64, id: u64) -> Option<String> {
    PLAYLIST_ART.get(server, id).flatten()
}

/// Remember the file URL a playback of video `id` was negotiated to play.
pub(crate) fn put_stream(server: u64, id: u64, url: String) {
    STREAMS.put(server, id, url);
}

/// Remember the captions the last playback of video `id` was negotiated with: the subtitle
/// streams' paths (`media::rewrite`) are read back to their files from them.
pub(crate) fn put_captions(server: u64, id: u64, captions: Vec<Caption>) {
    CAPTIONS.put(server, id, captions);
}

/// The captions of the last playback of video `id`, in the order its subtitle streams number them.
pub(crate) fn captions(server: u64, id: u64) -> Vec<Caption> {
    CAPTIONS.get(server, id).unwrap_or_default()
}

/// The file URL the last playback of video `id` was negotiated to play.
pub(crate) fn stream(server: u64, id: u64) -> Option<String> {
    STREAMS.get(server, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facts_are_kept_per_instance() {
        put_channel(1, 5, ChannelInfo { handle: "a@one.example".into(), ..ChannelInfo::default() });
        put_channel(2, 5, ChannelInfo { handle: "b@two.example".into(), ..ChannelInfo::default() });
        assert_eq!(channel(1, 5).map(|c| c.handle).as_deref(), Some("a@one.example"));
        assert_eq!(channel(2, 5).map(|c| c.handle).as_deref(), Some("b@two.example"));
        assert_eq!(channel(3, 5), None);
    }

    #[test]
    fn a_full_map_is_cleared_rather_than_growing() {
        let m: Map<u64> = Map::new();
        for i in 0..(LIMIT as u64 + 10) {
            m.put(9, i, i);
        }
        assert_eq!(m.get(9, LIMIT as u64 + 9), Some(LIMIT as u64 + 9), "the newest entry is kept");
        assert_eq!(m.get(9, 0), None, "older entries went with the clear");
    }
}
