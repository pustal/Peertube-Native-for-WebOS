//! **Playing a PeerTube HLS rendition as the one file it is.**
//!
//! PeerTube stores each HLS resolution as a single fragmented MP4 file (`…-720-fragmented.mp4`),
//! and its media playlist only names byte ranges of that file (`#EXT-X-BYTERANGE`). The app's own
//! HLS reader takes MPEG-TS segments only (`crate::hls`), but its progressive player reads MP4 over
//! range requests, so the file itself is playable as it is, the way a web video is.
//!
//! Except for one thing: a fragmented MP4 with no global index (`mfra`) can only be found its way
//! through fragment by fragment, and libavformat does exactly that when it opens one, a request per
//! fragment (about four seconds of video each) before the first picture. The index it lacks is in
//! the playlist, though: every fragment's offset and duration. So before such a file plays, this
//! module reads the playlist and the file's initialisation segment (its `moov`, a few kilobytes),
//! builds the `mfra` box the file would have had ([`build_mfra`]), and hands it to the player,
//! which serves it after the file's last byte (`ff::VirtualTail`) and asks the demuxer to seek by
//! it (`use_mfra_for=pts`). Opening and seeking then cost a request or two, as with a web video.
//!
//! A rendition whose audio is in a separate playlist (PeerTube 7.1's split audio, a video-only file)
//! cannot play from one file and is not offered.
use super::media;
use crate::http::Method;
use std::sync::Mutex;

/// The most bytes read for the initialisation segment: a `moov` is a few kilobytes; anything
/// claiming more is not the shape this module knows.
const INIT_MAX: u64 = 256 * 1024;

/// One fragment of the file, as the media playlist lists it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Fragment {
    /// Where its bytes start (the fragment's first box, a `sidx` or its `moof`).
    pub(crate) offset: u64,
    /// Its length in seconds (`#EXTINF`).
    pub(crate) seconds: f64,
}

/// What a media playlist says about the single file it ranges over.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MediaPlaylist {
    /// The file every range is in (the `#EXT-X-MAP` URI, as written).
    pub(crate) file: String,
    /// The initialisation segment's length (it starts at byte 0).
    pub(crate) init_len: u64,
    pub(crate) fragments: Vec<Fragment>,
}

/// The variant of a master playlist for a resolution `height`, as the URI written in it. A
/// rendition with an `AUDIO` group (its audio elsewhere) is not one file and is skipped.
pub(crate) fn variant_for(master: &str, height: i64) -> Option<String> {
    let mut lines = master.lines().map(str::trim);
    while let Some(line) = lines.next() {
        let Some(attrs) = line.strip_prefix("#EXT-X-STREAM-INF:") else { continue };
        let uri = lines.by_ref().find(|l| !l.is_empty() && !l.starts_with('#'))?;
        let res_height = attrs.split(',').find_map(|a| a.strip_prefix("RESOLUTION="))
            .and_then(|r| r.split_once('x')).and_then(|(_, h)| h.parse::<i64>().ok());
        let split_audio = attrs.contains("AUDIO=");
        if res_height == Some(height) && !split_audio {
            return Some(uri.to_string());
        }
    }
    None
}

/// A media playlist that ranges over one file: its initialisation segment at byte 0 and every
/// fragment after it. `None` for any other shape (segments in separate files, encryption, a live
/// playlist still growing), which this module does not play.
pub(crate) fn parse_media(playlist: &str) -> Option<MediaPlaylist> {
    if !playlist.trim_start().starts_with("#EXTM3U") || playlist.contains("#EXT-X-KEY:METHOD=AES") {
        return None;
    }
    if !playlist.contains("#EXT-X-ENDLIST") && !playlist.contains("#EXT-X-PLAYLIST-TYPE:VOD") {
        return None;
    }
    let mut file = None;
    let mut init_len = None;
    let mut fragments = Vec::new();
    let mut pending_seconds: Option<f64> = None;
    let mut pending_range: Option<(u64, u64)> = None;
    for line in playlist.lines().map(str::trim) {
        if let Some(map) = line.strip_prefix("#EXT-X-MAP:") {
            let uri = attr(map, "URI")?;
            let (len, at) = byterange(&attr(map, "BYTERANGE")?)?;
            if at != 0 {
                return None;
            }
            file = Some(uri);
            init_len = Some(len);
        } else if let Some(d) = line.strip_prefix("#EXTINF:") {
            pending_seconds = d.split(',').next()?.trim().parse().ok();
        } else if let Some(r) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            pending_range = Some(byterange(r)?);
        } else if !line.is_empty() && !line.starts_with('#') {
            // A segment URI: it must be the same file the map names, at an explicit range.
            if Some(line) != file.as_deref() {
                return None;
            }
            let (_, offset) = pending_range.take()?;
            fragments.push(Fragment { offset, seconds: pending_seconds.take()? });
        }
    }
    (!fragments.is_empty()).then_some(MediaPlaylist { file: file?, init_len: init_len?, fragments })
}

