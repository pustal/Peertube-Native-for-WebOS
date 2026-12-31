//! The virtual tail (`VirtualTail`): bytes served after a file's real body, which is how a
//! PeerTube HLS file's fragment index (`peertube::hls`) reaches the MP4 demuxer. None of these
//! touch a network: the source is `Src::Idle`, so any read or seek that reached it would fail.

use super::*;

/// A real body of `size` bytes followed by `tail`, positioned at `off`.
fn tailed(aq: *mut AuQueue, size: i64, tail: &[u8], off: i64) -> AvioState {
    AvioState {
        src: Src::Idle,
        aq,
        off,
        size,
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
        tail: Some(VirtualTail { bytes: tail.to_vec(), away: false }),
        split: None,
            window: None,
    }
}

#[test]
fn the_demuxer_is_told_the_body_and_the_tail_and_reads_the_tail_from_memory() {
    let mut aq = crate::aq::aq_new(1 << 16);
    let mut st = tailed(&mut *aq, 100, b"0123456789", 0);
    let op = &mut st as *mut AvioState as *mut c_void;
    assert_eq!(seek_cb(op, 0, AVSEEK_SIZE), 110);
    // The mov demuxer's first look: the last 16 bytes' worth, here the last 4, from the end.
    assert_eq!(seek_cb(op, -4, SEEK_END), 106, "a seek into the tail needs no network");
    assert!(st.source_away());
    let mut buf = [0u8; 16];
    let n = read_cb(op, buf.as_mut_ptr(), buf.len() as c_int);
    assert_eq!(&buf[..n as usize], b"6789");
    assert_eq!(read_cb(op, buf.as_mut_ptr(), buf.len() as c_int), AVERROR_EOF, "the tail is the file's end");
    drop(st);
    crate::aq::aq_destroy(&mut *aq);
}

#[test]
fn a_read_from_the_network_stops_where_the_real_body_does() {
    let mut aq = crate::aq::aq_new(1 << 16);
    let st = tailed(&mut *aq, 100, b"0123456789", 95);
    assert_eq!(st.network_read_len(64), 5, "the tail's bytes are not on the wire");
    let untailed = AvioState { tail: None, ..tailed(&mut *aq, 100, b"", 95) };
    assert_eq!(untailed.network_read_len(64), 64);
    assert_eq!(untailed.demuxer_size(), 100);
    drop(st);
    drop(untailed);
    crate::aq::aq_destroy(&mut *aq);
}

#[test]
fn an_unsized_body_has_no_tail_to_seek_into() {
    let mut aq = crate::aq::aq_new(1 << 16);
    let st = tailed(&mut *aq, -1, b"0123456789", 0);
    assert_eq!(st.demuxer_size(), -1, "with no known end, the tail has nowhere to go");
    drop(st);
    crate::aq::aq_destroy(&mut *aq);
}
