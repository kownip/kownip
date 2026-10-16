#!/usr/bin/env python3
"""
check_freshness.py - refuse to trust a reference server whose metadata cache is
older than the corpus.

Why this exists (measured, 2026-10-16): nginx-vod-module caches parsed metadata
keyed on file_key = md5(host + mapped_uri) with NO mtime/etag validation
(CONTEXT.md s1 Stage 2). Replacing a source file under a running server - e.g.
`docker cp` after re-encoding - makes it keep serving metadata from the OLD file.
We hit exactly this: two containers served byte-different init segments for a
byte-identical `hevc_aac.mp4`; the only difference was one byte inside hvcC, and
restarting the container made them identical. It silently corrupted the HEVC
goldens, because every timing was unchanged - only the stsd bytes differed.

The reference's own test harness warns about the same hazard:
reference/nginx-vod-module/test/verify_test_entries.py:8 ("need to disable the
moov atom cache and the response cache when running the tests").

Usage:
    tests/tools/check_freshness.py                 # container vod-ref
    tests/tools/check_freshness.py --container c --corpus d
Exit 0 = safe to capture; 2 = stale (restart the container first).
"""

import argparse
import datetime
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))


def container_started(container):
    out = subprocess.run(
        ["docker", "inspect", "-f", "{{.State.StartedAt}}", container],
        capture_output=True, text=True)
    if out.returncode != 0:
        return None
    # e.g. 2026-10-16T22:08:20.924733334Z
    return datetime.datetime.strptime(
        out.stdout.strip()[:26], "%Y-%m-%dT%H:%M:%S.%f").replace(
        tzinfo=datetime.timezone.utc)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--container", default="vod-ref")
    ap.add_argument("--corpus", default=os.path.join(REPO, "tests", "corpus", "files"))
    ap.add_argument("--quiet", action="store_true")
    args = ap.parse_args()

    started = container_started(args.container)
    if started is None:
        print("check_freshness: container %r not inspectable - skipping the check "
              "(capture anyway, but be aware stale metadata cannot be ruled out)"
              % args.container)
        return 0

    stale = []
    for name in sorted(os.listdir(args.corpus)):
        if not name.endswith((".mp4", ".mkv")):
            continue
        path = os.path.join(args.corpus, name)
        mtime = datetime.datetime.fromtimestamp(os.path.getmtime(path),
                                                tz=datetime.timezone.utc)
        if mtime > started:
            stale.append((name, mtime))

    if not stale:
        if not args.quiet:
            print("check_freshness: ok (%s started after every corpus file)"
                  % args.container)
        return 0

    print("check_freshness: STALE - %d corpus file(s) changed after %s started:"
          % (len(stale), args.container))
    for name, mtime in stale:
        print("  %-24s modified %s" % (name, mtime.isoformat()))
    print("\nThe reference caches metadata by path with no mtime check, so it is "
          "serving metadata for the OLD bytes.\nRestart it and re-run:\n"
          "  docker restart %s" % args.container)
    return 2


if __name__ == "__main__":
    sys.exit(main())
