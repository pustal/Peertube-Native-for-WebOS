//! PeerTube ids ⇄ the item ids the app keys on.
//!
//! A PeerTube instance numbers each kind of object on its own (video 4, channel 4 and category 4
//! are three different things), while the app expects one 128-bit id per item, written as 32 hex
//! digits, and derives its integer keys from their first 13 digits (`jf::ids::intern`). So an id
//! here is
//!
//! ```text
//!   k  nnnnnnnnnnnn  9ee77ebe00000000000
//!   │  │             └─ 19 digits that mark the id as one of ours
//!   │  └─ the PeerTube id, 12 hex digits
//!   └─ the kind (one hex digit, see [`Kind`])
//! ```
//!
//! The kind and the number fill the 13 digits the app turns into a key, so every object gets its
//! own key, and the same key on every boot (a pinned item or a resume target stays valid). The
//! mapping is a pure function both ways: nothing is stored.
//!
//! The ids are the instance's own numbers. A video federated from another instance has a number
//! of its own on every instance that knows it, so an id only means something together with the
//! instance it came from, which is how the app keys everything anyway (per server).
//!
//! # Series, seasons and episodes
//!
//! A channel holds videos in an order, and so does a playlist, so each is shown as a **series**
//! ([`Source`]): its page has
//! the app's Play, Shuffle and episode list, and its videos play one after another. Those ids pack
//! more than one PeerTube id into the 12 digits ([`series_guid`], [`season_guid`],
//! [`episode_guid`]):
//!
//! ```text
//!   series   7  000000  s sssss        s sssss = the source: its kind (1 digit) and id (5 digits)
//!   season   8  ssssss  nnnnnn         nnnnnn  = the season's number
//!   episode  9  ssssss  vvvvvv         vvvvvv  = the video's id
//! ```
//!
//! A source or video id too large for its digits (over a million, or sixteen million) has no such
//! id; the object is then simply not offered that way (a video is offered as itself).

/// The 19 hex digits after the kind and number: mark an id as a PeerTube one. Different from the
/// Stash adapter's mark, so the two can never read each other's ids.
pub(crate) const MARK: &str = "9ee77ebe00000000000";

/// What a PeerTube id names. The value is the id's first hex digit, so it must never change once
/// ids have been stored (pins, resume targets).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    /// A video (`/api/v1/videos/{id}`).
    Video = 1,
    /// A video channel.
    Channel = 2,
    /// A video category (the instance's list, `/api/v1/videos/categories`): the genre filter.
    Category = 3,
    /// A video playlist (only ever inside a [`Source`]).
    Playlist = 4,
    /// A [`Source`] shown as a series ([`series_guid`]).
    Series = 7,
    /// One season (a run of [`SEASON_SIZE`] videos) of a series ([`season_guid`]).
    Season = 8,
    /// A video as an episode of a series ([`episode_guid`]).
    Episode = 9,
    /// A library view; the number says which ([`RECENT_VIEW`], [`CHANNELS_VIEW`]…).
    View = 0xa,
    /// A video on **another instance**, found with Sepia Search ([`super::remote`]) and played
    /// from its own instance. It has no number on the instance the app browses, so the number is
    /// derived from its UUID ([`remote_number`]), the one name it has everywhere.
    Remote = 0xb,
    /// The viewer. Browsing needs no account, so the number is always 1.
    User = 0xe,
    /// The instance itself; the number is derived from its address ([`server_number`]).
    Server = 0xf,
}

impl Kind {
    fn from_digit(d: u32) -> Option<Self> {
        Some(match d {
            1 => Self::Video,
            2 => Self::Channel,
            3 => Self::Category,
            4 => Self::Playlist,
            7 => Self::Series,
            8 => Self::Season,
            9 => Self::Episode,
            0xa => Self::View,
            0xb => Self::Remote,
            0xe => Self::User,
            0xf => Self::Server,
            _ => return None,
        })
    }
}

