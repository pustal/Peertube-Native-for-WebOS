//! **Channels followed on this TV**: a visitor's subscriptions.
//!
//! Signed in, subscribing to a channel is the account's subscription on its instance
//! ([`super::account::subscribe`]). A visitor has no account to keep one in, so, as PeerTube for
//! webOS does, the channels a visitor follows are kept here, per instance: their *Subscriptions*
//! library is built on the TV from each followed channel's newest videos ([`feed`]), and the
//! channel's page and *Favourites* show them as subscribed.
//!
//! Each follow keeps the channel object the instance answered (number, name, host, display name,
//! pictures, description), so a followed channel is listed without asking the instance again.
//! The file sits with the sign-in file (`nj_base::paths::peertube_following_candidates`) and goes
//! with *Delete all local data*.
use serde_json::{json, Value};
use std::sync::Mutex;

/// The most channels followed on one instance, as in PeerTube for webOS: the feed asks each of
/// them, so more would make *Subscriptions* slow to load.
pub(crate) const MAX_PER_INSTANCE: usize = 100;
/// Videos asked of each followed channel for the feed.
const FEED_PER_CHANNEL: i64 = 8;
/// Channels asked at once for the feed: a TV on Wi-Fi is not flooded.
const FEED_CONCURRENCY: usize = 4;
/// How long a built feed is reused: going back and forth to Home does not rebuild it.
const FEED_TTL: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// The fields of a channel object a follow keeps.
const KEPT_FIELDS: [&str; 8] = ["id", "name", "host", "displayName", "description", "avatars", "banners", "createdAt"];

/// One followed channel: the instance it was followed on (an [`super::ids::server_number`]), and
/// the channel object.
#[derive(Clone, Debug, PartialEq)]
struct Follow {
    server: u64,
    channel: Value,
}

/// What is followed, read from the file the first time it is needed.
static FOLLOWS: Mutex<Option<Vec<Follow>>> = Mutex::new(None);
/// The feed last built, per instance, and when.
static FEEDS: Mutex<Vec<(u64, std::time::Instant, Vec<Value>)>> = Mutex::new(Vec::new());

fn with<R>(f: impl FnOnce(&mut Vec<Follow>) -> R) -> R {
    let mut guard = FOLLOWS.lock().unwrap_or_else(|e| e.into_inner());
    let follows = guard.get_or_insert_with(|| read(&paths()));
    f(follows)
}

fn number_of(channel: &Value) -> Option<u64> {
    channel["id"].as_u64()
}

/// The channels followed on instance `server`, most recently followed first.
pub(crate) fn channels(server: u64) -> Vec<Value> {
    with(|all| all.iter().filter(|f| f.server == server).map(|f| f.channel.clone()).collect())
}

/// Whether channel `id` is followed on instance `server`.
pub(crate) fn is_followed(server: u64, id: u64) -> bool {
    with(|all| all.iter().any(|f| f.server == server && number_of(&f.channel) == Some(id)))
}

/// Whether anything is followed on instance `server`.
pub(crate) fn any(server: u64) -> bool {
    with(|all| all.iter().any(|f| f.server == server))
}

/// Follow `channel` (a channel object from instance `server`), or stop following channel `id`.
/// `false` when nothing changed: already so, or (following) the instance's limit is reached. The
/// file is written at once; a failure to write is logged, and the follow holds for this run.
pub(crate) fn set(server: u64, id: u64, channel: Option<&Value>) -> bool {
    let changed = with(|all| {
        let at = all.iter().position(|f| f.server == server && number_of(&f.channel) == Some(id));
        match (channel, at) {
            (None, Some(i)) => {
                all.remove(i);
                true
            }
            (Some(c), None) => {
                if all.iter().filter(|f| f.server == server).count() >= MAX_PER_INSTANCE {
                    return false;
                }
                let kept: serde_json::Map<String, Value> = KEPT_FIELDS.iter()
                    .filter_map(|k| c.get(*k).filter(|v| !v.is_null()).map(|v| (k.to_string(), v.clone())))
                    .collect();
                all.insert(0, Follow { server, channel: Value::Object(kept) });
                true
            }
            _ => false,
        }
    });
    if changed {
        FEEDS.lock().unwrap_or_else(|e| e.into_inner()).retain(|(s, _, _)| *s != server);
        let all = with(|all| all.clone());
        if !write(&paths(), &all) {
            nj_base::eventlog::log("peertube: the channels followed could not be kept; they hold until the app closes");
        }
    }
    changed
}

