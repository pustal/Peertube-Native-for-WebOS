//! Playback reports (`/Sessions/Playing`, `…/Progress`, `…/Stopped`) → the resume point, the
//! watched mark and the instance's view count.
//!
//! **Without an account there is nowhere on the instance to keep a resume point**, so it is kept
//! here, in memory, for as long as the app runs ([`progress`]): a video stopped part-way carries on
//! from there when it is opened again, and *Continue watching* lists it. Keeping it on the
//! instance (PeerTube's own watch history, `PUT /videos/{id}/watching`) comes with signing in.
//!
//! The rules follow the other clients in this family:
//!
//! * Nothing is kept until 5 seconds have been watched.
//! * The resume point follows every report after that (memory is cheap, unlike a server write).
//! * Stopping within the last 30 seconds clears the resume point and marks the video watched.
//!
//! The instance is told a video is being watched the way PeerTube's own player does it,
//! `POST /videos/{id}/views` with the position, once 5 seconds are in and then at most every 30
//! seconds: that is what counts a view (once per viewer and video) and keeps the live viewer
//! count. A report that cannot be sent is logged and does not touch playback.
//!
//! "Watched" is time actually spent playing, measured between reports from the position the
//! player reports; a seek is not watching.
use super::api;
use crate::catalog::Client;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Watched seconds before anything is kept or reported.
const MIN_WATCHED_S: f64 = 5.0;
/// How often the instance is told the video is still being watched.
const VIEW_EVERY: Duration = Duration::from_secs(30);
/// Stopping this close to the end finishes the video.
const END_ZONE_S: f64 = 30.0;
/// A position step larger than the time since the last report by more than this is a seek.
const SEEK_SLACK_S: f64 = 5.0;

/// Which report arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Report {
    Start,
    Progress,
    Stop,
}

// ---- the viewer's progress, kept for this run ---------------------------------------------

/// Where the viewer is in one video.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Progress {
    /// The resume point in seconds; 0 for none.
    pub(crate) position: f64,
    /// Finished (or marked watched) during this run.
    pub(crate) played: bool,
    /// When the progress last changed, for *Continue watching*'s order (most recent first).
    pub(crate) at: Option<Instant>,
}

fn progress_table() -> &'static Mutex<HashMap<(u64, u64), Progress>> {
    static T: OnceLock<Mutex<HashMap<(u64, u64), Progress>>> = OnceLock::new();
    T.get_or_init(Default::default)
}

/// The viewer's progress in video `video` of instance `server` (default: none).
pub(crate) fn progress(server: u64, video: u64) -> Progress {
    progress_table().lock().map(|t| t.get(&(server, video)).copied().unwrap_or_default()).unwrap_or_default()
}

/// Change video `video`'s progress on instance `server`.
fn update(server: u64, video: u64, f: impl FnOnce(&mut Progress)) {
    if let Ok(mut t) = progress_table().lock() {
        let p = t.entry((server, video)).or_default();
        f(p);
        p.at = Some(Instant::now());
    }
}

/// Start video `video`'s progress from the account's watch history (`at` seconds into a video of
/// `duration`), unless this run already has progress of its own for it, which is newer. A point
/// within the last 30 seconds is a finished video.
pub(crate) fn seed(server: u64, video: u64, at: f64, duration: f64) {
    let Ok(mut t) = progress_table().lock() else { return };
    if t.contains_key(&(server, video)) || at <= 0.0 {
        return;
    }
    let finished = duration > 0.0 && at >= duration - END_ZONE_S;
    // No `at`: a history entry is older than anything watched in this run, and sorts after it.
    t.insert((server, video), Progress { position: if finished { 0.0 } else { at }, played: finished, at: None });
}

/// Mark a video watched (finished, no resume point) or unwatched (no mark, no resume point).
pub(crate) fn set_played(server: u64, video: u64, played: bool) {
    update(server, video, |p| {
        p.played = played;
        p.position = 0.0;
    });
}

/// The videos with a resume point watched in this run on instance `server`, the most recently
/// watched first (a resume point only learned from the account's history is the history's to list).
#[cfg(test)]
pub(crate) fn resumable(server: u64, limit: usize) -> Vec<u64> {
    resumable_at(server, limit).into_iter().map(|(_, v)| v).collect()
}

