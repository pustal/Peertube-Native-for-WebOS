//! **Home's shelves, answered from their last answer while the instance is asked again.**
//!
//! A Home shelf is one `GET /api/v1/videos` (the newest, trending, local or live videos), and
//! some instances take a long while to answer one: makertube.net, measured from the television's
//! network, takes about 5 s for its newest videos and about 15 s for its trending ones. Home lands
//! a source's shelves together, so the slowest list held the whole of Home on *Loading your
//! library…*, every time Home was refreshed.
//!
//! So each shelf's last answer is kept, per instance and per exact request, in memory and in one
//! small file ([`nj_base::paths::peertube_shelves_candidates`]):
//!
//! - **Fresh** (answered less than [`FRESH`] ago): it is the answer; the instance is not asked.
//! - **Kept, but older** (or read back from an earlier run): it is the answer at once, and the
//!   instance is asked again off-thread. When the new answer lands and differs, Home is told to
//!   fetch again ([`take_refreshed`]), and that fetch finds it fresh.
//! - **Never answered**: the instance is asked off-thread and the shelf waits up to
//!   [`FIRST_WAIT`] for it. A list slower than that leaves its shelf out of this landing (the rest
//!   of Home draws), and lands with the refresh its answer asks for.
//!
//! The answer kept is the instance's raw page, not the converted rows: converting a page records
//! the facts the artwork and playback paths need (`super::cache`), and those must be learned again
//! in every run.
use super::api::{self, ApiError};
use super::gateway::Ctx;
use crate::catalog::ServerId;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long an answer stands without asking again.
const FRESH: Duration = Duration::from_secs(120);
/// How long a shelf never answered before waits for its first answer.
const FIRST_WAIT: Duration = Duration::from_secs(4);
/// How often the wait looks for that answer.
const WAIT_STEP: Duration = Duration::from_millis(50);
/// The most answers kept; past it the oldest go.
const LIMIT: usize = 64;
/// How old a kept answer from an earlier run may be and still be drawn while the new one comes.
const KEPT_FOR_SECS: u64 = 7 * 24 * 3600;

/// One kept answer.
struct Kept {
    /// The instance's page, as it answered.
    page: Arc<Value>,
    /// When it answered, in this run; `None` for one read back from an earlier run (never fresh).
    at: Option<Instant>,
    /// When it answered, in seconds since the epoch, for the file.
    saved: u64,
}

/// The kept answers and the requests out now.
#[derive(Default)]
struct Shelves {
    /// By instance number and request.
    kept: HashMap<(u64, String), Kept>,
    /// The requests being asked again now, so a second ask does not send a second request.
    asking: HashSet<(u64, String)>,
    /// Whether the file was read back in this run.
    read: bool,
}

static SHELVES: Mutex<Option<Shelves>> = Mutex::new(None);
/// Set when an answer asked again off-thread differs from the one drawn.
static REFRESHED: AtomicBool = AtomicBool::new(false);

fn with<R>(f: impl FnOnce(&mut Shelves) -> R) -> R {
    let mut guard = SHELVES.lock().unwrap_or_else(|e| e.into_inner());
    let shelves = guard.get_or_insert_with(Shelves::default);
    if !shelves.read {
        shelves.read = true;
        read_into(shelves, &paths());
    }
    f(shelves)
}

/// `GET /api/v1{path}` for a Home shelf, answered as this module's doc says. `params` are the
/// list's; the sensitive-videos choice and whether an account is signed in are part of what is
/// kept apart, since either changes the answer.
pub(super) fn get(ctx: &Ctx<'_>, path: &str, params: Vec<(&'static str, String)>) -> Result<Value, ApiError> {
    // The adapter's tests each stand up their own instance under the same numbers: an answer kept
    // by one would be drawn by the next. They ask the instance directly.
    if cfg!(test) {
        return ctx.get(path, &params);
    }
    let request = format!("{}|{}{}|{}", super::account::signed_in(ctx), path, api::query(&params), api::nsfw());
    let key = (ctx.server, request);
    let (kept, fresh, ask) = with(|s| {
        let kept = s.kept.get(&key);
        let fresh = kept.and_then(|k| k.at).is_some_and(|at| at.elapsed() < FRESH);
        let page = kept.map(|k| Arc::clone(&k.page));
        let ask = !fresh && s.asking.insert(key.clone());
        (page, fresh, ask)
    });
    if fresh {
        return Ok(kept.map(|p| (*p).clone()).unwrap_or(Value::Null));
    }
    if ask {
        let had = kept.clone();
        let (sid, path) = (ctx.client.id(), path.to_string());
        let key2 = key.clone();
        let spawned = nj_base::task::spawn_small("pt-shelf", move || ask_again(sid, &path, &params, key2, had));
        if !spawned {
            with(|s| s.asking.remove(&key));
        }
    }
    if let Some(page) = kept {
        return Ok((*page).clone());
    }
    // Never answered: wait a while for the first answer.
    let until = Instant::now() + FIRST_WAIT;
    loop {
        let (page, out) = with(|s| (s.kept.get(&key).map(|k| Arc::clone(&k.page)), !s.asking.contains(&key)));
        if let Some(page) = page {
            return Ok((*page).clone());
        }
        if out {
            // Asked and not answered: the request failed.
            return Err(ApiError::Transport);
        }
        if Instant::now() >= until {
            nj_base::eventlog::log("peertube: a Home shelf is slow to answer — Home draws without it for now");
            return Err(ApiError::Transport);
        }
        std::thread::sleep(WAIT_STEP);
    }
}