/// A quoted or bare attribute of an HLS tag's attribute list.
fn attr(list: &str, name: &str) -> Option<String> {
    let at = list.find(&format!("{name}="))? + name.len() + 1;
    let rest = &list[at..];
    Some(match rest.strip_prefix('"') {
        Some(q) => q.split('"').next()?.to_string(),
        None => rest.split(',').next()?.to_string(),
    })
}

/// `length@offset`, both required (this module only reads explicit ranges).
fn byterange(s: &str) -> Option<(u64, u64)> {
    let (len, at) = s.trim().split_once('@')?;
    Some((len.trim().parse().ok()?, at.trim().parse().ok()?))
}

// ---- the MP4 boxes --------------------------------------------------------------------------

/// The boxes directly inside `buf[start..end]`: (type, start, size).
fn boxes(buf: &[u8], start: usize, end: usize) -> Vec<([u8; 4], usize, usize)> {
    let mut out = Vec::new();
    let mut i = start;
    while i + 8 <= end.min(buf.len()) {
        let size = u32::from_be_bytes(buf[i..i + 4].try_into().unwrap_or([0; 4])) as usize;
        let kind: [u8; 4] = buf[i + 4..i + 8].try_into().unwrap_or([0; 4]);
        if size < 8 || i + size > end.min(buf.len()) {
            break;
        }
        out.push((kind, i, size));
        i += size;
    }
    out
}

/// A 32-bit field of a full box (`version` byte at `at + 8`), at `v0` bytes in for version 0 and
/// `v1` for version 1.
fn full_box_u32(buf: &[u8], at: usize, v0: usize, v1: usize) -> Option<u32> {
    let off = at + if *buf.get(at + 8)? == 0 { v0 } else { v1 };
    Some(u32::from_be_bytes(buf.get(off..off + 4)?.try_into().ok()?))
}

/// The tracks of an initialisation segment: (track id, media timescale), from each
/// `moov/trak/tkhd` and `moov/trak/mdia/mdhd`.
pub(crate) fn tracks(init: &[u8]) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for (kind, at, size) in boxes(init, 0, init.len()) {
        if &kind != b"moov" {
            continue;
        }
        for (kind, trak, trak_size) in boxes(init, at + 8, at + size) {
            if &kind != b"trak" {
                continue;
            }
            let mut id = None;
            let mut scale = None;
            for (kind, inner, inner_size) in boxes(init, trak + 8, trak + trak_size) {
                if &kind == b"tkhd" {
                    id = full_box_u32(init, inner, 20, 28);
                }
                if &kind == b"mdia" {
                    for (kind, mdhd, _) in boxes(init, inner + 8, inner + inner_size) {
                        if &kind == b"mdhd" {
                            scale = full_box_u32(init, mdhd, 20, 28);
                        }
                    }
                }
            }
            if let (Some(id), Some(scale)) = (id, scale.filter(|s| *s > 0)) {
                out.push((id, scale));
            }
        }
    }
    out
}

/// An MP4 box of `kind` around `body`.
fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut b = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    b.extend_from_slice(kind);
    b.extend_from_slice(body);
    b
}