/// Forget every follow, in memory and on disk: *Delete all local data* (which removes the file
/// itself).
pub(crate) fn forget_all() {
    *FOLLOWS.lock().unwrap_or_else(|e| e.into_inner()) = Some(Vec::new());
    FEEDS.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// **The followed channels' newest videos, newest first**: each channel of instance `server`
/// asked for its [`FEED_PER_CHANNEL`] newest by `fetch` (its handle → a `{data: [video]}` page),
/// [`FEED_CONCURRENCY`] at a time, merged and kept for [`FEED_TTL`]. A channel that cannot be read
/// costs only its videos. **Blocking.**
pub(crate) fn feed(server: u64, fetch: &(dyn Fn(&str, i64) -> Option<Value> + Sync)) -> Vec<Value> {
    if let Some((_, _, videos)) = FEEDS.lock().unwrap_or_else(|e| e.into_inner()).iter()
        .find(|(s, at, _)| *s == server && at.elapsed() < FEED_TTL)
    {
        return videos.clone();
    }
    let handles: Vec<String> = channels(server).iter().filter_map(|c| {
        let name = c["name"].as_str()?;
        Some(match c["host"].as_str() {
            Some(host) => format!("{name}@{host}"),
            None => name.to_string(),
        })
    }).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let pages: Mutex<Vec<Value>> = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..FEED_CONCURRENCY.min(handles.len()) {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(handle) = handles.get(i) else { break };
                if let Some(page) = fetch(handle, FEED_PER_CHANNEL) {
                    pages.lock().unwrap_or_else(|e| e.into_inner()).push(page);
                }
            });
        }
    });
    let videos = merge(pages.into_inner().unwrap_or_else(|e| e.into_inner()));
    let mut feeds = FEEDS.lock().unwrap_or_else(|e| e.into_inner());
    feeds.retain(|(s, _, _)| *s != server);
    feeds.push((server, std::time::Instant::now(), videos.clone()));
    videos
}

/// The videos of `pages`, each once (by `uuid`), newest published first.
fn merge(pages: Vec<Value>) -> Vec<Value> {
    let mut seen = std::collections::HashSet::new();
    let mut all: Vec<Value> = pages.into_iter()
        .flat_map(|p| p["data"].as_array().cloned().unwrap_or_default())
        .filter(|v| v["uuid"].as_str().is_some_and(|u| seen.insert(u.to_string())))
        .collect();
    // RFC 3339 times in one zone (PeerTube writes UTC) order as text.
    all.sort_by(|a, b| b["publishedAt"].as_str().unwrap_or("").cmp(a["publishedAt"].as_str().unwrap_or("")));
    all
}

/// Where the follows are kept. None in a test: tests write and read their own files.
fn paths() -> Vec<std::path::PathBuf> {
    if cfg!(test) { Vec::new() } else { nj_base::paths::peertube_following_candidates() }
}

/// The kept form: `{"version": 1, "follows": [[instance, channel], …]}`, the instance numbers as
/// strings (they use all 64 bits).
fn file_of(all: &[Follow]) -> Value {
    json!({ "version": 1, "follows": all.iter().map(|f| json!([f.server.to_string(), f.channel])).collect::<Vec<_>>() })
}

/// Write `all` to the first of `paths` that takes it, removing any copy at a better one.
fn write(paths: &[std::path::PathBuf], all: &[Follow]) -> bool {
    if paths.is_empty() {
        return true;
    }
    let Ok(bytes) = serde_json::to_vec(&file_of(all)) else { return false };
    for (i, p) in paths.iter().enumerate() {
        if crate::catalog::session::write_atomic(p, &bytes).is_ok() {
            for better in &paths[..i] {
                let _ = std::fs::remove_file(better);
            }
            return true;
        }
    }
    false
}

/// The follows kept at the first of `paths` holding a readable file; none when none does.
fn read(paths: &[std::path::PathBuf]) -> Vec<Follow> {
    let Some(file) = paths.iter().find_map(|p| serde_json::from_slice::<Value>(&std::fs::read(p).ok()?).ok()) else {
        return Vec::new();
    };
    file["follows"].as_array().into_iter().flatten().filter_map(|row| {
        let server: u64 = row[0].as_str()?.parse().ok()?;
        let channel = row[1].clone();
        number_of(&channel)?;
        channel["name"].as_str()?;
        Some(Follow { server, channel })
    }).collect()
}

