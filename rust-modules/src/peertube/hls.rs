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
//! **Split audio** (PeerTube 7.1: a video-only file per resolution and one audio-only file, the
//! master naming the audio as an `#EXT-X-MEDIA` rendition): the player still reads one file, a
//! virtual one ([`Layout`]). It begins with one initialisation segment holding both tracks
//! ([`merge_init`]: the video's, and the audio's renumbered as track 2), then has every fragment of
//! both files in start-time order, and ends with an `mfra` indexing both tracks. The video's
//! fragments are read from the network in order, at their own offsets; the audio's are read by
//! range, a run of fragments per request, ahead of the demuxer ([`AudioAhead`]), and renumbered.
//! Both files are fragmented MP4 whose fragments count their data from their own `moof` (`default-base-is-moof`, which
//! ffmpeg's HLS muxer writes), so a fragment plays wherever it is put.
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
    /// Its length in bytes (`#EXT-X-BYTERANGE`), its `sidx` included.
    pub(crate) len: u64,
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

/// Whether a variant's attributes (`RESOLUTION=WxH`) are PeerTube's resolution `height`: its
/// height, or for a portrait picture its width, which is what PeerTube names its resolution by
/// (a 768×1152 rendition is "768p").
fn is_resolution(attrs: &str, height: i64) -> bool {
    let Some((w, h)) = attrs.split(',').find_map(|a| a.strip_prefix("RESOLUTION="))
        .and_then(|r| r.split_once('x'))
        .and_then(|(w, h)| Some((w.parse::<i64>().ok()?, h.parse::<i64>().ok()?)))
    else {
        return false;
    };
    h == height || (w < h && w == height)
}

/// The variant of a master playlist for a resolution `height`, as the URI written in it. A
/// rendition with an `AUDIO` group (its audio elsewhere) is not one file and is skipped: see
/// [`split_variant_for`].
pub(crate) fn variant_for(master: &str, height: i64) -> Option<String> {
    let mut lines = master.lines().map(str::trim);
    while let Some(line) = lines.next() {
        let Some(attrs) = line.strip_prefix("#EXT-X-STREAM-INF:") else { continue };
        let uri = lines.by_ref().find(|l| !l.is_empty() && !l.starts_with('#'))?;
        let split_audio = attrs.contains("AUDIO=");
        if is_resolution(attrs, height) && !split_audio {
            return Some(uri.to_string());
        }
    }
    None
}

/// The variant for a resolution `height` whose audio is a separate rendition (PeerTube 7.1's split
/// audio): its own playlist's URI and its audio playlist's, as written in the master. The audio is
/// the `#EXT-X-MEDIA:TYPE=AUDIO` of the variant's `AUDIO` group with a `URI`, its default first.
pub(crate) fn split_variant_for(master: &str, height: i64) -> Option<(String, String)> {
    let mut lines = master.lines().map(str::trim);
    let mut video = None;
    while let Some(line) = lines.next() {
        let Some(attrs) = line.strip_prefix("#EXT-X-STREAM-INF:") else { continue };
        let uri = lines.by_ref().find(|l| !l.is_empty() && !l.starts_with('#'))?;
        if is_resolution(attrs, height) {
            if let Some(group) = attr(attrs, "AUDIO") {
                video = Some((uri.to_string(), group));
                break;
            }
        }
    }
    let (video, group) = video?;
    let renditions: Vec<&str> = master.lines().map(str::trim)
        .filter_map(|l| l.strip_prefix("#EXT-X-MEDIA:"))
        .filter(|a| attr(a, "TYPE").as_deref() == Some("AUDIO") && attr(a, "GROUP-ID").as_deref() == Some(group.as_str()))
        .collect();
    let audio = renditions.iter().find(|a| attr(a, "DEFAULT").as_deref() == Some("YES"))
        .or(renditions.first())
        .and_then(|a| attr(a, "URI"))?;
    Some((video, audio))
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
            let (len, offset) = pending_range.take()?;
            fragments.push(Fragment { offset, seconds: pending_seconds.take()?, len });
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
    let starts = start_times(fragments);
    let entries: Vec<(f64, u64)> = starts.iter().zip(fragments).map(|(t, f)| (*t, f.offset)).collect();
    let per_track: Vec<(u32, u32, &[(f64, u64)])> = tracks.iter().map(|&(id, scale)| (id, scale, entries.as_slice())).collect();
    mfra_of(&per_track)
}

/// Each fragment's start, in seconds from the first.
fn start_times(fragments: &[Fragment]) -> Vec<f64> {
    let mut t = 0.0;
    fragments.iter().map(|f| {
        let start = t;
        t += f.seconds;
        start
    }).collect()
}