/// [`resumable`], each with when its progress last changed (to merge two keys' lists in order).
pub(crate) fn resumable_at(server: u64, limit: usize) -> Vec<(Instant, u64)> {
    let Ok(t) = progress_table().lock() else { return Vec::new() };
    let mut list: Vec<(Instant, u64)> = t.iter()
        .filter(|((s, _), p)| *s == server && p.position > 0.0)
        .filter_map(|((_, v), p)| Some((p.at?, *v)))
        .collect();
    list.sort_by(|a, b| b.0.cmp(&a.0));
    list.truncate(limit);
    list
}

// ---- one viewing --------------------------------------------------------------------------

/// One playback in progress, keyed by its `PlaySessionId`.
#[derive(Debug)]
struct Viewing {
    /// The video's length in seconds (0 when the report did not say).
    duration: f64,
    position: f64,
    paused: bool,
    at: Instant,
    /// Seconds watched in this viewing.
    watched: f64,
    /// When the instance was last told the video is being watched.
    viewed_at: Option<Instant>,
}

/// What a report calls for: pure, so the rules above are testable without an instance.
#[derive(Debug, Default, PartialEq)]
struct Writes {
    /// Keep this resume point (seconds).
    keep: Option<f64>,
    /// The video was finished: clear the resume point, mark it watched.
    finished: bool,
    /// Tell the instance the video is being watched, at this position (seconds).
    view: Option<f64>,
}

impl Viewing {
    /// Take a report: the player's position and pause state at `now`.
    fn report(&mut self, kind: Report, position: f64, paused: bool, now: Instant) -> Writes {
        let elapsed = now.saturating_duration_since(self.at).as_secs_f64();
        let step = position - self.position;
        // Only time spent playing counts, and a jump bigger than the time that passed is a seek.
        if !self.paused && step > 0.0 && step <= elapsed + SEEK_SLACK_S {
            self.watched += step;
        }
        self.position = position;
        self.paused = paused;
        self.at = now;

        let mut w = Writes::default();
        if self.watched < MIN_WATCHED_S {
            return w;
        }
        let near_end = self.duration > 0.0 && position >= self.duration - END_ZONE_S;
        if kind == Report::Stop && near_end {
            w.finished = true;
        } else {
            w.keep = Some(position);
        }
        let due = self.viewed_at.is_none_or(|t| now.saturating_duration_since(t) >= VIEW_EVERY);
        if kind != Report::Stop && due {
            w.view = Some(position);
            self.viewed_at = Some(now);
        }
        w
    }
}

fn viewings() -> &'static Mutex<HashMap<String, Viewing>> {
    static T: OnceLock<Mutex<HashMap<String, Viewing>>> = OnceLock::new();
    T.get_or_init(Default::default)
}

/// Take one playback report (the JSON body the player sends) and do what it calls for. Answers
/// whether the report was taken.
///
/// A video on another instance ([`super::remote`]) is filed under its own key, and its view is
/// reported to its own instance.
pub(crate) fn report(client: &Client, server: u64, kind: Report, body: &Value) -> bool {
    let Some((server, video)) = body["ItemId"].as_str().and_then(|g| super::remote::key_of(g, server)) else { return false };
    let session = body["PlaySessionId"].as_str().filter(|s| !s.is_empty()).map(str::to_string)
        .unwrap_or_else(|| format!("video-{video}"));
    let position = super::convert::seconds(body["PositionTicks"].as_i64().unwrap_or(0));
    let paused = body["IsPaused"].as_bool().unwrap_or(false);
    let now = Instant::now();
    let writes = {
        let Ok(mut t) = viewings().lock() else { return false };
        let v = t.entry(session.clone()).or_insert_with(|| Viewing {
            duration: super::convert::seconds(body["RunTimeTicks"].as_i64().unwrap_or(0))
                .max(super::cache::duration(server, video).unwrap_or(0.0)),
            position, paused, at: now, watched: 0.0, viewed_at: None,
        });
        let w = v.report(kind, position, paused, now);
        if kind == Report::Stop {
            t.remove(&session);
        }
        w
    };
    apply(client, server, video, &writes);
    true
}

