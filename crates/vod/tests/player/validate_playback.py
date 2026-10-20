#!/usr/bin/env python3
"""
validate_playback.py - prove a real player can PLAY a served manifest.

    ./validate_playback.py http://127.0.0.1:18080/avc_aac.mp4/fmp4/index.m3u8
    ./validate_playback.py http://127.0.0.1:8001/local/hlsfmp4/content/avc_aac.mp4/index.m3u8
    ./validate_playback.py <dash-manifest.mpd> --json report.json

Takes a manifest URL and validates that a real demuxer/decoder consumes it:

  1. DECODE with ffmpeg as the player: ffmpeg consumes the served manifest
     over HTTP natively (HLS) with `-v error -map 0 -f null -`. Exit status
     must be 0 and stderr must be empty, so an undecodable audio track cannot
     hide behind a good video track. DASH is driven the same way except for
     delivery: this ffmpeg build has no MPD demuxer
     (`ffmpeg -demuxers | grep dash` shows only `webm_dash_manifest`), so the
     tool expands the manifest's own SegmentTimeline, downloads exactly the
     segments it advertises (init + media, per representation), concatenates
     them, and decodes the result with the same ffmpeg -map 0 pass.
  2. FRAME-ACCURATE ACCOUNTING: ffprobe -count_frames -show_streams on the
     served output gives per-stream nb_read_frames; packet dumps give the
     decoded span. Both are compared against the SOURCE file
     (tests/corpus/files/<file>, auto-discovered from the URL, or --source).
  3. A/V SYNC: for fixtures with video+audio, decoded start times and end
     times must agree within AV_SYNC_TOLERANCE (see TOLERANCES below).

Exit code 0 = PASS (possibly with visible SKIPs). Non-zero = FAIL.
A stream that cannot be validated is a SKIP with a reason, never silence.

Conventions follow tests/verifier/verify_timing.py: a single verdict line,
--json with an atomic write, stdlib only.
"""

import argparse
import json
import os
import subprocess
import sys
import tempfile
import urllib.request

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)),
                                "..", "verifier"))
import manifests  # noqa: E402  (read-only reuse; owned by another workstream)

# ---------------------------------------------------------------------------
# Tolerances. Every number is justified by a measurement of the ffmpeg oracle
# on avc_aac.mp4 (see README "Tolerances"; do not tune these to pass).
# ---------------------------------------------------------------------------
FRAME_TOLERANCE = 1        # at most 1 frame per track

# WebM decodability policy (PLAN.md D9). The reference's own WebM VIDEO does not
# decode (ffmpeg rc=183 on its init+fragment) while its timing tables are
# self-consistent, so a WebM stream is judged by whether ffmpeg consumes it, NOT
# by byte-equality with the reference. By default a WebM representation that does
# not decode is a FAILURE: a skip here would let a writer claim a gate it never
# passed. --allow-undecodable-webm exists only for runs against the known-broken
# reference, and records a skip with the reason.
ALLOW_UNDECODABLE_WEBM = False
DURATION_TOLERANCE = 0.05  # seconds, per track decoded-span vs source duration
AV_SYNC_TOLERANCE = 0.05   # seconds, |video.start - audio.start| and |end - end|

TIMEOUT = 180  # seconds per ffmpeg/ffprobe call
QUIET = False


def log(msg):
    if not QUIET:
        print(msg, flush=True)


def http_get(url, timeout=30):
    req = urllib.request.Request(url, headers={"User-Agent": "vod-player-check/1.0"})
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return resp.status, resp.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()
    except Exception as e:  # noqa: BLE001
        return -1, ("fetch error: %s" % e).encode()


def run_cmd(cmd, timeout=TIMEOUT):
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        return p.returncode, p.stdout, p.stderr
    except subprocess.TimeoutExpired:
        return 124, "", "timed out after %ds: %s" % (timeout, " ".join(cmd))
    except Exception as e:  # noqa: BLE001
        return 127, "", "could not run %s: %s" % (cmd[0], e)


