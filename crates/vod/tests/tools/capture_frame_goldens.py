#!/usr/bin/env python3
"""
capture_frame_goldens.py - write the per-package frame-table goldens.

Ground truth is ffprobe, not the reference: it is an independent demuxer, it
exposes a packet-level view, and it is CORRECT for Matroska, where the reference
is measurably wrong (its last-GOP estimate yields a 0.99s final frame - see
PLAN.md s9 D1). A golden taken from the reference would enshrine that bug.

Writes, per fixture, one JSON per package testdata dir:

    internal/mp4/testdata/frames/<fixture>.json
    internal/mkv/testdata/frames/<fixture>.json

Schema and comparison rules: PLAN.md s13.1; the Go side is
internal/testutil/goldens.go.

Usage:
    tests/tools/capture_frame_goldens.py                 # all fixtures
    tests/tools/capture_frame_goldens.py avc_aac.mp4     # one fixture
    tests/tools/capture_frame_goldens.py --check         # verify, do not write
"""

import argparse
import hashlib
import json
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
CORPUS = os.path.join(REPO, "tests", "corpus", "files")

# Which package owns which fixture (the container decides the demuxer).
PACKAGE_BY_EXT = {".mp4": "mp4", ".mkv": "mkv"}

STREAM_KIND = {"video": "video", "audio": "audio", "subtitle": "subtitle"}


def ffprobe_json(args):
    out = subprocess.run(["ffprobe", "-v", "error", "-of", "json"] + args,
                         capture_output=True, text=True, check=True)
    return json.loads(out.stdout or "{}")


def _int_or(value, default):
    """int(value) unless it is missing/null; 0 is a value, not a default."""
    if value is None:
        return default
    return int(value)


def tracks_for(path):
    """Per-track golden data, in ffprobe stream order (video first is the
    demuxers' job to reorder, so keep ffprobe's order and compare per track)."""
    streams = ffprobe_json(["-show_streams", path]).get("streams", [])
    packets = ffprobe_json(["-show_packets", path]).get("packets", [])

    # group packets by stream_index, preserving decode order
    by_stream = {}
    for p in packets:
        by_stream.setdefault(p.get("stream_index"), []).append(p)

    tracks = []
    for si, st in enumerate(streams):
        codec_type = st.get("codec_type")
        if codec_type not in STREAM_KIND:
            continue
        pkts = by_stream.get(si, [])
        if not pkts:
            continue
        time_base = st.get("time_base", "1/1000")
        try:
            tb_den = int(time_base.split("/")[1])
        except (IndexError, ValueError):
            tb_den = 1000

        frames = []
        for i, p in enumerate(pkts):
            # NOTE: `p.get("pts") or dts` is WRONG - pts may legitimately be 0,
            # and `0 or dts` silently substitutes dts, which zeroes pts_delay for
            # exactly the frames whose pts is 0 (measured: hevc_aac.mp4 frame 0
            # has pts=0, dts=-1024, so the true pts_delay is 1024 and the buggy
            # form recorded 0). Always distinguish None from 0.
            dts = _int_or(p.get("dts"), 0)
            pts = _int_or(p.get("pts"), dts)
            nxt = _int_or(pkts[i + 1].get("dts"), None) if i + 1 < len(pkts) else None
            dur = (nxt - dts) if nxt is not None else _int_or(p.get("duration"), 0)
            if dur <= 0:
                dur = _int_or(p.get("duration"), 0)
            flags = p.get("flags", "")
            frames.append({
                "dts": dts,
                "pts": pts,
                "size": int(p.get("size") or 0),
                # ffprobe flags look like "K__" / "K_D"; K means keyframe
                "key": 1 if "K" in flags else 0,
                "duration": dur,
                # Normalised the way the demuxers must: non-negative pts_delay.
                "pts_delay": max(0, pts - dts),
            })

        key_frames = sum(1 for f in frames if f["key"])
        track = {
            "index": len(tracks),
            "media_type": STREAM_KIND[codec_type],
            "codec": st.get("codec_name"),
            "time_base": time_base,
            "packet_count": len(frames),
            "key_frames": key_frames,
            "first_dts": frames[0]["dts"],
            "first_pts": frames[0]["pts"],
            "total_duration": sum(f["duration"] for f in frames),
            "total_size": sum(f["size"] for f in frames),
            "frames": frames,
            "frames_sha256": hashlib.sha256(
                json.dumps(frames, sort_keys=True).encode()).hexdigest(),
            "_time_base_den": tb_den,
        }
        if codec_type == "video":
            ipt = ctts_initial_pts_delay(path, si)
            if ipt is not None:
                # track timescale units, exactly what media.VideoInfo carries
                track["initial_pts_delay"] = ipt
        tracks.append(track)
    return tracks