/// The `mfra` box (a movie fragment random-access index) for `fragments` of a file whose tracks
/// are `tracks`: one `tfra` per track, an entry per fragment (its start time in the track's
/// timescale and its offset), then the `mfro` that says how long the whole box is, which is what a
/// demuxer reads first, from the very end of the file. Version 1 boxes: 64-bit times and offsets.
pub(crate) fn build_mfra(tracks: &[(u32, u32)], fragments: &[Fragment]) -> Vec<u8> {
    let mut tfras = Vec::new();
    for &(id, scale) in tracks {
        let mut body = vec![1, 0, 0, 0]; // version 1, flags 0
        body.extend_from_slice(&id.to_be_bytes());
        body.extend_from_slice(&0u32.to_be_bytes()); // traf, trun and sample numbers: one byte each
        body.extend_from_slice(&(fragments.len() as u32).to_be_bytes());
        let mut t = 0.0f64;
        for f in fragments {
            body.extend_from_slice(&((t * scale as f64).round() as u64).to_be_bytes());
            body.extend_from_slice(&f.offset.to_be_bytes());
            body.extend_from_slice(&[1, 1, 1]); // the first traf, trun and sample of the fragment
            t += f.seconds;
        }
        tfras.extend(mp4_box(b"tfra", &body));
    }
    const MFRO_LEN: usize = 16;
    let total = 8 + tfras.len() + MFRO_LEN;
    let mut mfro = vec![0, 0, 0, 0]; // version 0, flags 0
    mfro.extend_from_slice(&(total as u32).to_be_bytes());
    tfras.extend(mp4_box(b"mfro", &mfro));
    mp4_box(b"mfra", &tfras)
}

// ---- preparing a playback ---------------------------------------------------------------------

/// The fragment indexes built for files about to play, by [`key`]. Bounded: a handful of
/// playbacks are prepared at a time.
static TAILS: Mutex<Vec<(String, Vec<u8>)>> = Mutex::new(Vec::new());
const TAILS_KEPT: usize = 8;

/// A file URL as a lookup key: lower-case scheme and host, the scheme's own port dropped, so the
/// URL the adapter chose and the one the player opens (which always spells its port) agree.
fn key(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_string() };
    let scheme = scheme.to_ascii_lowercase();
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let mut authority = authority.to_ascii_lowercase();
    for default in [(":443", "https"), (":80", "http")] {
        if scheme == default.1 {
            if let Some(a) = authority.strip_suffix(default.0) {
                authority = a.to_string();
            }
        }
    }
    format!("{scheme}://{authority}{path}")
}

/// The virtual tail (the `mfra` fragment index) prepared for the file at `url`, for the player
/// to serve after its last byte. `None` for every file nothing was prepared for.
pub(crate) fn tail_for(url: &str) -> Option<Vec<u8>> {
    if !super::active() {
        return None;
    }
    let k = key(url);
    TAILS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(u, _)| *u == k).map(|(_, t)| t.clone())
}

/// One `GET` of an absolute URL (a playlist, or a byte range of a file), on whatever host it
/// names, with no credential. **Blocking.**
fn fetch(url: &str, range: Option<(u64, u64)>) -> Option<Vec<u8>> {
    let target = media::stream_target(url)?;
    let range_header = range.map(|(from, to)| format!("Range: bytes={from}-{to}"));
    let headers: Vec<&str> = range_header.as_deref().into_iter().collect();
    let reply = crate::http::request_bulk(&target.origin, &target.path, Method::Get, &headers, None)?;
    reply.ok().then_some(reply.body)
}

/// `relative` resolved against the URL of the playlist it was written in.
fn resolve(base: &str, relative: &str) -> String {
    if relative.contains("://") {
        return relative.to_string();
    }
    if let Some(abs) = relative.strip_prefix('/') {
        let authority_end = base.find("://").map(|i| i + 3).and_then(|i| base[i..].find('/').map(|j| i + j)).unwrap_or(base.len());
        return format!("{}/{abs}", &base[..authority_end]);
    }
    let dir = base.split(['?', '#']).next().unwrap_or(base);
    format!("{}/{relative}", &dir[..dir.rfind('/').unwrap_or(dir.len())])
}