# ---------------------------------------------------------------------------
# ffmpeg / ffprobe primitives. Exact commands are echoed in the report.
# ---------------------------------------------------------------------------
def ffmpeg_decode(url_or_file):
    cmd = ["ffmpeg", "-v", "error", "-i", url_or_file,
           "-map", "0", "-f", "null", "-"]
    return cmd, run_cmd(cmd)


def ffprobe_streams(url_or_file, count_frames=True):
    cmd = ["ffprobe", "-v", "error"]
    if count_frames:
        cmd.append("-count_frames")
    cmd += ["-show_entries",
            "stream=index,codec_type,codec_name,width,height,"
            "sample_rate,channels,nb_read_frames,start_time,duration",
            "-of", "json", url_or_file]
    rc, out, err = run_cmd(cmd)
    if rc != 0:
        return cmd, None, err
    try:
        return cmd, json.loads(out).get("streams", []), ""
    except ValueError as e:
        return cmd, None, "ffprobe output unparsable: %s" % e


def ffprobe_packets(url_or_file, stream_spec):
    cmd = ["ffprobe", "-v", "error", "-select_streams", stream_spec,
           "-show_entries", "packet=pts_time,duration_time",
           "-of", "json", url_or_file]
    rc, out, err = run_cmd(cmd)
    if rc != 0:
        return cmd, None, err
    try:
        return cmd, json.loads(out).get("packets", []), ""
    except ValueError as e:
        return cmd, None, "ffprobe output unparsable: %s" % e


def packet_span(packets):
    """(first_pts, end_time) from a packet dump; None when empty/unparseable."""
    try:
        first = float(packets[0]["pts_time"])
        last = packets[-1]
        end = float(last["pts_time"]) + float(last.get("duration_time", 0))
        return first, end
    except (IndexError, KeyError, TypeError, ValueError):
        return None


# ---------------------------------------------------------------------------
# Manifest handling
# ---------------------------------------------------------------------------
def looks_like_mpd(url, body):
    if url.split("?")[0].endswith(".mpd"):
        return True
    head = body[:200].decode("utf-8", "replace")
    return "<MPD" in head


def hls_media_playlists(manifest_url):
    """Return [(label, media_url)] for every playable (non-iframe) variant."""
    status, body = http_get(manifest_url)
    if status != 200:
        raise SystemExit("manifest %s -> HTTP %s" % (manifest_url, status))
    text = body.decode("utf-8", "replace")
    if not manifests.looks_like_hls_master(text):
        return [("media", manifest_url)]
    master = manifests.parse_hls_master(body, manifest_url)
    out = []
    for i, variant in enumerate(master.variants):
        if variant.get("iframe"):
            continue
        out.append(("v%d bw=%s codecs=%s" % (
            i, variant.get("BANDWIDTH"), variant.get("CODECS")),
            variant["uri"]))
    if not out:
        raise SystemExit("no playable variants in master playlist")
    return out


def hls_segments(media_url):
    status, body = http_get(media_url)
    if status != 200:
        raise SystemExit("media playlist %s -> HTTP %s" % (media_url, status))
    pl = manifests.parse_hls_media(body, media_url)
    is_ts = any(s["uri"].split("?")[0].endswith(".ts") for s in pl.segments)
    return pl, ("ts" if is_ts else "fmp4")


def dash_representations(manifest_url):
    status, body = http_get(manifest_url)
    if status != 200:
        raise SystemExit("manifest %s -> HTTP %s" % (manifest_url, status))
    mpd = manifests.parse_dash(body, manifest_url)
    if not mpd.representations:
        raise SystemExit("no representations in MPD")
    return mpd


def download(url, path):
    status, body = http_get(url)
    if status != 200:
        return status, 0
    with open(path, "wb") as f:
        f.write(body)
    return status, len(body)


# ---------------------------------------------------------------------------
# Source discovery
# ---------------------------------------------------------------------------
def guess_source(manifest_url, corpus_dir):
    """Find tests/corpus/files/<file> from the URL layout.

    Reference/Go: .../content/<file>/index.m3u8. Oracle: /<file>/{ts,fmp4,dash}/...
    """
    parts = [p for p in manifest_url.split("?")[0].split("/") if p]
    candidates = []
    if "content" in parts:
        i = parts.index("content")
        if i + 1 < len(parts):
            candidates.append(parts[i + 1])
    if len(parts) >= 3:
        # oracle layout: host/<file>/<proto>/<manifest>
        candidates.append(parts[-3])
    for name in candidates:
        path = os.path.join(corpus_dir, name)
        if os.path.isfile(path):
            return path
    return None


