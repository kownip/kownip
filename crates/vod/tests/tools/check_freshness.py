#!/usr/bin/env python3
"""
check_freshness.py - verify that a reference container is serving the SAME BYTES
we think it is.

Why this exists (measured, 2026-10-16): nginx-vod-module caches parsed metadata
keyed on file_key = md5(host + mapped_uri) with NO mtime/etag validation
(CONTEXT.md s1 Stage 2). Replacing a source file under a running server - e.g.
`docker cp` after re-encoding - leaves it serving metadata for the PREVIOUS bytes.
We hit this for real: two containers served byte-different init segments for a
byte-identical hevc_aac.mp4, differing in one byte inside hvcC, and restarting the
container made them identical. It silently corrupted three goldens, because every
timing matched - only the stsd bytes differed. The reference's own harness warns
about the same hazard (test/verify_test_entries.py:8).

v2 (this version) compares CONTENT, not mtimes. The first version compared
corpus mtimes against the container start time, which produced a false positive
the moment a file was `touch`ed (mtime moved, bytes identical) and also blocked
runs over fixtures the container legitimately does not have. Content is what
matters:

    OK                    host bytes == container bytes
    MISMATCH              different bytes  -> the container is stale, restart it (exit 2)
    MISSING_IN_CONTAINER  not present      -> informational note only (exit 0)

Usage:
    tests/tools/check_freshness.py                       # containers vod-ref, vod-ref-mkv
    tests/tools/check_freshness.py --container vod-ref
    tests/tools/check_freshness.py --files hevc_aac.mp4 avc_aac.mp4
    tests/tools/check_freshness.py --quiet
Exit 0 = safe to trust; 2 = a MISMATCH (restart required); 3 = could not check.
"""

import argparse
import hashlib
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
CORPUS = os.path.join(REPO, "tests", "corpus", "files")
CONTAINER_DIR = "/web/content"


def host_hash(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def container_hashes(container, names):
    """One docker exec for all files: {'<name>': sha256 or None}."""
    cmd = ["docker", "exec", container, "sha256sum"] + \
          ["%s/%s" % (CONTAINER_DIR, n) for n in names]
    out = subprocess.run(cmd, capture_output=True, text=True)
    if out.returncode != 0 and not out.stdout.strip():
        return None
    found = {}
    for line in out.stdout.splitlines():
        parts = line.split()
        if len(parts) != 2:
            continue
        digest, path = parts
        found[os.path.basename(path)] = digest
    return found


def check(container, names, quiet):
    host = {}
    for n in names:
        p = os.path.join(CORPUS, n)
        if os.path.exists(p):
            host[n] = host_hash(p)
    remote = container_hashes(container, list(host))
    if remote is None:
        print("  %-14s could not inspect (no docker, or exec failed) - SKIPPED"
              % container)
        return None  # unknown, not a failure

    mismatch, missing, ok = [], [], 0
    for n, digest in sorted(host.items()):
        got = remote.get(n)
        if got is None:
            missing.append(n)
        elif got != digest:
            mismatch.append((n, digest, got))
        else:
            ok += 1

    if mismatch:
        print("  %-14s STALE: %d file(s) differ from the host copy:" % (container, len(mismatch)))
        for n, want, got in mismatch:
            print("      %-24s host %s  container %s" % (n, want[:16], got[:16]))
        print("      the container caches metadata by path with no mtime check, so it is")
        print("      serving metadata for the OLD bytes. Restart it: docker restart %s" % container)
        return False
    if not quiet:
        note = "" if not missing else "  (%d fixture(s) not present in the container: %s)" % (
            len(missing), ", ".join(missing[:4]) + ("..." if len(missing) > 4 else ""))
        print("  %-14s OK - %d file(s) byte-identical%s" % (container, ok, note))
    return True


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--container", action="append", default=None,
                    help="container name (repeatable); default: vod-ref and vod-ref-mkv")
    ap.add_argument("--files", nargs="*", default=None,
                    help="fixture names to check (default: every corpus media file)")
    ap.add_argument("--quiet", action="store_true")
    args = ap.parse_args()

    if args.files:
        names = args.files
    else:
        names = sorted(f for f in os.listdir(CORPUS) if f.endswith((".mp4", ".mkv")))

    containers = args.container or ["vod-ref", "vod-ref-mkv"]
    results = [check(c, names, args.quiet) for c in containers]

    usable = [r for r in results if r is not None]
    if not usable:
        print("check_freshness: could not check any container")
        return 3
    if False in usable:
        return 2
    if not args.quiet:
        print("check_freshness: safe to trust (content comparison, not mtimes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
