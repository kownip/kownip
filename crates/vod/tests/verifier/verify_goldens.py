#!/usr/bin/env python3
"""
verify_goldens.py - golden capture helper + offline comparator.

Golden layout: tests/goldens/<oracle>/<input-file>/<protocol>.json
(commit-able small JSON; no media bytes). <oracle> is "reference" (.mp4
inputs, captured from the faithful nginx-vod-module) or "ffmpeg" (.mkv
inputs, captured from the ffmpeg oracle - the MKV-enabled reference has a
measured last-GOP duration defect, see tests/README.md finding 1b).

Two modes:

  capture (used by tests/capture_goldens.sh, one URL at a time):
    verify_goldens.py capture-one --url <manifest> --protocol hls|hlsfmp4|dash
        --source reference|ffmpeg --input-file <name> --input-sha256 <hex>
        --media-duration <seconds> --captured-from <base> --out <path>
    Fetches the manifest plus every segment/init, extracts per-segment
    declared durations and per-stream timing (via analysis.py - imported, not
    reimplemented) and an init-segment summary (via mp4parse.py), then
    self-validates: sum(declared durations) within 5% of the media duration
    and every advertised segment served (HTTP 200/206). On validation failure
    NOTHING is written and a loud warning is printed.

  compare (the acceptance check, works against any server):
    verify_goldens.py <base-url> <goldens-dir> [--flavor reference|ffmpeg]
    Re-captures the same structure live from <base-url> (URL construction is
    -template aware, see --template) and reports per input/protocol MATCH or a
    diff listing each differing field with expected/actual. Exit non-zero on
    any mismatch.
"""

import argparse
import hashlib
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import analysis  # noqa: E402
import fetch as http  # noqa: E402
import manifests  # noqa: E402
import mp4parse  # noqa: E402
import tsparse  # noqa: E402


PROTOCOLS = ("hls", "hlsfmp4", "dash")

# {flavor: {protocol: (proto_path, manifest)}}
FLAVORS = {
    "reference": {
        "hls": ("local/hls/content", "index.m3u8"),
        "hlsfmp4": ("local/hlsfmp4/content", "index.m3u8"),
        "dash": ("local/dash/content", "manifest.mpd"),
    },
    "ffmpeg": {
        "hls": ("ts", "index.m3u8"),
        "hlsfmp4": ("fmp4", "index.m3u8"),
        "dash": ("dash", "manifest.mpd"),
    },
}

# Default URL template per flavor. Placeholders: {base} {proto_path} {proto}
# {file} {manifest}. The reference nests file under the location
# (/local/hls/content/<file>/...); the ffmpeg static oracle nests the
# protocol under the file (/<file>/ts/...).
FLAVOR_TEMPLATES = {
    "reference": "{base}/{proto_path}/{file}/{manifest}",
    "ffmpeg": "{base}/{file}/{proto_path}/{manifest}",
}

DEFAULT_TEMPLATE = FLAVOR_TEMPLATES["reference"]

# Inputs where vod differs from the reference on purpose. A difference here is
# reported as ALLOWED and does not fail the run; a match is still a MATCH.
ALLOWED_DEVIATIONS = {
    "editlist.mp4": (
        "vod trims a positive edit-list media_time longer than 100 ms; the "
        "reference ignores it (its audio and video start at 0, 8.6 s declared "
        "against 8.1 s of picture)"
    ),
}


def build_url(template, base, flavor, protocol, input_file):
    proto_path, manifest = FLAVORS[flavor][protocol]
    url = template.replace("{base}", base.rstrip("/"))
    url = url.replace("{proto_path}", proto_path)
    url = url.replace("{proto}", protocol)
    url = url.replace("{file}", input_file)
    url = url.replace("{manifest}", manifest)
    return url


def _basename(url):
    return url.split("?", 1)[0].rsplit("/", 1)[-1]


def _utf8(data):
    return data.decode("utf-8", "replace") if isinstance(data, bytes) else data