def ctts_initial_pts_delay(path, stream_index_zero_based):
    """Derive initial_pts_delay the way the reference does, from the ctts bytes
    alone - an INDEPENDENT derivation, not ffprobe (ffprobe does not expose it).

    mp4_parser.c:1166-1213 and :1216-1324 compute
        dts_shift = max over negative ctts offsets of (-offset)
        initial_pts_delay = dts_shift + first entry's offset
    in the track's media timescale. ctts_entry_t is {count, duration} where
    "duration" is the composition OFFSET, and the atom header (version+flags +
    entry count) is 8 bytes of payload, so entry[i] starts at payload+8+8*i with
    count at +0 and offset at +4.

    Returns None when the file has no ctts (progressive MP4 without B-frames, or
    MKV, where ffprobe reports the track but the concept does not apply).
    """
    import struct
    data = open(path, 'rb').read()
    idx = 0
    while True:
        idx = data.find(b'ctts', idx + 1)
        if idx < 0:
            return None
        box = idx - 4
        payload = box + 8
        entries = struct.unpack('>I', data[payload + 4:payload + 8])[0]
        if entries == 0:
            return None
        first = struct.unpack('>I', data[payload + 12:payload + 16])[0]
        dts_shift = 0
        for i in range(entries):
            e = payload + 8 + 8 * i
            off = struct.unpack('>i', data[e + 4:e + 8])[0]
            if off < 0 and -off > dts_shift:
                dts_shift = -off
        return dts_shift + first


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("fixture", nargs="*", help="fixture names (default: all)")
    ap.add_argument("--check", action="store_true",
                    help="report drift instead of writing")
    args = ap.parse_args()

    names = args.fixture or sorted(
        f for f in os.listdir(CORPUS) if os.path.splitext(f)[1] in PACKAGE_BY_EXT)
    if not names:
        sys.exit("no fixtures found in %s" % CORPUS)

    written = drift = 0
    for name in names:
        path = os.path.join(CORPUS, name)
        if not os.path.exists(path):
            print("  SKIP %s (missing)" % name)
            continue
        pkg = PACKAGE_BY_EXT[os.path.splitext(name)[1]]
        out_dir = os.path.join(REPO, "internal", pkg, "testdata", "frames")
        os.makedirs(out_dir, exist_ok=True)
        out_path = os.path.join(out_dir, name + ".json")

        golden = {
            "fixture": name,
            "input_sha256": sha256_file(path),
            "source": "ffprobe",
            "tracks": tracks_for(path),
        }
        for t in golden["tracks"]:
            t.pop("_time_base_den", None)

        text = json.dumps(golden, indent=1) + "\n"
        n_frames = sum(t["packet_count"] for t in golden["tracks"])

        if args.check:
            if not os.path.exists(out_path):
                print("  DRIFT %s (golden missing)" % name)
                drift += 1
                continue
            if open(out_path).read() != text:
                print("  DRIFT %s (golden differs; media or ffprobe changed?)" % name)
                drift += 1
                continue
            print("  ok    %s (%d tracks, %d frames)" % (name, len(golden["tracks"]), n_frames))
            continue

        with open(out_path, "w") as f:
            f.write(text)
        written += 1
        print("  wrote %s (%d tracks, %d frames) -> internal/%s/testdata/frames/"
              % (name, len(golden["tracks"]), n_frames, pkg))

    if args.check:
        sys.exit(1 if drift else 0)
    print("\n%d golden(s) written" % written)


if __name__ == "__main__":
    main()
