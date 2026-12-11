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
    "avc_aac_allkey.mp4": (
        "the file has no stss box, so every sample is a sync sample (ISO 14496-12 "
        "8.6.2); vod marks them key frames, the reference marks none (found by the "
        "per-sample key-frame check, which the older timing-only goldens could not see)"
    ),
    "hls avc_ac3.mp4": (
        "AC-3 in MPEG-TS: vod packs frames into PES packets from the first frame it "
        "outputs, and with the leading audio before the first video frame omitted the "
        "grouping (and so the per-PES hashes) differs from the reference's; the fMP4 "
        "and DASH outputs carry the same frames and match one for one"
    ),
    "editlist.mp4": (
        "vod drops the pre-roll of a cut file (video before the first key "
        "frame at or after the edit-list media_time, audio before its first "
        "sample at or after it); the reference keeps it, so the sample counts "
        "differ and the timeline is shorter"
    ),
}

# Inputs whose output may differ from the reference by a constant offset per
# track (checked with the timing-tolerant mode, after a byte comparison fails):
# vod honours the edit-list media_time and moves each track earlier by its own
# media_time (see docs/api.md, "Edit lists"), and, for inputs with video, may omit
# the audio before the first video frame (docs/api.md). Inputs whose output is
# still byte-identical are matched in byte mode first and never reach the
# tolerant comparison.
TIMING_TOLERANT_INPUTS = {
    "avc_aac.mp4", "avc_aac_2audio.mp4", "avc_aac_allkey.mp4",
    "avc_aac_faststart.mp4", "avc_aac_movtext.mp4", "avc_aac_negcts.mp4",
    "avc_aac_vfr.mp4", "avc_ac3.mp4", "hevc_aac.mp4", "tiny_3s.mp4",
    "vp9_opus.mp4", "nonzero_start.mp4", "editlist.mp4",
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
        if getattr(t, "samples", None):
            streams[t.key]["samples"] = t.samples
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
TIMING_FIELDS = ("start_dts", "end_dts", "min_pts", "max_pts")
# Timestamps are rescaled to 90 kHz (and tracks to their own tick) on capture, so
# one constant per track holds only to the rounding of that rescale.
TIMING_TOLERANCE_TICKS = 2


def _track_samples(reps_by_id, rid, key):
    """The samples of one track across all segments, in segment order, as
    parallel lists."""
    cols = {"dts": [], "pts": [], "sizes": [], "keys": [], "hashes": []}
    for seg in sorted(reps_by_id[rid]["segments"], key=lambda s: s["index"]):
        st = seg["streams"].get(key, {}).get("samples")
        if not st:
            continue
        cols["dts"] += [int(v) for v in st["dts"].split(",")]
        cols["pts"] += [int(v) for v in st["pts"].split(",")]
        cols["sizes"] += st["sizes"].split(",")
        cols["keys"] += list(st["keys"])
        cols["hashes"] += st["hashes"].split(",")
    return cols


def _media_types(reps):
    """{(rep id, stream key): media_type} over all segments."""
    out = {}
    for r in reps:
        for seg in r["segments"]:
            for key, st in seg["streams"].items():
                out.setdefault((r["id"], key), st.get("media_type"))
    return out


def _first_video_pts(reps):
    """The earliest video pts in the set (90 kHz), or None without video. An
    fMP4 writer may subtract the B-frame delay from every composition offset
    (a pts that sits before its dts, with no edit list to undo it); the frame
    is then presented that much later than its listed pts, so the delay (the
    largest dts - pts of the first segment's samples) is added back."""
    best = None
    for r in reps:
        for seg in r["segments"][:1]:
            for st in seg["streams"].values():
                if st.get("media_type") != "video" or st.get("min_pts") is None:
                    continue
                smp = st.get("samples") or {}
                delay = 0
                if smp.get("dts") and smp.get("pts"):
                    delay = max([0] + [int(d) - int(p) for d, p in
                                       zip(smp["dts"].split(","), smp["pts"].split(","))])
                start = st["min_pts"] + delay
                best = start if best is None else min(best, start)
    return best


def diff_reps_tolerant(expected_reps, actual_reps):
    """Timing-tolerant comparison for shifted inputs. Returns (diffs, extras, drops).

    The representations, init segments and codecs must match exactly. The
    segment count, the segment URLs and the declared durations are NOT compared:
    vod's timeline can be longer than the reference's, so it lists segments of
    its own (every one of them is read). Each track is compared across all its
    segments, concatenated: the reference's samples must equal vod's first N
    samples (same sizes, bytes (hash) and key flags, and dts and pts equal after
    subtracting ONE constant for the track). vod may have extra samples only
    after the reference's last one; `extras` maps each track to how many.
    For an input with video, vod starts the presentation at the first video
    frame, so an audio track may lack LEADING samples whose pts is before the
    first video pts of the reference; `drops` maps each such track to how many.
    The rest of the audio must still equal vod's samples one for one.
    Which segment a sample falls in may differ, so segment-level counts and
    timestamps are not compared. Anything else is a difference."""
    diffs = []
    extras = {}
    drops = {}
    exp_by_id = {r["id"]: r for r in expected_reps}
    act_by_id = {r["id"]: r for r in actual_reps}
    video_start = _first_video_pts(actual_reps)
    exp_types = _media_types(expected_reps)

    def bare(reps):
        out = []
        for r in reps:
            r = dict(r)
            r["segments"] = []
            r["segment_count"] = 0
            out.append(r)
        return out
    diffs += diff_reps(bare(expected_reps), bare(actual_reps))
    for rid, exp in exp_by_id.items():
        act = act_by_id.get(rid)
        if act is None:
            continue
        exp_keys = {k for s in exp["segments"] for k in s["streams"]}
        act_keys = {k for s in act["segments"] for k in s["streams"]}
        if exp_keys != act_keys:
            diffs.append("rep %s streams: expected=%s actual=%s"
                         % (rid, sorted(exp_keys), sorted(act_keys)))
        for key in sorted(exp_keys & act_keys):
            e = _track_samples(exp_by_id, rid, key)
            a = _track_samples(act_by_id, rid, key)
            label = "rep %s stream %s" % (rid, key)
            if not e["dts"] and not a["dts"]:
                diffs.append("%s: no per-sample data in the golden (recapture it)" % label)
                continue
            # Leading audio before the first video frame may be omitted. The
            # reference's samples map to vod's by the track's one constant, so
            # the dropped ones are checked against vod's own first video pts.
            k = 0
            if video_start is not None and exp_types.get((rid, key)) == "audio":
                for cand in range(1, len(e["dts"])):
                    m = len(e["dts"]) - cand
                    if m > len(a["dts"]):
                        continue
                    if e["hashes"][cand] != a["hashes"][0]:
                        continue
                    if not all(e[f][cand:] == a[f][:m] for f in ("sizes", "keys", "hashes")):
                        continue
                    offset = a["pts"][0] - e["pts"][cand]
                    if all(e["pts"][j] + offset < video_start + TIMING_TOLERANCE_TICKS
                           for j in range(cand)):
                        k = cand
                    break
            if k:
                drops[label] = k
                e = {f: v[k:] for f, v in e.items()}
            n = len(e["dts"])
            if len(a["dts"]) < n:
                diffs.append("%s sample count: expected=%d actual=%d (vod has fewer)"
                             % (label, n, len(a["dts"])))
                continue
            if len(a["dts"]) > n:
                extras[label] = len(a["dts"]) - n
            for field in ("sizes", "keys", "hashes"):
                if e[field] != a[field][:n]:
                    first = next(i for i, (x, y) in enumerate(zip(e[field], a[field])) if x != y)
                    diffs.append("%s %s differ from sample %d: expected=%r actual=%r"
                                 % (label, field, first, e[field][first], a[field][first]))
            for field in ("dts", "pts"):
                offset = a[field][0] - e[field][0]
                bad = [i for i in range(n)
                       if abs((a[field][i] - e[field][i]) - offset) > TIMING_TOLERANCE_TICKS]
                if bad:
                    i = bad[0]
                    diffs.append("%s %s: %d samples off the constant offset %d; first is "
                                 "sample %d expected=%d actual=%d"
                                 % (label, field, len(bad), offset, i, e[field][i], a[field][i]))
    return diffs, extras, drops


def diff_reps(expected_reps, actual_reps):
    """Byte mode: every field of every stream equal."""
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
                fields = ("media_type",) + TIMING_FIELDS + (
                    "sample_count", "frame_duration", "samples")
                for field in fields:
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
    matched = failed = allowed = tolerant = 0
    extra_total = extra_inputs = drop_total = drop_inputs = 0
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
        if diffs and args.timing_tolerant and input_file in TIMING_TOLERANT_INPUTS:
            loose, extra, dropped = diff_reps_tolerant(golden["representations"], reps)
            if not loose:
                tolerant += 1
                note = ""
                if extra:
                    extra_total += sum(extra.values())
                    extra_inputs += 1
                    note = "; vod has extra samples after the reference's last: " + ", ".join(
                        "%s +%d" % kv for kv in sorted(extra.items()))
                if dropped:
                    drop_total += sum(dropped.values())
                    drop_inputs += 1
                    note += "; vod omits leading audio before the first video frame: " + ", ".join(
                        "%s -%d" % kv for kv in sorted(dropped.items()))
                print("TIMING %s: same samples, sizes, bytes and key frames; "
                      "timestamps differ by one constant per track%s" % (label, note))
                continue
            diffs = loose
        allow = ALLOWED_DEVIATIONS.get(label) or ALLOWED_DEVIATIONS.get(input_file)
        if diffs and allow:
            allowed += 1
            print("ALLOWED %s: %s" % (label, allow))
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
    print("goldens: byte-identical %d, timing-tolerant %d, failed %d, allowed deviations %d"
          % (matched, tolerant, failed, allowed))
    if extra_total:
        print("extra samples after the reference's last: %d in %d outputs"
              % (extra_total, extra_inputs))
    if drop_total:
        print("leading audio omitted (before the first video frame): %d samples in %d outputs"
              % (drop_total, drop_inputs))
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
    ap.add_argument("--timing-tolerant", action="store_true",
                    help="for inputs in TIMING_TOLERANT_INPUTS, accept a "
                         "constant timestamp offset per track when the "
                         "samples (count, sizes, bytes, key frames) match")
    parsed = ap.parse_args(argv)
    if parsed.template is None:
        parsed.template = FLAVOR_TEMPLATES[parsed.flavor]
    return cmd_verify(parsed)


if __name__ == "__main__":
    sys.exit(main())