/// Ask the instance again (off-thread), keep the answer and, when one was drawn before and this
/// one differs, tell Home.
fn ask_again(sid: ServerId, path: &str, params: &[(&'static str, String)], key: (u64, String), had: Option<Arc<Value>>) {
    let asked = Instant::now();
    let answer = crate::catalog::client_for(sid).map(|c| api::get(c, path, params));
    if let Some(Err(e)) = &answer {
        nj_base::eventlog::log(&format!("peertube: a Home shelf was not answered ({e:?}); it is asked again when drawn"));
    } else if answer.is_none() {
        nj_base::eventlog::log("peertube: a Home shelf's instance has left; its shelf is not asked again");
    }
    let changed = with(|s| {
        s.asking.remove(&key);
        let Some(Ok(page)) = answer else { return false };
        // A shelf drawn from an older answer that differs, or one Home landed without because its
        // first answer took longer than it waited.
        let changed = match had.as_deref() {
            Some(old) => *old != page,
            None => asked.elapsed() >= FIRST_WAIT,
        };
        s.kept.insert(key, Kept { page: Arc::new(page), at: Some(Instant::now()), saved: now_secs() });
        trim(s);
        changed
    });
    if changed {
        REFRESHED.store(true, Ordering::Relaxed);
    }
    keep();
}

/// Whether a shelf drawn from a kept answer has a newer one, once: Home fetches again when it does.
pub(crate) fn take_refreshed() -> bool {
    REFRESHED.swap(false, Ordering::Relaxed)
}

/// The oldest answers go past [`LIMIT`].
fn trim(s: &mut Shelves) {
    while s.kept.len() > LIMIT {
        let Some(oldest) = s.kept.iter().min_by_key(|(_, k)| k.saved).map(|(key, _)| key.clone()) else { break };
        s.kept.remove(&oldest);
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

// ---- on disk --------------------------------------------------------------------------------------

/// Where the answers are kept. None in a test: tests write and read their own files.
fn paths() -> Vec<std::path::PathBuf> {
    if cfg!(test) { Vec::new() } else { nj_base::paths::peertube_shelves_candidates() }
}

/// The kept form: `{"version": 1, "shelves": [[instance, request, saved, page], …]}`, the instance
/// numbers as strings (they use all 64 bits).
fn file_of(s: &Shelves) -> Value {
    let rows: Vec<Value> = s.kept.iter()
        .map(|((server, request), k)| json!([server.to_string(), request, k.saved, *k.page]))
        .collect();
    json!({ "version": 1, "shelves": rows })
}

/// Write the answers down (off-thread, after an answer), to the first path that takes them,
/// removing any copy at a better one. A failure is logged; the next answer tries again.
fn keep() {
    // One writer at a time, each taking its snapshot inside: two answers landing together must not
    // let the older snapshot be written last.
    static WRITING: Mutex<()> = Mutex::new(());
    let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    write(&paths(), &with(|s| file_of(s)));
}

fn write(paths: &[std::path::PathBuf], file: &Value) -> bool {
    if paths.is_empty() {
        return true;
    }
    let Ok(bytes) = serde_json::to_vec(file) else { return false };
    for (i, p) in paths.iter().enumerate() {
        if crate::catalog::session::write_atomic(p, &bytes).is_ok() {
            for better in &paths[..i] {
                let _ = std::fs::remove_file(better);
            }
            return true;
        }
    }
    nj_base::eventlog::log("peertube: Home's shelves could not be kept; they are asked again after a restart");
    false
}

/// Read back the answers kept at the first of `paths` holding a readable file, those not older
/// than [`KEPT_FOR_SECS`]; never fresh, so each is asked again when drawn.
fn read_into(s: &mut Shelves, paths: &[std::path::PathBuf]) {
    let Some(file) = paths.iter().find_map(|p| serde_json::from_slice::<Value>(&std::fs::read(p).ok()?).ok()) else {
        return;
    };
    let now = now_secs();
    for row in file["shelves"].as_array().into_iter().flatten() {
        let (Some(server), Some(request), Some(saved)) =
            (row[0].as_str().and_then(|v| v.parse::<u64>().ok()), row[1].as_str(), row[2].as_u64()) else { continue };
        if now.saturating_sub(saved) > KEPT_FOR_SECS || !row[3].is_object() {
            continue;
        }
        s.kept.insert((server, request.to_string()), Kept { page: Arc::new(row[3].clone()), at: None, saved });
    }
    trim(s);
}

/// Forget every answer, in memory and on disk: *Delete all local data* (its sweep removes the file).
pub(crate) fn forget_all() {
    let mut guard = SHELVES.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(Shelves { read: true, ..Shelves::default() });
    REFRESHED.store(false, Ordering::Relaxed);
}

#[cfg(test)]
#[path = "shelves_tests.rs"]
mod tests;