def source_truth(source_path):
    """Per-codec-type packet counts and spans for the source file."""
    truth = {}
    _, streams, err = ffprobe_streams(source_path, count_frames=False)
    if streams is None:
        raise SystemExit("ffprobe on source %s failed: %s" % (source_path, err))
    for st in streams:
        ctype = st.get("codec_type")
        if ctype not in ("video", "audio"):
            continue
        if ctype in truth:
            continue  # first stream of each type defines the expectation
        spec = "v:0" if ctype == "video" else "a:0"
        _, packets, err = ffprobe_packets(source_path, spec)
        if packets is None:
            raise SystemExit("packet dump on source failed: %s" % err)
        span = packet_span(packets)
        truth[ctype] = {
            "codec": st.get("codec_name"),
            "expected_frames": len(packets),
            "duration": _float(st.get("duration")),
            "span": span,
        }
    return truth


def _float(value):
    try:
        return float(value)
    except (TypeError, ValueError):
        return None


# ---------------------------------------------------------------------------
# Checks
# ---------------------------------------------------------------------------
class Report:
    def __init__(self):
        self.rows = []     # frame-accounting table rows
        self.skipped = []  # visible SKIPs with reasons
        self.errors = []   # failure strings
        self.commands = []  # exact ffmpeg/ffprobe commands run
        self.downloads = []  # (url, status, bytes) for DASH segments


def check_decoded_stream(rep, streams, packets_by_type, truth, frame_tol,
                         dur_tol):
    """Compare each decoded audio/video stream against source truth."""
    if not streams:
        rep_error(rep, "ffprobe listed no streams")
        return False
    ok = True
    for st in streams:
        ctype = st.get("codec_type")
        label = "%s#%s/%s" % (rep, st.get("index"), st.get("codec_name"))
        if ctype not in ("video", "audio"):
            rep_skipped(rep, streams, label,
                        "codec_type=%s has no source counterpart; decode "
                        "covered by the -map 0 pass" % ctype)
            continue
        decoded_frames = _int(st.get("nb_read_frames"))
        span = packet_span(packets_by_type.get(ctype, []))
        exp = (truth or {}).get(ctype)
        if exp is None:
            if truth is None:
                rep_skipped(rep, streams, label,
                            "no source file (decode-only run)")
            else:
                rep_skipped(rep, streams, label,
                            "no %s stream in the source file" % ctype)
            continue
        if decoded_frames is None:
            rep_error(rep, "track %s: ffprobe gave no frame count" % label)
            ok = False
            continue
        frame_delta = decoded_frames - exp["expected_frames"]
        frame_ok = abs(frame_delta) <= frame_tol
        if span is None or exp["span"] is None:
            dur_delta = None
            dur_ok = False
        else:
            decoded_span = span[1] - span[0]
            dur_delta = decoded_span - (exp["span"][1] - exp["span"][0])
            dur_ok = abs(dur_delta) <= dur_tol
        verdict = "PASS" if (frame_ok and dur_ok) else "FAIL"
        if verdict == "FAIL":
            ok = False
            rep_error(rep, "track %s: frames %d vs %d (delta %+d, tol %d), "
                           "span delta %s (tol %.3fs)" % (
                               label, decoded_frames, exp["expected_frames"],
                               frame_delta, frame_tol,
                               ("%.3fs" % dur_delta) if dur_delta is not None
                               else "n/a", dur_tol))
        return_row(rep, label, exp["expected_frames"], decoded_frames,
                   frame_delta, exp["span"], span, dur_delta, verdict)
    return ok


def _int(value):
    try:
        return int(value)
    except (TypeError, ValueError):
        return None


# The three helpers below append to the module-level CURRENT report so the
# check functions stay small. Set once per manifest in main().
CURRENT = None


def rep_error(rep, msg):
    CURRENT.errors.append("[%s] %s" % (rep, msg))


