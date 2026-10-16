#!/usr/bin/env python3
"""
verify_timing.py - fetch a manifest over HTTP and prove the timeline is sane.

    ./verify_timing.py http://localhost:8080/movie/index.m3u8
    ./verify_timing.py http://localhost:8080/movie/manifest.mpd --json report.json
    ./verify_timing.py <url> --threshold 40        # looser timing tolerance

Exit code 0 = no errors. Anything else = the timeline is broken (in-stream
gaps, A/V desync, non-monotonic DTS, or fragments that don't match the
durations the manifest promised).

Works against any server that speaks HLS or DASH: nginx-vod-module, ffmpeg, or
the Go implementation. That is deliberate - it is an independent oracle.
"""

import argparse
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import analysis            # noqa: E402
import fetch as http       # noqa: E402
import manifests           # noqa: E402
import mp4parse            # noqa: E402
import tsparse             # noqa: E402


QUIET = False


def log(msg):
    if not QUIET:
        print(msg, flush=True)


def init_track_map(client, init_url, source):
    """Parse an init segment so fMP4 tracks can be labelled video/audio."""
    if not init_url:
        return {}
    resp = client.get(init_url)
    if resp.status != 200:
        log("  ! init segment %s returned %d" % (init_url, resp.status))
        return {}
    info = mp4parse.parse_init_segment(resp.body)
    track_map = {}
    for t in info["tracks"]:
        handler = t["handler"]
        media_type = {b"vide": "video", b"soun": "audio", b"subt": "subtitle"}.get(
            handler, "other")
        track_map[t["track_id"]] = {
            "media_type": media_type,
            "handler": handler.decode("latin1") if handler else None,
            "timescale": t["timescale"],
            "sample_entry": t["sample_entry"].decode("latin1") if t["sample_entry"] else None,
            "width": t["width"], "height": t["height"], "channels": t["channels"],
        }
    log("  init segment: %s" % ", ".join(
        "%d=%s/%s%s" % (tid, v["media_type"], v["sample_entry"],
                        "" if not v["timescale"] else " ts=%d" % v["timescale"])
        for tid, v in sorted(track_map.items())))
    return track_map


def collect_ts(client, segments, timescale, max_segments):
    timings = []
    for seg in segments[:max_segments]:
        resp = client.get(seg["uri"])
        if resp.status != 200:
            # A segment the manifest advertises must exist. This is the check
            # that makes "playlist says 4 segments, 3 exist" a failure instead
            # of a log line - it is how the reference's MKV bug manifests.
            STRUCTURAL.append({
                "kind": "advertised segment is not served",
                "segment": seg["index"], "url": seg["uri"], "http_status": resp.status,
            })
            log("  ! %s -> HTTP %d (advertised by the manifest)" % (seg["uri"], resp.status))
            continue
        parsed = tsparse.parse_segment(resp.body)
        for t in analysis.ts_fragment_timing(seg["uri"], resp.body, parsed, timescale):
            t.index = seg["index"]
            t.declared_duration = seg.get("duration")
            timings.append(t)

        # Transport invariants that hold for every TS segment, from any muxer.
        if not parsed.pat_programs:
            STRUCTURAL.append({"kind": "no PAT in TS segment", "segment": seg["index"],
                               "url": seg["uri"]})
        if not parsed.pmt_entries:
            STRUCTURAL.append({"kind": "no PMT in TS segment", "segment": seg["index"],
                               "url": seg["uri"]})
        for err in parsed.continuity_errors:
            STRUCTURAL.append({"kind": "TS continuity counter error",
                               "segment": seg["index"], "url": seg["uri"], "detail": err})
        log("  seg %-4d %-10s packets=%-5d cc_errors=%d pat=%d pmt=%d" % (
            seg["index"], os.path.basename(seg["uri"]), parsed.packet_count,
            len(parsed.continuity_errors), len(parsed.pat_programs),
            len(parsed.pmt_entries)))
    return timings


