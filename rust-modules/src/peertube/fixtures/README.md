# Split-audio fixtures

Cut from a video-only and an audio-only fragmented MP4 made the way PeerTube 7.1 makes a split
HLS rendition (ffmpeg's `hls` muxer, `-hls_segment_type fmp4 -hls_flags single_file`, one run with
`-an` and one with `-vn`), from ffmpeg's own synthetic sources (`testsrc2`, `sine`): no real media.

| file | what |
|---|---|
| `split-video-init.mp4` | the video file's initialisation segment (`ftyp`, `moov`; track 1, H.264) |
| `split-audio-init.mp4` | the audio file's initialisation segment (`ftyp`, `moov`; track 1, AAC) |
| `split-video-moof.mp4` | the video file's first fragment's `sidx` and `moof` (its `mdat` left out) |
| `split-audio-moof.mp4` | the audio file's first fragment's `sidx` and `moof` (its `mdat` left out) |

Made with:

```
ffmpeg -f lavfi -i testsrc2=size=640x360:rate=25 -t 30 -c:v libx264 -g 50 -pix_fmt yuv420p -an \
  -hls_time 4 -hls_playlist_type vod -hls_segment_type fmp4 -hls_flags single_file \
  -hls_segment_filename v-360-fragmented.mp4 -f hls v-360.m3u8
ffmpeg -f lavfi -i sine=frequency=440:sample_rate=48000 -t 30 -c:a aac -b:a 128k -vn \
  -hls_time 4 -hls_playlist_type vod -hls_segment_type fmp4 -hls_flags single_file \
  -hls_segment_filename a-0-fragmented.mp4 -f hls a-0.m3u8
```

and cut at the byte ranges their playlists give (`#EXT-X-MAP` for the initialisation segments).
`peertube::hls::tests::a_split_rendition_plays_as_one_file_ffmpeg_reads` (ignored) rebuilds the
whole virtual file from such a pair and has `ffprobe` read it.