def rep_skipped(rep, streams, label, reason):
    CURRENT.skipped.append("[%s] %s: SKIP (%s)" % (rep, label, reason))


def return_row(rep, label, exp_frames, dec_frames, delta, exp_span, dec_span,
               dur_delta, verdict):
    def fmt_span(span):
        if span is None:
            return ("n/a", "n/a", "n/a")
        return ("%.3f" % span[0], "%.3f" % span[1], "%.3f" % (span[1] - span[0]))
    es, ee, elen = fmt_span(exp_span)
    ds, de, dlen = fmt_span(dec_span)
    CURRENT.rows.append({
        "rep": rep, "track": label,
        "expected_frames": exp_frames, "decoded_frames": dec_frames,
        "frame_delta": delta,
        "expected_start": es, "expected_end": ee, "expected_len": elen,
        "decoded_start": ds, "decoded_end": de, "decoded_len": dlen,
        "span_delta": ("%.3f" % dur_delta) if dur_delta is not None else "n/a",
        "verdict": verdict,
    })


def check_av_sync(rep, streams, packets_by_type, sync_tol):
    """Decoded video/audio start and end times must agree within sync_tol."""
    if "video" not in packets_by_type or "audio" not in packets_by_type:
        return True
    vspan = packet_span(packets_by_type["video"])
    aspan = packet_span(packets_by_type["audio"])
    if vspan is None or aspan is None:
        rep_error(rep, "A/V sync: empty packet dump")
        return False
    start_delta = vspan[0] - aspan[0]
    end_delta = vspan[1] - aspan[1]
    ok = abs(start_delta) <= sync_tol and abs(end_delta) <= sync_tol
    log("  A/V sync: video start=%.3f end=%.3f | audio start=%.3f end=%.3f | "
        "start_delta=%+.3fs end_delta=%+.3fs (tol %.3fs) -> %s" % (
            vspan[0], vspan[1], aspan[0], aspan[1],
            start_delta, end_delta, sync_tol, "PASS" if ok else "FAIL"))
    if not ok:
        rep_error(rep, "A/V sync: start_delta=%+.3fs end_delta=%+.3fs "
                       "exceeds %.3fs" % (start_delta, end_delta, sync_tol))
    return ok


# ---------------------------------------------------------------------------
# Drivers
# ---------------------------------------------------------------------------
def validate_hls_variant(label, media_url, work, frame_tol, dur_tol, sync_tol,
                         truth):
    rep = "hls:%s" % label
    log("variant %s: %s" % (label, media_url))
    pl, container = hls_segments(media_url)
    log("  %d segments, container=%s" % (len(pl.segments), container))
    if not pl.segments:
        rep_error(rep, "playlist has no segments")
        return

    cmd, (rc, out, err) = ffmpeg_decode(media_url)
    CURRENT.commands.append(" ".join(cmd))
    log("  ffmpeg decode: rc=%d stderr_bytes=%d" % (rc, len(err)))
    if rc != 0:
        rep_error(rep, "ffmpeg exited %d: %s" % (rc, (err or out)[:500]))
        return
    if err.strip():
        rep_error(rep, "ffmpeg stderr not empty: %s" % err[:500])
        return

    cmd, streams, err = ffprobe_streams(media_url)
    CURRENT.commands.append(" ".join(cmd))
    if streams is None:
        rep_error(rep, "ffprobe failed: %s" % err)
        return
    packets_by_type = {}
    for ctype, spec in (("video", "v:0"), ("audio", "a:0")):
        cmd, packets, err = ffprobe_packets(media_url, spec)
        CURRENT.commands.append(" ".join(cmd))
        if packets:
            packets_by_type[ctype] = packets
    check_decoded_stream(rep, streams, packets_by_type, truth, frame_tol,
                         dur_tol)
    check_av_sync(rep, streams, packets_by_type, sync_tol)