# ---------------------------------------------------------------------------
# init-segment summary
# ---------------------------------------------------------------------------
def _stsd_hashes(buf):
    """{track_id: sha256(stsd payload bytes)} walked per trak box."""
    out = {}
    for top in mp4parse.iter_boxes(buf):
        if top.type != b"moov":
            continue
        for trak in mp4parse.children(buf, top):
            if trak.type != b"trak":
                continue
            summary = mp4parse.parse_trak_summary(buf, trak)
            tid = summary.get("track_id")
            for mdia in mp4parse.children(buf, trak):
                if mdia.type != b"mdia":
                    continue
                for minf in mp4parse.children(buf, mdia):
                    if minf.type != b"minf":
                        continue
                    for stbl in mp4parse.children(buf, minf):
                        if stbl.type != b"stbl":
                            continue
                        for stsd in mp4parse.children(buf, stbl):
                            if stsd.type == b"stsd" and tid is not None:
                                payload = bytes(buf[stsd.payload_start:stsd.payload_end])
                                out[str(tid)] = hashlib.sha256(payload).hexdigest()
    return out


def init_summary(client, init_url):
    """Parse an init segment; returns (summary_dict_or_None, fetch_status)."""
    if not init_url:
        return None, None
    resp = client.get(init_url)
    if resp.status != 200:
        return None, resp.status
    try:
        info = mp4parse.parse_init_segment(resp.body)
    except Exception as e:  # noqa: BLE001 - EBML/WebM or truncated input
        return {"note": "init segment is not ISOBMFF: %s" % e,
                "url": _basename(init_url)}, resp.status
    if not info.get("tracks"):
        return {"note": "no moov/trak found (probably WebM output)",
                "url": _basename(init_url)}, resp.status
    tracks = []
    for t in info["tracks"]:
        handler = t["handler"].decode("latin1") if t["handler"] else None
        entry = t["sample_entry"].decode("latin1") if t["sample_entry"] else None
        tracks.append({"track_id": t["track_id"], "handler": handler,
                       "timescale": t["timescale"], "sample_entry": entry,
                       "width": t["width"], "height": t["height"],
                       "channels": t["channels"]})
    try:
        stsd = _stsd_hashes(resp.body)
    except Exception:  # noqa: BLE001 - never let hashing fail a capture
        stsd = {}
    major = info.get("major_brand")
    return {"url": _basename(init_url),
            "major_brand": major.decode("latin1") if major else None,
            "has_mvex": info.get("has_mvex"),
            "tracks": tracks, "stsd_sha256": stsd}, resp.status


# ---------------------------------------------------------------------------
# segment timing (analysis.py does the work; this only drives fetching)
# ---------------------------------------------------------------------------
def _streams_from_timings(timings):
    streams = {}
    for t in timings:
        streams[t.key] = {"media_type": t.media_type,
                          "start_dts": t.start_dts, "end_dts": t.end_dts,
                          "min_pts": t.min_pts, "max_pts": t.max_pts,
                          "sample_count": t.sample_count,
                          "frame_duration": t.frame_duration}
    return streams


