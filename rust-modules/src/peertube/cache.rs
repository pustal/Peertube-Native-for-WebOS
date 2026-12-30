//! **What an id alone cannot say**, remembered from the answers it came in.
//!
//! The app asks for artwork and streams by item id (`/Items/{id}/Images/Primary`,
//! `/Videos/{id}/stream`), and a Jellyfin server answers those from the id alone. A PeerTube
//! instance cannot: a thumbnail's file name is not derived from the video's number, a channel is
//! addressed by its handle (`name@host`) rather than its number, and the file a playback plays was
//! chosen when it was negotiated. So every conversion records those facts here, keyed by the
//! instance and the object, and the media paths ([`super::media`]) read them back.
//!
//! Only the channels are kept on disk ([`keep_channels`], read back by [`channel`] the first time
//! one is unknown in a run): a channel pinned to Home is opened by its number after a restart, and
//! nothing can turn the number back into the handle the API wants. Everything else is learned again
//! from the first listing or page that shows the object, and a video's artwork can always be looked
//! up again ([`super::media::video_art`]). The maps are bounded; past [`LIMIT`] entries one is
//! simply cleared and refilled as screens are shown.
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// The most entries one map holds before it is cleared.
const LIMIT: usize = 4000;

/// A video's pictures, as paths on the instance that listed it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct VideoArt {
    /// The small card picture (`thumbnailPath`, or the 280-wide one of `thumbnails`).
    pub(crate) thumbnail: Option<String>,
    /// The large picture (the 1280-wide one of `thumbnails`, or `previewPath`), for backdrops.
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

    /// Every entry, for keeping them.
    fn all(&self) -> Vec<((u64, u64), T)> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner()).iter().flatten().map(|(k, v)| (*k, v.clone())).collect()
    }

    fn clear(&self) {
        *self.entries.lock().unwrap_or_else(|e| e.into_inner()) = None;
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

/// Remember channel `id`'s handle and pictures; [`keep_channels`] then writes them down.
pub(crate) fn put_channel(server: u64, id: u64, info: ChannelInfo) {
    if CHANNELS.get(server, id).as_ref() != Some(&info) {
        CHANNELS.put(server, id, info);
        CHANNELS_CHANGED.store(true, Ordering::Relaxed);
    }
}

/// Channel `id`'s handle and pictures, when a listing or page has shown the channel, in this run or
/// (read back once, the first time one is unknown) an earlier one.
pub(crate) fn channel(server: u64, id: u64) -> Option<ChannelInfo> {
    CHANNELS.get(server, id).or_else(|| read_earlier().then(|| CHANNELS.get(server, id)).flatten())
}

/// Read back the channels of earlier runs, once a run: `true` when this call did.
fn read_earlier() -> bool {
    if CHANNELS_READ.swap(true, Ordering::Relaxed) {
        return false;
    }
    let read = read_channels(&channel_paths());
    nj_base::eventlog::log(&format!("peertube: {} channels known from earlier runs", read.len()));
    for ((s, n), info) in read {
        // What this run has learned is newer.
        if CHANNELS.get(s, n).is_none() {
            CHANNELS.put(s, n, info);
        }
    }
    true
}

/// Where the channels are kept. None in a test: tests write and read their own files.
fn channel_paths() -> Vec<std::path::PathBuf> {
    if cfg!(test) { Vec::new() } else { nj_base::paths::peertube_channels_candidates() }
}

/// Whether a channel was learned or changed since they were last written down.
static CHANNELS_CHANGED: AtomicBool = AtomicBool::new(false);
/// Whether the channels of earlier runs were read back in this run.
static CHANNELS_READ: AtomicBool = AtomicBool::new(false);

/// Write the channels down, when one was learned or changed: once per request, after it
/// (`gateway::answer`). **Blocking**: one small file. A failure is logged and tried again next time.
pub(crate) fn keep_channels() {
    if !CHANNELS_CHANGED.swap(false, Ordering::Relaxed) {
        return;
    }
    // The ones of earlier runs first, so writing this run's does not drop them.
    read_earlier();
    let paths = channel_paths();
    if paths.is_empty() {
        return;
    }
    if !write_channels(&paths, &CHANNELS.all()) {
        nj_base::eventlog::log("peertube: the channels learned could not be kept; a pinned channel opens after a listing shows it");
        CHANNELS_CHANGED.store(true, Ordering::Relaxed);
    }
}

/// Forget the channels, in memory and on disk: *Delete all local data*.
pub(crate) fn forget_channels() {
    CHANNELS.clear();
    CHANNELS_CHANGED.store(false, Ordering::Relaxed);
    CHANNELS_READ.store(true, Ordering::Relaxed);
}

/// The kept form: `{"channels": [[instance, number, handle, avatar, banner], …]}`.
fn channels_file(all: &[((u64, u64), ChannelInfo)]) -> serde_json::Value {
    let rows: Vec<serde_json::Value> = all.iter()
        .map(|((s, n), c)| serde_json::json!([s.to_string(), n, c.handle, c.avatar, c.banner]))
        .collect();
    serde_json::json!({ "version": 1, "channels": rows })
}

/// Write `all` to the first of `paths` that takes it, removing any copy at a better one. The
/// instance numbers are written as strings: they use all 64 bits.
fn write_channels(paths: &[std::path::PathBuf], all: &[((u64, u64), ChannelInfo)]) -> bool {
    let Ok(json) = serde_json::to_vec(&channels_file(all)) else { return false };
    for (i, p) in paths.iter().enumerate() {
        if crate::catalog::session::write_atomic(p, &json).is_ok() {
            for better in &paths[..i] {
                let _ = std::fs::remove_file(better);
            }
            return true;
        }
    }
    false
}

/// The channels kept at the first of `paths` holding a readable file; nothing when none does.
fn read_channels(paths: &[std::path::PathBuf]) -> Vec<((u64, u64), ChannelInfo)> {
    let Some(file) = paths.iter().find_map(|p| serde_json::from_slice::<serde_json::Value>(&std::fs::read(p).ok()?).ok()) else {
        return Vec::new();
    };
    file["channels"].as_array().into_iter().flatten().filter_map(|row| {
        let server: u64 = row[0].as_str()?.parse().ok()?;
        let id = row[1].as_u64()?;
        let handle = row[2].as_str().filter(|h| !h.is_empty())?.to_string();
        let picture = |i: usize| row[i].as_str().map(str::to_string);
        Some(((server, id), ChannelInfo { handle, avatar: picture(3), banner: picture(4) }))
    }).take(LIMIT).collect()
}

/// Remember video `id`'s length in seconds (for the playback reports' end-of-video rule).
pub(crate) fn put_duration(server: u64, id: u64, seconds: f64) {
    DURATIONS.put(server, id, seconds);
}

/// Video `id`'s length in seconds, when a listing or page has shown it.
pub(crate) fn duration(server: u64, id: u64) -> Option<f64> {
    DURATIONS.get(server, id)
}

/// Remember playlist `id`'s picture (its card picture, `convert::picture`; `None` for a playlist
/// without one).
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

    /// The channels learned are written down and read back: a pinned channel's handle outlives
    /// the run that learned it. An unreadable or foreign file reads as none.
    #[test]
    fn channels_are_kept_and_read_back() {
        let dir = std::env::temp_dir().join(format!("npt-channels-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let unwritable = std::path::PathBuf::from("/proc/npt-not-here/channels.json");
        let path = dir.join("peertube-channels.json");
        let paths = [unwritable, path.clone()];
        let big = u64::MAX - 7;
        let all = vec![
            ((big, 5), ChannelInfo { handle: "kim_channel@tube.example".into(), avatar: Some("/lazy-static/avatars/k.png".into()), banner: None }),
            ((1, 9), ChannelInfo { handle: "news@other.example".into(), ..ChannelInfo::default() }),
        ];
        assert!(write_channels(&paths, &all), "the second path takes it");
        let mut read = read_channels(&paths);
        read.sort_by_key(|(k, _)| k.1);
        assert_eq!(read, all, "every bit of the instance number survives");
        std::fs::write(&path, b"not json").unwrap();
        assert!(read_channels(&paths).is_empty());
        std::fs::write(&path, br#"{"channels":[["1",2,""],["x",3,"a@b"],[4,5,"c@d"]]}"#).unwrap();
        assert!(read_channels(&paths).is_empty(), "rows without a handle or a readable instance are skipped");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
