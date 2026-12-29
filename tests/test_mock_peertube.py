"""The synthetic PeerTube instance's contracts (tests/mock_peertube.py, the README screenshots'
Demo Tube), over real HTTP against an in-process server.

Offline and without ffmpeg: nothing here asks for a picture or a clip, which are derived from the
demo library's cached sources. What is pinned is what the adapter (`rust-modules/src/peertube/`)
and the screenshot manifest (`tests/screenshots/peertube.json`) rely on: the ids the scenes name,
the fields the conversions read, comment threads with replies, and that a request the instance
cannot answer is recorded (the driver fails a scene on it) while a title-logo lookup is not.
"""
import json
import pathlib
import unittest
import urllib.error
import urllib.parse
import urllib.request

import mock_peertube

# The server is on loopback; a proxy from the environment must not be asked for it.
OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))
SCENES = pathlib.Path(__file__).resolve().parent / "screenshots" / "peertube.json"


class Instance(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = mock_peertube.serve(0)
        cls.base = f"http://127.0.0.1:{cls.server.server_address[1]}"

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def setUp(self):
        self.server.unknown.clear()

    def get(self, path):
        with OPENER.open(self.base + path, timeout=5) as reply:
            return json.loads(reply.read())

    def status(self, path):
        try:
            with OPENER.open(self.base + path, timeout=5) as reply:
                return reply.status
        except urllib.error.HTTPError as e:
            return e.code

    def test_config_names_the_instance_and_a_split_audio_version(self):
        config = self.get("/api/v1/config")
        self.assertEqual(config["instance"]["name"], "Demo Tube")
        self.assertEqual(config["serverVersion"], "7.1.0")

    def test_video_one_is_the_screenshots_hero_and_the_newest(self):
        page = self.get("/api/v1/videos?start=0&count=3&sort=-publishedAt")
        self.assertEqual(page["total"], len(mock_peertube.VIDEOS))
        first = page["data"][0]
        self.assertEqual((first["id"], first["name"]), (1, "Sprite Fright"))
        dates = [v["publishedAt"] for v in page["data"]]
        self.assertEqual(dates, sorted(dates, reverse=True))

    def test_a_video_in_full_has_what_the_adapter_reads(self):
        video = self.get("/api/v1/videos/1")
        for field in ("uuid", "name", "description", "duration", "thumbnailPath", "previewPath",
                      "publishedAt", "category", "channel", "account", "files", "streamingPlaylists"):
            self.assertIn(field, video, field)
        self.assertEqual(video["duration"], 600)
        self.assertTrue(video["files"][0]["fileUrl"].endswith("-720.mp4"))
        self.assertEqual(self.get(f"/api/v1/videos/{video['uuid']}")["id"], 1, "a UUID names it too")

    def test_paging_and_the_category_filter(self):
        films = self.get("/api/v1/videos?categoryOneOf=2&count=100")
        self.assertEqual(films["total"], len(mock_peertube.FILMS_LIST))
        self.assertEqual(len(self.get("/api/v1/videos?start=24&count=10")["data"]), len(mock_peertube.VIDEOS) - 24)
        self.assertEqual(self.get("/api/v1/videos?isLive=true")["total"], 0)

    def test_channels_by_handle_and_their_videos(self):
        channels = self.get("/api/v1/video-channels")["data"]
        self.assertEqual([c["displayName"] for c in channels], ["Blender Studio", "ESA/Hubble"])
        studio = self.get("/api/v1/video-channels/blender_studio@127.0.0.1")
        self.assertEqual(studio["videosCount"], len(mock_peertube.FILMS_LIST))
        videos = self.get("/api/v1/video-channels/esa_hubble/videos?count=100")["data"]
        self.assertTrue(videos and all(v["channel"]["name"] == "esa_hubble" for v in videos))

    def test_the_first_video_has_threads_with_replies_and_the_rest_none(self):
        threads = self.get("/api/v1/videos/1/comment-threads?start=0&count=30&sort=-createdAt")
        self.assertEqual(threads["total"], len(mock_peertube.COMMENTS))
        replied = next(t for t in threads["data"] if t["totalReplies"])
        tree = self.get(f"/api/v1/videos/1/comment-threads/{replied['id']}")
        self.assertEqual(len(tree["children"]), replied["totalReplies"])
        self.assertEqual(self.get("/api/v1/videos/2/comment-threads")["total"], 0)

    def test_search_finds_videos_and_channels(self):
        self.assertEqual(self.get("/api/v1/search/video-channels?search=hubble")["total"], 1)
        self.assertGreater(self.get("/api/v1/search/videos?search=hubble")["total"], 0)

    def test_an_unanswered_request_is_recorded_and_a_logo_lookup_is_not(self):
        self.assertEqual(self.status("/Items/10000000000019ee77ebe00000000000/Images/Logo?format=Png"), 404)
        self.assertEqual(self.server.unknown, [])
        self.assertEqual(self.status("/api/v1/plugins"), 404)
        self.assertEqual(self.server.unknown, ["GET /api/v1/plugins"])

    def post_form(self, path, fields):
        data = urllib.parse.urlencode(fields).encode()
        req = urllib.request.Request(self.base + path, data=data, method="POST",
                                     headers={"Content-Type": "application/x-www-form-urlencoded"})
        try:
            with OPENER.open(req, timeout=5) as reply:
                return reply.status, json.loads(reply.read() or b"null")
        except urllib.error.HTTPError as e:
            return e.code, json.loads(e.read() or b"null")

    def get_as(self, path, token):
        req = urllib.request.Request(self.base + path, headers={"Authorization": f"Bearer {token}"})
        try:
            with OPENER.open(req, timeout=5) as reply:
                return reply.status, json.loads(reply.read())
        except urllib.error.HTTPError as e:
            return e.code, None

    def test_the_account_signs_in_and_reads_its_own_lists(self):
        client = self.get("/api/v1/oauth-clients/local")
        grant = {"client_id": client["client_id"], "client_secret": client["client_secret"], "grant_type": "password",
                 "username": "demo", "password": "wrong"}
        self.assertEqual(self.post_form("/api/v1/users/token", grant)[0], 400, "a wrong password")
        status, tokens = self.post_form("/api/v1/users/token", dict(grant, password="demo"))
        self.assertEqual(status, 200)
        token = tokens["access_token"]
        self.assertEqual(self.get_as("/api/v1/users/me", "nope")[0], 401, "no account without its token")
        status, me = self.get_as("/api/v1/users/me", token)
        self.assertEqual((status, me["account"]["name"]), (200, "demo"))
        status, subs = self.get_as("/api/v1/users/me/subscriptions/videos?count=5", token)
        self.assertEqual(status, 200)
        self.assertTrue(subs["data"] and all(v["channel"]["name"] == "blender_studio" for v in subs["data"]))
        self.assertEqual(self.get_as("/api/v1/users/me/history/videos", token), (200, {"total": 0, "data": []}))
        self.assertEqual(self.get_as("/api/v1/accounts/demo/ratings?rating=like", token)[0], 200)
        self.server.fail_me = 500
        try:
            self.assertEqual(self.get_as("/api/v1/users/me", token)[0], 500, "--fail-me")
        finally:
            self.server.fail_me = 0
        self.assertEqual(self.server.unknown, [])


class Manifest(unittest.TestCase):
    """The scene manifest names items by the app's integer keys; they must be this instance's."""

    def test_the_scenes_name_video_one_and_the_studio_channel(self):
        manifest = json.loads(SCENES.read_text())
        self.assertEqual(manifest["instance"], "peertube")
        video = int("1" + f"{1:012x}", 16)  # peertube::ids: kind 1 (video), number 1
        series = int("7" + f"{(2 << 20) | 1:012x}", 16)  # kind 7 (series) of channel 1
        named = {s["name"]: s["triggers"] for s in manifest["scenes"]}
        self.assertEqual(named["peertube-video"]["detail"], str(video))
        self.assertEqual(named["peertube-player"]["play"], str(video))
        self.assertEqual(named["peertube-channel"]["detail"], str(series))

    def test_every_asset_it_shows_is_pinned_in_the_demo_library(self):
        self.assertEqual(sorted(a for a in mock_peertube.used_assets() if a not in mock_peertube.ASSETS), [])


if __name__ == "__main__":
    unittest.main()
