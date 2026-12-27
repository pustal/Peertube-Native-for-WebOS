//! **A video's comments**, read with its page and shown by the video page's Comments column and
//! sheet (`screens::detail::about`, `screens::comments_panel`).
//!
//! The newest [`PAGE`] comment threads are read when the video page asks for the video
//! (`GET /api/v1/videos/{id}/comment-threads`, from the video's own instance for one found with
//! Sepia Search), on the request thread that asked, and kept here per video. The screens read
//! them back without touching the network ([`for_item`]). They are read-only: a television is a
//! poor place to write, and replies are counted, not opened.
//!
//! PeerTube sends a comment's text as HTML (a paragraph per paragraph, links, mentions); it is
//! shown as plain text ([`plain_text`]).
use super::convert::{number, text};
use super::ids;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;

/// How many threads are read: the newest first. One sheet of reading on a television; the rest is
/// on the instance.
pub(crate) const PAGE: i64 = 30;

/// How many videos' comments are kept before the oldest are forgotten.
const KEPT: usize = 64;

/// One comment, as the screens show it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Comment {
    /// Who wrote it: their display name, else their handle.
    pub(crate) author: String,
    /// When, as PeerTube sent it (ISO 8601).
    pub(crate) created: String,
    /// What it says, as plain text, paragraphs separated by a blank line.
    pub(crate) text: String,
    /// How many replies it has (not shown, only counted).
    pub(crate) replies: i64,
}

/// A video's comments, as far as they were read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Comments {
    /// Comments are open on the video. Closed, the column says so and there is nothing to open.
    pub(crate) enabled: bool,
    /// How many threads the video has in all (not only those read).
    pub(crate) total: i64,
    /// The newest threads, newest first; deleted ones left out.
    pub(crate) list: Vec<Comment>,
}

static KEPT_COMMENTS: Mutex<Option<HashMap<(u64, u64), Comments>>> = Mutex::new(None);

/// Keep video `video`'s comments under key `server` (an instance's number, or the remote key).
pub(crate) fn put(server: u64, video: u64, comments: Comments) {
    let mut guard = KEPT_COMMENTS.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(HashMap::new);
    if map.len() >= KEPT && !map.contains_key(&(server, video)) {
        map.clear();
    }
    map.insert((server, video), comments);
}

/// The comments of video `video` under key `server`, when its page has read them.
pub(crate) fn get(server: u64, video: u64) -> Option<Comments> {
    KEPT_COMMENTS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&(server, video)).cloned()
}

/// The comments of the item the video page shows (`rk`, its item id), for the screens: read from
/// what its page fetched, on the instance signed in to now. `None` with PeerTube off, for an item
/// that is not a video, and before its page has read them.
pub(crate) fn for_item(rk: &str) -> Option<Comments> {
    if !super::active() {
        return None;
    }
    let roster = crate::jf::store::roster();
    let origin = roster.current()?.origin()?;
    let guid = ids::of_key(rk)?;
    let (server, video) = super::remote::key_of(&guid, ids::server_number(&origin.server_url()))?;
    get(server, video)
}

/// A page of comment threads (`{"total", "data": [...]}`) as [`Comments`]; `enabled` is the
/// video's own policy ([`enabled`]).
pub(crate) fn parse(page: &Value, enabled: bool) -> Comments {
    let list = page["data"].as_array().into_iter().flatten()
        .filter(|c| c["isDeleted"].as_bool() != Some(true) && c["deletedAt"].is_null())
        .filter_map(|c| {
            let said = plain_text(text(c, "text")?);
            if said.is_empty() {
                return None;
            }
            let account = &c["account"];
            let author = text(account, "displayName").filter(|n| !n.trim().is_empty()).or_else(|| text(account, "name")).unwrap_or("").to_string();
            Some(Comment {
                author,
                created: text(c, "createdAt").unwrap_or("").to_string(),
                text: said,
                replies: number(c, "totalReplies").unwrap_or(0.0) as i64,
            })
        })
        .collect();
    Comments { enabled, total: number(page, "total").unwrap_or(0.0) as i64, list }
}

/// Whether video `details` takes comments: `commentsPolicy` (PeerTube 6.2 and later: 1 enabled,
/// 2 disabled, 3 enabled with approval), else the older `commentsEnabled`.
pub(crate) fn enabled(details: &Value) -> bool {
    match details["commentsPolicy"]["id"].as_i64() {
        Some(policy) => policy != 2,
        None => details["commentsEnabled"].as_bool() != Some(false),
    }
}

