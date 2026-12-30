#!/usr/bin/env python3
"""A synthetic PeerTube instance for the README screenshots: `make screenshots-peertube`.

    python3 tests/mock_peertube.py --port 9300          # serve on 127.0.0.1:9300 until stopped
    python3 tests/mock_peertube.py --prepare            # fetch and derive its pictures, then exit

It answers the PeerTube REST API the app's adapter (`rust-modules/src/peertube/`) calls, for a
visitor, from a fixed little instance, "Demo Tube":

* **Blender Studio**, a channel of Blender Studio's open films, each pictured by its project's own
  header artwork, with summaries written for this library;
* **ESA/Hubble**, a channel of Hubblecast episodes, pictured by their own video frames, titled and
  summarised with ESA/Hubble's own texts;
* a handful of comments, with replies, under one film, written for this library by invented
  viewers.

Every picture is one of the demo library's pinned assets (`tests/demo_library/assets.json`,
fetched and hash-checked by `--prepare`, which fetches only these), resized here with ffmpeg into the cache
(`$NJ_DEMO_CACHE/peertube`); `docs/screenshots/CREDITS.md` names each source and its licence. A
video "plays" a clip of its own picture held still for its length: no film is copied.

**An account**, for trying the signed-in paths: `demo` with the password `demo` signs in through
PeerTube's OAuth password grant (`/oauth-clients/local`, `/users/token`), and its token reads
`/users/me` and the signed-in lists (subscriptions, history, likes, its playlists: all empty but
one subscription). `--fail-me STATUS` makes `/users/me` answer that status instead, as an instance
that refuses it would; `--refuse-token` grants tokens that every signed-in request (and a refresh)
then refuses. Nothing a screenshot scene asks for needs the account.

Times are pinned (`NOW`), so every run answers byte-identically. A request it cannot answer is
answered 404 and recorded in the server's `unknown` (printed as `UNHANDLED <path>` when run on its
own), which the screenshot driver treats as a failure.
"""
import argparse
import datetime
import hashlib
import http.server
import importlib.util
import json
import pathlib
import subprocess
import threading
import time
import urllib.parse

ROOT = pathlib.Path(__file__).resolve().parent.parent
# The cache and the pinned sources. tools/demo_library.py shares its name with the
# tests/demo_library package, so it is loaded by path under another name (as tools/screenshots.py
# does) rather than through sys.path.
_spec = importlib.util.spec_from_file_location("demo_library_tool", ROOT / "tools" / "demo_library.py")
demo_library = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(demo_library)

#: The instant every date is measured from: midday on Monday 2026-09-21, UTC.
NOW = datetime.datetime(2026, 9, 21, 12, tzinfo=datetime.timezone.utc)

INSTANCE = {"name": "Demo Tube", "shortDescription": "A small PeerTube instance of open films and science videos."}

#: PeerTube's own category numbers.
FILMS, SCIENCE = (2, "Films"), (15, "Science & Technology")
CATEGORIES = {1: "Music", 2: "Films", 3: "Vehicles", 4: "Art", 5: "Sports", 6: "Travels", 7: "Gaming",
              8: "People", 9: "Comedy", 10: "Entertainment", 11: "News & Politics", 12: "How To",
              13: "Education", 14: "Activism", 15: "Science & Technology", 16: "Animals", 17: "Kids",
              18: "Food"}

CHANNELS = [
    {"id": 1, "name": "blender_studio", "displayName": "Blender Studio", "asset": "bs-sprite-fright-header",
     "description": "Open films made with free software, released under Creative Commons."},
    {"id": 2, "name": "esa_hubble", "displayName": "ESA/Hubble", "asset": "hubblecast-heic2021a",
     "description": "Hubblecast: short films about the discoveries of the NASA/ESA Hubble Space Telescope."},
]