/// The *Recent* library: every video the instance knows, newest first.
pub(crate) const RECENT_VIEW: u64 = 1;
/// The *Trending* library: the instance's trending videos.
pub(crate) const TRENDING_VIEW: u64 = 2;
/// The *Local* library: the instance's own videos (not those federated from others).
pub(crate) const LOCAL_VIEW: u64 = 3;
/// The *Channels* library: the instance's channels, as series.
pub(crate) const CHANNELS_VIEW: u64 = 4;
/// The *Subscriptions* library (signed in): the newest videos of the channels the account follows.
pub(crate) const SUBSCRIPTIONS_VIEW: u64 = 5;
/// The *Playlists* library (signed in): the account's own playlists, as series.
pub(crate) const PLAYLISTS_VIEW: u64 = 6;
/// The *Live* library: the live streams streaming now, newest first.
pub(crate) const LIVE_VIEW: u64 = 7;

/// How many videos one season of a series holds. A long channel is cut into seasons of this many,
/// so no screen ever loads more than this at once.
pub(crate) const SEASON_SIZE: u64 = 100;

/// Something that holds videos and is shown as a series: its kind and PeerTube id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Source {
    Channel(u64),
    Playlist(u64),
}

/// The largest source id a series id can carry (5 hex digits).
const MAX_SOURCE: u64 = 0xf_ffff;
/// The largest video id (or season number) an episode (or season) id can carry (6 hex digits).
const MAX_VIDEO: u64 = 0xff_ffff;

impl Source {
    /// The source's kind and PeerTube id.
    pub(crate) fn parts(self) -> (Kind, u64) {
        match self {
            Self::Channel(n) => (Kind::Channel, n),
            Self::Playlist(n) => (Kind::Playlist, n),
        }
    }

    /// The source of `kind` with id `n`, for the kinds that hold videos.
    pub(crate) fn of(kind: Kind, n: u64) -> Option<Self> {
        match kind {
            Kind::Channel => Some(Self::Channel(n)),
            Kind::Playlist => Some(Self::Playlist(n)),
            _ => None,
        }
    }

    /// The source as six hex digits' worth (its kind, then its id), or `None` when the id is too
    /// large to pack.
    fn packed(self) -> Option<u64> {
        let (kind, n) = self.parts();
        (n <= MAX_SOURCE).then(|| (u64::from(kind as u32) << 20) | n)
    }

    fn unpacked(v: u64) -> Option<Self> {
        Self::of(Kind::from_digit((v >> 20) as u32 & 0xf)?, v & MAX_SOURCE)
    }
}

/// The series id of `source`, or `None` when its id is too large to pack.
pub(crate) fn series_guid(source: Source) -> Option<String> {
    Some(guid(Kind::Series, source.packed()?))
}

/// The id of season `number` (1, 2, …) of `source`'s series.
pub(crate) fn season_guid(source: Source, number: u64) -> Option<String> {
    (number <= MAX_VIDEO).then_some(())?;
    Some(guid(Kind::Season, (source.packed()? << 24) | number))
}

/// The id of video `video` as an episode of `source`'s series, or `None` when either id is too
/// large to pack (the video is then offered as itself, outside the series).
pub(crate) fn episode_guid(source: Source, video: u64) -> Option<String> {
    (video <= MAX_VIDEO).then_some(())?;
    Some(guid(Kind::Episode, (source.packed()? << 24) | video))
}

/// The source a series id names.
pub(crate) fn series_of(g: &str) -> Option<Source> {
    match parse(g)? {
        (Kind::Series, n) => Source::unpacked(n),
        _ => None,
    }
}

/// The source and number a season id names.
pub(crate) fn season_of(g: &str) -> Option<(Source, u64)> {
    match parse(g)? {
        (Kind::Season, n) => Some((Source::unpacked(n >> 24)?, n & MAX_VIDEO)),
        _ => None,
    }
}

/// The source and video an episode id names.
pub(crate) fn episode_of(g: &str) -> Option<(Source, u64)> {
    match parse(g)? {
        (Kind::Episode, n) => Some((Source::unpacked(n >> 24)?, n & MAX_VIDEO)),
        _ => None,
    }
}

/// The PeerTube video an item id plays, whichever way it shows the video: as itself, or as an
/// episode of a series.
pub(crate) fn video_of(g: &str) -> Option<u64> {
    match parse(g)? {
        (Kind::Video, n) => Some(n),
        (Kind::Episode, _) => episode_of(g).map(|(_, video)| video),
        _ => None,
    }
}