def hls_capture(client, media_url, errors):
    resp = client.get(media_url)
    if resp.status != 200:
        errors.append("manifest %s -> HTTP %d" % (media_url, resp.status))
        return None
    pl = manifests.parse_hls_media(resp.body, resp.url)
    if not pl.segments:
        errors.append("manifest %s has no segments" % media_url)
        return None
    is_ts = any(s["uri"].split("?")[0].endswith(".ts") for s in pl.segments)
    kind = "hls-ts" if is_ts else ("hls-fmp4" if pl.init_uri else "hls-vtt")
    init, init_status = init_summary(client, pl.init_uri)
    if pl.init_uri and init_status != 200:
        errors.append("init segment %s -> HTTP %s" % (pl.init_uri, init_status))
    track_map = {}
    if pl.init_uri and init and "tracks" in init:
        for t in init["tracks"]:
            mt = {"vide": "video", "soun": "audio", "subt": "subtitle"}.get(
                t["handler"], "other")
            track_map[t["track_id"]] = {"media_type": mt,
                                        "timescale": t["timescale"] or 90000}
    segs = []
    for seg in pl.segments:
        r = client.get(seg["uri"])
        if r.status not in (200, 206):
            errors.append("segment %s -> HTTP %d (advertised by the manifest)"
                          % (seg["uri"], r.status))
            continue
        if is_ts:
            parsed = tsparse.parse_segment(r.body)
            timings = analysis.ts_fragment_timing(
                seg["uri"], r.body, parsed, analysis.DEFAULT_TIMESCALE)
        else:
            timings = analysis.fmp4_fragment_timing(
                seg["uri"], r.body, track_map, seg["index"],
                analysis.DEFAULT_TIMESCALE)
        for t in timings:
            t.declared_duration = seg.get("duration")
        segs.append({"index": seg["index"], "url": _basename(seg["uri"]),
                     "declared_duration": seg.get("duration"),
                     "streams": _streams_from_timings(timings)})
    return {"id": "media", "kind": kind,
            "manifest_url": _basename(media_url),
            "init_url": _basename(pl.init_uri) if pl.init_uri else None,
            "init": init, "segment_count": len(pl.segments), "segments": segs}


def dash_capture(client, mpd_url, errors):
    resp = client.get(mpd_url)
    if resp.status != 200:
        errors.append("manifest %s -> HTTP %d" % (mpd_url, resp.status))
        return None
    mpd = manifests.parse_dash(resp.body, resp.url)
    reps = []
    for rep in mpd.representations:
        if not rep.segments:
            errors.append("rep %s exposes no segments" % rep.id)
            continue
        webm = (rep.mime_type or "").endswith("webm")
        kind = "dash-webm" if webm else "dash-mp4"
        init, init_status = init_summary(client, rep.init_uri)
        if rep.init_uri and init_status != 200:
            errors.append("init segment %s -> HTTP %s" % (rep.init_uri, init_status))
        track_map = {}
        if init and "tracks" in init:
            for t in init["tracks"]:
                mt = {"vide": "video", "soun": "audio", "subt": "subtitle"}.get(
                    t["handler"], "other")
                track_map[t["track_id"]] = {"media_type": mt,
                                            "timescale": t["timescale"] or 90000}
        segs = []
        for seg in rep.segments:
            r = client.get(seg.uri)
            if r.status not in (200, 206):
                errors.append("segment %s -> HTTP %d (advertised by the manifest)"
                              % (seg.uri, r.status))
                continue
            if webm:
                streams = {}
            else:
                timings = analysis.fmp4_fragment_timing(
                    seg.uri, r.body, track_map, seg.index,
                    analysis.DEFAULT_TIMESCALE, key_prefix="rep%s" % rep.id)
                for t in timings:
                    t.declared_duration = seg.duration
                streams = _streams_from_timings(timings)
            segs.append({"index": seg.index, "url": _basename(seg.uri),
                         "declared_duration": seg.duration, "streams": streams})
        reps.append({"id": rep.id, "kind": kind,
                     "mime_type": rep.mime_type, "codecs": rep.codecs,
                     "init_url": _basename(rep.init_uri) if rep.init_uri else None,
                     "init": init, "segment_count": len(rep.segments),
                     "segments": segs})
    if not reps:
        return None
    return reps


def capture_manifest(client, url, protocol):
    """Returns (representations_list, errors). Full segment downloads."""
    errors = []
    if url.split("?", 1)[0].endswith(".mpd") or protocol == "dash":
        reps = dash_capture(client, url, errors)
        reps = reps if reps is not None else []
    else:
        rep = hls_capture(client, url, errors)
        reps = [rep] if rep is not None else []
    return reps, errors


