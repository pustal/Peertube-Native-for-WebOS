# Credits, licence and trademarks

## Native Jelly

Native PeerTube is built on [Native Jelly](https://github.com/sostk/native-jelly), the native Jellyfin
client for LG webOS televisions by **sostk**. Native PeerTube keeps its player, its GPU-drawn interface
and nearly all of its architecture, and answers its Jellyfin requests from a PeerTube instance
instead (`rust-modules/src/peertube/`). Thank you for making it available to build on.

## PlxNative

Native Jelly is in turn built on [PlxNative](https://github.com/GLinnik21/plx-native), the native
Plex client for LG webOS televisions created by **Gleb Linnik** ([GLinnik21](https://github.com/GLinnik21)).
Its native player, its GPU-drawn interface and much of its architecture and implementation are
PlxNative's work.

The Native Jelly and PlxNative names, artwork and branding remain their authors'; Native PeerTube
claims none of them.

## Native PeerTube and PeerTube for webOS

Native PeerTube began as a copy of [Native PeerTube](https://github.com/pustal/Peertube-Native-for-WebOS), the
same author's native client for Stash, and answers requests the way Native PeerTube's Stash adapter
does. It follows [PeerTube for webOS](https://github.com/pustal/Peertube-for-WebOS), the same
author's web client for PeerTube: its logo and the features it is being built up to match.

## Third-party components

Native PeerTube contains or builds on third-party components (FFmpeg, libass, FreeType, HarfBuzz,
fonts and Rust crates, among others). Their licences and notices are in
[THIRD-PARTY-NOTICES.md](../THIRD-PARTY-NOTICES.md) and [licenses/](../licenses/). Please retain
them when redistributing Native PeerTube.

The optional HBR support for rooted TVs uses the `earc_route` kernel module (GPL-2.0-only), from
[dts_restore_plus](https://github.com/josippapez/dts_restore_plus) with a webOS 6 patch by
[Mokto](https://github.com/Mokto). It is not part of the Native PeerTube package; its complete source
is in [companion/hbr/earc_route/](../companion/hbr/earc_route/).

## Licence

Native PeerTube is licensed under [GPL-3.0-or-later](../LICENSE); see [LICENSING.md](../LICENSING.md).

## Trademarks

See [TRADEMARKS.md](../TRADEMARKS.md). Native PeerTube is not affiliated with, endorsed by, or
sponsored by Framasoft or the PeerTube project, the Native Jelly or PlxNative developers, or LG
Electronics.
