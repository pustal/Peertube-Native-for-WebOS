//! **Editing the account's playlists**: the Jellyfin playlist calls Native Jelly's playlist
//! editor and *Add to playlist* picker make (`jf::playlists`), answered with PeerTube's own.
//!
//! | Jellyfin                                         | PeerTube                                          |
//! |--------------------------------------------------|---------------------------------------------------|
//! | `GET /Items?IncludeItemTypes=Playlist`           | `/accounts/{name}/video-playlists`                |
//! | `GET /Playlists/{id}` (its videos' ids)          | `/video-playlists/{id}/videos`                    |
//! | `GET /Playlists/{id}/Items`                      | the same, each video with its element id as its   |
//! |                                                  | `PlaylistItemId`                                  |
//! | `POST /Playlists` (`Name`, `Ids`)                | `POST /video-playlists` (private), then each video|
//! | `POST /Playlists/{id}` (`Name`)                  | `PUT /video-playlists/{id}` (`displayName`)       |
//! | `POST /Playlists/{id}/Items?ids=`                | `POST /video-playlists/{id}/videos` (`videoId`)   |
//! | `DELETE /Playlists/{id}/Items?entryIds=`         | `DELETE /video-playlists/{id}/videos/{element}`   |
//! | `POST /Playlists/{id}/Items/{element}/Move/{i}`  | `POST /video-playlists/{id}/videos/reorder`       |
//!
//! A playlist is a [`Kind::Playlist`] item here, its PeerTube number; an element (one occurrence of
//! a video) is named by PeerTube's element id, which is unique even when a video appears twice.
//! Only a signed-in account has playlists; a visitor is answered as Jellyfin answers a user with
//! none. A playlist made from the TV is **private**, as the editor's `IsPublic: false` asks. After
//! every change, the kept playlist orders are forgotten so the *Playlists* library shows it.
use super::api::{self, ApiError};
use super::convert::{self, number, text};
use super::gateway::{self, convert_rows, empty, ok, status, Answer, Ctx, Request};
use super::ids::{self, Kind};
use serde_json::{json, Value};

/// PeerTube's `privacy` of a playlist only its owner sees.
const PRIVATE: i64 = 3;

/// The most elements read to find one's position, or to list a playlist's ids.
const ELEMENTS_LIMIT: i64 = 1000;

/// Whether the video page's *Add to playlist* is offered for item `rk` on `client`'s instance: a
/// signed-in account, and a video of the instance in use (one found on another with Sepia Search
/// cannot be added: its number means nothing here).
pub(crate) fn can_add(client: &crate::catalog::Client, rk: &str) -> bool {
    super::auth::signed_in(client) && ids::of_key(rk).is_some_and(|g| ids::video_of(&g).is_some())
}

/// `GET /Items?IncludeItemTypes=Playlist`: the account's playlists, by name, as `Playlist` items.
pub(super) fn list(ctx: &Ctx<'_>, req: &Request) -> Answer {
    let Some(account) = super::account::name(ctx)? else { return Ok(ok(empty())) };
    let (start, limit) = gateway::paging(req);
    let page = ctx.get(&format!("/accounts/{}/video-playlists", crate::catalog::urlenc_str(&account)),
        &[("start", start.to_string()), ("count", limit.to_string()), ("sort", "displayName".into())])?;
    let (rows, total) = convert_rows(&page, |p| playlist_item(p, &ctx.server_id));
    Ok(ok(convert::query_result(rows, total, start)))
}

/// A playlist object as a Jellyfin `Playlist` item.
pub(super) fn playlist_item(p: &Value, server_id: &str) -> Option<Value> {
    let n = convert::id_of(p)?;
    let name = text(p, "displayName")?;
    let mut item = json!({
        "Id": ids::guid(Kind::Playlist, n), "Name": name, "ServerId": server_id,
        "Type": "Playlist", "MediaType": "Video", "IsFolder": true,
        "ChildCount": number(p, "videosLength").unwrap_or(0.0) as i64,
    });
    if let Some(d) = text(p, "description") {
        item["Overview"] = json!(d);
    }
    Some(item)
}

/// The PeerTube number of playlist item `id`.
fn number_of(id: &str) -> Option<u64> {
    ids::number_of(id, Kind::Playlist)
}

