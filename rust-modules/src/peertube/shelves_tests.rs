//! The kept shelves' file and bounds. (The answering itself needs an instance; the replays and
//! the TV test list cover it.)
use super::*;

fn kept(page: Value, saved: u64) -> Kept {
    Kept { page: Arc::new(page), at: Some(Instant::now()), saved }
}

/// Written and read back, every answer returns, never fresh, so each is asked again when drawn.
#[test]
fn answers_are_kept_and_read_back_never_fresh() {
    let dir = tempfile_dir();
    let path = dir.join("peertube-shelves.json");
    let mut s = Shelves::default();
    let page = json!({ "total": 1, "data": [{ "id": 7, "name": "A video" }] });
    s.kept.insert((u64::MAX, "false|/videos?count=16|false".into()), kept(page.clone(), now_secs()));
    assert!(write(&[path.clone()], &file_of(&s)));
    let mut back = Shelves::default();
    read_into(&mut back, &[path]);
    let k = back.kept.get(&(u64::MAX, "false|/videos?count=16|false".to_string())).expect("read back");
    assert_eq!(*k.page, page);
    assert!(k.at.is_none(), "an answer of an earlier run is never fresh");
}

/// An answer kept longer ago than a week, or a row that is not one, is not read back.
#[test]
fn old_or_broken_answers_are_not_read_back() {
    let dir = tempfile_dir();
    let path = dir.join("peertube-shelves.json");
    let file = json!({ "version": 1, "shelves": [
        ["1", "old", now_secs() - KEPT_FOR_SECS - 10, { "data": [] }],
        ["1", "broken", now_secs(), "not a page"],
        ["not a number", "x", now_secs(), { "data": [] }],
        ["1", "good", now_secs(), { "data": [] }],
    ]});
    std::fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();
    let mut s = Shelves::default();
    read_into(&mut s, &[path]);
    let keys: Vec<&str> = s.kept.keys().map(|(_, r)| r.as_str()).collect();
    assert_eq!(keys, ["good"]);
}

/// Past the limit, the oldest answers go.
#[test]
fn the_oldest_answers_go_past_the_limit() {
    let mut s = Shelves::default();
    for i in 0..(LIMIT as u64 + 5) {
        s.kept.insert((1, format!("r{i}")), kept(json!({}), 1000 + i));
    }
    trim(&mut s);
    assert_eq!(s.kept.len(), LIMIT);
    assert!(!s.kept.contains_key(&(1, "r0".to_string())));
    assert!(s.kept.contains_key(&(1, format!("r{}", LIMIT as u64 + 4))));
}

/// A fresh directory for one test's file.
fn tempfile_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("pt-shelves-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::create_dir_all(&dir);
    dir
}