def validate_dash_rep(mpd_rep, work, frame_tol, dur_tol,
                      sync_tol, truth):
    """Wrapper around the body: with --allow-undecodable-webm (reference runs
    only), any defect found inside a WebM representation is recorded as a SKIP
    carrying the reason instead of an error. The reference's WebM is broken in
    more than one way - its video does not decode at all, and its audio decodes
    while carrying a phantom second stream - so allowing only the decode probe
    was not enough for the reference to be usable as a *comparison* run. Our own
    server never gets this flag, so its WebM must decode and account cleanly.
    """
    if ALLOW_UNDECODABLE_WEBM and "webm" in (mpd_rep.mime_type or ""):
        mark = len(CURRENT.errors)
        _validate_dash_rep_body(mpd_rep, work, frame_tol, dur_tol,
                                sync_tol, truth)
        for e in CURRENT.errors[mark:]:
            CURRENT.skipped.append(
                "[dash:%s] WebM defect (allowed, reference): %s"
                % (mpd_rep.id, e))
        del CURRENT.errors[mark:]
        return
    _validate_dash_rep_body(mpd_rep, work, frame_tol, dur_tol, sync_tol, truth)


def _validate_dash_rep_body(mpd_rep, work, frame_tol, dur_tol,
                            sync_tol, truth):
    rep = "dash:%s" % mpd_rep.id
    mime = mpd_rep.mime_type or ""
    log("rep id=%s mime=%s codecs=%s segments=%d" % (
        mpd_rep.id, mime, mpd_rep.codecs, len(mpd_rep.segments)))
    webm_probed = False
    if "webm" in mime:
        # Decodability is the verdict for WebM (PLAN.md D9). Fetch every
        # advertised segment, concatenate init+fragments and hand it to ffmpeg;
        # a stream that does not decode FAILS unless the flag allows it. The
        # normal accounting path below then measures frames on the same bytes.
        missing = fetch_all(mpd_rep, work, check_body=True)
        if missing:
            rep_error(rep, missing)
            return
        probe_parts = []
        if mpd_rep.init_uri:
            probe_parts.append(os.path.join(work, "init-%s" % mpd_rep.id))
        for seg in mpd_rep.segments:
            probe_parts.append(os.path.join(work, "seg-%s-%d" % (mpd_rep.id, seg.index)))
        probe = os.path.join(work, "cat-%s.webm" % mpd_rep.id)
        with open(probe, "wb") as out:
            for part in probe_parts:
                with open(part, "rb") as f:
                    out.write(f.read())
        cmd, (rc, out, err) = ffmpeg_decode(probe)
        CURRENT.commands.append(" ".join(cmd))
        if rc != 0 or err.strip():
            detail = "ffmpeg rc=%d: %s" % (rc, (err or out).strip()[:400])
            if ALLOW_UNDECODABLE_WEBM:
                CURRENT.skipped.append(
                    "[%s] WebM does not decode (allowed by --allow-undecodable-webm): %s"
                    % (rep, detail))
            else:
                rep_error(rep, "WebM does not decode: %s" % detail)
            return
        log("  WebM decodes (%d parts, %d bytes); running frame accounting"
            % (len(probe_parts), os.path.getsize(probe)))
        webm_probed = True
    missing = "" if webm_probed else fetch_all(mpd_rep, work, check_body=True)
    if missing:
        rep_error(rep, missing)
        return
    parts = []
    if mpd_rep.init_uri:
        parts.append(os.path.join(work, "init-%s" % mpd_rep.id))
    for seg in mpd_rep.segments:
        parts.append(os.path.join(work, "seg-%s-%d" % (mpd_rep.id, seg.index)))
    cat_path = os.path.join(work, "cat-%s.mp4" % mpd_rep.id)
    with open(cat_path, "wb") as out:
        for part in parts:
            with open(part, "rb") as f:
                out.write(f.read())
    log("  concat %d parts -> %s (%d bytes)" % (
        len(parts), os.path.basename(cat_path), os.path.getsize(cat_path)))

    cmd, (rc, out, err) = ffmpeg_decode(cat_path)
    CURRENT.commands.append(" ".join(cmd))
    log("  ffmpeg decode: rc=%d stderr_bytes=%d" % (rc, len(err)))
    if rc != 0:
        rep_error(rep, "ffmpeg exited %d: %s" % (rc, (err or out)[:500]))
        return
    if err.strip():
        rep_error(rep, "ffmpeg stderr not empty: %s" % err[:500])
        return

    cmd, streams, err = ffprobe_streams(cat_path)
    CURRENT.commands.append(" ".join(cmd))
    if streams is None:
        rep_error(rep, "ffprobe failed: %s" % err)
        return
    packets_by_type = {}
    for ctype, spec in (("video", "v:0"), ("audio", "a:0")):
        cmd, packets, err = ffprobe_packets(cat_path, spec)
        CURRENT.commands.append(" ".join(cmd))
        if packets:
            packets_by_type[ctype] = packets
    check_decoded_stream(rep, streams, packets_by_type, truth, frame_tol,
                         dur_tol)
    # A/V sync is a cross-representation property for DASH (one track per
    # file); it is checked across reps in main(), not here.