#: Blender Studio's open films: (asset, title, year, minutes, summary written for this library).
FILMS_LIST = [
    ("bs-sprite-fright-header", "Sprite Fright", 2021, 10, "A school trip into the woods goes wrong when a group of teenagers meets the small, mossy creatures who live there."),
    ("bs-charge-header", "Charge", 2022, 4, "In a frozen, energy-starved future, an old man guards the last working charging station against a desperate thief."),
    ("bs-wing-it-header", "Wing It!", 2023, 4, "A bird and a cat, a rickety rocket and a launch that nobody quite planned."),
    ("bs-spring-header", "Spring", 2019, 8, "A shepherd girl and her dog climb into the mountains to face the ancient spirits that hold back the season."),
    ("bs-coffee-run-header", "Coffee Run", 2020, 3, "A young woman races through the city on her morning coffee run, chasing more than caffeine."),
    ("bs-sintel-header", "Sintel", 2010, 15, "A lone young woman crosses frozen wastes in search of the baby dragon she raised."),
    ("bs-cosmos-laundromat-header", "Cosmos Laundromat", 2015, 12, "A sheep on a lonely island is offered a strange deal by a mysterious salesman."),
    ("bs-hero-header", "Hero", 2018, 4, "A short showcase of hand-drawn animation inside a 3D world, made with Grease Pencil."),
    ("bs-glass-half-header", "Glass Half", 2015, 3, "Two art critics in a gallery argue about a painting, and the argument gets out of hand."),
    ("bs-caminandes-3-header", "Caminandes 3: Llamigos", 2016, 3, "Koro the llama meets a penguin with designs on the same berries."),
    ("bs-elephants-dream-header", "Elephants Dream", 2006, 11, "Two men explore a vast, strange machine, each seeing something different in it."),
    ("bs-singularity-header", "Singularity", 2026, 5, "A short film about a robot learning to see the world for the first time."),
]

#: The Hubblecast episodes among the fetched assets, by the demo library's own catalog.
HUBBLE_ASSETS = [
    "hubblecast-heic1813a", "hubblecast-heic1620a", "hubblecast-heic1808a",
    "hubblecast-heic1814a", "hubblecast-hubblecast126a", "hubblecast-hubblecast98a", "hubblecast-hubblecast87a",
    "hubblecast-heic1921b", "hubblecast-hubblecast102a", "hubblecast-heic1916a", "hubblecast-heic2013a",
    "hubblecast-heic1518a", "hubblecast-heic2021a", "hubblecast-hubblecast121b",
]

#: Comments under the first film, by invented viewers: (author, display name, text, minutes ago, replies).
COMMENTS = [
    ("mossfan", "Ines", "The little mushroom creatures are the best part. I watched it three times in a row.", 90, [
        ("treehouse", "Tomás", "Same here, the sound design in the forest is wonderful."),
        ("mossfan", "Ines", "Yes! You can hear every leaf."),
    ]),
    ("pixelpush", "Mara", "Amazing to see this made entirely with free software.", 300, [
        ("nodegraph", "Kenji", "And the production files are open too, if you want to see how a shot was built."),
    ]),
    ("lunchbreak", "Sam", "Perfect length for a coffee break.", 1440, []),
    ("framebyframe", "Aiko", "The way the light comes through the trees in the opening shot is beautiful.", 2880, []),
]

CACHE = demo_library.cache_dir() / "peertube"
#: The demo library's pinned sources, and its catalog (the Hubblecast episodes' titles and texts).
ASSETS = json.loads((ROOT / "tests" / "demo_library" / "assets.json").read_text())["assets"]
CATALOG = json.loads((ROOT / "tests" / "demo_library" / "catalog.json").read_text())


def _ffmpeg(args):
    subprocess.run(["ffmpeg", "-hide_banner", "-loglevel", "error", "-y", "-threads", "1"] + args, check=True)


def derive(asset, kind):
    """The picture `kind` (thumbnail 560x315, preview 1280x720, banner 1920x317, avatar 240x240) of
    `asset`, made once into the cache: a centred cover crop, JPEG."""
    sizes = {"thumbnail": (560, 315), "preview": (1280, 720), "banner": (1920, 317), "avatar": (240, 240)}
    w, h = sizes[kind]
    out = CACHE / f"{kind}-{asset}.jpg"
    if not out.exists():
        src = demo_library.source_path(asset, ASSETS[asset])
        if not src.exists():
            raise FileNotFoundError(f"{asset} is not fetched: run `python3 tests/mock_peertube.py --prepare`")
        out.parent.mkdir(parents=True, exist_ok=True)
        _ffmpeg(["-i", str(src), "-vf", f"scale={w}:{h}:force_original_aspect_ratio=increase:flags=lanczos,crop={w}:{h}",
                 "-frames:v", "1", "-q:v", "2", str(out)])
    return out