/// A comment's HTML as plain text: a paragraph or line break becomes a line break (a blank line
/// between paragraphs), tags are dropped, the five entities PeerTube's sanitiser writes and
/// numeric ones are decoded, and runs of blank lines are folded.
pub(crate) fn plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let Some(gt) = rest[lt..].find('>') else {
            rest = &rest[lt..];
            break;
        };
        let tag = rest[lt + 1..lt + gt].trim().to_ascii_lowercase();
        let name = tag.trim_start_matches('/').split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("");
        match (name, tag.starts_with('/')) {
            ("br", _) => out.push('\n'),
            ("p", true) => out.push_str("\n\n"),
            _ => {}
        }
        rest = &rest[lt + gt + 1..];
    }
    out.push_str(rest);
    let decoded = decode_entities(&out);
    let lines: Vec<&str> = decoded.lines().map(str::trim_end).collect();
    let mut folded = String::new();
    let mut blank = 0;
    for line in lines {
        if line.trim().is_empty() {
            blank += 1;
            continue;
        }
        if !folded.is_empty() {
            folded.push_str(if blank > 0 { "\n\n" } else { "\n" });
        }
        blank = 0;
        folded.push_str(line.trim_start());
    }
    folded
}

/// `&amp;`, `&lt;`, `&gt;`, `&quot;`, `&#39;`, `&nbsp;` and numeric references, decoded; anything
/// else left as written.
fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let tail = &rest[amp..];
        let Some(semi) = tail[..tail.len().min(12)].find(';') else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &tail[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn html_becomes_plain_paragraphs() {
        assert_eq!(plain_text("<p>Great video!</p><p>Second &amp; last <a href=\"x\">link</a></p>"), "Great video!\n\nSecond & last link");
        assert_eq!(plain_text("one<br>two<br/>three"), "one\ntwo\nthree");
        assert_eq!(plain_text("<p>&lt;3 &#39;quoted&#39; &#x263A; caf&eacute;</p>"), "<3 'quoted' \u{263a} caf&eacute;");
        assert_eq!(plain_text("<p>a</p>\n\n\n<p>b</p>"), "a\n\nb", "blank runs fold");
        assert_eq!(plain_text("plain text, no tags"), "plain text, no tags");
        assert_eq!(plain_text("unterminated <b"), "unterminated <b");
        assert_eq!(plain_text("<p>   </p>"), "");
    }

    #[test]
    fn a_page_of_threads_keeps_the_readable_newest() {
        let page = json!({ "total": 42, "data": [
            { "id": 1, "text": "<p>First!</p>", "createdAt": "2026-12-01T10:00:00.000Z", "totalReplies": 3,
              "account": { "name": "ana", "displayName": "Ana", "host": "videos.example.org" } },
            { "id": 2, "text": "", "isDeleted": true, "deletedAt": "2026-12-02T00:00:00.000Z", "account": {} },
            { "id": 3, "text": "<p>No display name</p>", "account": { "name": "bob", "displayName": " " } },
        ] });
        let c = parse(&page, true);
        assert_eq!(c.total, 42);
        assert_eq!(c.list.len(), 2, "a deleted comment is left out");
        assert_eq!((c.list[0].author.as_str(), c.list[0].text.as_str(), c.list[0].replies), ("Ana", "First!", 3));
        assert_eq!(c.list[1].author, "bob", "the handle when there is no display name");
    }

    #[test]
    fn a_videos_policy_says_whether_it_takes_comments() {
        assert!(enabled(&json!({})), "older instances say nothing: open");
        assert!(!enabled(&json!({ "commentsEnabled": false })));
        assert!(!enabled(&json!({ "commentsPolicy": { "id": 2 } })));
        assert!(enabled(&json!({ "commentsPolicy": { "id": 3 }, "commentsEnabled": false })), "the newer field wins");
    }

    #[test]
    fn kept_comments_are_found_per_video() {
        let _serial = nj_base::testlock::serial();
        put(901, 7, Comments { enabled: true, total: 1, list: vec![Comment { author: "a".into(), ..Default::default() }] });
        assert_eq!(get(901, 7).map(|c| c.total), Some(1));
        assert_eq!(get(902, 7), None, "another instance's video of that number");
    }
}