#[cfg(test)]
pub(crate) fn reset_for_test() {
    forget_all();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(id: u64, name: &str) -> Value {
        json!({ "id": id, "name": name, "host": "tube.example", "displayName": name.to_uppercase(),
            "avatars": [{ "path": "/a.png", "width": 120 }], "followersCount": 3, "ownerAccount": { "id": 9 } })
    }

    /// Following keeps the channel per instance, newest first, with only the fields a listing
    /// needs; stopping removes it; doing either twice changes nothing.
    #[test]
    fn follows_are_kept_per_instance() {
        let _serial = nj_base::testlock::serial();
        reset_for_test();
        assert!(set(1, 5, Some(&channel(5, "five"))));
        assert!(set(1, 6, Some(&channel(6, "six"))));
        assert!(set(2, 5, Some(&channel(5, "elsewhere"))));
        assert!(!set(1, 5, Some(&channel(5, "five"))), "already followed");
        assert!(is_followed(1, 5) && is_followed(2, 5) && !is_followed(2, 6));
        let listed = channels(1);
        let listed_names: Vec<&str> = listed.iter().map(|c| c["name"].as_str().unwrap()).collect();
        assert_eq!(listed_names, ["six", "five"]);
        assert!(listed[0].get("followersCount").is_none() && listed[0].get("ownerAccount").is_none());
        assert_eq!(listed[0]["displayName"], "SIX");
        assert!(set(1, 6, None));
        assert!(!set(1, 6, None), "not followed");
        assert!(any(1) && !is_followed(1, 6));
        assert!(set(1, 5, None));
        assert!(!any(1) && any(2));
        reset_for_test();
    }

    /// No more than [`MAX_PER_INSTANCE`] on one instance.
    #[test]
    fn an_instance_takes_a_limited_number_of_follows() {
        let _serial = nj_base::testlock::serial();
        reset_for_test();
        for n in 0..MAX_PER_INSTANCE as u64 {
            assert!(set(3, n, Some(&channel(n, "c"))));
        }
        assert!(!set(3, 999, Some(&channel(999, "c"))));
        assert!(set(4, 999, Some(&channel(999, "c"))), "another instance has its own");
        reset_for_test();
    }

    /// The kept file reads back as written.
    #[test]
    fn the_file_reads_back() {
        let dir = std::env::temp_dir().join(format!("npt-follows-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("peertube-following.json");
        let all = vec![Follow { server: u64::MAX, channel: channel(5, "five") }];
        assert!(write(std::slice::from_ref(&path), &all));
        assert_eq!(read(std::slice::from_ref(&path)), all);
        assert!(read(&[dir.join("missing.json")]).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The feed asks every followed channel, merges their videos newest first, each once, and
    /// skips a channel that cannot be read; it is reused until a follow changes.
    #[test]
    fn the_feed_merges_the_followed_channels_newest_first() {
        let _serial = nj_base::testlock::serial();
        reset_for_test();
        set(7, 1, Some(&channel(1, "one")));
        set(7, 2, Some(&channel(2, "two")));
        set(7, 3, Some(&channel(3, "broken")));
        let asked = Mutex::new(Vec::new());
        let fetch = |handle: &str, count: i64| {
            asked.lock().unwrap().push((handle.to_string(), count));
            match handle {
                "one@tube.example" => Some(json!({ "data": [
                    { "uuid": "a", "publishedAt": "2026-12-01T10:00:00.000Z" },
                    { "uuid": "shared", "publishedAt": "2026-12-03T10:00:00.000Z" } ] })),
                "two@tube.example" => Some(json!({ "data": [
                    { "uuid": "b", "publishedAt": "2026-12-02T10:00:00.000Z" },
                    { "uuid": "shared", "publishedAt": "2026-12-03T10:00:00.000Z" } ] })),
                _ => None,
            }
        };
        let videos = feed(7, &fetch);
        let order: Vec<&str> = videos.iter().map(|v| v["uuid"].as_str().unwrap()).collect();
        assert_eq!(order, ["shared", "b", "a"]);
        assert_eq!(asked.lock().unwrap().len(), 3);
        assert!(asked.lock().unwrap().iter().all(|(_, n)| *n == FEED_PER_CHANNEL));
        feed(7, &fetch);
        assert_eq!(asked.lock().unwrap().len(), 3, "reused");
        set(7, 3, None);
        feed(7, &fetch);
        assert_eq!(asked.lock().unwrap().len(), 5, "a follow changed: built again");
        reset_for_test();
    }
}