/// Prepare the HLS file `file_url` (resolution `height` of the master playlist at `master_url`)
/// to play as one file: read the playlist and the initialisation segment, build the fragment
/// index and keep it for the player. **Blocking**: three requests. `false` when the rendition is
/// not one file (or anything could not be read), and the file is then not offered.
pub(crate) fn prepare(file_url: &str, master_url: &str, height: i64) -> bool {
    let Some(master) = fetch(master_url, None).and_then(|b| String::from_utf8(b).ok()) else {
        nj_base::eventlog::log("peertube: the HLS master playlist could not be read");
        return false;
    };
    let Some(variant) = variant_for(&master, height) else {
        nj_base::eventlog::log(&format!("peertube: the HLS master playlist has no single-file {height}p rendition"));
        return false;
    };
    let playlist_url = resolve(master_url, &variant);
    let Some(media) = fetch(&playlist_url, None).and_then(|b| String::from_utf8(b).ok()).as_deref().and_then(parse_media) else {
        nj_base::eventlog::log(&format!("peertube: the {height}p HLS playlist is not one file's byte ranges"));
        return false;
    };
    // The playlist's file must be the one about to play.
    if key(&resolve(&playlist_url, &media.file)) != key(file_url) {
        nj_base::eventlog::log(&format!("peertube: the {height}p HLS playlist ranges over another file"));
        return false;
    }
    if media.init_len == 0 || media.init_len > INIT_MAX {
        return false;
    }
    let Some(init) = fetch(file_url, Some((0, media.init_len - 1))) else {
        nj_base::eventlog::log("peertube: the HLS file's initialisation segment could not be read");
        return false;
    };
    let tracks = tracks(&init);
    if tracks.is_empty() {
        nj_base::eventlog::log("peertube: the HLS file's initialisation segment names no tracks");
        return false;
    }
    let tail = build_mfra(&tracks, &media.fragments);
    nj_base::eventlog::log(&format!(
        "peertube: {height}p HLS file indexed: {} fragments, {} tracks, {} bytes of index",
        media.fragments.len(), tracks.len(), tail.len()
    ));
    let mut kept = TAILS.lock().unwrap_or_else(|e| e.into_inner());
    let k = key(file_url);
    kept.retain(|(u, _)| *u != k);
    if kept.len() >= TAILS_KEPT {
        kept.remove(0);
    }
    kept.push((k, tail));
    true
}

