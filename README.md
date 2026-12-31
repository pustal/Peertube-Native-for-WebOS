<p align="center"><img src="pkg/icon160.png" width="128" alt="Native PeerTube icon"></p>

# Native PeerTube

An unofficial, **native** [PeerTube](https://joinpeertube.org) client for LG webOS TVs. Its interface is drawn directly on the TV's GPU instead of in a web page, and video goes straight to the TV's own hardware decoder, the same one the built-in apps use.

It is the native sibling of [PeerTube for webOS](https://github.com/pustal/Peertube-for-WebOS), the web-app client, and is built the same way as [Native Stash](https://github.com/pustal/native-stash-webos): on [Native Jelly](https://github.com/sostk/native-jelly), sostk's native Jellyfin client, which is itself built on [PlxNative](https://github.com/GLinnik21/plx-native) by Gleb Linnik. Their player and interface do the heavy lifting; Native PeerTube teaches them to talk to PeerTube.

If you enjoy it, please consider [buying me a Ko-fi](https://ko-fi.com/pustal).

## Status

Version 1.0.0 of Native PeerTube browses PeerTube instances with or without an account (several kept side by side), plays their videos (web videos and HLS alike) with their captions and a choice of resolution, and their live streams, shows their comments, brings a signed-in account's subscriptions, playlists (which you can add videos to and edit), likes and watch history, and can search all of PeerTube with Sepia Search.

| Stage | What | State |
| --- | --- | --- |
| 0 | The project: name, package id, logo, splash and icons | **done** |
| 1 | Pick an instance and browse it without an account: Recent, Trending and Local libraries, channels with Play and Shuffle, video pages, search on the instance. Playback of the instance's **web videos** (plain MP4 files), federated ones included, with resume until the app closes | **0.1.0** |
| 2 | Signing in (username and password, through PeerTube's own OAuth): subscriptions, watch history and resume kept on your account, playlists, likes | **0.2.0** |
| 3 | Playback of **HLS-only** videos: each resolution's fragmented MP4 played as one file, with a seek index built from its playlist | **0.3.0** |
| 4 | Several instances side by side, each with its own sign-in, and Sepia Search across the federation (opt-in), its videos played from their own instance | **0.4.0** |
| 5 | Captions (PeerTube's WebVTT files, as subtitles), and choosing the resolution on the video page (*Version*) | **0.5.0** |
| 6 | Live streams: played from their HLS playlist, and a *Live* library | **0.6.0** |
| 7 | Comments, read on the video page (its Comments column, and a sheet of the newest) | **0.7.0** |
| 8 | Adding a video to your playlists from the TV, and editing them (rename, reorder, remove) | **0.8.0** |
| 9 | Signing in with two-factor authentication: the authenticator app's code, after the password | **0.9.0** |
| 10 | Lives played near real time: started at the live edge, not the oldest segment listed | **0.10.0** |
| 11 | Videos with **split audio** (PeerTube 7.1): picture and sound files played as one | **0.11.0** |
| 12 | Channels kept across restarts, so a pinned channel opens at once | **0.12.0** |
| 13 | Liked videos listed in Favourites | **0.13.0** |
| 14 | Comment replies, shown under their comment | **0.14.0** |
| — | Native Stash's Stash adapter and its screens, carried over switched off, removed | **0.15.0** |
| — | Titles shown as text where a video has no title art, Native Stash's words (*scene*, *collection*, *studio*) replaced with PeerTube's, and screenshots in this README | **0.15.1** |
| 15 | Suggested instances on the first sign-in step, as the web app has them, with PeerTube.org and TROM Videos always listed | **0.16.0** |
| — | *Continue as a visitor* on the sign-in step; a sign-in whose account cannot be read is refused with the instance's status; a refused sign-in no longer stalls Home; *Switch server or account* always in the account menu | **0.16.1** |
| 16 | A tab per instance in the top bar, as the web app's sidebar has them; **Show sensitive videos** and an **Image cache** page in Settings; sign-ins and settings kept under the app's own storage ids | **0.17.0** |
| — | Pictures from PeerTube 8's list of sizes (PeerTube.org's cards had none, and its backdrops were the 1920-wide files); the search field drawn as a box | **0.17.1** |
| 17 | Lives with their sound apart (PeerTube.org's) play; split-audio videos read their sound ahead instead of a request every few seconds; subscribing to channels as a visitor, kept on the TV; *Go to channel* on video pages | **0.18.0** |
| — | Connections to an instance kept and TLS sessions resumed, instead of a full handshake for every list and picture | **0.18.1** |
| — | HLS videos stream at the network's speed (the demuxer's jumps inside a fragment answered from memory, not a new connection each); Home shelves drawn from their last answer while a slow instance is asked again | **0.18.2** |
| — | First stable release: 0.18.2, renumbered; listed in the [webos-repo](https://github.com/pustal/webos-repo) Homebrew Channel repository | **1.0.0** |

### How HLS videos play

PeerTube serves video in two ways: **web videos** (one MP4 file per resolution) and **HLS** (one fragmented MP4 file per resolution, which its playlist cuts into byte ranges of about four seconds). The player inherited from Native Jelly plays MP4 files directly, and its HLS reader deliberately takes only MPEG-TS segments, so Native PeerTube plays an HLS resolution as the single file it is. That file has no index of its fragments, and finding one's way through it would cost a request per fragment before the first picture; so, before it plays, the app reads the resolution's playlist and the file's few-kilobyte header and builds the index the file lacks (an MP4 `mfra` box), which the player serves after the file's last byte. Opening and seeking then cost a request or two, as with a web video. Web videos are still preferred when an instance keeps both.

Since PeerTube 7.1 an instance can also **split audio**: each resolution's file then has no sound, and the sound is one file of its own. The player still reads one file, a virtual one: a header describing both tracks (the video's, and the audio's renumbered), then both files' fragments in time order, then an index of both. The video's fragments are read from the network straight on; the audio's are fetched a fragment at a time as playback reaches them.

## Features

- **Sign in, or don't.** Enter an instance's address (`videos.example.org` is enough), or pick one from **Popular instances** under the field: [PeerTube.org](https://peertube.org) and [TROM Videos](https://videos.trom.tf) first, then the largest instances in the PeerTube project's public [directory](https://instances.joinpeertube.org) (adult-only ones left out), as the web app suggests them (see [PRIVACY.md](PRIVACY.md)). Then sign in with your account there, or choose **Continue as a visitor**: an account is never required. Your password is sent once to the instance and never kept; the app keeps the instance's sign-in tokens and renews them by itself. An account with two-factor authentication on is then asked for the code its authenticator app shows (over an `https://` address).
- **Two tabs of libraries**, switched with the pills under the top bar:
  - **Videos**: **Subscriptions** (the newest videos of the channels you subscribe to: your account's, or, as a visitor, those followed on the TV), **Recent** (every video the instance knows, newest first), **Trending**, and **Local** (only the instance's own videos).
  - **Channels**: the channels the instance knows, and (signed in) **Playlists**: your own, Watch later included, each with Play and Shuffle.
- **Home**: Continue watching, and the newest videos and channels of each library.
- **Sorting and filters**: name, date, views and length; the genre filter lists the instance's categories.
- **Video page**: thumbnail, description, date, length, category and tags; **Go to channel** opens the video's channel; More like this shows other videos of the channel.
- **Subscribe** on a channel's page (the star, which reads *Subscribe* or *Unsubscribe* when focused): signed in, it is your account's subscription on the instance; as a visitor, the channel is followed on the TV (up to 100 per instance), and its newest videos join **Subscriptions** (each channel's eight newest, merged newest first). Subscribed channels are the favourite channels in **Favourites**.
- **Channels**: each opens with **Play** (carries on with a video stopped part-way, else the first one not yet watched), **Shuffle**, and its videos newest first, in parts of 100. Its videos play one after another, with **Previous** and **Next** in the player.
- **Several instances**: the top bar has a tab for every instance you keep, as the web app's sidebar has them: the current one is marked with a dot, OK on another switches to it from any page, and **+** adds another instance (or another account, or a visitor, on one already kept). Each keeps its own sign-in. Two accounts on one instance are told apart by the account, two instances with the same name by their addresses. *Switch server or account* (account menu) also opens *Who's watching?*, which names the instance under each person.
- **Sensitive videos**: videos their uploaders marked as sensitive (violence, nudity and the like) are left out of every list, as PeerTube does by default. **Show sensitive videos** (Settings) lists them, on every instance and in Sepia Search.
- **Image cache** (Settings): how much of the artwork the app shows is kept on the TV — none (memory only), 25, 50 (recommended, the default), 100 or 200 MB — with what is stored now, and a button to clear it. Lowering the limit frees the space at once.
- **Search** across the instance's videos and channels. With **Search all of PeerTube** on (Settings, off unless you turn it on), an **Across PeerTube** row adds the videos [Sepia Search](https://sepiasearch.org) finds on every instance it indexes; one the instance does not know opens and plays from its own instance, as a visitor (no like, channel link or account history for it). Sepia Search is run by Framasoft and sees what you search for; see [PRIVACY.md](PRIVACY.md).
- **Player** (Native Jelly's): hardware decoding of the instance's videos, web videos and HLS alike, federated ones included (their files are played from their own instance), at the largest resolution the quality limit in Settings allows.
- **Comments**: on a video's page, the footer's fourth column is **Comments**: how many there are and the newest one. OK on it opens a sheet of the newest 30, each with its author, date and how many replies it has, paged with UP/DOWN. The replies of the newest ten comments that have any (up to twenty each) are shown under them, indented. They are read-only.
- **Live streams**: a *Live* library lists the instance's live streams that are streaming now; one plays from its live HLS playlist near real time (about three segments behind its live edge, as PeerTube's own player), with no seeking; a live whose sound is a playlist of its own (PeerTube.org's) plays with it. One that has not started or has ended says it cannot be played.
- **Captions**: a video's captions are its subtitle tracks, in the player's Subtitles menu and the video page's *Audio & Subtitles*, chosen by your subtitle language preferences like any other. Ones made by speech recognition say *(auto)*.
- **Resolution**: on the video page, *Version* lists **Automatic** (the largest resolution the quality limit allows) and each resolution the video has.
- **Progress**: a video stopped part-way is listed under Continue watching and resumes. Signed in, it is kept in your account's watch history on the instance (so it survives the app closing, and shows on your other devices), and marking a video unwatched removes it from the history; as a visitor it is kept until the app closes. The instance counts your view, as with PeerTube's own player.
- **Playlists** (signed in): *Add to playlist* on a video's page puts it in one of your playlists, or a new private one; the editor renames a playlist, moves its videos and takes them out. Your playlists are the *Playlists* library. A video found with Sepia Search cannot be added.
- **Subscriptions and likes** (signed in): a channel's favourite star subscribes to it, and a video's likes it; Favourites lists the channels you follow and the videos you like, the most recently liked first.
- **GitHub and Ko-fi** (Settings → About): each opens a page with its address and a QR code to scan with your phone.
- **Magic Remote** pointing, from Native Jelly.

## Screenshots

| | |
| --- | --- |
| ![Home: the newest video as the hero, with its title, description and Play, the newest videos below](docs/screenshots/peertube-home.jpg) | ![The Videos tab: Recent, Trending, Local and Live, the newest videos and the whole list](docs/screenshots/peertube-videos.jpg) |
| **Home** | **Videos** |
| ![A video page: title, category, resolution, description, date, length and Play, more of the channel below](docs/screenshots/peertube-video.jpg) | ![The Comments sheet: the newest comment and its two replies indented under it](docs/screenshots/peertube-comments.jpg) |
| **A video's page** | **Comments, with replies** |
| ![A channel: its banner, description, number of videos, Play and Shuffle, its videos below](docs/screenshots/peertube-channel.jpg) | ![Search for "hubble": twelve videos and one channel](docs/screenshots/peertube-search.jpg) |
| **A channel** | **Search** |
| ![The player, paused, with the title, seek bar, time left and the captions, quality and more buttons](docs/screenshots/peertube-player.jpg) | |
| **The player** | |

These show *Demo Tube*, a made-up instance browsed as a visitor: the films are [Blender Studio](https://studio.blender.org)'s open movies, the science videos [ESA/Hubble](https://esahubble.org)'s Hubblecast episodes, both pictured by their own artwork under CC BY 4.0, and the comments are invented. [docs/screenshots/CREDITS.md](docs/screenshots/CREDITS.md) credits every picture.

## Requirements

- An LG TV on **webOS 4.0 (2018) or newer**.
- A PeerTube instance to watch: your own or any public one.

## Install on the TV

No root is needed.

- **Homebrew Channel**: add the repository `https://pustal.github.io/webos-repo/api/apps.json` (Homebrew Channel → Settings → Add repository), then install **Native PeerTube** from the list. Updates come through the same entry.
- **By hand**: download the `.ipk` from the [latest release](https://github.com/pustal/Peertube-Native-for-WebOS/releases/latest) and install it with the [Homebrew Channel](https://github.com/webosbrew/webos-homebrew-channel) or [dev-manager-desktop](https://github.com/webosbrew/dev-manager-desktop) (Developer Mode).

## How it works

Native Jelly's screens, stores and player speak Jellyfin: `/Items` queries, `PlaybackInfo` negotiations and `/Sessions` reports, all through one request door (`catalog::Client::jf_send`). Native Stash showed that a different server can sit behind that door: an adapter answers each request in the shape a Jellyfin server would send. Native PeerTube does the same with PeerTube's REST API (`/api/v1/…`), and everything above the door keeps working, and keeps its tests, unchanged.

| PeerTube | Shown in the app as |
| --- | --- |
| video | a title |
| channel, playlist | a series: its videos are the episodes |
| category | the genre filter |
| subscription | a channel's favourite, and the Subscriptions library |
| like | a video's favourite, and Favourites' movies |
| playlist | a series in the Playlists library |
| watch history | the resume point (kept until the app closes for a visitor) |
| instance | the server |

## Building

The build, the simulator and the test tiers are Native Jelly's, renamed; [docs/building.md](docs/building.md) has the whole story. In short:

```sh
make setup-env                                  # the webOS NDK (on x86_64 Linux it is built from source)
rustup toolchain install nightly --component rust-src --component clippy
make FLAVOR=stable RELEASE=1 ipk                # pkg/io.github.pustal.nativepeertube_<version>_arm.ipk
make check                                      # the host test suite
```

The screenshots above are rendered by the simulator, not photographed: `make screenshots-peertube` boots it once per scene in [tests/screenshots/peertube.json](tests/screenshots/peertube.json) against [tests/mock_peertube.py](tests/mock_peertube.py), the synthetic instance, and writes them with their credits (`SHOT_CHECK=1` renders each twice and compares). It needs `ffmpeg`, and no display.

The PeerTube adapter has its own tests:

```sh
cd rust-modules
cargo +nightly test --lib peertube
```

The brand artwork is drawn by a script, not exported from an editor:

```sh
python3 tools/mkbrand.py                                                  # assets/logo-master.png, assets/splash-master.png
python3 tools/mkicons.py assets/logo-master.png --splash=assets/splash-master.png
python3 tools/mkicons.py assets/logo-master.png --out-dir=pkg/dev --sizes=80,130 --badge=DEV
python3 tools/mkicons.py assets/logo-master.png --out-dir=pkg/nightly --sizes=80,130 --badge=NIGHTLY --badge-fill=#cdd3dd
```

## Project layout

```
rust-modules/src/peertube/ the PeerTube adapter: REST transport, sign-in, conversion, the request
                          gateway, channels and playlists as series, playlist editing, the
                          account's features,
                          media paths and playback reports (see its mod.rs)
rust-modules/src/         the application, from Native Jelly: screens, stores, player, UI framework
src/                      the C boot shim and the Starfish media seam
locales/                  the interface's text, per language
assets/                   the logo and splash masters, drawn by tools/mkbrand.py
pkg/                      what goes into the .ipk: appinfo.json, icons and splash (tools/mkicons.py), fonts
docs/                     Native Jelly's engineering documents, plus this project's release notes
```

## Licence

Native PeerTube is licensed under [GPL-3.0-or-later](LICENSE), like Native Stash, Native Jelly and PlxNative it is built on; see [LICENSING.md](LICENSING.md), [TRADEMARKS.md](TRADEMARKS.md) and the [credits](docs/credits.md). Third-party components and their licences are listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

PeerTube is a trademark of Framasoft. The app's icon is original artwork, not PeerTube's logo. Native PeerTube is not affiliated with, endorsed by, or sponsored by Framasoft or the PeerTube project, the Native Jelly or PlxNative developers, or LG Electronics.

## Support

Native PeerTube is free and open source ([github.com/pustal/Peertube-Native-for-WebOS](https://github.com/pustal/Peertube-Native-for-WebOS)). If it's useful to you, please consider [buying me a Ko-fi](https://ko-fi.com/pustal). Thank you!