# ---------------------------------------------------------------------------
# capture-one (self-validating; writes nothing on failure)
# ---------------------------------------------------------------------------
def validate(reps, media_duration):
    problems = []
    if not reps:
        return ["no representations captured"]
    for rep in reps:
        if not rep["segments"]:
            problems.append("rep %s: no segments captured" % rep["id"])
            continue
        declared = [s["declared_duration"] for s in rep["segments"]
                    if s["declared_duration"] is not None]
        if len(declared) != len(rep["segments"]):
            problems.append("rep %s: %d/%d segments lack a declared duration"
                            % (rep["id"], len(rep["segments"]) - len(declared),
                               len(rep["segments"])))
            continue
        total = sum(declared)
        if media_duration and abs(total - media_duration) > 0.05 * media_duration:
            problems.append(
                "rep %s: sum(declared)=%.3fs differs from media duration %.3fs "
                "by more than 5%%" % (rep["id"], total, media_duration))
        if rep["kind"] in ("hls-fmp4", "dash-mp4") and not rep.get("init"):
            problems.append("rep %s: fMP4 without a parseable init segment"
                            % rep["id"])
    return problems


def cmd_capture_one(args):
    client = http.Client()
    reps, errors = capture_manifest(client, args.url, args.protocol)
    problems = list(errors)
    media_duration = float(args.media_duration) if args.media_duration else 0.0
    problems += validate(reps, media_duration)
    if problems:
        print("WARNING: NOT writing golden for %s %s - self-validation failed:"
              % (args.input_file, args.protocol))
        for p in problems:
            print("  - %s" % p)
        return 1
    golden = {"source": args.source, "protocol": args.protocol,
              "input_file": args.input_file, "input_sha256": args.input_sha256,
              "media_duration": media_duration,
              "captured_from": args.captured_from, "manifest_url": args.url,
              "manifest_basename": _basename(args.url),
              "representations": reps}
    os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
    with open(args.out, "w") as f:
        json.dump(golden, f, indent=2, sort_keys=True)
        f.write("\n")
    nseg = sum(len(r["segments"]) for r in reps)
    print("captured %s %s: %d rep(s), %d segment(s) -> %s"
          % (args.input_file, args.protocol, len(reps), nseg, args.out))
    return 0


# ---------------------------------------------------------------------------
# compare
# ---------------------------------------------------------------------------
def diff_reps(expected_reps, actual_reps):
    diffs = []
    actual_by_id = {r["id"]: r for r in actual_reps}
    for exp in expected_reps:
        act = actual_by_id.get(exp["id"])
        if act is None:
            diffs.append("rep %s: missing live (expected %d segments)"
                         % (exp["id"], exp["segment_count"]))
            continue
        if act["segment_count"] != exp["segment_count"]:
            diffs.append("rep %s segment_count: expected=%s actual=%s"
                         % (exp["id"], exp["segment_count"], act["segment_count"]))
        if (act.get("init") is not None) != (exp.get("init") is not None):
            diffs.append("rep %s init: expected=%s actual=%s"
                         % (exp["id"], "present" if exp.get("init") else "absent",
                            "present" if act.get("init") else "absent"))
        elif exp.get("init") is not None and act.get("init") != exp.get("init"):
            diffs.append("rep %s init: expected=%s actual=%s"
                         % (exp["id"], json.dumps(exp["init"], sort_keys=True),
                            json.dumps(act["init"], sort_keys=True)))
        actual_segs = {s["index"]: s for s in act["segments"]}
        for es in exp["segments"]:
            a = actual_segs.get(es["index"])
            if a is None:
                diffs.append("rep %s seg %s: missing live (expected url %s)"
                             % (exp["id"], es["index"], es["url"]))
                continue
            for field in ("url", "declared_duration"):
                if a.get(field) != es.get(field):
                    diffs.append("rep %s seg %s %s: expected=%r actual=%r"
                                 % (exp["id"], es["index"], field,
                                    es.get(field), a.get(field)))
            if set(a["streams"]) != set(es["streams"]):
                diffs.append("rep %s seg %s streams: expected=%s actual=%s"
                             % (exp["id"], es["index"],
                                sorted(es["streams"]), sorted(a["streams"])))
                continue
            for key in sorted(es["streams"]):
                for field in ("media_type", "start_dts", "end_dts",
                              "min_pts", "max_pts", "sample_count",
                              "frame_duration"):
                    if a["streams"][key].get(field) != es["streams"][key].get(field):
                        diffs.append(
                            "rep %s seg %s stream %s %s: expected=%r actual=%r"
                            % (exp["id"], es["index"], key, field,
                               es["streams"][key].get(field),
                               a["streams"][key].get(field)))
    for rid in sorted(set(actual_by_id) - {r["id"] for r in expected_reps}):
        diffs.append("rep %s: unexpected live representation" % rid)
    return diffs


