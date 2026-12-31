# TV test list

What to try on a real LG TV, release by release. The PeerTube adapter is
checked by the host test suite (`make check`), which feeds it recorded PeerTube
answers but never plays a video. This list keeps track of what still needs a TV.

Tick an item when it works on the TV (note the TV model and webOS version next to
the release heading). If it fails, open an issue and link it on the item's line;
the event log (`/tmp/nativepeertube-events.log` on the TV) names every request the
app could not answer, as `peertube: …` lines.

Items are in the order they are easiest to reach. ★ marks the ones most likely to
behave differently on a TV than in the tests: hardware video decoding, files
served from another host, the remote's own keys, memory, and the app being
suspended and resumed.

Good instances to try: a small one, a large federated one, and one known to serve
**only HLS** (most recent instances; check a video's files in the web interface's
download dialog: "HLS" only, no "Web video").

## 1.0.0 — first stable release

TV: · webOS:

The same build as 0.18.2, renumbered; nothing new to try. Installing from the Homebrew Channel:

- [ ] With https://pustal.github.io/webos-repo/api/apps.json added as a repository, Native
      PeerTube is listed, installs, and updates an installed 0.18.x in place (same id).

## 0.18.2 — videos at the network's speed

TV: · webOS:

- [ ] ★ The KDE documentary on tube.kockatoo.org (or any HLS video that stuttered) at its
      highest resolution: plays without stopping; Stats for nerds' Network row near what the TV
      downloads, Buffer growing past a second.
- [ ] ★ Seeking to the middle of that video, and back: picture within a few seconds each time.
- [ ] ★ A web video (MP4) and a live stream: play as in 0.18.1.
- [ ] ★ makertube.net's Home: first start draws its rows within a few seconds (Trending may join
      later); after quitting and starting again, every row draws at once.
- [ ] Settings → Delete all local data, then Home: rows are asked for again.

## 0.18.1 — connections kept

TV: · webOS:

- [ ] ★ Home on PeerTube.org (cold start): time until its rows show, and until their pictures
      show; compare with 0.18.0.
