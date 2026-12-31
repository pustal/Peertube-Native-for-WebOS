//! The read window (`ReadWindow`): a PeerTube HLS file's demuxer jumps back and forth inside each
//! fragment, and those jumps must not each cost a connection. Here a local server answering
//! ranges, as an instance does, logs every request.

use super::*;
use std::io::{Read, Write};
use std::sync::Arc;

/// The body: 40 000 bytes that say where they are.
fn body() -> Vec<u8> {
    (0..40_000u32).map(|i| (i % 251) as u8).collect()
}

/// A server for [`body`] that answers ranges and logs each request's range.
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
                let body = body();
                let range = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("range: bytes=").map(str::to_string));
                let (from, to) = range.as_deref().and_then(|r| r.split_once('-')).map_or((0, body.len() - 1), |(a, b)| {
                    (a.parse().unwrap_or(0), b.parse().unwrap_or(body.len() - 1).min(body.len() - 1))
                });
                log.lock().unwrap().push(format!("{from}-{to}"));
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

fn state(port: u16, hs: *mut nj_net::stream::HttpStream, aq: *mut AuQueue, window: bool) -> AvioState {
    AvioState {
        src: Src::Socket {
            hs,
            host: CString::new("127.0.0.1").unwrap(),
            port: port as c_int,
            path: CString::new("/f.mp4").unwrap(),
        },
        aq,
        off: 0,
        size: body().len() as i64,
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
        split: None,
        window: window.then(ReadWindow::default),
    }
}

/// Read `n` bytes at the current offset through `read_cb`.
fn read(op: *mut c_void, n: usize) -> Vec<u8> {
    let mut got = Vec::new();
    let mut buf = vec![0u8; n];
    while got.len() < n {
        let r = read_cb(op, buf.as_mut_ptr(), (n - got.len()) as c_int);
        assert!(r > 0, "read failed: {r}");
        got.extend_from_slice(&buf[..r as usize]);
    }
    got
}

/// The demuxer's pattern inside a fragment: some video, a jump forward to the audio, a jump back
/// to the video, again. With the window, one request serves all of it, every byte right; without
/// it (any other source), each jump is a request, as before.
#[test]
fn jumps_within_a_fragment_cost_no_connection() {
    let _serial = nj_base::testlock::serial();
    let jumps = |window: bool| {
        let (port, seen) = serve();
        let mut hs = nj_net::stream::http_stream_boxed();
        let mut aq = crate::aq::aq_new(1 << 20);
        let mut st = state(port, &mut *hs, &mut *aq, window);
        let op = &mut st as *mut AvioState as *mut c_void;
        let want = body();
        assert_eq!(seek_cb(op, 0, SEEK_SET), 0);
        let check = |at: i64, n: usize| {
            assert_eq!(seek_cb(op, at, SEEK_SET), at);
            assert_eq!(read(op, n), want[at as usize..at as usize + n], "bytes at {at}");
        };
        check(0, 3_000); // video, second one
        check(12_000, 500); // forward to the audio
        check(3_000, 3_000); // back to the video
        check(12_500, 500); // the audio again
        check(6_000, 6_000); // the rest of the video
        check(13_000, 9_000); // straight on into the next fragment
        let requests = seen.lock().unwrap().len();
        requests
    };
    assert_eq!(jumps(true), 1, "one connection for every jump inside the window");
    assert!(jumps(false) >= 5, "without it, a connection per jump");
}

/// A seek far past what was read, or back before the window, reopens at the byte, and the window
/// starts over there; reading on from it is right.
#[test]
fn a_far_seek_reopens_and_the_window_starts_again() {
    let _serial = nj_base::testlock::serial();
    let (port, seen) = serve();
    let mut hs = nj_net::stream::http_stream_boxed();
    let mut aq = crate::aq::aq_new(1 << 20);
    let mut st = state(port, &mut *hs, &mut *aq, true);
    let op = &mut st as *mut AvioState as *mut c_void;
    let want = body();
    assert_eq!(seek_cb(op, 30_000, SEEK_SET), 30_000);
    assert_eq!(read(op, 1_000), want[30_000..31_000]);
    // Back before the window: a reopen.
    assert_eq!(seek_cb(op, 100, SEEK_SET), 100);
    assert_eq!(read(op, 1_000), want[100..1_100]);
    let s = unsafe { &*(op as *mut AvioState) };
    assert_eq!(s.window.as_ref().map(|w| (w.start, w.end())), Some((100, 1_100)), "the window starts at the reopen");
    assert_eq!(seen.lock().unwrap().as_slice(), ["30000-39999", "100-39999"]);
}

/// The window keeps a bounded amount, trimming its oldest bytes.
#[test]
fn the_window_is_bounded() {
    let mut w = ReadWindow::default();
    let chunk = vec![7u8; 1 << 20];
    for i in 0..(WINDOW_KEEP + WINDOW_SLACK) / chunk.len() + 3 {
        w.record((i * chunk.len()) as i64, &chunk);
        assert!(w.buf.len() <= WINDOW_KEEP + WINDOW_SLACK);
    }
    assert_eq!(w.end() - w.start, w.buf.len() as i64);
    assert!(!w.holds(0), "the oldest bytes are gone");
    // A read that does not continue it starts it over.
    w.record(5, &[1, 2, 3]);
    assert_eq!((w.start, w.end()), (5, 8));
}
