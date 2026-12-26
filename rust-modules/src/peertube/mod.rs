//! **The PeerTube backend.** Native PeerTube talks to a [PeerTube](https://joinpeertube.org)
//! instance.
//!
//! # How it fits in
//!
//! This application began as Native Jelly, a Jellyfin client, and almost everything above the
//! network layer (the stores, the screens, the route planner and the player) speaks in Jellyfin's
//! terms: `BaseItemDto` rows, `/Items` queries, `PlaybackInfo` negotiations and `/Sessions` reports.
//! All of that reaches the network through one door, `catalog::Client::jf_send`, and the media
//! (artwork, streams) through a few more (`jf_file_get`, `fetch_built_outcome`, the playback
//! module's `stream_url`).
//!
//! This module sits behind those doors, as Native PeerTube's Stash adapter did (`crate::stash`, which
//! this app still carries but leaves switched off). [`gateway::answer`] takes each Jellyfin
//! request the app makes, answers it from PeerTube's REST API, and hands back the JSON a Jellyfin
//! server would have sent; [`media`] turns artwork and stream paths into the instance's own. The
//! code above it is unchanged and keeps its tests; PeerTube is only spoken here.
//!
//! How PeerTube's concepts appear to the rest of the app:
//!
//! | PeerTube       | Seen above the door as                                        |
//! | -------------- | ------------------------------------------------------------- |
//! | video          | a `Movie` in the *Recent*, *Trending* and *Local* libraries   |
//! |                | (`CollectionType: movies`), each in its own order              |
//! | channel        | a `Series` in the *Channels* library (`tvshows`); its videos   |
//! |                | are the `Episode`s, cut into `Season`s ([`channels`]), so its  |
//! |                | page has Play, Shuffle and Next                                |
//! | category       | the item's `Genres`: the genre filter                          |
//! | channel        | also the item's `Studios`, so a video's page links to it       |
//! | progress       | `UserData.PlaybackPositionTicks` / `Played`, kept for this run |
//! |                | ([`sessions`]) until signing in keeps it on the instance       |
//!
//! # Modules
//!
//! * [`ids`]: PeerTube's per-type numbers ⇄ the 32-hex-digit item ids the app keys on.
//! * [`api`]: the REST transport (`/api/v1/…`).
//! * [`convert`]: PeerTube objects → Jellyfin-shaped JSON.
//! * [`cache`]: what an id cannot say (pictures, a channel's handle, the negotiated file).
//! * [`gateway`]: the request router and its handlers.
//! * [`channels`]: channels as series.
//! * [`media`]: artwork and stream paths.
//! * [`sessions`]: playback reports → resume point, watched mark and view count.
//!
//! # Signing in
//!
//! Not yet: every public video can be watched without an account, so the sign-in takes an empty
//! username and password and stores [`ANONYMOUS`], which is never sent anywhere. Signing in to an
//! account (PeerTube's OAuth password grant, its subscriptions and watch history) is stage 2.
//!
//! # Federated files
//!
//! A video federated from another instance is listed by the instance the app browses, but its
//! files live on its own instance (or that instance's object storage). Its stream is therefore an
//! absolute URL on another host ([`media::stream_url`]), while its pictures are served by the
//! instance the app browses.
pub(crate) mod api;
pub(crate) mod cache;
pub(crate) mod channels;
pub(crate) mod convert;
pub(crate) mod gateway;
pub(crate) mod ids;
pub(crate) mod media;
pub(crate) mod sessions;

#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicBool, Ordering};

/// The credential stored for a visitor (no account). It is never sent: nothing here sends a
/// credential yet.
pub(crate) const ANONYMOUS: &str = "peertube-visitor";

/// The product name the gateway reports for a PeerTube instance (`PublicSystemInfo.ProductName`).
pub(crate) const PRODUCT: &str = "PeerTube";

/// Whether the PeerTube backend answers the app's requests.
///
/// On in every build of the app. The host test suite inherited from Native Jelly drives the
/// Jellyfin client against recorded Jellyfin answers, so there it starts off, and the PeerTube
/// tests switch it on for themselves ([`set_active_for_test`]).
static ACTIVE: AtomicBool = AtomicBool::new(cfg!(not(test)));

/// Is the PeerTube backend answering requests (see [`ACTIVE`])?
pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// Turn the PeerTube backend on or off for a test. Tests that use it hold `nj_base::testlock::serial`.
#[cfg(test)]
pub(crate) fn set_active_for_test(on: bool) {
    ACTIVE.store(on, Ordering::Relaxed);
}

/// The default ports when an address names none: `(plaintext, TLS)`. Instances are web servers.
pub(crate) const PORTS: (i32, i32) = (80, 443);