def fetch_all(mpd_rep, work, check_body):
    """Download init + every advertised segment. Returns an error string or ''."""
    if mpd_rep.init_uri:
        dest = os.path.join(work, "init-%s" % mpd_rep.id)
        status, size = download(mpd_rep.init_uri, dest)
        CURRENT.downloads.append((mpd_rep.init_uri, status, size))
        if status != 200:
            return ("init segment %s -> HTTP %s (advertised by the manifest)"
                    % (mpd_rep.init_uri, status))
    for seg in mpd_rep.segments:
        dest = os.path.join(work, "seg-%s-%d" % (mpd_rep.id, seg.index))
        status, size = download(seg.uri, dest)
        CURRENT.downloads.append((seg.uri, status, size))
        log("  seg %-4d bytes=%-8d http=%s" % (seg.index, size, status))
        if status != 200:
            return ("segment %d %s -> HTTP %s (advertised by the manifest)"
                    % (seg.index, seg.uri, status))
        if check_body and size < 256:
            return ("segment %d %s is %d bytes (degenerate)"
                    % (seg.index, seg.uri, size))
    return ""


def main():
    global QUIET, CURRENT
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("url", help="master/media playlist (.m3u8) or MPD (.mpd) URL")
    ap.add_argument("--source", default=None,
                    help="source media file for frame accounting "
                         "(default: auto-discover under --corpus-dir)")
    ap.add_argument("--corpus-dir", default=None,
                    help="corpus root for source auto-discovery "
                         "(default: <repo>/tests/corpus/files)")
    ap.add_argument("--allow-undecodable-webm", action="store_true",
                    help="record an undecodable WebM representation as a SKIP "
                         "instead of a FAILURE; for the known-broken reference only "
                         "(PLAN.md D9)")
    ap.add_argument("--no-source", action="store_true",
                    help="decode-only: skip frame accounting (no source)")
    ap.add_argument("--frame-tolerance", type=int, default=FRAME_TOLERANCE)
    ap.add_argument("--duration-tolerance", type=float, default=DURATION_TOLERANCE)
    ap.add_argument("--sync-tolerance", type=float, default=AV_SYNC_TOLERANCE)
    ap.add_argument("--workdir", default=None,
                    help="keep downloads here (default: temp dir, removed)")
    ap.add_argument("--keep", action="store_true",
                    help="keep the workdir (with --workdir, it is kept anyway)")
    ap.add_argument("--json", default=None, help="write the report as JSON here")
    ap.add_argument("--quiet", action="store_true",
                    help="only print the table and verdict")
    args = ap.parse_args()
    global ALLOW_UNDECODABLE_WEBM
    ALLOW_UNDECODABLE_WEBM = args.allow_undecodable_webm
    QUIET = args.quiet
    CURRENT = Report()

    repo_tests = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    corpus_dir = args.corpus_dir or os.path.join(repo_tests, "corpus", "files")

    if args.workdir:
        work = args.workdir
        if not os.path.isdir(work):
            os.makedirs(work)
        keep = True
    else:
        work = tempfile.mkdtemp(prefix="vod-player-")
        keep = args.keep

    truth = None
    source_path = args.source
    if not args.no_source and source_path is None:
        source_path = guess_source(args.url, corpus_dir)
    if args.no_source:
        CURRENT.skipped.append("frame accounting: SKIP (--no-source)")
    elif source_path is None:
        CURRENT.skipped.append(
            "frame accounting: SKIP (no source file discovered for URL)")
    else:
        log("source: %s" % source_path)
        truth = source_truth(source_path)

    log("validating %s" % args.url)
    status, body = http_get(args.url)
    if status != 200:
        print("FAILED: manifest %s -> HTTP %s" % (args.url, status))
        return 1
    if looks_like_mpd(args.url, body):
        mpd = dash_representations(args.url)
        log("MPD duration=%s reps=%d" % (
            mpd.media_presentation_duration, len(mpd.representations)))
        for mpd_rep in mpd.representations:
            validate_dash_rep(mpd_rep, work, args.frame_tolerance,
                              args.duration_tolerance, args.sync_tolerance,
                              truth)
        # Cross-representation A/V sync for DASH: compare the per-rep spans.
        sync_ok = dash_av_sync(args.sync_tolerance)
    else:
        sync_ok = True
        for label, media_url in hls_media_playlists(args.url):
            validate_hls_variant(label, media_url, work, args.frame_tolerance,
                                 args.duration_tolerance, args.sync_tolerance,
                                 truth)

    # The frame-accounting table.
    log("")
    log("%-16s %-14s %8s %8s %6s %10s %10s %8s %-6s" % (
        "rep", "track", "exp_fr", "dec_fr", "delta",
        "exp_len", "dec_len", "span_d", "verdict"))
    for r in CURRENT.rows:
        log("%-16s %-14s %8s %8s %+6d %10s %10s %+8s %-6s" % (
            r["rep"][:16], r["track"][:14], r["expected_frames"],
            r["decoded_frames"], r["frame_delta"], r["expected_len"],
            r["decoded_len"], r["span_delta"], r["verdict"]))

    for s in CURRENT.skipped:
        log("SKIP %s" % s)

    log("")
    if CURRENT.errors:
        print("FAILED: %d error(s)" % len(CURRENT.errors))
        for e in CURRENT.errors:
            log("  %s" % e)
    else:
        skip_note = (" (%d skipped)" % len(CURRENT.skipped)
                     if CURRENT.skipped else "")
        print("PASSED: %d track(s) decoded and accounted%s" % (
            len(CURRENT.rows), skip_note))

    if args.json:
        report = {
            "url": args.url,
            "source": source_path,
            "frame_tolerance": args.frame_tolerance,
            "duration_tolerance": args.duration_tolerance,
            "sync_tolerance": args.sync_tolerance,
            "rows": CURRENT.rows,
            "errors": CURRENT.errors,
            "skipped": CURRENT.skipped,
            "commands": CURRENT.commands,
            "verdict": "FAILED" if CURRENT.errors else "PASSED",
        }
        tmp = "%s.tmp.%d" % (args.json, os.getpid())
        with open(tmp, "w") as f:
            json.dump(report, f, indent=2)
            f.write("\n")
        os.replace(tmp, args.json)
        log("report written to %s (verdict=%s)" % (args.json, report["verdict"]))

    if not keep:
        import shutil
        shutil.rmtree(work, ignore_errors=True)
    return 1 if CURRENT.errors else 0


def dash_av_sync(sync_tol):
    """Compare decoded spans across DASH representations (one track each)."""
    spans = {}
    for r in CURRENT.rows:
        if r["verdict"] != "PASS":
            continue
        try:
            spans[r["rep"]] = (float(r["decoded_start"]),
                               float(r["decoded_end"]))
        except ValueError:
            continue
    reps = sorted(spans)
    if len(reps) < 2:
        return True
    starts = [spans[r][0] for r in reps]
    ends = [spans[r][1] for r in reps]
    start_delta = max(starts) - min(starts)
    end_delta = max(ends) - min(ends)
    ok = start_delta <= sync_tol and end_delta <= sync_tol
    log("  DASH A/V sync across %d reps: start_spread=%.3fs end_spread=%.3fs "
        "(tol %.3fs) -> %s" % (
            len(reps), start_delta, end_delta, sync_tol,
            "PASS" if ok else "FAIL"))
    if not ok:
        CURRENT.errors.append(
            "DASH A/V sync: start_spread=%.3fs end_spread=%.3fs exceeds %.3fs"
            % (start_delta, end_delta, sync_tol))
    return ok


if __name__ == "__main__":
    sys.exit(main())