/// Up to [`ELEMENTS_LIMIT`] elements of playlist `n`, in its order: `{id, position, video}`.
fn elements(ctx: &Ctx<'_>, n: u64) -> Result<Vec<Value>, ApiError> {
    let mut found = Vec::new();
    let mut start = 0;
    while start < ELEMENTS_LIMIT {
        let page = ctx.get(&format!("/video-playlists/{n}/videos"), &[("start", start.to_string()), ("count", gateway::PAGE_MAX.to_string())])?;
        let rows = page["data"].as_array().cloned().unwrap_or_default();
        let total = page["total"].as_i64().unwrap_or(0);
        start += gateway::PAGE_MAX;
        let done = rows.is_empty() || start >= total;
        found.extend(rows);
        if done {
            break;
        }
    }
    Ok(found)
}

/// `GET /Playlists/{id}`: the playlist and its videos' item ids, in order (what the editor reads
/// before an edit). A deleted or hidden video's element has no id to give and is left out.
pub(super) fn membership(ctx: &Ctx<'_>, id: &str) -> Answer {
    let Some(n) = number_of(id) else { return Ok(status(404)) };
    let ids: Vec<String> = elements(ctx, n)?.iter()
        .filter_map(|e| e.get("video").and_then(convert::id_of).map(|v| ids::guid(Kind::Video, v)))
        .collect();
    Ok(ok(json!({ "OpenAccess": false, "Shares": [], "ItemIds": ids })))
}

/// `GET /Playlists/{id}/Items`: the playlist's videos, a page at a time, each carrying its element
/// id as `PlaylistItemId` (what a move or a removal names).
pub(super) fn entries(ctx: &Ctx<'_>, req: &Request, id: &str) -> Answer {
    let Some(n) = number_of(id) else { return Ok(status(404)) };
    let (start, limit) = gateway::paging(req);
    let page = ctx.get(&format!("/video-playlists/{n}/videos"), &[("start", start.to_string()), ("count", limit.to_string())])?;
    let (rows, total) = convert_rows(&page, |e| {
        let element = convert::id_of(e)?;
        let mut row = ctx.video(e.get("video").filter(|v| v.is_object())?, ids::PLAYLISTS_VIEW)?;
        row["PlaylistItemId"] = json!(element.to_string());
        Some(row)
    });
    Ok(ok(convert::query_result(rows, total, start)))
}

/// `POST /Playlists`: a new private playlist named `Name`, holding `Ids` (in that order).
pub(super) fn create(ctx: &Ctx<'_>, req: &Request) -> Answer {
    let Some(name) = req.body["Name"].as_str().map(str::trim).filter(|n| !n.is_empty()) else { return Ok(status(400)) };
    let made = api::post(ctx.client, "/video-playlists", &json!({ "displayName": name, "privacy": PRIVATE }))?;
    let Some(n) = made["videoPlaylist"]["id"].as_u64() else { return Ok(status(500)) };
    for guid in req.body["Ids"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if let Some(video) = ids::video_of(guid) {
            api::post(ctx.client, &format!("/video-playlists/{n}/videos"), &json!({ "videoId": video }))?;
        }
    }
    super::series::forget();
    Ok(ok(json!({ "Id": ids::guid(Kind::Playlist, n) })))
}

/// `POST /Playlists/{id}`: rename it (`Name`). Replacing its whole order (`Ids`, which the editor
/// sends only for duplicates without element ids, which PeerTube does not have) is refused.
pub(super) fn update(ctx: &Ctx<'_>, req: &Request, id: &str) -> Answer {
    let Some(n) = number_of(id) else { return Ok(status(404)) };
    let Some(name) = req.body["Name"].as_str().map(str::trim).filter(|n| !n.is_empty()) else { return Ok(status(400)) };
    api::put(ctx.client, &format!("/video-playlists/{n}"), &json!({ "displayName": name }))?;
    super::series::forget();
    Ok(status(204))
}

/// `POST /Playlists/{id}/Items?ids=`: add each video, at the end.
pub(super) fn add(ctx: &Ctx<'_>, req: &Request, id: &str) -> Answer {
    let Some(n) = number_of(id) else { return Ok(status(404)) };
    for guid in req.list("ids") {
        let Some(video) = ids::video_of(&guid) else { return Ok(status(400)) };
        api::post(ctx.client, &format!("/video-playlists/{n}/videos"), &json!({ "videoId": video }))?;
    }
    super::series::forget();
    Ok(status(204))
}

