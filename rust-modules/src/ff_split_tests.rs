//! The split-audio virtual file (`SplitRead`): the demuxer reads a `peertube::hls::Layout` through
//! `split_read_cb` and `split_seek_cb`, whose video pieces come from the body (here a local server
//! answering ranges, as an instance does) at their own offsets, and whose audio pieces are fetched
//! by range from the audio file and renumbered.

use super::*;
use crate::peertube::hls::{Layout, Piece, Source};
use std::io::{Read, Write};
use std::sync::Arc;

/// The video body: bytes that say where they are.
fn video_body() -> Vec<u8> {
    (0..20_000u32).map(|i| (i % 251) as u8).collect()
}

/// The audio file: a 100-byte header, then three copies of a real fragment's `sidx` and `moof`.
fn audio_file() -> Vec<u8> {
    let mut f = vec![0xAA; 100];
    for _ in 0..3 {
        f.extend_from_slice(crate::peertube::hls::AUDIO_FRAGMENT_FOR_TEST);
    }
    f
}

/// A server answering `GET` with `Range: bytes=a-b` (or the whole body) for `/v.mp4` and `/a.mp4`,
/// for as many connections as come. Its request lines, with their ranges, are kept.
fn serve() -> (u16, Arc<std::sync::Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut c) = conn else { return };
            let log = log.clone();
            std::thread::spawn(move || {
                let mut req = Vec::new();
                let mut b = [0u8; 2048];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match c.read(&mut b) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => req.extend_from_slice(&b[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&req).to_string();
                let path = head.split(' ').nth(1).unwrap_or("").split('?').next().unwrap_or("").to_string();
                let body = match path.as_str() {
                    "/v.mp4" => video_body(),
                    "/a.mp4" => audio_file(),
                    _ => Vec::new(),
                };
                let range = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("range: bytes=").map(str::to_string));
                let (from, to) = range.as_deref().and_then(|r| r.split_once('-')).map_or((0, body.len() - 1), |(a, b)| {
                    (a.parse().unwrap_or(0), b.parse().unwrap_or(body.len() - 1).min(body.len() - 1))
                });
                log.lock().unwrap().push(format!("{path} {from}-{to}"));
                let part = &body[from..=to];
                let status = if range.is_some() { "206 Partial Content" } else { "200 OK" };
                let _ = c.write_all(format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{to}/{}\r\nConnection: close\r\n\r\n",
                    part.len(), body.len()
                ).as_bytes());
                let _ = c.write_all(part);
            });
        }
    });
    (port, seen)
}

/// The layout: a 64-byte header, video pieces of 5000 bytes at their own offsets with an audio
/// fragment after each of the first three, and a 32-byte index.
fn layout(port: u16) -> Layout {
    let fragment = crate::peertube::hls::AUDIO_FRAGMENT_FOR_TEST.len() as u64;
    let mut pieces = vec![Piece { start: 0, len: 64, source: Source::Memory(vec![b'H'; 64].into()) }];
    let mut at = 64;
    for i in 0..4u64 {
        pieces.push(Piece { start: at, len: 5000, source: Source::Video(i * 5000) });
        at += 5000;
        if i < 3 {
            pieces.push(Piece { start: at, len: fragment, source: Source::Audio(i as usize) });
            at += fragment;
        }
    }
    pieces.push(Piece { start: at, len: 32, source: Source::Memory(vec![b'M'; 32].into()) });
    at += 32;
    Layout {
        pieces,
        len: at,
        audio_url: format!("http://127.0.0.1:{port}/a.mp4"),
        audio: (0..3).map(|i| (100 + i * fragment, fragment)).collect(),
    }
}

/// What the virtual file must read as, piece by piece.
fn expected(layout: &Layout) -> Vec<u8> {
    let video = video_body();
    let mut out = Vec::new();
    for p in &layout.pieces {
        match &p.source {
            Source::Memory(b) => out.extend_from_slice(b),
            Source::Video(real) => out.extend_from_slice(&video[*real as usize..(*real + p.len) as usize]),
            Source::Audio(_) => out.extend(crate::peertube::hls::renumber_audio(crate::peertube::hls::AUDIO_FRAGMENT_FOR_TEST.to_vec()).unwrap()),
        }
    }
    out
}

/// Read the virtual file to its end through `split_read_cb`, in reads of `chunk`.
fn read_all(op: *mut c_void, chunk: usize) -> (Vec<u8>, c_int) {
    let mut got = Vec::new();
    let mut buf = vec![0u8; chunk];
    loop {
        let r = split_read_cb(op, buf.as_mut_ptr(), buf.len() as c_int);
        if r <= 0 {
            return (got, r);
        }
        got.extend_from_slice(&buf[..r as usize]);
    }
}