/// Remember nothing more: a test's or a sign-out's clean slate.
#[cfg(test)]
pub(crate) fn forget_all() {
    TAILS.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

#[cfg(test)]
pub(crate) fn keep_for_test(url: &str, tail: Vec<u8>) {
    TAILS.lock().unwrap_or_else(|e| e.into_inner()).push((key(url), tail));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A media playlist shaped exactly as PeerTube's transcoder (ffmpeg's `hls` muxer with
    /// `-hls_segment_type fmp4 -hls_flags single_file`) writes it.
    const MEDIA: &str = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:4\n#EXT-X-MEDIA-SEQUENCE:0\n\
        #EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-MAP:URI=\"a1-720-fragmented.mp4\",BYTERANGE=\"1353@0\"\n\
        #EXTINF:4.000000,\n#EXT-X-BYTERANGE:439873@1353\na1-720-fragmented.mp4\n\
        #EXTINF:4.000000,\n#EXT-X-BYTERANGE:439301@441226\na1-720-fragmented.mp4\n\
        #EXTINF:2.500000,\n#EXT-X-BYTERANGE:100000@880527\na1-720-fragmented.mp4\n#EXT-X-ENDLIST\n";

    #[test]
    fn a_single_file_playlist_gives_its_init_and_every_fragment() {
        let m = parse_media(MEDIA).expect("parses");
        assert_eq!(m.file, "a1-720-fragmented.mp4");
        assert_eq!(m.init_len, 1353);
        assert_eq!(m.fragments, [
            Fragment { offset: 1353, seconds: 4.0 },
            Fragment { offset: 441226, seconds: 4.0 },
            Fragment { offset: 880527, seconds: 2.5 },
        ]);
    }

    #[test]
    fn other_playlist_shapes_are_not_played_as_one_file() {
        assert!(parse_media(&MEDIA.replace("a1-720-fragmented.mp4\n#EXTINF:2.5", "other.mp4\n#EXTINF:2.5")).is_none(), "a second file");
        assert!(parse_media(&MEDIA.replace("#EXT-X-PLAYLIST-TYPE:VOD\n", "").replace("#EXT-X-ENDLIST\n", "")).is_none(), "still growing");
        assert!(parse_media(&MEDIA.replace("#EXT-X-VERSION:7", "#EXT-X-VERSION:7\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"")).is_none(), "encrypted");
        assert!(parse_media("#EXTM3U\n#EXTINF:4,\nseg0.ts\n#EXT-X-ENDLIST\n").is_none(), "MPEG-TS segments, no map");
    }

    #[test]
    fn the_master_names_each_resolution_and_split_audio_is_skipped() {
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360,CODECS=\"avc1.64001f,mp4a.40.2\"\na1-360.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=2500000,RESOLUTION=1280x720,CODECS=\"avc1.64001f,mp4a.40.2\"\na1-720.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=4500000,RESOLUTION=1920x1080,AUDIO=\"audio\"\na1-1080.m3u8\n";
        assert_eq!(variant_for(master, 720).as_deref(), Some("a1-720.m3u8"));
        assert_eq!(variant_for(master, 1080), None, "its audio is in another playlist");
        assert_eq!(variant_for(master, 480), None);
    }

    #[test]
    fn uris_resolve_against_their_playlist_and_keys_ignore_the_default_port() {
        assert_eq!(resolve("https://x.example/static/hls/a/master.m3u8", "a-720.m3u8"), "https://x.example/static/hls/a/a-720.m3u8");
        assert_eq!(resolve("https://x.example/static/hls/a/master.m3u8", "/other/b.m3u8"), "https://x.example/other/b.m3u8");
        assert_eq!(resolve("https://x.example/a/master.m3u8", "https://cdn.example/a.mp4"), "https://cdn.example/a.mp4");
        assert_eq!(key("HTTPS://X.example:443/a/b.mp4"), key("https://x.example/a/b.mp4"));
        assert_ne!(key("https://x.example:8443/a.mp4"), key("https://x.example/a.mp4"));
    }

    /// A minimal initialisation segment: `ftyp` and a `moov` with a video track (id 1, timescale
    /// 15360) and an audio track (id 2, 48000), the two boxes `tracks` reads in each.
    fn init_segment() -> Vec<u8> {
        let full = |kind: &[u8; 4], version: u8, fields: &[u8]| {
            let mut body = vec![version, 0, 0, 0];
            body.extend_from_slice(fields);
            mp4_box(kind, &body)
        };
        let trak = |id: u32, scale: u32| {
            // tkhd v0: creation, modification, then the track id.
            let mut tkhd = vec![0u8; 8];
            tkhd.extend_from_slice(&id.to_be_bytes());
            tkhd.extend_from_slice(&[0u8; 72]);
            // mdhd v0: creation, modification, then the timescale.
            let mut mdhd = vec![0u8; 8];
            mdhd.extend_from_slice(&scale.to_be_bytes());
            mdhd.extend_from_slice(&[0u8; 8]);
            let mdia = mp4_box(b"mdia", &full(b"mdhd", 0, &mdhd));
            let mut t = full(b"tkhd", 0, &tkhd);
            t.extend(mdia);
            mp4_box(b"trak", &t)
        };
        let mut moov = trak(1, 15360);
        moov.extend(trak(2, 48000));
        let mut out = mp4_box(b"ftyp", b"iso5\0\0\x02\0iso6mp41");
        out.extend(mp4_box(b"moov", &moov));
        out
    }

    #[test]
    fn an_init_segment_names_its_tracks_and_timescales() {
        assert_eq!(tracks(&init_segment()), [(1, 15360), (2, 48000)]);
        assert!(tracks(b"not an mp4").is_empty());
    }

    #[test]
    fn the_index_has_an_entry_per_fragment_and_ends_in_its_own_length() {
        let fragments = parse_media(MEDIA).unwrap().fragments;
        let mfra = build_mfra(&[(1, 15360), (2, 48000)], &fragments);
        assert_eq!(&mfra[4..8], b"mfra");
        assert_eq!(u32::from_be_bytes(mfra[..4].try_into().unwrap()) as usize, mfra.len());
        // The mfro's last field is the whole box's length: what a demuxer reads from the file's end.
        assert_eq!(u32::from_be_bytes(mfra[mfra.len() - 4..].try_into().unwrap()) as usize, mfra.len());
        // Each tfra: 8 header + 4 version + 4 track + 4 sizes + 4 count + 19 per entry.
        let tfra_len = 8 + 16 + 19 * 3;
        assert_eq!(mfra.len(), 8 + 2 * tfra_len + 16);
        // The second track's third entry: 8 s at 48 kHz, at the third fragment's offset.
        let entry = 8 + tfra_len + 8 + 16 + 19 * 2;
        assert_eq!(u64::from_be_bytes(mfra[entry..entry + 8].try_into().unwrap()), 8 * 48000);
        assert_eq!(u64::from_be_bytes(mfra[entry + 8..entry + 16].try_into().unwrap()), 880527);
    }

    #[test]
    fn a_prepared_tail_is_found_by_the_url_the_player_opens() {
        let _serial = nj_base::testlock::serial();
        super::super::set_active_for_test(true);
        forget_all();
        keep_for_test("https://media.example/static/a-720-fragmented.mp4", vec![1, 2, 3]);
        let found = tail_for("https://media.example:443/static/a-720-fragmented.mp4");
        super::super::set_active_for_test(false);
        assert_eq!(found, Some(vec![1, 2, 3]));
        forget_all();
    }

    /// A plain-HTTP server for `prepare`'s three requests: `/master.m3u8`, `/a-720.m3u8` and byte
    /// ranges of `/a-720-fragmented.mp4` (`file`). Answers each connection once, then closes it;
    /// returns the port and a log of the request lines.
    fn serve(master: String, media: String, file: Vec<u8>) -> (u16, std::sync::Arc<Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = std::sync::Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming().take(3) {
                let Ok(mut c) = conn else { return };
                let mut req = Vec::new();
                let mut b = [0u8; 1024];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    let Ok(n) = c.read(&mut b) else { return };
                    if n == 0 { return; }
                    req.extend_from_slice(&b[..n]);
                }
                let req = String::from_utf8_lossy(&req).to_string();
                let line = req.lines().next().unwrap_or("").to_string();
                let range = req.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("range: bytes=").map(str::to_string));
                seen.lock().unwrap().push(format!("{line} {}", range.clone().unwrap_or_default()));
                let (status, body) = if line.contains("/master.m3u8") {
                    ("200 OK", master.clone().into_bytes())
                } else if line.contains("/a-720.m3u8") {
                    ("200 OK", media.clone().into_bytes())
                } else if let Some((from, to)) = range.as_deref().and_then(|r| r.split_once('-')) {
                    let (from, to): (usize, usize) = (from.parse().unwrap(), to.parse().unwrap());
                    ("206 Partial Content", file[from..=to.min(file.len() - 1)].to_vec())
                } else {
                    ("404 Not Found", Vec::new())
                };
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = c.write_all(head.as_bytes());
                let _ = c.write_all(&body);
            }
        });
        (port, log)
    }

    #[test]
    fn preparing_reads_the_playlists_and_the_init_and_keeps_the_index() {
        let _serial = nj_base::testlock::serial();
        forget_all();
        let init = init_segment();
        let mut file = init.clone();
        file.extend(std::iter::repeat_n(0u8, 2000));
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=2500000,RESOLUTION=1280x720\na-720.m3u8\n".to_string();
        let at = init.len();
        let media = format!("#EXTM3U\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-MAP:URI=\"a-720-fragmented.mp4\",BYTERANGE=\"{at}@0\"\n\
            #EXTINF:4.0,\n#EXT-X-BYTERANGE:1000@{at}\na-720-fragmented.mp4\n#EXTINF:3.0,\n#EXT-X-BYTERANGE:1000@{}\na-720-fragmented.mp4\n#EXT-X-ENDLIST\n", at + 1000);
        let (port, log) = serve(master, media, file);
        let base = format!("http://127.0.0.1:{port}");
        super::super::set_active_for_test(true);
        let ok = prepare(&format!("{base}/a-720-fragmented.mp4"), &format!("{base}/master.m3u8"), 720);
        let tail = tail_for(&format!("{base}/a-720-fragmented.mp4"));
        super::super::set_active_for_test(false);
        assert!(ok, "requests: {:?}", log.lock().unwrap());
        let expected = build_mfra(&[(1, 15360), (2, 48000)], &[
            Fragment { offset: at as u64, seconds: 4.0 },
            Fragment { offset: at as u64 + 1000, seconds: 3.0 },
        ]);
        assert_eq!(tail, Some(expected));
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 3, "{log:?}");
        assert!(log[2].ends_with(&format!(" 0-{}", at - 1)), "only the init is read: {log:?}");
        forget_all();
    }
}