/// The largest number an id can carry (12 hex digits).
const MAX_NUMBER: u64 = 0xffff_ffff_ffff;

/// The item id for PeerTube object `number` of `kind`. Numbers too large for 12 hex digits (they
/// are database row numbers, so in practice never) are clamped rather than wrapped, so two objects
/// can never be confused by an overflow; such an object simply cannot be opened.
pub(crate) fn guid(kind: Kind, number: u64) -> String {
    format!("{:x}{:012x}{MARK}", kind as u32, number.min(MAX_NUMBER))
}

/// What an item id names: its kind and PeerTube number. `None` for an id that is not one of ours.
/// Accepts the dashed and upper-case spellings of the same id, as Jellyfin ids may be written.
pub(crate) fn parse(guid: &str) -> Option<(Kind, u64)> {
    let norm: String = guid.chars().filter(char::is_ascii_hexdigit).map(|c| c.to_ascii_lowercase()).collect();
    if norm.len() != 32 || !norm.ends_with(MARK) {
        return None;
    }
    let kind = Kind::from_digit(u32::from_str_radix(&norm[..1], 16).ok()?)?;
    let number = u64::from_str_radix(&norm[1..13], 16).ok()?;
    Some((kind, number))
}

/// The item id behind a screen's item key: the screens keep Jellyfin's short numeric *rating key*
/// (`jf::ids::rating_key`), not the id itself, though an id is taken as it is.
pub(crate) fn of_key(key: &str) -> Option<String> {
    if parse(key).is_some() {
        return Some(key.to_string());
    }
    crate::jf::ids::guid_of_key(key).filter(|g| parse(g).is_some())
}

/// The tail of a [`file_source_id`]: not [`MARK`], so a source id is never read as an item id.
const FILE_MARK: &str = "ff9ee77ebe00";

/// The media source id of video item `guid`'s file of resolution `height`: one *Version* of the
/// video page, picked by the viewer instead of by the quality limit. The item's own id stays the
/// *Automatic* version. 32 hex digits, as Jellyfin's are: the item's kind and number, the height,
/// then [`FILE_MARK`].
pub(crate) fn file_source_id(guid: &str, height: i64) -> Option<String> {
    let norm: String = guid.chars().filter(char::is_ascii_hexdigit).map(|c| c.to_ascii_lowercase()).collect();
    parse(&norm)?;
    let height = u32::try_from(height).ok().filter(|h| *h < 0x1000_0000)?;
    Some(format!("{}{height:07x}{FILE_MARK}", &norm[..13]))
}

/// The resolution a media source id picks for item `guid` ([`file_source_id`]), or `None` for
/// the item's own id (*Automatic*) and anything else.
pub(crate) fn file_height(guid: &str, source_id: &str) -> Option<i64> {
    let norm: String = source_id.chars().filter(char::is_ascii_hexdigit).map(|c| c.to_ascii_lowercase()).collect();
    let item: String = guid.chars().filter(char::is_ascii_hexdigit).map(|c| c.to_ascii_lowercase()).collect();
    if norm.len() != 32 || !norm.ends_with(FILE_MARK) || item.get(..13) != norm.get(..13) {
        return None;
    }
    i64::from_str_radix(&norm[13..20], 16).ok()
}

/// The PeerTube number of an item id of `kind`.
pub(crate) fn number_of(guid: &str, kind: Kind) -> Option<u64> {
    match parse(guid)? {
        (k, n) if k == kind => Some(n),
        _ => None,
    }
}

/// The number of the [`Kind::Remote`] video with UUID `uuid`: stable across runs (a resume target
/// stays valid), the same however the UUID is spelled.
pub(crate) fn remote_number(uuid: &str) -> u64 {
    server_number(uuid.trim())
}