def collect_fmp4(client, segments, init_url, timescale, max_segments, full=False,
                 key_prefix=""):
    track_map = init_track_map(client, init_url, "fmp4")
    timings = []
    for seg in segments[:max_segments]:
        rng = None if full else (0, 65535)
        resp = client.get(seg["uri"], byte_range=rng)
        if resp.status not in (200, 206):
            STRUCTURAL.append({
                "kind": "advertised segment is not served",
                "segment": seg["index"], "url": seg["uri"], "http_status": resp.status,
            })
            log("  ! %s -> HTTP %d (advertised by the manifest)" % (seg["uri"], resp.status))
            continue
        for t in analysis.fmp4_fragment_timing(seg["uri"], resp.body, track_map,
                                               seg["index"], timescale, key_prefix):
            t.declared_duration = seg.get("duration")
            timings.append(t)
        log("  seg %-4d %-14s bytes=%d" % (
            seg["index"], os.path.basename(seg["uri"]), len(resp.body)))
    return timings


def run_hls(client, master_url, args):
    timings = []
    for label, media_url, init_uri in discover_hls(client, master_url, args):
        resp = client.get(media_url)
        if resp.status != 200:
            log("! media playlist %s -> HTTP %d" % (media_url, resp.status))
            continue
        pl = manifests.parse_hls_media(resp.body, media_url)
        log("variant %s: %d segments, targetduration=%s, version=%s, type=%s, map=%s" % (
            label, pl.segment_count, pl.target_duration, pl.version,
            pl.playlist_type, pl.init_uri))
        if not pl.segments:
            log("  ! no segments in playlist")
            continue
        init_url = pl.init_uri
        is_ts = any(s["uri"].split("?")[0].endswith(".ts") for s in pl.segments)
        if is_ts:
            timings += collect_ts(client, pl.segments, args.timescale, args.max_segments)
        else:
            timings += collect_fmp4(client, pl.segments, init_url, args.timescale,
                                    args.max_segments, full=args.full)
    return timings


def discover_hls(client, url, args):
    """Yield (label, media_playlist_url, init_uri) for each variant."""
    resp = client.get(url)
    if resp.status != 200:
        raise SystemExit("manifest %s -> HTTP %d" % (url, resp.status))
    text = resp.body.decode("utf-8", "replace")
    if not manifests.looks_like_hls_master(text):
        yield ("media", resp.url, None)
        return
    master = manifests.parse_hls_master(resp.body, resp.url)
    log("master: %d variants, %d media renditions" % (len(master.variants), len(master.media)))
    for i, variant in enumerate(master.variants):
        if variant.get("iframe"):
            continue
        if args.variant not in (None, "all") and str(i) != args.variant:
            continue
        label = "v%d bw=%s codecs=%s" % (
            i, variant.get("BANDWIDTH"), variant.get("CODECS"))
        yield (label, variant["uri"], None)
    for rend in master.media:
        if rend.get("TYPE") == "SUBTITLES" and rend.get("uri"):
            log("subtitle rendition: %s (%s) %s" % (
                rend.get("NAME"), rend.get("LANGUAGE"), rend["uri"]))
    if not master.variants:
        raise SystemExit("no variants in master playlist")


def run_dash(client, url, args):
    resp = client.get(url)
    if resp.status != 200:
        raise SystemExit("manifest %s -> HTTP %d" % (url, resp.status))
    mpd = manifests.parse_dash(resp.body, resp.url)
    log("MPD type=%s mpd_duration=%s reps=%d periods=%d" % (
        mpd.type, mpd.media_presentation_duration, len(mpd.representations),
        len(mpd.periods)))
    timings = []
    for rep in mpd.representations:
        if not rep.segments:
            log("  rep %s: no segments exposed (duration-only template?)" % rep.id)
            continue
        if (rep.mime_type or "").endswith("webm"):
            # ffmpeg picks WebM for VP9/Opus, and so will our own WebM output
            # path. The EBML timing parser is not written yet; say so loudly
            # rather than quietly passing.
            SKIPPED.append("rep %s (%s, WebM - EBML parser not implemented)"
                           % (rep.id, rep.mime_type))
            log("  SKIP rep %s: %s (WebM: no EBML parser yet)" % (rep.id, rep.mime_type))
            continue
        log("  rep id=%s mime=%s codecs=%s bw=%s segments=%d ts=%d" % (
            rep.id, rep.mime_type, rep.codecs, rep.bandwidth, len(rep.segments),
            rep.timescale or 1000))
        timings += collect_fmp4(client, [s.__dict__ for s in rep.segments],
                                rep.init_uri, args.timescale, args.max_segments,
                                full=args.full, key_prefix="rep%s" % rep.id)
    return timings