/// `DELETE /Playlists/{id}/Items?entryIds=`: remove each element.
pub(super) fn remove(ctx: &Ctx<'_>, req: &Request, id: &str) -> Answer {
    let Some(n) = number_of(id) else { return Ok(status(404)) };
    for entry in req.list("entryids") {
        let Ok(element) = entry.parse::<u64>() else { return Ok(status(400)) };
        api::delete(ctx.client, &format!("/video-playlists/{n}/videos/{element}"))?;
    }
    super::series::forget();
    Ok(status(204))
}

/// Where PeerTube's reorder puts an element at 1-based `from` so that it ends at 0-based `to`:
/// `insertAfterPosition` names the position it follows *before* the move (0 for the very start),
/// so moving down counts past the element's own place.
pub(super) fn insert_after(from: i64, to: i64) -> i64 {
    let target = to + 1;
    if target <= from { target - 1 } else { target }
}

/// `POST /Playlists/{id}/Items/{element}/Move/{index}`: move one element to 0-based `index`.
pub(super) fn move_to(ctx: &Ctx<'_>, id: &str, element: &str, index: &str) -> Answer {
    let (Some(n), Ok(element), Ok(to)) = (number_of(id), element.parse::<u64>(), index.parse::<i64>()) else { return Ok(status(400)) };
    let Some(from) = elements(ctx, n)?.iter().find(|e| convert::id_of(e) == Some(element)).and_then(|e| e["position"].as_i64()) else {
        return Ok(status(404));
    };
    if from == to + 1 {
        return Ok(status(204));
    }
    api::post(ctx.client, &format!("/video-playlists/{n}/videos/reorder"),
        &json!({ "startPosition": from, "insertAfterPosition": insert_after(from, to), "reorderLength": 1 }))?;
    super::series::forget();
    Ok(status(204))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_playlist_object_is_a_playlist_item() {
        let p = json!({ "id": 12, "displayName": "Talks", "videosLength": 4, "description": "Best of" });
        let item = playlist_item(&p, "srv").unwrap();
        assert_eq!(item["Id"], ids::guid(Kind::Playlist, 12));
        assert_eq!((item["Type"].as_str(), item["ChildCount"].as_i64(), item["Overview"].as_str()), (Some("Playlist"), Some(4), Some("Best of")));
        assert_eq!(number_of(item["Id"].as_str().unwrap()), Some(12));
        assert_eq!(number_of(&ids::guid(Kind::Video, 12)), None, "a video is not a playlist");
    }

    /// Only an account's own instance's videos are offered: not a visitor's, not a remote video's.
    #[test]
    fn add_to_playlist_needs_an_account_and_a_video_of_this_instance() {
        let origin = crate::catalog::Origin::parse("http://127.0.0.1:9").unwrap();
        let token = super::super::auth::Token { access: "a".into(), refresh: "r".into(), expires_at: u64::MAX / 2 }.encode();
        let account = crate::catalog::Client::for_test(origin.clone(), &token);
        let visitor = crate::catalog::Client::for_test(origin, "");
        let video = ids::guid(Kind::Video, 7);
        assert!(can_add(&account, &video));
        // The video page holds the item's short key, not its id (the bug comments had in 0.7.0).
        assert!(can_add(&account, &crate::jf::ids::rating_key(&video)));
        assert!(!can_add(&visitor, &video));
        assert!(!can_add(&account, &ids::guid(Kind::Remote, 7)));
        assert!(!can_add(&account, &ids::guid(Kind::Channel, 7)));
    }

    /// PeerTube's reorder: a 1-based start position, inserted after a position counted before the
    /// move. Jellyfin's move: a 0-based final index.
    #[test]
    fn a_move_to_an_index_is_inserted_after_the_right_position() {
        // [a b c d]: c (3) to the front (0) follows nothing.
        assert_eq!(insert_after(3, 0), 0);
        // b (2) to the end (3): after d (4).
        assert_eq!(insert_after(2, 3), 4);
        // d (4) to index 1: after a (1).
        assert_eq!(insert_after(4, 1), 1);
        // a (1) to index 2: after c (3).
        assert_eq!(insert_after(1, 2), 3);
    }
}