def cmd_verify(args):
    goldens = []
    for root, _, files in os.walk(args.goldens_dir):
        for fn in sorted(files):
            if fn.endswith(".json"):
                goldens.append(os.path.join(root, fn))
    if not goldens:
        print("no goldens found under %s" % args.goldens_dir)
        return 2
    client = http.Client()
    matched = failed = allowed = 0
    failures = []
    for path in sorted(goldens):
        with open(path) as f:
            golden = json.load(f)
        proto = golden["protocol"]
        input_file = golden["input_file"]
        url = build_url(args.template, args.base, args.flavor, proto, input_file)
        reps, errors = capture_manifest(client, url, proto)
        label = "%s %s" % (proto, input_file)
        if errors and not reps:
            failed += 1
            failures.append(label)
            print("FAIL %s" % label)
            for e in errors:
                print("  - %s" % e)
            continue
        diffs = diff_reps(golden["representations"], reps)
        if diffs and input_file in ALLOWED_DEVIATIONS:
            allowed += 1
            print("ALLOWED %s: %s" % (label, ALLOWED_DEVIATIONS[input_file]))
        elif diffs:
            failed += 1
            failures.append(label)
            print("FAIL %s" % label)
            for d in diffs[:30]:
                print("  - %s" % d)
            if len(diffs) > 30:
                print("  - ... and %d more" % (len(diffs) - 30))
        else:
            matched += 1
            print("MATCH %s" % label)
    print("")
    print("goldens: matched %d, failed %d, allowed deviations %d" % (matched, failed, allowed))
    if failures:
        print("failures:")
        for fl in failures:
            print("  %s" % fl)
        return 1
    return 0


def main(argv=None):
    if argv is None:
        argv = sys.argv[1:]
    if argv[:1] == ["capture-one"]:
        ap = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
        ap.add_argument("mode", choices=("capture-one",))
        ap.add_argument("--url", required=True)
        ap.add_argument("--protocol", required=True, choices=PROTOCOLS)
        ap.add_argument("--source", required=True, choices=("reference", "ffmpeg"))
        ap.add_argument("--input-file", required=True)
        ap.add_argument("--input-sha256", required=True)
        ap.add_argument("--media-duration", required=True)
        ap.add_argument("--captured-from", required=True)
        ap.add_argument("--out", required=True)
        return cmd_capture_one(ap.parse_args(argv))

    # compare mode: verify_goldens.py <base-url> <goldens-dir>
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("base", help="base URL of the server under test")
    ap.add_argument("goldens_dir", help="goldens dir (e.g. tests/goldens/reference)")
    ap.add_argument("--flavor", default="reference", choices=tuple(FLAVORS),
                    help="URL layout of the server under test (default %(default)s)")
    ap.add_argument("--template", default=None,
                    help="URL template with {base} {proto_path} {proto} {file} "
                         "{manifest} (default depends on --flavor)")
    parsed = ap.parse_args(argv)
    if parsed.template is None:
        parsed.template = FLAVOR_TEMPLATES[parsed.flavor]
    return cmd_verify(parsed)


if __name__ == "__main__":
    sys.exit(main())