- [ ] ★ A video that stutters: Stats for nerds (player's … menu) photographed while it does —
      the Buffer and network rows. Then the same video at 480p (video page → Version): smooth?
- [ ] Switching instance tab, then back: quicker the second time.
- [ ] Signing in, and Plex-style key-mode (no clock) paths unchanged: sign in still works.

## 0.18.0 — lives, split-audio videos, visitor subscriptions

TV: · webOS:

- [ ] ★ A **live on PeerTube.org** (Videos → Live) plays, with sound, near real time, for a few
      minutes without dropping the sound.
- [ ] ★ A recent **PeerTube.org video** (most have their sound apart) plays without stuttering; a
      jump to the middle resumes within a couple of seconds; the sound stays in step after seeks.
- [ ] A **portrait** video plays.
- [ ] Starting a video: how long the screen freezes before the player appears (note it).
- [ ] ★ As a visitor, a channel's page: the star reads *Subscribe* when focused; OK fills it and it
      reads *Unsubscribe*; *Subscriptions* appears in Videos with the channel's newest videos;
      Favourites lists the channel. After a restart, still there. Unsubscribing undoes it.
- [ ] Signed in, Subscribe is the account's subscription (check on the web).
- [ ] A video's page has **Go to channel**; it opens the channel.
- [ ] Delete all local data forgets the followed channels.

## 0.17.1 — pictures on PeerTube.org; the search field

TV: · webOS:

- [ ] ★ On **PeerTube.org**, Home's rows fill with pictures within a few seconds, and the banner's
      backdrops appear; switching to it from another instance's tab is no slower than that.
- [ ] On an older instance (Framatube, say), cards and backdrops look as in 0.17.0.
- [ ] The Search tab opens on a field drawn as a box, brighter while focused; OK on it opens the
      keyboard.
- [ ] Sepia Search results still show their pictures.

## 0.17.0 — instance tabs, sensitive videos, image cache

TV: · webOS:

- [ ] ★ **With Native Jelly installed too**: sign in to an instance with an account, restart the app:
      still signed in? Change a setting, restart: kept? (0.16.x shared Native Jelly's storage.)
- [ ] ★ Updating from 0.16.1 keeps your instances and sign-ins.
- [ ] The top bar shows a tab per kept instance after Favourites, the current one with a dot, then **+**.
- [ ] ★ OK on another instance's tab switches to it and its Home loads (no lasting *Loading your
      library…*); the dot moves; back again works.
- [ ] **+** opens *Add server or account*; adding one adds its tab.
- [ ] Two instances named the same show their addresses; two accounts on one show the account.
- [ ] Settings → **Show sensitive videos**, off: no video marked sensitive in Recent, Trending,
      search or a channel. On: they appear (try an instance that has some), Sepia Search too.
- [ ] Settings → **Image cache**: shows the limit (50 MB) and what is stored; Clear empties it;
      *Don't store* keeps none after a restart; the choice survives a restart.

## 0.16.1 — an account is optional; refused sign-ins

TV: · webOS:

- [ ] ★ The sign-in step shows **Continue as a visitor** under Sign in; it opens Home without an
      account, even with something typed in the fields.
- [ ] ★ Sign in to **PeerTube.org** with an account: Home opens with your account (your initial on
      the avatar), or the sign-in step shows *Password accepted, but the server would not open your
      account (error N)*. **Note N.**
- [ ] The account menu always offers **Switch server or account**; it opens *Who's watching?*.
- [ ] A wrong password says to check it, or continue as a visitor.

## 0.16.0 — suggested instances

TV: · webOS:

- [ ] ★ The first step (or *Add server or account*) lists **Popular instances** under Connect:
      PeerTube.org and TROM Videos first, then the directory's, each with its address, videos and
      languages. The heading shows which rows of how many are shown.
- [ ] DOWN past the last row shown scrolls the list; UP scrolls back; focus never leaves the panel.
- [ ] OK on a suggestion connects to it and moves on to the sign-in, as typing its address does.
- [ ] With the network to the directory blocked (or offline), the list is PeerTube.org, TROM Videos
      and Framatube, and the heading says the directory is unreachable.
- [ ] The hint under the field no longer asks for a port.

## 0.15.1 — titles as text, PeerTube's words

TV: · webOS:

- [ ] ★ Home's hero and a video's page show the video's **title as text**, not its thumbnail in a
      box where the title belongs.
- [ ] The words are PeerTube's: a video's page says *Video* (not *Scene*), a channel's says
      "*N* videos" and its menu *Go to Channel*; *New video* on a new one; the Videos filter's
      *Tag* row (if shown) says *Tag*, not *Studio*.
- [ ] Favourites, empty: it speaks of liked videos and subscribed channels.

## 0.15.0 — Native Stash's adapter removed

TV: · webOS:

- [ ] ★ The app starts, browses, signs in and plays as in 0.14.0.
- [ ] Settings: every row opens; nothing is missing that was there before (no Stash section or PIN
      lock was ever shown).
- [ ] A video's page: its buttons (Play, Restart, Playlist, Favourite…) are all there and work.

## 0.14.0 — comment replies

TV: · webOS:

- [ ] ★ A video whose comments have replies: in the Comments sheet, the replies sit under their
      comment, indented, in order, each with its author and date.
- [ ] A long thread pages with UP/DOWN like the rest; the rail follows; BACK closes.
- [ ] The video page opens about as quickly as before (the replies come with it).
- [ ] A video found with Sepia Search shows its replies too.

## 0.13.0 — liked videos in Favourites

TV: · webOS:

- [ ] ★ Signed in, star (like) two videos, then open Favourites: both are in its Movies row, the
      most recently liked first, beside the subscribed channels.
- [ ] Unstar one (on its page or from Favourites): it leaves the row, and is no longer liked on the
      instance.
- [ ] A like made in the instance's web interface shows up too.
- [ ] As a visitor, Favourites is empty and says so.

## 0.12.0 — pinned channels after a restart

TV: · webOS:

- [ ] ★ Pin a channel to Home, close the app fully, open it again: the pinned channel shows its
      picture and opens straight away, before any listing has shown it.
- [ ] Settings → Delete all local data, then open the app again: a pin made after that still works,
      and nothing from before is left (the event log says "0 channels known from earlier runs").

## 0.11.0 — videos with split audio

TV: · webOS:

- [ ] ★ A video from an instance on PeerTube 7.1 or newer with split audio on (its download
      dialog lists the resolutions and an "Audio only" file): it plays, picture and sound in step.
      The event log says "split-audio rendition laid out as one file".
- [ ] ★ Seek forwards and back: picture and sound both resume at the new place, in step.
- [ ] The video page's *Version* lists every resolution, and each plays with its sound.
- [ ] It plays to the end, the playbar the video's full length; resume part-way works.
- [ ] A video from an instance without split audio still plays as before.

## 0.10.0 — lives near real time

TV: · webOS:

- [ ] ★ A live streaming now: it starts within about three segments (typically 10–20 s) of the
      instance's web player, not about a minute behind.
- [ ] It keeps playing without stalling for several minutes after the start.
- [ ] An ended live's replay, and an ordinary video, still start from the beginning (or resume).

## 0.9.0 — two-factor sign-in

TV: · webOS:

- [ ] ★ An account with two-factor authentication on (https instance): after the username and
      password, **Enter your code** opens with its field and the keyboard up.
- [ ] Typing the code your app shows (with or without its space) signs in.
- [ ] A wrong or stale code says so, empties the field, and the current one then works.
- [ ] BACK from the code returns to the password, still filled in; a wrong password there still
      says to check the username and password.
- [ ] An account without two-factor signs in as before, with no code step.
- [ ] After a day, the account is still signed in: renewing its sign-in needs no code.

## 0.8.0 — adding to playlists

TV: · webOS:

- [ ] ★ Signed in, a video's page offers **Add to playlist**; as a visitor it does not, nor does a
      video found with Sepia Search.
- [ ] ★ It lists your account's playlists (Watch later among them, if the instance lists it); picking
      one adds the video, and the video shows in that playlist in the *Playlists* library.
- [ ] Adding a video already in the playlist says it is already there, and adds nothing.
- [ ] **New playlist** with a name: it appears on the instance's web interface as **private**,
      holding the video.
- [ ] In the editor: rename a playlist, move a video up and down, take one out; the web interface
      agrees after each.
- [ ] ★ Comments (the 0.7.0 list below) now actually show: this release fixes their lookup.

## 0.7.0 — comments

TV: · webOS:

- [ ] ★ A video with comments: its page's footer shows **Comments** (where Accessibility was),
      with how many there are and the newest one's author and first lines.
- [ ] ★ Focus reaches it: DOWN from the About card (or RIGHT from Languages), and UP goes back
      to the card. It lifts like the Languages column.
- [ ] ★ OK on it opens the **Comments** sheet: the video's title, the count, and the newest
      comments, each with author, date and replies. UP/DOWN page it; the rail moves; BACK closes.
- [ ] Long comments wrap and keep their paragraphs; links and mentions read as plain text, and
      `&`, quotes and emoji show as themselves.
- [ ] A video with more than 30 comments: the sheet's footer says it shows the newest 30.
- [ ] A video with none says "No comments yet" and the column is not a stop.
- [ ] A video whose author turned comments off says "Comments are turned off".
- [ ] A channel's video (opened from a channel, as an episode) has its comments too.
- [ ] A video found with Sepia Search: its comments come from its own instance.
- [ ] Opening a video page is not noticeably slower than in 0.6.0.

## 0.6.0 — live streams

TV: · webOS:

You need an instance with a live stream running (the instance's web interface lists them under
*Lives*; a large instance usually has one). Note the time you test: lives come and go.

- [ ] ★ Home and the library list show **Live**; it lists the lives streaming now.
- [ ] ★ Opening one and pressing Play **plays it**: picture and sound, and it keeps going past
      the first minute (the playlist is refreshed). The event log shows `hls: segmented demux
      start` and no `UnsupportedTag`.
- [ ] How far behind the instance's own web player it is (a minute at most is expected).
- [ ] The progress bar shows no length, and seeking does not jump (a live has no seeking).
- [ ] Stopping and playing it again starts near the live point again.
- [ ] A live that has ended while you watch: the player ends cleanly, no crash.
- [ ] A permanent live that is not streaming (or a live not started yet) says it cannot be played,
      and the event log says `is not streaming (state 4)` (or 5 for ended).
- [ ] A live on an instance that keeps its lives on object storage plays too.
- [ ] Regression: with *Enable direct play* off in Settings (or a file the TV cannot decode
      directly), an ordinary video still plays (it is now named by a path of the app's own shape;
      the event log shows no `api_key` going to the file's host).

## 0.5.0 — captions, resolutions

TV: · webOS:

You need a video with captions (PeerTube shows a *CC* in its player) and one with several
resolutions; most transcoded videos have several.

### Captions

- [ ] ★ A video with captions: the player's Subtitles menu lists them by language. Choosing one
      shows it, **in time** with the speech; Off hides it.
- [ ] The video page's *Audio & Subtitles* lists them too, and the choice carries into the player.
- [ ] With a preferred subtitle language set (Settings → Subtitles) that the video has, that
      caption comes on by itself.
- [ ] A caption made by speech recognition is named "… (auto)".
- [ ] An HLS-only video's captions work as a web video's do.
- [ ] A video found with Sepia Search (0.4.0): its captions come from its own instance and show.
- [ ] A video without captions plays as before; the event log shows no error about captions.

### Resolution

- [ ] ★ The video page of a video with several resolutions shows **Version**: *Automatic*, then
      each resolution, largest first.
- [ ] ★ Picking a smaller one (say 480p) plays that file (the player's info panel shows 480 lines;
      the event log names the `-480` file).
- [ ] *Automatic* follows the quality limit in Settings, as before.
- [ ] A video with one resolution shows no Version pill.

## 0.4.0 — several instances, Sepia Search

TV: · webOS:

### Several instances

- [ ] Account menu → **Add server or account** opens the sign-in at the address, with the
      instance in use under *Recent*. BACK there returns to the instance in use, signed in as
      before.
- [ ] ★ Sign in to a **second instance** (or as a visitor there): Home shows its libraries,
      not the first one's. Its videos play.
- [ ] *Who's watching?* lists both, and the footer names the instance of the focused person.
      Picking the first one switches back; its sign-in still works (no password asked).
- [ ] Continue watching and resume are each instance's own: a video stopped on one does not
      show on the other.
- [ ] **Add server or account** with *Recent* adds a second account (or a visitor) on the same
      instance; switching between the two works.
- [ ] ★ Close the app and open it again: every kept instance and sign-in is still there.
- [ ] Sign out of one: the others stay.

### Sepia Search (Settings → Search all of PeerTube)

- [ ] With the switch **off** (the default), Search shows only the instance's Videos and
      Channels, and the event log shows no `sepiasearch.org` request.
- [ ] ★ Turn it on and search: an **Across PeerTube** row follows, with pictures.
- [ ] ★ Open a video from that row that the instance in use does not know: its page shows its
      description, date and length; it **plays** (from its own instance).
- [ ] Seeking and resume work for it during this run; it shows under Continue watching.
- [ ] Its favourite star does nothing harmful (a like is not possible for it).
- [ ] With the switch on and no network to Sepia (or Sepia down), the instance's own results
      still show.

## 0.3.0 — HLS-only videos

TV: · webOS:

- [ ] ★ **An HLS-only video plays** (no web videos on its instance). The event log
      shows `peertube: 720p HLS file indexed: … fragments` and the player log
      `ff: fragment index from the HLS playlist (use_mfra_for=pts)`.
- [ ] ★ It **starts about as fast as a web video**: no long wait before the first
      picture (the index means the file is not walked fragment by fragment).
- [ ] ★ **Seeking** in a long HLS-only video lands where asked, forwards and back,
      and the progress bar shows the **whole length**, not four seconds.
- [ ] It plays to the end, and Next (in a channel) carries on.
- [ ] Resume and Continue watching work for it as for a web video.
- [ ] With a quality limit set in Settings, a smaller resolution is played (the
      file name ends in `-720-fragmented.mp4`, `-480-fragmented.mp4`…).
- [ ] An HLS video **federated** from another instance (its files on that
      instance's host or object storage) plays.
- [ ] On an instance that keeps both, the **web video** is still the one played
      (the file name has no `-fragmented`).
- [ ] A live stream still says it cannot be played, cleanly.

## 0.2.0 — signing in

TV: · webOS:

- [ ] ★ **Sign in with a username and password** on an instance where you have an
      account; the account's name shows in the app.
- [ ] A wrong password is refused with the "did not work" message.
- [ ] An account with two-factor authentication is refused, and the event log says
      why.
- [ ] On a plain `http://` instance, the app asks once before sending the password.
- [ ] The **Subscriptions** library lists the newest videos of the channels you follow.
- [ ] Favourite (star) a channel: you are subscribed to it on the instance (check in
      a web browser), and it shows under Favourites. Unstar it: unsubscribed.
- [ ] Favourite (star) a video: it is liked on the instance. Unstar: the like goes.
- [ ] The **Playlists** library lists your playlists, Watch later included; each
      opens with Play and Shuffle and its videos in the playlist's order.
- [ ] ★ Stop a video part-way, **close the app**, open it again: Continue watching
      still lists it, and it resumes where you stopped. The instance's web interface
      shows the same point in your history.
- [ ] A video stopped part-way in a web browser shows under Continue watching on the
      TV and resumes there.
- [ ] Mark a video unwatched: it leaves your history on the instance (PeerTube 6 or
      newer).
- [ ] ★ **A day later** (the access token lives a day), the app still works without
      signing in again: the sign-in renewed itself. After a restart too.
- [ ] Signing out, then back in as a visitor (both fields empty), still works.

## 0.1.0 — first release: browse without an account, play web videos

TV: · webOS:

### Installing and signing in

- [ ] The ipk installs from the Homebrew Channel or with `ares-install`, and the
      icon (the 3D TV on three peers) shows in the launcher, with the splash on
      launch.
- [ ] Sign in with the instance's address only (`videos.example.org`, no `https://`
      and no port): the app finds it over HTTPS on 443.
- [ ] Username and Password left empty sign in as a visitor.
- [ ] A username or password is refused with the "not available yet" message
      (signing in comes in a later version).
- [ ] An address that is not a PeerTube instance (any other website) says so.
- [ ] No Quick Connect button, no Playlists tab.

### Browsing

- [ ] The Videos tab holds three libraries, **Recent**, **Trending** and **Local**,
      each in its own order (newest, trending, newest of the instance's own).
- [ ] The Channels tab lists the instance's channels with their avatars.
- [ ] Home: the Recent, Trending, Local and New Channels rows fill in, with
      thumbnails.
- [ ] A library's sort menu (name, date, views, length) changes the order.
- [ ] The genre filter lists the instance's categories and filters by them.
- [ ] A video's page: thumbnail and backdrop, description, date, length, category,
      tags, and the channel's name, which opens the channel.
- [ ] More like this on a video's page shows other videos of its channel.
- [ ] Search finds videos and channels.
- [ ] ★ A long library scrolls and keeps loading (pages of 100), with no blank
      thumbnails; the instance's rate limit (50 calls in 10 s) is not hit.
- [ ] Sensitive videos follow the instance's own policy for visitors.

### Playing

- [ ] ★ **A video plays** (direct play of a web video: H.264 and AAC in MP4).
- [ ] ★ **A federated video plays** (its file on another instance's host).
- [ ] ★ A video whose instance keeps its files on object storage (another host)
      plays.
- [ ] ★ Seeking, pausing and the progress bar, in a long video (range requests on
      the file).
- [ ] With a quality limit set in Settings, a smaller resolution is played (check
      the playback diagnostics: the file name ends in `-720.mp4`, `-480.mp4`…).
- [ ] (An HLS-only video: see 0.3.0.)
- [ ] A live stream does the same.
- [ ] ★ A WebM original (on an instance that keeps originals) plays or says it
      cannot, cleanly.

### Progress (kept until the app closes)

- [ ] Stopping part-way: the video appears under Continue watching, and opening it
      again offers to resume.
- [ ] Watching to the end marks it watched (and it leaves Continue watching).
- [ ] Mark watched / unwatched from a video's menu.
- [ ] After closing and reopening the app, Continue watching is empty (expected
      until signing in keeps progress on the instance).
- [ ] The video's view count on the instance goes up after watching it (check in a
      web browser).

### Channels

- [ ] A channel opens with **Play**, **Shuffle** and its videos newest first.
- [ ] A channel with more than 100 videos is split into parts (*1–100*,
      *101–200*…) and opens quickly.
- [ ] Play starts a video stopped part-way, else the first not yet watched.
- [ ] ★ Videos then play one after another; **Previous** and **Next** in the
      player.
- [ ] A channel reached from a video's page (its name) opens.

### The rest of the app

- [ ] Settings → About: GitHub and Ko-fi each open a page with a QR code.
- [ ] Settings has no Stash server section and no PIN lock (both removed in 0.15.0).
- [ ] ★ Magic Remote: pointing and clicking works alongside the D-pad.
- [ ] ★ Suspend and resume (Home button, then back to the app) keeps the page and
      playback position.