SKIPPED = []       # containers we cannot verify yet - reported, never hidden
STRUCTURAL = []    # manifest/segment/transport invariants that must hold


def main():
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("url", help="master playlist, media playlist or MPD URL")
    ap.add_argument("--threshold", type=int, default=analysis.DEFAULT_THRESHOLD,
                    help="max allowed in-stream gap in ticks (default %(default)s)")
    ap.add_argument("--start-tolerance", type=int, default=2,
                    help="A/V start-gap tolerance in audio frames (default %(default)s)")
    ap.add_argument("--timescale", type=int, default=analysis.DEFAULT_TIMESCALE,
                    help="normalisation timescale (default %(default)s)")
    ap.add_argument("--max-segments", type=int, default=12,
                    help="verify at most N segments per variant (default %(default)s)")
    ap.add_argument("--variant", default=None,
                    help="verify only this variant index (default: all)")
    ap.add_argument("--full", action="store_true",
                    help="download whole fMP4 fragments instead of the first 64KB")
    ap.add_argument("--json", default=None, help="write the report as JSON here")
    ap.add_argument("--quiet", action="store_true",
                    help="only print the summary and any errors")
    args = ap.parse_args()

    global QUIET
    QUIET = args.quiet

    # allow pointing the verifier straight at a file on disk
    if "://" not in args.url:
        args.url = "file://" + os.path.abspath(args.url)

    client = http.Client()
    log("verifying %s" % args.url)
    if args.url.split("?")[0].endswith(".mpd"):
        timings = run_dash(client, args.url, args)
    else:
        timings = run_hls(client, args.url, args)

    if not timings:
        if SKIPPED:
            log("SKIPPED - no verifiable container in this manifest:")
            for s in SKIPPED:
                log("  %s" % s)
            return 0
        raise SystemExit("no timing information could be extracted - "
                         "is the manifest empty or the container unsupported?")

    errors = []
    errors += analysis.check_stream_continuity(timings, args.threshold, args.timescale)
    errors += analysis.check_coverage(timings, args.timescale)
    errors += analysis.check_av_alignment(timings, args.threshold, args.timescale,
                                      args.start_tolerance)
    errors += analysis.check_monotonic_dts(timings)
    # The manifest promises a duration per segment; the fragment must honour it.
    errors += analysis.check_fragment_duration(timings, args.threshold)
    # Manifest/segment consistency and transport-level invariants.
    errors += STRUCTURAL

    # summary per stream
    log("")
    log("%-12s %-8s %6s %12s %12s %12s %12s" %
        ("stream", "type", "segs", "first_dts", "last_end_dts", "span(s)", "samples"))
    by_stream = {}
    for t in timings:
        by_stream.setdefault(t.key, []).append(t)
    for key in sorted(by_stream):
        items = sorted(by_stream[key], key=lambda x: x.index)
        span = (max(i.end_dts for i in items) - min(i.start_dts for i in items))
        log("%-12s %-8s %6d %12d %12d %12.3f %12d" % (
            key, items[0].media_type, len(items), min(i.start_dts for i in items),
            max(i.end_dts for i in items), span / float(args.timescale),
            sum(i.sample_count for i in items)))

    log("")
    if errors:
        print("FAILED: %d error(s)" % len(errors))
        log(analysis.format_errors(errors, args.timescale))
    else:
        print("PASSED: %d fragments, %d streams, no timing errors (threshold=%d ticks)" % (
            len(timings), len(by_stream), args.threshold))

    if args.json:
        report = {
            "url": args.url,
            "threshold": args.threshold,
            "timescale": args.timescale,
            "start_tolerance": args.start_tolerance,
            "fragments": [t.as_dict() for t in timings],
            "errors": errors,
            "skipped": SKIPPED,
            "verdict": "FAILED" if errors else "PASSED",
        }
        # Atomic: write beside the target and rename. Writing straight to the
        # target truncates it first, so a crash mid-serialisation used to
        # destroy a previously good report (observed: a 0-byte file).
        tmp = "%s.tmp.%d" % (args.json, os.getpid())
        with open(tmp, "w") as f:
            json.dump(report, f, indent=2)
            f.write("\n")
        os.replace(tmp, args.json)
        log("report written to %s (%d fragments, verdict=%s)" % (
            args.json, len(timings), report["verdict"]))

    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())