def clip(asset, seconds):
    """An H.264 720p clip of `asset`'s preview held still for `seconds` (the video's own length,
    so the player's times agree with the page), with a silent AAC track, made once. An ordinary
    25 frames a second, which the simulator's clock plays like any file (at one frame a second it
    never left 0:00), and a keyframe every ten seconds, so a seek lands on a whole ten; a still
    costs almost nothing between keyframes."""
    out = CACHE / f"clip-{asset}-{seconds}s.mp4"
    if not out.exists():
        still = derive(asset, "preview")
        _ffmpeg(["-loop", "1", "-framerate", "25", "-i", str(still), "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo",
                 "-t", str(seconds), "-vf", "format=yuv420p", "-c:v", "libx264", "-preset", "veryfast", "-tune", "stillimage",
                 "-g", "250", "-c:a", "aac", "-b:a", "32k", "-movflags", "+faststart", "-shortest", str(out)])
    return out


def uuid_of(n):
    """A stable UUID for video `n`."""
    h = hashlib.sha256(f"demo-video-{n}".encode()).hexdigest()
    return f"{h[:8]}-{h[8:12]}-4{h[13:16]}-a{h[17:20]}-{h[20:32]}"


def published(days):
    """`days` before `NOW`, as PeerTube writes a date."""
    t = NOW - datetime.timedelta(days=days)
    return t.strftime("%Y-%m-%dT%H:%M:%S.000Z")


