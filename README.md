<p align="center"><img src="pkg/icon160.png" width="128" alt="Native PeerTube icon"></p>

# Native PeerTube

An unofficial, **native** [PeerTube](https://joinpeertube.org) client for LG webOS TVs. Its interface is drawn directly on the TV's GPU instead of in a web page, and video goes straight to the TV's own hardware decoder, the same one the built-in apps use.

It is the native sibling of [PeerTube for webOS](https://github.com/pustal/Peertube-for-WebOS), the web-app client, and is built the same way as [Native Stash](https://github.com/pustal/native-stash-webos): on [Native Jelly](https://github.com/sostk/native-jelly), sostk's native Jellyfin client, which is itself built on [PlxNative](https://github.com/GLinnik21/plx-native) by Gleb Linnik. Their player and interface do the heavy lifting; Native PeerTube teaches them to talk to PeerTube.

If you enjoy it, please consider [buying me a Ko-fi](https://ko-fi.com/pustal).

## Status

Native PeerTube is **just starting**. The repository is a copy of Native Stash with its own name and artwork; the package id moves to `io.github.pustal.nativepeertube` with the first build, and the PeerTube adapter is being written. Until stage 1 lands, there is no release to install.

| Stage | What | State |
| --- | --- | --- |
| 0 | The project: name, logo, splash and icons (the package id follows with the first build) | **done** |
| 1 | Pick an instance and browse it without an account: Home rows (trending, recent, local), video pages, channels, search on the instance. Playback of the instance's **web videos** (plain MP4 files) with resume | planned |
| 2 | Signing in (username and password, through PeerTube's own OAuth): subscriptions, watch history and resume saved to your account, playlists, likes | planned |
| 3 | Playback of **HLS-only** instances (fragmented MP4 with byte ranges, which the player cannot read yet), and choosing the resolution | planned |
| 4 | Several instances side by side, as in PeerTube for webOS, and Sepia Search across the federation | planned |
| 5 | Comments, captions, live streams | planned |

Nothing has been tried on a television yet: the [TV test list](docs/tv-test-list.md) keeps track of what still needs one.

### Why web videos first

PeerTube serves video in two ways: **web videos** (one MP4 file per resolution) and **HLS** (one fragmented MP4 file per resolution, played as byte ranges of that file). The player inherited from Native Jelly plays MP4 files directly, and its HLS reader deliberately takes only MPEG-TS segments. Many instances keep web videos on, so stage 1 plays those; stage 3 teaches the player PeerTube's HLS, after which instances that serve only HLS work too.

## Planned features

What the stages above add up to, so you know where this is going. None of it is in the app yet.

- **Browse any instance without an account**: trending, recently added and local videos, categories, channels and their playlists.
- **Video page**: thumbnail, title, channel, description, tags, views, likes and duration, and more from the same channel.
- **Player** (Native Jelly's): hardware decoding, the resolution limit from Settings, and the **colour buttons** of the other pustal apps (Red from the start, Green previous, Yellow pause, Blue next).
- **Your account**: subscriptions, watch history and the resume point kept on your instance, so they follow you to the web interface and other apps; your playlists; likes.
- **Several instances** at once, each with its own sign-in.
- **Search** on the instance, and across the federation through Sepia Search.
- **GitHub and Ko-fi** (Settings → About): each opens a page with its address and a QR code to scan with your phone.

## Requirements

- An LG TV on **webOS 4.0 (2018) or newer**.
- A PeerTube instance to watch: your own or any public one.

## Install on the TV

No root is needed. Once the first release is out:

- **Homebrew Channel**: add the repository `https://pustal.github.io/webos-repo/api/apps.json` (Homebrew Channel → Settings → Add repository), then install **Native PeerTube** from the list. Updates come through the same entry.
- **By hand**: download the `.ipk` from the [latest release](https://github.com/pustal/Peertube-Native-for-WebOS/releases/latest) and install it with the [Homebrew Channel](https://github.com/webosbrew/webos-homebrew-channel) or [dev-manager-desktop](https://github.com/webosbrew/dev-manager-desktop) (Developer Mode).

## How it works

Native Jelly's screens, stores and player speak Jellyfin: `/Items` queries, `PlaybackInfo` negotiations and `/Sessions` reports, all through one request door (`catalog::Client::jf_send`). Native Stash showed that a different server can sit behind that door: an adapter answers each request in the shape a Jellyfin server would send. Native PeerTube does the same with PeerTube's REST API (`/api/v1/…`), and everything above the door keeps working, and keeps its tests, unchanged.

| PeerTube | Shown in the app as |
| --- | --- |
| video | a title |
| channel, playlist | a series: its videos are the episodes |
| account | a person (the uploader) |
| watch position | the resume point |
| instance | the server |

## Building

The build, the simulator and the test tiers are Native Jelly's, renamed; [docs/building.md](docs/building.md) has the whole story. In short:

```sh
make setup-env                                  # the webOS NDK (on x86_64 Linux it is built from source)
rustup toolchain install nightly --component rust-src --component clippy
make FLAVOR=stable RELEASE=1 ipk                # pkg/io.github.pustal.nativepeertube_<version>_arm.ipk
make check                                      # the host test suite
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
rust-modules/src/         the application, from Native Jelly: screens, stores, player, UI framework
                          (the PeerTube adapter will live in rust-modules/src/peertube/)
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