/// The writes a report called for.
fn apply(client: &Client, server: u64, video: u64, w: &Writes) {
    if let Some(position) = w.keep {
        update(server, video, |p| p.position = position);
    }
    if w.finished {
        update(server, video, |p| {
            p.position = 0.0;
            p.played = true;
        });
    }
    if let Some(position) = w.view.filter(|_| server == super::remote::SERVER) {
        super::remote::report_view(client, video, position);
        return;
    }
    if let Some(position) = w.view {
        let body = json!({ "currentTime": position.max(0.0).floor() as i64 });
        if let Err(e) = api::post(client, &format!("/videos/{video}/views"), &body) {
            nj_base::eventlog::log(&format!("peertube: could not report watching video {video}: {e:?}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn viewing(duration: f64, t0: Instant) -> Viewing {
        Viewing { duration, position: 0.0, paused: false, at: t0, watched: 0.0, viewed_at: None }
    }

    #[test]
    fn nothing_is_kept_before_five_seconds_are_watched() {
        let t0 = Instant::now();
        let mut v = viewing(600.0, t0);
        assert_eq!(v.report(Report::Progress, 4.0, false, t0 + Duration::from_secs(4)), Writes::default());
        assert_eq!(v.report(Report::Stop, 4.5, false, t0 + Duration::from_millis(4500)), Writes::default());
    }

    #[test]
    fn the_view_is_reported_once_in_and_then_every_thirty_seconds() {
        let t0 = Instant::now();
        let mut v = viewing(600.0, t0);
        let w = v.report(Report::Progress, 10.0, false, t0 + Duration::from_secs(10));
        assert_eq!((w.keep, w.view), (Some(10.0), Some(10.0)));
        let w = v.report(Report::Progress, 20.0, false, t0 + Duration::from_secs(20));
        assert_eq!((w.keep, w.view), (Some(20.0), None), "the resume point follows, the view waits");
        let w = v.report(Report::Progress, 41.0, false, t0 + Duration::from_secs(41));
        assert_eq!(w.view, Some(41.0));
    }

    #[test]
    fn a_seek_is_not_watching() {
        let t0 = Instant::now();
        let mut v = viewing(600.0, t0);
        v.report(Report::Progress, 3.0, false, t0 + Duration::from_secs(3));
        let w = v.report(Report::Progress, 300.0, false, t0 + Duration::from_secs(4));
        assert_eq!(w, Writes::default(), "three seconds watched, then a jump: still under five");
    }

    #[test]
    fn stopping_near_the_end_finishes_the_video() {
        let t0 = Instant::now();
        let mut v = viewing(100.0, t0);
        v.report(Report::Progress, 80.0, false, t0 + Duration::from_secs(80));
        let w = v.report(Report::Stop, 90.0, false, t0 + Duration::from_secs(90));
        assert!(w.finished && w.keep.is_none() && w.view.is_none(), "{w:?}");
    }

    #[test]
    fn the_history_seeds_progress_but_never_overrides_this_runs_own() {
        let _serial = nj_base::testlock::serial();
        seed(903, 1, 120.0, 600.0);
        assert_eq!(progress(903, 1).position, 120.0);
        seed(903, 2, 590.0, 600.0);
        assert!(progress(903, 2).played && progress(903, 2).position == 0.0, "a point at the very end is a finished video");
        update(903, 3, |p| p.position = 50.0);
        seed(903, 3, 400.0, 600.0);
        assert_eq!(progress(903, 3).position, 50.0, "this run's progress is newer than the history");
        assert!(resumable(903, 10) == [3], "only what this run watched is listed from memory");
    }

    #[test]
    fn resumable_videos_are_listed_most_recent_first_per_instance() {
        let _serial = nj_base::testlock::serial();
        update(901, 1, |p| p.position = 10.0);
        std::thread::sleep(Duration::from_millis(2));
        update(901, 2, |p| p.position = 20.0);
        update(902, 3, |p| p.position = 30.0);
        update(901, 4, |p| p.position = 0.0);
        assert_eq!(resumable(901, 10), [2, 1]);
        set_played(901, 2, true);
        assert_eq!(resumable(901, 10), [1], "a finished video leaves the list");
        assert!(progress(901, 2).played);
    }
}
