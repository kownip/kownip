#!/usr/bin/env python3
"""
mp4dump.py - print the box tree of an MP4/MOV/fMP4 file.

A debugging companion to the verifier: when something fails, this is how you
see whether the problem is in the source file, the init segment, or a fragment.

    ./mp4dump.py corpus/files/avc_aac.mp4
    ./mp4dump.py --tracks corpus/files/avc_aac_2audio.mp4
"""

import argparse
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "verifier"))

import mp4parse  # noqa: E402


def dump(buf, start, end, depth, out):
    for box in mp4parse.iter_boxes(buf, start, end):
        truncated = (box.start + box.size) > end
        out.append("%s%s size=%d%s" % (
            "  " * depth,
            box.type.decode("latin1"),
            box.size,
            "  [TRUNCATED]" if truncated else ""))
        if box.type in mp4parse.CONTAINERS:
            dump(buf, box.payload_start, min(box.payload_end, len(buf)), depth + 1, out)
        elif box.type == b"stsd":
            entries = mp4parse.u32(buf, box.payload_start + 4)
            out.append("%sentry_count=%d" % ("  " * (depth + 1), entries))
            e = box.payload_start + 8
            for _ in range(entries):
                if e + 8 > box.payload_end:
                    break
                size = mp4parse.u32(buf, e)
                fmt = bytes(buf[e + 4:e + 8]).decode("latin1")
                out.append("%s%s size=%d" % ("  " * (depth + 1), fmt, size))
                for child in mp4parse.iter_boxes(buf, e + 8, min(e + size, box.payload_end)):
                    out.append("%s%s size=%d" % ("  " * (depth + 2),
                                                 child.type.decode("latin1"), child.size))
                e += size
        elif box.type in (b"stts", b"stss", b"ctts", b"stsc", b"stco", b"co64", b"stsz", b"stz2"):
            count = mp4parse.u32(buf, box.payload_start + 4)
            out.append("%sentry_count=%d" % ("  " * (depth + 1), count))
            if box.type == b"stsz":
                uniform = mp4parse.u32(buf, box.payload_start + 4)
                out.append("%ssample_size=%s" % ("  " * (depth + 2),
                                                 uniform if uniform else "per-sample"))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("file")
    ap.add_argument("--tracks", action="store_true",
                    help="print the init-segment track summary")
    args = ap.parse_args()

    with open(args.file, "rb") as f:
        buf = f.read()

    out = []
    dump(buf, 0, len(buf), 0, out)
    print("\n".join(out))

    if args.tracks:
        info = mp4parse.parse_init_segment(buf)
        print("\ntracks:")
        for t in info["tracks"]:
            print("  %s" % t)


if __name__ == "__main__":
    main()