/// The `mfra` box for tracks that each have their own fragments: (track id, timescale, and each
/// fragment's start in seconds and offset in the file).
fn mfra_of(tracks: &[(u32, u32, &[(f64, u64)])]) -> Vec<u8> {
    let mut tfras = Vec::new();
    for &(id, scale, entries) in tracks {
        let mut body = vec![1, 0, 0, 0]; // version 1, flags 0
        body.extend_from_slice(&id.to_be_bytes());
        body.extend_from_slice(&0u32.to_be_bytes()); // traf, trun and sample numbers: one byte each
        body.extend_from_slice(&(entries.len() as u32).to_be_bytes());
        for &(t, offset) in entries {
            body.extend_from_slice(&((t * scale as f64).round() as u64).to_be_bytes());
            body.extend_from_slice(&offset.to_be_bytes());
            body.extend_from_slice(&[1, 1, 1]); // the first traf, trun and sample of the fragment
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
/// index and keep it for the player. **Blocking**: three requests. A `split` rendition (a
/// video-only file whose audio is another file) is laid out with its audio ([`prepare_split`]). `false` when the rendition is
/// not one file (or anything could not be read), and the file is then not offered.
pub(crate) fn prepare(file_url: &str, master_url: &str, height: i64, split: bool) -> bool {
    let Some(master) = fetch(master_url, None).and_then(|b| String::from_utf8(b).ok()) else {
        nj_base::eventlog::log("peertube: the HLS master playlist could not be read");
        return false;
    };
    if split {
        return prepare_split(file_url, &master, master_url, height);
    }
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

// ---- split audio: one virtual file of two ----------------------------------------------------

/// The track number the audio has in the combined file (the video keeps its own, 1).
const AUDIO_TRACK: u32 = 2;

/// The box `kind` directly inside `buf[start..end]`: (start, size).
fn find_box(buf: &[u8], start: usize, end: usize, kind: &[u8; 4]) -> Option<(usize, usize)> {
    boxes(buf, start, end).into_iter().find(|(k, _, _)| k == kind).map(|(_, at, size)| (at, size))
}

/// Set a full box's 32-bit field (as [`full_box_u32`] reads it) to `value`.
fn set_full_box_u32(buf: &mut [u8], at: usize, v0: usize, v1: usize, value: u32) -> Option<()> {
    let off = at + if *buf.get(at + 8)? == 0 { v0 } else { v1 };
    buf.get_mut(off..off + 4)?.copy_from_slice(&value.to_be_bytes());
    Some(())
}

/// **One initialisation segment for both files**: the video's `ftyp` and `moov`, its `mvhd`
/// saying the next free track is 3, with the audio's `trak` and `trex` added as track 2. `None`
/// unless each file has exactly one track, numbered 1, and both movies share a timescale (the
/// audio's edit list is in movie time).
pub(crate) fn merge_init(video: &[u8], audio: &[u8]) -> Option<Vec<u8>> {
    let (vftyp, vftyp_size) = find_box(video, 0, video.len(), b"ftyp")?;
    let (vmoov, vmoov_size) = find_box(video, 0, video.len(), b"moov")?;
    let (amoov, amoov_size) = find_box(audio, 0, audio.len(), b"moov")?;
    if tracks(video).iter().map(|t| t.0).collect::<Vec<_>>() != [1] || tracks(audio).iter().map(|t| t.0).collect::<Vec<_>>() != [1] {
        return None;
    }
    let (amvhd, _) = find_box(audio, amoov + 8, amoov + amoov_size, b"mvhd")?;
    let (vmvhd, _) = find_box(video, vmoov + 8, vmoov + vmoov_size, b"mvhd")?;
    if full_box_u32(video, vmvhd, 20, 28)? != full_box_u32(audio, amvhd, 20, 28)? {
        return None;
    }
    // The audio's track, renumbered.
    let (atrak, atrak_size) = find_box(audio, amoov + 8, amoov + amoov_size, b"trak")?;
    let mut trak = audio[atrak..atrak + atrak_size].to_vec();
    let (tkhd, _) = find_box(&trak, 8, trak.len(), b"tkhd")?;
    set_full_box_u32(&mut trak, tkhd, 20, 28, AUDIO_TRACK)?;
    let (amvex, amvex_size) = find_box(audio, amoov + 8, amoov + amoov_size, b"mvex")?;
    let (atrex, atrex_size) = find_box(audio, amvex + 8, amvex + amvex_size, b"trex")?;
    let mut trex = audio[atrex..atrex + atrex_size].to_vec();
    trex.get_mut(12..16)?.copy_from_slice(&AUDIO_TRACK.to_be_bytes());
    // The video's movie, the audio's track and its fragment defaults added in.
    let mut moov = Vec::new();
    for (kind, at, size) in boxes(video, vmoov + 8, vmoov + vmoov_size) {
        let mut b = video[at..at + size].to_vec();
        match &kind {
            b"mvhd" => {
                let n = b.len();
                b.get_mut(n - 4..)?.copy_from_slice(&(AUDIO_TRACK + 1).to_be_bytes());
                moov.extend(b);
            }
            b"trak" => {
                moov.extend(b);
                moov.extend_from_slice(&trak);
            }
            b"mvex" => {
                let mut body = b[8..].to_vec();
                body.extend_from_slice(&trex);
                moov.extend(mp4_box(b"mvex", &body));
            }
            _ => moov.extend(b),
        }
    }
    let mut out = video[vftyp..vftyp + vftyp_size].to_vec();
    out.extend(mp4_box(b"moov", &moov));
    Some(out)
}

/// Whether every track fragment in `buf` (the start of a fragment: its `sidx`, `moof`…) counts its
/// data from its own `moof`, so the fragment can be moved: no `tfhd` gives an absolute
/// `base-data-offset`. A fragment whose `moof` is not wholly in `buf` is not known to be.
pub(crate) fn relocatable(buf: &[u8]) -> bool {
    let Some((moof, moof_size)) = find_box(buf, 0, buf.len(), b"moof") else { return false };
    let trafs: Vec<_> = boxes(buf, moof + 8, moof + moof_size).into_iter().filter(|(k, _, _)| k == b"traf").collect();
    !trafs.is_empty() && trafs.iter().all(|&(_, traf, traf_size)| {
        find_box(buf, traf + 8, traf + traf_size, b"tfhd").is_some_and(|(tfhd, _)| {
            let flags = u32::from_be_bytes([0, buf[tfhd + 9], buf[tfhd + 10], buf[tfhd + 11]]);
            flags & 0x1 == 0
        })
    })
}

/// An audio fragment as the combined file holds it: its `sidx` and every `tfhd` renumbered to the
/// audio's track. `None` when it is not the relocatable fragment shape this expects.
pub(crate) fn renumber_audio(mut bytes: Vec<u8>) -> Option<Vec<u8>> {
    if !relocatable(&bytes) {
        return None;
    }
    for (kind, at, size) in boxes(&bytes, 0, bytes.len()) {
        match &kind {
            b"sidx" => bytes.get_mut(at + 12..at + 16)?.copy_from_slice(&AUDIO_TRACK.to_be_bytes()),
            b"moof" => {
                for (kind, traf, traf_size) in boxes(&bytes, at + 8, at + size) {
                    if &kind == b"traf" {
                        let (tfhd, _) = find_box(&bytes, traf + 8, traf + traf_size, b"tfhd")?;
                        bytes.get_mut(tfhd + 12..tfhd + 16)?.copy_from_slice(&AUDIO_TRACK.to_be_bytes());
                    }
                }
            }
            _ => {}
        }
    }
    Some(bytes)
}

/// Where one stretch of the virtual file comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    /// Bytes in memory: the combined initialisation segment, or the `mfra` at the end.
    Memory(std::sync::Arc<[u8]>),
    /// The video file (the one the player opened), from this offset.
    Video(u64),
    /// The audio fragment at this index of [`Layout::audio`], renumbered ([`AudioAhead`]).
    Audio(usize),
}

/// One stretch of the virtual file: where it starts in it, how long it is, where it comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Piece {
    pub(crate) start: u64,
    pub(crate) len: u64,
    pub(crate) source: Source,
}

/// **A split rendition as one file**: what the player reads at each offset ([`Self::at`]).
#[derive(Debug, PartialEq)]
pub(crate) struct Layout {
    pub(crate) pieces: Vec<Piece>,
    /// The virtual file's length.
    pub(crate) len: u64,
    /// The audio file, and each of its fragments' byte range (offset, length).
    pub(crate) audio_url: String,
    pub(crate) audio: Vec<(u64, u64)>,
}

impl Layout {
    /// Lay out a split rendition: the combined `init`, then the video's and the audio's fragments
    /// in start-time order (a video fragment first when they start together), then an `mfra` for
    /// both tracks (`tracks`: the video's and the audio's (id, timescale), in that order).
    pub(crate) fn build(init: Vec<u8>, video: &MediaPlaylist, audio: &MediaPlaylist, audio_url: &str, tracks: [(u32, u32); 2]) -> Layout {
        let mut pieces = vec![Piece { start: 0, len: init.len() as u64, source: Source::Memory(init.into()) }];
        let mut at = pieces[0].len;
        let (vstarts, astarts) = (start_times(&video.fragments), start_times(&audio.fragments));
        let (mut vi, mut ai) = (0, 0);
        let (mut ventries, mut aentries) = (Vec::new(), Vec::new());
        while vi < video.fragments.len() || ai < audio.fragments.len() {
            let video_next = ai >= audio.fragments.len() || (vi < video.fragments.len() && vstarts[vi] <= astarts[ai] + 1e-6);
            if video_next {
                let f = &video.fragments[vi];
                ventries.push((vstarts[vi], at));
                pieces.push(Piece { start: at, len: f.len, source: Source::Video(f.offset) });
                at += f.len;
                vi += 1;
            } else {
                let f = &audio.fragments[ai];
                aentries.push((astarts[ai], at));
                pieces.push(Piece { start: at, len: f.len, source: Source::Audio(ai) });
                at += f.len;
                ai += 1;
            }
        }
        let mfra = mfra_of(&[(tracks[0].0, tracks[0].1, &ventries), (AUDIO_TRACK, tracks[1].1, &aentries)]);
        pieces.push(Piece { start: at, len: mfra.len() as u64, source: Source::Memory(mfra.into()) });
        at += pieces.last().map_or(0, |p| p.len);
        Layout { pieces, len: at, audio_url: audio_url.to_string(), audio: audio.fragments.iter().map(|f| (f.offset, f.len)).collect() }
    }

    /// The piece holding virtual offset `off`, `None` at or past the end.
    pub(crate) fn at(&self, off: u64) -> Option<&Piece> {
        let i = self.pieces.partition_point(|p| p.start + p.len <= off);
        self.pieces.get(i).filter(|p| p.start <= off && off < p.start + p.len)
    }
}

/// The layouts prepared for split renditions about to play, by [`key`] of the video file's URL.
static LAYOUTS: Mutex<Vec<(String, std::sync::Arc<Layout>)>> = Mutex::new(Vec::new());

/// The virtual file prepared for the split rendition whose video file is `url`, for the player to
/// read instead of the file alone. `None` for every other file.
pub(crate) fn layout_for(url: &str) -> Option<std::sync::Arc<Layout>> {
    if !super::active() {
        return None;
    }
    let k = key(url);
    LAYOUTS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(u, _)| *u == k).map(|(_, l)| l.clone())
}

/// The bytes of the first run of audio fragments read after a start or a seek: small, so the
/// picture comes back quickly.
const AUDIO_RUN_FIRST: u64 = 192 * 1024;
/// The bytes of every later run: about a minute of PeerTube's 128 kb/s audio, one request.
const AUDIO_RUN: u64 = 1024 * 1024;
/// How many fragments before the end of what is kept the next run is fetched, in the background.
const AUDIO_AHEAD_FRAGMENTS: usize = 6;
/// How many fragments behind the one being read are kept (the demuxer can step back a little).
const AUDIO_KEPT_BEHIND: usize = 2;

/// **A split rendition's audio, read ahead in runs.** Reading each audio fragment as the demuxer
/// reaches it cost a request every few seconds of playback, made by the demuxer itself, so the
/// picture stalled on each one (most of a second on object storage) and a seek paid it fragment
/// by fragment. An audio file's fragments sit one after another, so one range request reads a run
/// of them: a small one after a start or a seek, then about a minute's worth, the next run fetched
/// on another thread before the reader gets there. What is kept stays a couple of runs long.
pub(crate) struct AudioAhead {
    layout: std::sync::Arc<Layout>,
    shared: std::sync::Arc<Mutex<Ahead>>,
}

/// What [`AudioAhead`] holds: the fragments read (renumbered), and whether a run is on its way.
#[derive(Default)]
struct Ahead {
    kept: std::collections::BTreeMap<usize, std::sync::Arc<[u8]>>,
    fetching: bool,
}

impl AudioAhead {
    pub(crate) fn new(layout: std::sync::Arc<Layout>) -> AudioAhead {
        AudioAhead { layout, shared: std::sync::Arc::new(Mutex::new(Ahead::default())) }
    }

    /// Audio fragment `index`, renumbered. **Blocking** only when it is not already read: then
    /// one request for a short run starting there. `None` when it could not be read.
    pub(crate) fn get(&self, index: usize) -> Option<std::sync::Arc<[u8]>> {
        let found = self.lock().kept.get(&index).cloned();
        let piece = match found {
            Some(piece) => piece,
            None => {
                let run = read_run(&self.layout, index, AUDIO_RUN_FIRST)?;
                let mut ahead = self.lock();
                ahead.kept.extend(run);
                ahead.kept.get(&index).cloned()?
            }
        };
        self.keep_from(index);
        Some(piece)
    }

    /// Drop what is well behind `index`, and start the next run when the end of what is kept is
    /// near.
    fn keep_from(&self, index: usize) {
        let next = {
            let mut ahead = self.lock();
            ahead.kept.retain(|&i, _| i + AUDIO_KEPT_BEHIND >= index);
            // The first fragment missing after `index`, counting only the run `index` is in.
            let mut next = index;
            while ahead.kept.contains_key(&next) {
                next += 1;
            }
            if ahead.fetching || next >= self.layout.audio.len() || next > index + AUDIO_AHEAD_FRAGMENTS {
                return;
            }
            ahead.fetching = true;
            next
        };
        let (layout, shared) = (self.layout.clone(), self.shared.clone());
        let spawned = nj_base::task::spawn_small("audio-ahead", move || {
            let run = read_run(&layout, next, AUDIO_RUN);
            let mut ahead = shared.lock().unwrap_or_else(|e| e.into_inner());
            ahead.fetching = false;
            // Kept only when the reader is still about there: a seek elsewhere meanwhile makes it
            // stale, and it would only take memory.
            let reading = ahead.kept.keys().next().copied();
            if let Some(run) = run.filter(|_| reading.is_some_and(|r| r + AUDIO_KEPT_BEHIND + AUDIO_AHEAD_FRAGMENTS + 1 >= next)) {
                ahead.kept.extend(run);
            }
        });
        if !spawned {
            // No thread: the run is read when the reader reaches it instead.
            self.lock().fetching = false;
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Ahead> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The audio fragments of `layout` from `first` on that sit one after another in the file, up to
/// about `budget` bytes (always at least one), read in one request and renumbered. **Blocking.**
fn read_run(layout: &Layout, first: usize, budget: u64) -> Option<Vec<(usize, std::sync::Arc<[u8]>)>> {
    let &(start, len) = layout.audio.get(first)?;
    let (mut end, mut last) = (start + len, first);
    while let Some(&(offset, len)) = layout.audio.get(last + 1) {
        if offset != end || end - start + len > budget {
            break;
        }
        end += len;
        last += 1;
    }
    let bytes = fetch(&layout.audio_url, Some((start, end - 1)))?;
    if bytes.len() as u64 != end - start {
        nj_base::eventlog::log(&format!("peertube: audio fragments {first}–{last} came back {} bytes, not {}", bytes.len(), end - start));
        return None;
    }
    (first..=last).map(|i| {
        let (offset, len) = layout.audio[i];
        let at = (offset - start) as usize;
        renumber_audio(bytes[at..at + len as usize].to_vec()).map(|piece| (i, piece.into()))
    }).collect()
}

/// Read a media playlist (the URL of the master it was named in, and the URI as written).
fn read_playlist(master_url: &str, uri: &str) -> Option<(String, MediaPlaylist)> {
    let url = resolve(master_url, uri);
    let media = fetch(&url, None).and_then(|b| String::from_utf8(b).ok()).as_deref().and_then(parse_media)?;
    Some((url, media))
}

/// Prepare the split rendition whose video-only file is `file_url` (resolution `height` of the
/// master at `master_url`) to play as one file ([`Layout`]). **Blocking**: both playlists, both
/// initialisation segments and the start of both first fragments (to check they can be moved).
/// `false` when anything is not the shape this plays, and the file is then not offered.
fn prepare_split(file_url: &str, master: &str, master_url: &str, height: i64) -> bool {
    let fail = |why: &str| {
        nj_base::eventlog::log(&format!("peertube: the {height}p split-audio rendition cannot play: {why}"));
        false
    };
    let Some((video_uri, audio_uri)) = split_variant_for(master, height) else { return fail("the master names no audio for it") };
    // The two playlists at once, and below the two files' heads: each is a round trip, and this
    // runs while the viewer waits for the picture.
    let (video_read, audio_read) = std::thread::scope(|scope| {
        let audio = scope.spawn(|| read_playlist(master_url, &audio_uri));
        (read_playlist(master_url, &video_uri), audio.join().ok().flatten())
    });
    let Some((video_list, video)) = video_read else { return fail("its playlist is not one file's byte ranges") };
    let Some((audio_list, audio)) = audio_read else { return fail("the audio playlist is not one file's byte ranges") };
    if key(&resolve(&video_list, &video.file)) != key(file_url) {
        return fail("its playlist ranges over another file");
    }
    let audio_url = resolve(&audio_list, &audio.file);
    for m in [&video, &audio] {
        if m.init_len == 0 || m.init_len > INIT_MAX {
            return fail("an initialisation segment is not the expected size");
        }
    }
    // The initialisation segments and the first fragments' start (their `moof`), in one range each.
    const PEEK: u64 = 64 * 1024;
    let head = |url: &str, m: &MediaPlaylist| {
        let first = m.fragments[0];
        let end = m.init_len.max(first.offset + first.len.min(PEEK));
        fetch(url, Some((0, end - 1))).filter(|b| b.len() as u64 == end)
            .map(|b| (b[..m.init_len as usize].to_vec(), b[first.offset as usize..].to_vec()))
    };
    let heads = std::thread::scope(|scope| {
        let audio_head = scope.spawn(|| head(&audio_url, &audio));
        (head(file_url, &video), audio_head.join().ok().flatten())
    });
    let (Some((vinit, vfirst)), Some((ainit, afirst))) = heads else {
        return fail("its initialisation segments could not be read");
    };
    if !relocatable(&vfirst) || !relocatable(&afirst) {
        return fail("its fragments give absolute data offsets");
    }
    let (Some(&vtrack), Some(&atrack)) = (tracks(&vinit).first(), tracks(&ainit).first()) else {
        return fail("an initialisation segment names no track");
    };
    let Some(init) = merge_init(&vinit, &ainit) else { return fail("its two tracks cannot share one movie") };
    let layout = Layout::build(init, &video, &audio, &audio_url, [vtrack, atrack]);
    nj_base::eventlog::log(&format!(
        "peertube: {height}p split-audio rendition laid out as one file: {} video and {} audio fragments, {} bytes",
        video.fragments.len(), audio.fragments.len(), layout.len
    ));
    let mut kept = LAYOUTS.lock().unwrap_or_else(|e| e.into_inner());
    let k = key(file_url);
    kept.retain(|(u, _)| *u != k);
    if kept.len() >= TAILS_KEPT {
        kept.remove(0);
    }
    kept.push((k, std::sync::Arc::new(layout)));
    true
}

/// Remember nothing more: a test's or a sign-out's clean slate.
#[cfg(test)]
pub(crate) fn forget_all() {
    TAILS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    LAYOUTS.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// The audio fragment shape the split tests stand in for, cut from an ffmpeg split pair
/// (`fixtures/README.md`): a `sidx` and a `moof`, track 1.
#[cfg(test)]
pub(crate) const AUDIO_FRAGMENT_FOR_TEST: &[u8] = include_bytes!("fixtures/split-audio-moof.mp4");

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
            Fragment { offset: 1353, seconds: 4.0, len: 439873 },
            Fragment { offset: 441226, seconds: 4.0, len: 439301 },
            Fragment { offset: 880527, seconds: 2.5, len: 100000 },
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
        let ok = prepare(&format!("{base}/a-720-fragmented.mp4"), &format!("{base}/master.m3u8"), 720, false);
        let tail = tail_for(&format!("{base}/a-720-fragmented.mp4"));
        super::super::set_active_for_test(false);
        assert!(ok, "requests: {:?}", log.lock().unwrap());
        let expected = build_mfra(&[(1, 15360), (2, 48000)], &[
            Fragment { offset: at as u64, seconds: 4.0, len: 1000 },
            Fragment { offset: at as u64 + 1000, seconds: 3.0, len: 1000 },
        ]);
        assert_eq!(tail, Some(expected));
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 3, "{log:?}");
        assert!(log[2].ends_with(&format!(" 0-{}", at - 1)), "only the init is read: {log:?}");
        forget_all();
    }

    // ---- split audio ----

    const SPLIT_VIDEO_INIT: &[u8] = include_bytes!("fixtures/split-video-init.mp4");
    const SPLIT_AUDIO_INIT: &[u8] = include_bytes!("fixtures/split-audio-init.mp4");
    const SPLIT_VIDEO_MOOF: &[u8] = include_bytes!("fixtures/split-video-moof.mp4");
    const SPLIT_AUDIO_MOOF: &[u8] = include_bytes!("fixtures/split-audio-moof.mp4");

    /// A PeerTube 7.1 master with split audio: each resolution's video names the audio group.
    const SPLIT_MASTER: &str = "#EXTM3U\n#EXT-X-VERSION:7\n\
        #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio\",NAME=\"Audio\",DEFAULT=YES,AUTOSELECT=YES,URI=\"a1-0.m3u8\"\n\
        #EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=640x360,CODECS=\"avc1.64001e\",AUDIO=\"audio\"\na1-360.m3u8\n\
        #EXT-X-STREAM-INF:BANDWIDTH=2600000,RESOLUTION=1280x720,CODECS=\"avc1.64001f\",AUDIO=\"audio\"\na1-720.m3u8\n";

    #[test]
    fn a_split_master_names_each_resolutions_video_and_the_audio() {
        assert_eq!(split_variant_for(SPLIT_MASTER, 720), Some(("a1-720.m3u8".into(), "a1-0.m3u8".into())));
        assert_eq!(split_variant_for(SPLIT_MASTER, 1080), None);
        assert_eq!(variant_for(SPLIT_MASTER, 720), None, "not one file");
        let no_audio = SPLIT_MASTER.replace("#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio\"", "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"other\"");
        assert_eq!(split_variant_for(&no_audio, 720), None, "its group names no audio");
        // A portrait rendition is named by its width (PeerTube's "768p" is 768×1152).
        let portrait = "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio\",NAME=\"Audio\",DEFAULT=YES,URI=\"p-0.m3u8\"\n\
            #EXT-X-STREAM-INF:BANDWIDTH=925266,RESOLUTION=768x1152,CODECS=\"avc1.64001f,mp4a.40.2\",AUDIO=\"audio\"\np-768.m3u8\n";
        assert_eq!(split_variant_for(portrait, 768), Some(("p-768.m3u8".into(), "p-0.m3u8".into())));
        assert_eq!(split_variant_for(portrait, 1152), Some(("p-768.m3u8".into(), "p-0.m3u8".into())), "or by its height");
        assert!(!is_resolution("RESOLUTION=1280x720", 1280), "a landscape picture is never named by its width");
    }

    /// The combined initialisation segment has both tracks, the audio's as track 2, each with its
    /// own fragment defaults, and says the next free track is 3.
    #[test]
    fn the_two_initialisation_segments_become_one_with_two_tracks() {
        let init = merge_init(SPLIT_VIDEO_INIT, SPLIT_AUDIO_INIT).expect("merges");
        let ids: Vec<u32> = tracks(&init).iter().map(|t| t.0).collect();
        assert_eq!(ids, [1, AUDIO_TRACK]);
        assert_eq!(tracks(&init)[1].1, tracks(SPLIT_AUDIO_INIT)[0].1, "the audio keeps its timescale");
        let (moov, moov_size) = find_box(&init, 0, init.len(), b"moov").unwrap();
        let (mvex, mvex_size) = find_box(&init, moov + 8, moov + moov_size, b"mvex").unwrap();
        let trexes: Vec<u32> = boxes(&init, mvex + 8, mvex + mvex_size).into_iter()
            .filter(|(k, _, _)| k == b"trex").map(|(_, at, _)| u32::from_be_bytes(init[at + 12..at + 16].try_into().unwrap())).collect();
        assert_eq!(trexes, [1, AUDIO_TRACK]);
        let (mvhd, mvhd_size) = find_box(&init, moov + 8, moov + moov_size, b"mvhd").unwrap();
        assert_eq!(u32::from_be_bytes(init[mvhd + mvhd_size - 4..mvhd + mvhd_size].try_into().unwrap()), 3);
        assert_eq!(init.len(), SPLIT_VIDEO_INIT.len() + tracks_size(SPLIT_AUDIO_INIT), "nothing else added");
        // Two video tracks, or two movies on different clocks, are not merged.
        assert!(merge_init(SPLIT_VIDEO_INIT, &merge_init(SPLIT_VIDEO_INIT, SPLIT_AUDIO_INIT).unwrap()).is_none());
    }

    /// The bytes the audio's `trak` and `trex` add.
    fn tracks_size(init: &[u8]) -> usize {
        let (moov, moov_size) = find_box(init, 0, init.len(), b"moov").unwrap();
        let (_, trak) = find_box(init, moov + 8, moov + moov_size, b"trak").unwrap();
        let (mvex, mvex_size) = find_box(init, moov + 8, moov + moov_size, b"mvex").unwrap();
        let (_, trex) = find_box(init, mvex + 8, mvex + mvex_size, b"trex").unwrap();
        trak + trex
    }

    /// ffmpeg's fragments count their data from their own `moof`: they can be moved, and the
    /// audio's is renumbered in its `sidx` and `tfhd` without changing its length.
    #[test]
    fn fragments_move_and_the_audios_are_renumbered() {
        assert!(relocatable(SPLIT_VIDEO_MOOF) && relocatable(SPLIT_AUDIO_MOOF));
        let renumbered = renumber_audio(SPLIT_AUDIO_MOOF.to_vec()).expect("renumbers");
        assert_eq!(renumbered.len(), SPLIT_AUDIO_MOOF.len());
        let (sidx, _) = find_box(&renumbered, 0, renumbered.len(), b"sidx").unwrap();
        assert_eq!(u32::from_be_bytes(renumbered[sidx + 12..sidx + 16].try_into().unwrap()), AUDIO_TRACK);
        let (moof, moof_size) = find_box(&renumbered, 0, renumbered.len(), b"moof").unwrap();
        let (traf, traf_size) = find_box(&renumbered, moof + 8, moof + moof_size, b"traf").unwrap();
        let (tfhd, _) = find_box(&renumbered, traf + 8, traf + traf_size, b"tfhd").unwrap();
        assert_eq!(u32::from_be_bytes(renumbered[tfhd + 12..tfhd + 16].try_into().unwrap()), AUDIO_TRACK);
        // A fragment giving an absolute base-data-offset cannot be moved.
        let mut absolute = SPLIT_AUDIO_MOOF.to_vec();
        absolute[tfhd + 11] |= 0x1;
        assert!(!relocatable(&absolute) && renumber_audio(absolute).is_none());
        assert!(!relocatable(&SPLIT_AUDIO_MOOF[..100]), "a moof cut short is not known to be");
    }

    fn fragments(offset: u64, lens: &[(f64, u64)]) -> Vec<Fragment> {
        let mut at = offset;
        lens.iter().map(|&(seconds, len)| {
            let f = Fragment { offset: at, seconds, len };
            at += len;
            f
        }).collect()
    }

    /// The virtual file: the combined init, then both files' fragments by start time (the video's
    /// first on a tie), then the index; each offset leads to the piece holding it.
    #[test]
    fn a_split_rendition_is_laid_out_by_start_time() {
        let video = MediaPlaylist { file: "v.mp4".into(), init_len: 826, fragments: fragments(826, &[(4.0, 1000), (4.0, 1100), (2.0, 500)]) };
        let audio = MediaPlaylist { file: "a.mp4".into(), init_len: 765, fragments: fragments(765, &[(4.010667, 100), (3.989333, 110), (2.0, 50)]) };
        let layout = Layout::build(vec![0; 1500], &video, &audio, "https://x.example/a.mp4", [(1, 12800), (1, 48000)]);
        let sources: Vec<&Source> = layout.pieces.iter().map(|p| &p.source).collect();
        assert!(matches!(sources[0], Source::Memory(b) if b.len() == 1500));
        assert_eq!(&sources[1..7], [&Source::Video(826), &Source::Audio(0), &Source::Video(1826), &Source::Audio(1), &Source::Video(2926), &Source::Audio(2)]);
        assert!(matches!(sources[7], Source::Memory(_)), "the index last");
        assert_eq!(layout.at(0).unwrap().source, *sources[0]);
        assert_eq!(layout.at(1500).unwrap().source, Source::Video(826));
        assert_eq!(layout.at(2499).unwrap().source, Source::Video(826));
        assert_eq!(layout.at(2500).unwrap().source, Source::Audio(0));
        assert_eq!(layout.at(layout.len), None);
        assert_eq!(layout.pieces.iter().map(|p| p.len).sum::<u64>(), layout.len);
        assert_eq!(layout.audio, [(765, 100), (865, 110), (975, 50)]);
        // The index names both tracks, at their fragments' places in the virtual file.
        let Source::Memory(mfra) = &layout.pieces[7].source else { unreachable!() };
        let tfras: Vec<_> = boxes(mfra, 8, mfra.len()).into_iter().filter(|(k, _, _)| k == b"tfra").collect();
        assert_eq!(tfras.len(), 2);
        let entry_offset = |tfra: usize, i: usize| u64::from_be_bytes(mfra[tfra + 24 + i * 19 + 8..tfra + 24 + i * 19 + 16].try_into().unwrap());
        assert_eq!((entry_offset(tfras[0].1, 1), entry_offset(tfras[1].1, 0)), (2600, 2500));
    }

    /// **The virtual file, built whole from a real split pair and read by ffmpeg.** Ignored: set
    /// `NPT_SPLIT_DIR` to a folder holding `v-360.m3u8`, `v-360-fragmented.mp4`, `a-0.m3u8` and
    /// `a-0-fragmented.mp4` (made as `fixtures/README.md` says), and `NPT_SPLIT_OUT` to a file to
    /// write; then `ffprobe` and `ffmpeg -i` that file, with `-use_mfra_for pts` to seek.
    #[test]
    #[ignore]
    fn a_split_rendition_plays_as_one_file_ffmpeg_reads() {
        let dir = std::env::var("NPT_SPLIT_DIR").expect("NPT_SPLIT_DIR");
        let out = std::env::var("NPT_SPLIT_OUT").expect("NPT_SPLIT_OUT");
        let read = |name: &str| std::fs::read(format!("{dir}/{name}")).unwrap();
        let video_file = read("v-360-fragmented.mp4");
        let audio_file = read("a-0-fragmented.mp4");
        let video = parse_media(&String::from_utf8(read("v-360.m3u8")).unwrap()).unwrap();
        let audio = parse_media(&String::from_utf8(read("a-0.m3u8")).unwrap()).unwrap();
        let vinit = &video_file[..video.init_len as usize];
        let ainit = &audio_file[..audio.init_len as usize];
        let init = merge_init(vinit, ainit).unwrap();
        let layout = Layout::build(init, &video, &audio, "a-0-fragmented.mp4", [tracks(vinit)[0], tracks(ainit)[0]]);
        let mut bytes = Vec::new();
        for p in &layout.pieces {
            match &p.source {
                Source::Memory(b) => bytes.extend_from_slice(b),
                Source::Video(real) => bytes.extend_from_slice(&video_file[*real as usize..(*real + p.len) as usize]),
                Source::Audio(i) => {
                    let (off, len) = layout.audio[*i];
                    bytes.extend(renumber_audio(audio_file[off as usize..(off + len) as usize].to_vec()).unwrap());
                }
            }
        }
        assert_eq!(bytes.len() as u64, layout.len);
        std::fs::write(out, bytes).unwrap();
    }

    /// A server for named paths: playlists whole, files by `Range`. Its request lines are kept.
    fn serve_paths(paths: Vec<(&'static str, Vec<u8>)>) -> (u16, std::sync::Arc<Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = std::sync::Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming().take(16) {
                let Ok(mut c) = conn else { return };
                let mut req = Vec::new();
                let mut b = [0u8; 1024];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    let Ok(n) = c.read(&mut b) else { return };
                    if n == 0 { return; }
                    req.extend_from_slice(&b[..n]);
                }
                let req = String::from_utf8_lossy(&req).to_string();
                let path = req.split(' ').nth(1).unwrap_or("").to_string();
                let range = req.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("range: bytes=").map(str::to_string));
                seen.lock().unwrap().push(format!("{path} {}", range.clone().unwrap_or_default()));
                let found = paths.iter().find(|(p, _)| *p == path).map(|(_, b)| b.clone());
                let (status, body) = match (found, range.as_deref().and_then(|r| r.split_once('-'))) {
                    (Some(b), Some((from, to))) => {
                        let (from, to): (usize, usize) = (from.parse().unwrap(), to.parse().unwrap());
                        ("206 Partial Content", b[from..=to.min(b.len() - 1)].to_vec())
                    }
                    (Some(b), None) => ("200 OK", b),
                    (None, _) => ("404 Not Found", Vec::new()),
                };
                let _ = c.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
                let _ = c.write_all(&body);
            }
        });
        (port, log)
    }

    /// A split rendition's file of an initialisation segment and fragments that are the fixture's
    /// `sidx` and `moof` with padding standing for the `mdat`, and its single-file playlist.
    fn split_file(name: &str, init: &[u8], moof: &[u8], seconds: &[f64]) -> (Vec<u8>, String) {
        let mut file = init.to_vec();
        let mut playlist = format!("#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:4\n#EXT-X-PLAYLIST-TYPE:VOD\n\
            #EXT-X-MAP:URI=\"{name}\",BYTERANGE=\"{}@0\"\n", init.len());
        for s in seconds {
            let at = file.len();
            file.extend_from_slice(moof);
            file.extend(std::iter::repeat_n(0u8, 500));
            playlist.push_str(&format!("#EXTINF:{s:.6},\n#EXT-X-BYTERANGE:{}@{at}\n{name}\n", file.len() - at));
        }
        playlist.push_str("#EXT-X-ENDLIST\n");
        (file, playlist)
    }

    /// Preparing a split rendition reads its master, both playlists and the start of both files,
    /// and keeps a layout the player finds by the URL it opens (its port spelt out).
    #[test]
    fn preparing_a_split_rendition_lays_it_out_for_the_player() {
        let _serial = nj_base::testlock::serial();
        super::super::set_active_for_test(true);
        forget_all();
        let (video, video_list) = split_file("a1-720-fragmented.mp4", SPLIT_VIDEO_INIT, SPLIT_VIDEO_MOOF, &[4.0, 4.0, 2.0]);
        let (audio, audio_list) = split_file("a1-0-fragmented.mp4", SPLIT_AUDIO_INIT, SPLIT_AUDIO_MOOF, &[4.010667, 3.989333, 2.0]);
        let (port, seen) = serve_paths(vec![
            ("/hls/master.m3u8", SPLIT_MASTER.as_bytes().to_vec()),
            ("/hls/a1-720.m3u8", video_list.into_bytes()),
            ("/hls/a1-0.m3u8", audio_list.into_bytes()),
            ("/hls/a1-720-fragmented.mp4", video.clone()),
            ("/hls/a1-0-fragmented.mp4", audio.clone()),
        ]);
        let base = format!("http://127.0.0.1:{port}/hls");
        let file = format!("{base}/a1-720-fragmented.mp4");
        assert!(prepare(&file, &format!("{base}/master.m3u8"), 720, true), "{:?}", seen.lock().unwrap());
        let layout = layout_for(&file).expect("kept for the player");
        assert!(tail_for(&file).is_none(), "a layout, not a tail");
        assert_eq!(layout.audio_url, format!("{base}/a1-0-fragmented.mp4"));
        let audio_pieces = layout.pieces.iter().filter(|p| matches!(p.source, Source::Audio(_))).count();
        let video_pieces = layout.pieces.iter().filter(|p| matches!(p.source, Source::Video(_))).count();
        assert_eq!((video_pieces, audio_pieces), (3, 3));
        // The audio the player reads is renumbered, its length unchanged, and read as a run: the
        // first fragment asked for brings the ones after it in the same request.
        let before = seen.lock().unwrap().len();
        let ahead = AudioAhead::new(layout.clone());
        for index in 0..3 {
            let piece = ahead.get(index).expect("fetched");
            assert_eq!(piece.len() as u64, layout.audio[index].1);
            assert!(relocatable(&piece));
        }
        let audio_reads: Vec<String> = seen.lock().unwrap()[before..].to_vec();
        let (from, to) = (layout.audio[0].0, layout.audio[2].0 + layout.audio[2].1 - 1);
        assert_eq!(audio_reads, [format!("/hls/a1-0-fragmented.mp4 {from}-{to}")], "one request for the run");
        // A fragment asked for again after a seek back is read again (only two are kept behind).
        assert!(ahead.get(0).is_some());
        // A rendition whose master names no audio is not prepared.
        forget_all();
        assert!(!prepare(&format!("{base}/a1-720-fragmented.mp4"), &format!("{base}/master.m3u8"), 1080, true));
        super::super::set_active_for_test(false);
    }
}