/// A stable number for an instance, from its address: the server's own id in `PublicSystemInfo`.
/// One address is one instance for this app's purposes.
pub(crate) fn server_number(address: &str) -> u64 {
    // FNV-1a, 64 bits, folded into the 12 hex digits an id carries. Not cryptographic: it only has
    // to be stable and to spread different addresses apart.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in address.to_ascii_lowercase().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    (h ^ (h >> 48)) & MAX_NUMBER
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_round_trips_and_carries_its_kind() {
        let g = guid(Kind::Video, 4);
        assert_eq!(g, "10000000000049ee77ebe00000000000");
        assert_eq!(g.len(), 32);
        assert_eq!(parse(&g), Some((Kind::Video, 4)));
        assert_eq!(number_of(&g, Kind::Video), Some(4));
        assert_eq!(number_of(&g, Kind::Channel), None, "a video id is not a channel id");
    }

    #[test]
    fn the_same_number_of_two_kinds_gives_two_app_keys() {
        let video = crate::jf::ids::intern(&guid(Kind::Video, 7));
        let channel = crate::jf::ids::intern(&guid(Kind::Channel, 7));
        assert_ne!(video, channel);
        assert_eq!(video, crate::jf::ids::intern(&guid(Kind::Video, 7)), "the same object keeps its key");
    }

    #[test]
    fn foreign_and_stash_ids_are_not_ours() {
        assert_eq!(parse("36edf81507b5c8eda566778b2a316c29"), None);
        assert_eq!(parse("10000000000045ca1ab1e00000000000"), None, "a Stash scene id");
        assert_eq!(parse(""), None);
    }

    #[test]
    fn dashed_and_upper_case_spellings_are_the_same_id() {
        let g = guid(Kind::Channel, 0x2a);
        let dashed = format!("{}-{}-{}-{}-{}", &g[..8], &g[8..12], &g[12..16], &g[16..20], &g[20..]).to_ascii_uppercase();
        assert_eq!(parse(&dashed), Some((Kind::Channel, 0x2a)));
    }

    #[test]
    fn series_season_and_episode_ids_round_trip_and_name_their_video() {
        let source = Source::Channel(0x1234);
        let series = series_guid(source).unwrap();
        assert_eq!(series_of(&series), Some(source));
        let season = season_guid(source, 3).unwrap();
        assert_eq!(season_of(&season), Some((source, 3)));
        let episode = episode_guid(source, 77).unwrap();
        assert_eq!(episode_of(&episode), Some((source, 77)));
        assert_eq!(video_of(&episode), Some(77), "an episode plays its video");
        assert_eq!(video_of(&guid(Kind::Video, 77)), Some(77));
        assert_eq!(series_of(&episode), None, "an episode is not a series");
        assert_eq!(video_of(&series), None);
    }

    #[test]
    fn a_channel_and_a_playlist_of_the_same_number_are_two_series() {
        let channel = series_guid(Source::Channel(9)).unwrap();
        let playlist = series_guid(Source::Playlist(9)).unwrap();
        assert_ne!(channel, playlist);
        assert_eq!(series_of(&playlist), Some(Source::Playlist(9)));
        let a = episode_guid(Source::Channel(9), 5).unwrap();
        let b = episode_guid(Source::Playlist(9), 5).unwrap();
        assert_ne!(crate::jf::ids::intern(&a), crate::jf::ids::intern(&b), "one video in two series is two episodes");
        assert_eq!((video_of(&a), video_of(&b)), (Some(5), Some(5)));
    }

    #[test]
    fn ids_too_large_to_pack_have_no_series_form() {
        assert_eq!(series_guid(Source::Channel(MAX_SOURCE + 1)), None);
        assert_eq!(episode_guid(Source::Channel(1), MAX_VIDEO + 1), None);
        assert!(series_guid(Source::Channel(MAX_SOURCE)).is_some());
    }

    #[test]
    fn a_server_number_is_stable_and_fits() {
        let a = server_number("https://videos.example.org");
        assert_eq!(a, server_number("HTTPS://videos.example.org"));
        assert_ne!(a, server_number("https://tube.example.org"));
        assert!(a <= MAX_NUMBER);
    }

    /// The screens hold an item's short rating key; the adapter's lookups (comments, *Add to
    /// playlist*) need the id behind it.
    #[test]
    fn a_screens_item_key_leads_back_to_the_item_id() {
        let video = guid(Kind::Video, 77);
        assert_eq!(of_key(&video).as_deref(), Some(video.as_str()), "an id is taken as it is");
        assert_eq!(of_key(&crate::jf::ids::rating_key(&video)).as_deref(), Some(video.as_str()));
        assert_eq!(of_key("not a key"), None);
    }
}