#[test]
fn a_split_rendition_reads_as_one_file_and_jumps_within_it() {
    let _serial = nj_base::testlock::serial();
    crate::peertube::set_active_for_test(true);
    let (port, seen) = serve();
    let layout = Arc::new(layout(port));
    let want = expected(&layout);
    let mut hs = nj_net::stream::http_stream_boxed();
    let mut aq = crate::aq::aq_new(1 << 20);
    let mut state = AvioState {
        src: Src::Socket {
            hs: &mut *hs,
            host: CString::new("127.0.0.1").unwrap(),
            port: port as c_int,
            path: CString::new("/v.mp4").unwrap(),
        },
        aq: &mut *aq,
        off: 0,
        size: video_body().len() as i64,
        io_failed: false,
        body_active_us: 0,
        body_bytes: 0,
        first_byte_at: None,
        reserve_deadline: ReserveDeadlineState::new(None, false),
        transport_watchdog: None,
        acquisition: None,
        bounce: Vec::new(),
        bounce_pos: 0,
        heal: HealBudget::default(),
        tail: None,
        split: Some(SplitRead { ahead: crate::peertube::hls::AudioAhead::new(layout.clone()), layout: layout.clone(), voff: 0, audio: None }),
        window: None,
    };
    let op = &mut state as *mut AvioState as *mut c_void;
    assert_eq!(seek_cb(op, 0, SEEK_SET), 0, "the body's first open");
    assert_eq!(split_seek_cb(op, 0, AVSEEK_SIZE), layout.len as i64, "the virtual file's size");

    // Straight through: every byte where the layout puts it.
    let (got, end) = read_all(op, 4096);
    assert_eq!(end, AVERROR_EOF);
    assert_eq!(got.len(), want.len());
    assert!(got == want, "the virtual file reads as laid out");
    let opened: Vec<String> = seen.lock().unwrap().iter().filter(|l| l.starts_with("/v.mp4")).cloned().collect();
    assert_eq!(opened, ["/v.mp4 0-19999"], "played through, the body is read straight on: {opened:?}");
    // …and the audio in one request for its run of fragments, not one per fragment.
    let audio: Vec<String> = seen.lock().unwrap().iter().filter(|l| l.starts_with("/a.mp4")).cloned().collect();
    let (first, last) = (layout.audio[0], *layout.audio.last().unwrap());
    assert_eq!(audio, [format!("/a.mp4 {}-{}", first.0, last.0 + last.1 - 1)], "{audio:?}");

    // The demuxer's first look, at the index at the very end: no network.
    let before = seen.lock().unwrap().len();
    assert_eq!(split_seek_cb(op, -16, SEEK_END), layout.len as i64 - 16);
    let (tail, _) = read_all(op, 64);
    assert_eq!(tail, vec![b'M'; 16]);
    assert_eq!(seen.lock().unwrap().len(), before, "the index is in memory");

    // A jump into the third video piece reopens the body there, and reads on from it.
    let third = layout.pieces.iter().find(|p| p.source == Source::Video(10_000)).unwrap().start;
    assert_eq!(split_seek_cb(op, (third + 10) as i64, SEEK_SET), (third + 10) as i64);
    let (rest, _) = read_all(op, 1000);
    assert!(rest == want[(third + 10) as usize..], "from the jump to the end");
    assert!(seen.lock().unwrap().iter().any(|l| l == "/v.mp4 10010-19999"), "{:?}", seen.lock().unwrap());

    // A jump back into an audio fragment still kept reads it from memory.
    let before = seen.lock().unwrap().len();
    let second_audio = layout.pieces.iter().find(|p| p.source == Source::Audio(1)).unwrap().clone();
    split_seek_cb(op, second_audio.start as i64, SEEK_SET);
    let mut buf = vec![0u8; second_audio.len as usize];
    assert_eq!(split_read_cb(op, buf.as_mut_ptr(), buf.len() as c_int), second_audio.len as c_int, "one read stays in its piece");
    assert!(buf == want[second_audio.start as usize..(second_audio.start + second_audio.len) as usize]);
    assert_eq!(seen.lock().unwrap().len(), before, "kept, so no request");

    nj_net::stream::http_close(&mut *hs);
    crate::aq::aq_destroy(&mut *aq);
    crate::peertube::set_active_for_test(false);
}