def build():
    """Every video, newest first, as a dict: `id` (1 is the newest), `uuid`, `channel` (1 or 2),
    `asset`, `title`, `summary`, `minutes`, `days` (before `NOW`), `category`, `views`, `likes`.
    The films and the episodes alternate, three days apart each."""
    hubble = {e["thumb"]["asset"]: e for s in CATALOG["shows"] if s["id"] == "hubblecast"
              for season in s["seasons"] for e in season["episodes"] if isinstance(e.get("thumb"), dict)}
    videos = []
    for i, (asset, title, year, minutes, summary) in enumerate(FILMS_LIST):
        videos.append({"channel": 1, "asset": asset, "title": title, "summary": f"{summary} Blender Studio, {year}.",
                       "minutes": minutes, "days": 1 + i * 3, "category": FILMS, "views": 48210 // (i + 1), "likes": 2104 // (i + 1)})
    for i, asset in enumerate(a for a in HUBBLE_ASSETS if a in hubble):
        e = hubble[asset]
        # Some of the catalog's texts end in an empty "Credit:" (the credit line was a link).
        summary = e.get("summary", "").removesuffix("Credit:").strip()
        videos.append({"channel": 2, "asset": asset, "title": e["title"], "summary": summary, "minutes": e.get("minutes", 5),
                       "days": 2 + i * 3, "category": SCIENCE, "views": 18050 // (i + 1), "likes": 640 // (i + 1)})
    videos.sort(key=lambda v: v["days"])
    for n, v in enumerate(videos, 1):
        v["id"], v["uuid"] = n, uuid_of(n)
    return videos


class Instance:
    """The instance's answers, for a host it is reached at."""

    def __init__(self, host):
        self.host = host
        self.base = f"http://{host}"

    def channel(self, c, full=False):
        out = {"id": c["id"], "name": c["name"], "displayName": c["displayName"], "host": self.host,
               "url": f"{self.base}/video-channels/{c['name']}", "isLocal": True,
               "avatars": [{"width": 240, "path": f"/lazy-static/avatars/{c['asset']}.jpg"}]}
        if full:
            out.update({"description": c["description"], "followersCount": 1200 * c["id"] + 31,
                        "banners": [{"width": 1920, "path": f"/lazy-static/banners/{c['asset']}.jpg"}],
                        "createdAt": published(900), "videosCount": sum(v["channel"] == c["id"] for v in VIDEOS),
                        "ownerAccount": self.account(c)})
        return out

    def account(self, c):
        return {"id": c["id"], "name": c["name"], "displayName": c["displayName"], "host": self.host,
                "avatars": [{"width": 240, "path": f"/lazy-static/avatars/{c['asset']}.jpg"}]}

    def video(self, v, full=False):
        c = CHANNELS[v["channel"] - 1]
        out = {"id": v["id"], "uuid": v["uuid"], "shortUUID": v["uuid"][:8], "name": v["title"],
               "category": {"id": v["category"][0], "label": v["category"][1]},
               "licence": {"id": 1, "label": "Attribution"}, "language": {"id": "en", "label": "English"},
               "privacy": {"id": 1, "label": "Public"}, "nsfw": False, "isLocal": True, "isLive": False,
               "duration": v["minutes"] * 60, "views": v["views"], "likes": v["likes"], "dislikes": 0,
               "publishedAt": published(v["days"]), "createdAt": published(v["days"]),
               "originallyPublishedAt": None, "updatedAt": published(v["days"]),
               "thumbnailPath": f"/lazy-static/thumbnails/{v['asset']}.jpg",
               "previewPath": f"/lazy-static/previews/{v['asset']}.jpg",
               "truncatedDescription": v["summary"][:250], "state": {"id": 1, "label": "Published"},
               "channel": self.channel(c), "account": self.account(c), "url": f"{self.base}/w/{v['uuid'][:8]}"}
        if full:
            out.update({"description": v["summary"], "tags": ["open movie", "animation"] if v["channel"] == 1 else ["hubble", "astronomy"],
                        "commentsEnabled": True, "commentsPolicy": {"id": 1}, "downloadEnabled": True,
                        "files": [{"resolution": {"id": 720, "label": "720p"}, "size": 2_400_000, "fps": 25,
                                   "fileUrl": f"{self.base}/static/web-videos/{v['uuid']}-720.mp4", "hasAudio": True, "hasVideo": True}],
                        "streamingPlaylists": [], "support": None, "channel": self.channel(c, full=True)})
        return out


def page(items, query):
    """`items` as one PeerTube page (`{"total", "data"}`), by the query's `start` and `count`."""
    start = int(query.get("start", ["0"])[0])
    count = int(query.get("count", ["15"])[0])
    return {"total": len(items), "data": items[start:start + count]}


def comments(base):
    """The first video's comment threads, newest first, as `GET …/comment-threads` lists them."""
    threads = []
    for i, (name, display, text, minutes, replies) in enumerate(COMMENTS, 1):
        threads.append({"id": i, "threadId": i, "text": f"<p>{text}</p>", "createdAt": published(minutes / 1440),
                        "totalReplies": len(replies), "isDeleted": False, "deletedAt": None,
                        "account": {"name": name, "displayName": display, "host": base}})
    return threads


def thread(base, n):
    """Thread `n` (1, 2, …) with its replies, as `GET …/comment-threads/{n}` answers it."""
    name, display, text, minutes, replies = COMMENTS[n - 1]
    children = [{"comment": {"id": 100 * n + j, "text": f"<p>{r}</p>", "createdAt": published((minutes - 10 * (j + 1)) / 1440),
                             "isDeleted": False, "deletedAt": None, "account": {"name": rn, "displayName": rd, "host": base}},
                 "children": []} for j, (rn, rd, r) in enumerate(replies)]
    return {"comment": comments(base)[n - 1], "children": children}


class Handler(http.server.BaseHTTPRequestHandler):
    """One request. The server it belongs to carries `unknown` (every request it could not
    answer, for the screenshot driver to fail on) and `verbose` (print each request)."""
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def send(self, body, status=200, kind="application/json"):
        data = body if isinstance(body, bytes) else json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)

    def send_file(self, path, kind):
        size = path.stat().st_size
        rng = self.headers.get("Range", "")
        start, end = 0, size - 1
        if rng.startswith("bytes="):
            a, _, b = rng[6:].partition("-")
            start = int(a or 0)
            end = min(int(b), size - 1) if b else size - 1
        with open(path, "rb") as f:
            f.seek(start)
            data = f.read(end - start + 1)
        self.send_response(206 if rng else 200)
        self.send_header("Content-Type", kind)
        self.send_header("Accept-Ranges", "bytes")
        self.send_header("Content-Length", str(len(data)))
        if rng:
            self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)

    def do_HEAD(self):
        self.do_GET()

    def do_POST(self):
        time.sleep(self.server.latency)
        length = int(self.headers.get("Content-Length", "0") or 0)
        body = self.rfile.read(length).decode("utf-8", "replace")
        path = self.path.split("?")[0]
        if path.endswith("/views"):
            # A view, as anyone's app posts it: accepted, nothing kept.
            return self.send(b"", 204)
        if path == "/api/v1/users/token":
            form = urllib.parse.parse_qs(body)
            grant = form.get("grant_type", [""])[0]
            if self.server.verbose:
                print(f"POST {path} grant={grant} fields={sorted(form)} username={form.get('username', [''])[0]!r}", flush=True)
            if form.get("client_id", [""])[0] != CLIENT["client_id"]:
                return self.send({"code": "invalid_client"}, 400)
            if grant == "password" and form.get("username", [""])[0] == ACCOUNT["username"] and form.get("password", [""])[0] == ACCOUNT["password"]:
                return self.send(TOKENS)
            if grant == "refresh_token" and form.get("refresh_token", [""])[0] == TOKENS["refresh_token"]:
                if self.server.refuse_token:
                    return self.send({"code": "invalid_grant", "detail": "Invalid refresh token"}, 400)
                return self.send(TOKENS)
            return self.send({"code": "invalid_grant", "detail": "Invalid credentials"}, 400)
        if path == "/api/v1/users/revoke-token":
            return self.send(b"", 200)
        self.unhandled()

    def bearer(self):
        """Whether the request carries the account's access token."""
        return self.headers.get("Authorization", "") == f"Bearer {TOKENS['access_token']}"

    def account_answer(self, p, q, inst):
        """Answer a signed-in request under `/api/v1` (`p` without that prefix): `True` when `p`
        is one (answered 401 without the account's token, as PeerTube does), `False` otherwise."""
        if not (p.startswith("/users/me") or (p.startswith("/accounts/") and p.endswith("/ratings"))):
            return False
        self.answer_account(p, q, inst)
        return True

    def answer_account(self, p, q, inst):
        """The answer to signed-in request `p` (see `account_answer`)."""
        if not self.bearer() or self.server.refuse_token:
            return self.send({"code": "unauthorized_request", "detail": "Token is invalid", "status": 401}, 401)
        if p == "/users/me":
            if self.server.fail_me:
                return self.send({"detail": "refused by the test", "status": self.server.fail_me}, self.server.fail_me)
            return self.send(ME)
        if p == "/users/me/subscriptions":
            return self.send(page([inst.channel(CHANNELS[0], full=True)], q))
        if p == "/users/me/subscriptions/exist":
            uris = q.get("uris", [""])[0].split(",") if q.get("uris") else q.get("uris[]", [])
            return self.send({u: u.startswith(CHANNELS[0]["name"]) for u in uris if u})
        if p == "/users/me/subscriptions/videos":
            return self.send(page([inst.video(v) for v in VIDEOS if v["channel"] == 1], q))
        if p == "/users/me/history/videos":
            return self.send({"total": 0, "data": []})
        if p.startswith("/users/me/videos/") and p.endswith("/rating"):
            return self.send({"videoId": int(p.split("/")[4]), "rating": "none"})
        if p.endswith("/ratings"):
            return self.send({"total": 0, "data": []})
        return self.unhandled()

    def unhandled(self):
        self.server.unknown.append(f"{self.command} {self.path}")
        if self.server.verbose:
            print(f"UNHANDLED {self.command} {self.path}", flush=True)
        self.send({"error": "not in the demo instance"}, 404)

    def do_GET(self):
        time.sleep(self.server.latency)
        url = urllib.parse.urlsplit(self.path)
        q = urllib.parse.parse_qs(url.query)
        p = url.path
        inst = Instance(self.headers.get("Host", "127.0.0.1"))
        if self.server.verbose:
            print(f"GET {self.path}", flush=True)
        for kind, prefix in (("thumbnail", "/lazy-static/thumbnails/"), ("preview", "/lazy-static/previews/"),
                             ("avatar", "/lazy-static/avatars/"), ("banner", "/lazy-static/banners/")):
            if p.startswith(prefix):
                asset = p[len(prefix):].removesuffix(".jpg")
                if asset in ASSETS:
                    return self.send_file(derive(asset, kind), "image/jpeg")
                return self.unhandled()
        if p.startswith("/static/web-videos/"):
            uuid = p.split("/")[-1].rsplit("-", 1)[0]
            v = next((v for v in VIDEOS if v["uuid"] == uuid), None)
            return self.send_file(clip(v["asset"], v["minutes"] * 60), "video/mp4") if v else self.unhandled()
        if p.startswith("/Items/") and "/Images/" in p:
            # A picture PeerTube has no counterpart of (a title logo): the adapter sends it on
            # unchanged and the instance has none, as a real one answers.
            return self.send({"error": "Not found"}, 404)
        if not p.startswith("/api/v1/"):
            return self.unhandled()
        p = p[len("/api/v1"):]
        parts = [urllib.parse.unquote(x) for x in p.strip("/").split("/")]
        if p == "/oauth-clients/local":
            return self.send(CLIENT)
        if self.account_answer(p, q, inst):
            return
        if p == "/config":
            return self.send({"serverVersion": "7.1.0", "instance": INSTANCE, "signup": {"allowed": False},
                              "search": {"remoteUri": {"anonymous": False, "users": True}}})
        if p == "/config/about":
            return self.send({"instance": INSTANCE})
        if p == "/videos/categories":
            return self.send({str(k): v for k, v in CATEGORIES.items()})
        if p == "/videos":
            vs = VIDEOS
            if "categoryOneOf" in q:
                vs = [v for v in vs if str(v["category"][0]) in q["categoryOneOf"]]
            if q.get("isLive") == ["true"]:
                vs = []
            if q.get("sort", [""])[0] in ("-trending", "-hot", "-views"):
                vs = sorted(vs, key=lambda v: -v["views"])
            return self.send(page([inst.video(v) for v in vs], q))
        if p == "/search/videos":
            term = q.get("search", [""])[0].lower()
            vs = [v for v in VIDEOS if term in v["title"].lower() or term in v["summary"].lower()]
            return self.send(page([inst.video(v) for v in vs], q))
        if p == "/search/video-channels":
            term = q.get("search", [""])[0].lower()
            cs = [c for c in CHANNELS if term in c["displayName"].lower()]
            return self.send(page([inst.channel(c, full=True) for c in cs], q))
        if p == "/video-channels":
            return self.send(page([inst.channel(c, full=True) for c in CHANNELS], q))
        if len(parts) >= 2 and parts[0] == "video-channels":
            handle = parts[1].split("@")[0]
            c = next((c for c in CHANNELS if c["name"] == handle), None)
            if not c:
                return self.unhandled()
            if len(parts) == 2:
                return self.send(inst.channel(c, full=True))
            if parts[2] == "videos":
                return self.send(page([inst.video(v) for v in VIDEOS if v["channel"] == c["id"]], q))
            if parts[2] == "video-playlists":
                return self.send({"total": 0, "data": []})
        if len(parts) >= 2 and parts[0] == "videos":
            key = parts[1]
            v = next((v for v in VIDEOS if str(v["id"]) == key or v["uuid"] == key or v["uuid"][:8] == key), None)
            if not v:
                return self.unhandled()
            if len(parts) == 2:
                return self.send(inst.video(v, full=True))
            if parts[2] == "captions":
                return self.send({"total": 0, "data": []})
            if parts[2] == "comment-threads":
                if v["id"] != 1:
                    return self.send({"total": 0, "totalNotDeletedComments": 0, "data": []})
                if len(parts) == 4:
                    n = int(parts[3]) if parts[3].isdigit() else 0
                    return self.send(thread(inst.host, n)) if 1 <= n <= len(COMMENTS) else self.unhandled()
                data = comments(inst.host)
                every = len(data) + sum(len(c[4]) for c in COMMENTS)  # the threads and their replies
                return self.send({"total": len(data), "totalNotDeletedComments": every, "data": data})
        if len(parts) == 3 and parts[0] == "accounts" and parts[2] == "video-playlists":
            return self.send({"total": 0, "data": []})
        return self.unhandled()


VIDEOS = build()

#: The instance's OAuth client (`/oauth-clients/local`), the account's sign-in, and the tokens it
#: is given. The tokens last a day, so no run refreshes them.
CLIENT = {"client_id": "demo-client", "client_secret": "demo-secret"}
ACCOUNT = {"username": "demo", "password": "demo"}
TOKENS = {"token_type": "Bearer", "access_token": "demo-access", "refresh_token": "demo-refresh",
          "expires_in": 86400, "refresh_token_expires_in": 1209600}
#: `/users/me` for the account.
ME = {"id": 7, "username": "demo", "email": "demo@demo.invalid", "role": {"id": 2, "label": "User"},
      "account": {"id": 7, "name": "demo", "displayName": "Demo Viewer", "host": "127.0.0.1", "avatars": []},
      "videoChannels": [], "nsfwPolicy": "do_not_list", "videosHistoryEnabled": True}


def used_assets():
    """Every demo-library asset this instance shows."""
    return {v["asset"] for v in VIDEOS} | {c["asset"] for c in CHANNELS}


def serve(port, verbose=False, fail_me=0, refuse_token=False, latency=0.0):
    """Start the instance on loopback `port` (0: any free one) in a daemon thread; returns the
    server, whose `unknown` lists every request it could not answer. `fail_me`: a status
    `/users/me` answers instead of the account (0: the account). `refuse_token`: the token
    endpoint grants tokens that every signed-in request then refuses (401), refreshes too.
    `latency`: seconds every request waits before it is answered, as a distant instance would."""
    server = http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler)
    server.daemon_threads = True
    server.unknown = []
    server.verbose = verbose
    server.fail_me = fail_me
    server.refuse_token = refuse_token
    server.latency = latency
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--port", type=int, default=9300)
    ap.add_argument("--prepare", action="store_true",
                    help="fetch (if missing) and check this instance's pictures, derive every size of them and "
                         "the first video's clip, then exit")
    ap.add_argument("--fail-me", type=int, default=0, metavar="STATUS",
                    help="answer /users/me with this status instead of the account")
    ap.add_argument("--refuse-token", action="store_true",
                    help="grant tokens at sign-in, then refuse them on every signed-in request")
    ap.add_argument("--latency", type=int, default=0, metavar="MS",
                    help="wait this long before answering each request, as a distant instance would")
    args = ap.parse_args()
    if args.prepare:
        # Only this instance's pictures: fetched if missing, every one checked against its pin.
        demo_library.fetch(ASSETS, only=used_assets())
        for v in VIDEOS:
            for kind in ("thumbnail", "preview"):
                derive(v["asset"], kind)
        for c in CHANNELS:
            derive(c["asset"], "avatar")
            derive(c["asset"], "banner")
        clip(VIDEOS[0]["asset"], VIDEOS[0]["minutes"] * 60)
        print(f"mock_peertube: {len(VIDEOS)} videos prepared in {CACHE}")
        return
    server = serve(args.port, verbose=True, fail_me=args.fail_me, refuse_token=args.refuse_token,
                   latency=args.latency / 1000)
    print(f"mock_peertube: serving {len(VIDEOS)} videos on 127.0.0.1:{server.server_address[1]}", flush=True)
    threading.Event().wait()


if __name__ == "__main__":
    main()
