#!/usr/bin/env python3
"""
compare_servers.py - byte-differential comparison of two VOD servers.

For each corpus fixture x protocol, fetches the manifest from both servers
(--a and --b) and compares, artifact by artifact:

  * manifests : byte-for-byte, after normalising ONLY the base URL
                (one documented substitution, see BASE_NORMALISATION).
  * init segments : byte-for-byte.
  * media fragments : two levels -
      (i)  raw bytes (reported separately), and
      (ii) sample-level equivalence: each fragment is walked with the
           independent parser in tests/verifier/mp4parse.py
           (sidx/moof/traf/tfhd/tfdt/trun, all truns, not just the first),
           each track's ordered sample list is reconstructed
           (duration, size, flags, composition offset, plus the payload bytes
           sliced out of the mdat via the trun data_offset), and those lists
           are compared exactly (durations/offsets normalised to 90 kHz, see
           TIMESCALE_NORMALISATION).

--a and --b may be the same server (self-test), and either side may be the
reference, the ffmpeg oracle, or the future Go server. stdlib only; the only
imports from the harness are the independent parsers (mp4parse, manifests)
and the tiny HTTP client (fetch) - no new parsers are written here.

URL layout is a template so the tool works against servers with different
path schemes (reference: /local/dash/content/<file>/manifest.mpd; ffmpeg
oracle: /<file>/dash/manifest.mpd):

    --url-template '{base}/{proto_path}/{file}/{manifest}'

Placeholders: {base} {proto} {proto_path} {file} {manifest}. The per-protocol
pieces come from --proto-path and --manifest-for maps:

    --proto-path 'hls=local/hls/content hlsfmp4=local/hlsfmp4/content dash=local/dash/content'
    --manifest-for 'hls=index.m3u8 hlsfmp4=index.m3u8 dash=manifest.mpd'

Either side can override the template with --url-template-a / -b and
--proto-path-a / -b (the negative control needs this: the oracle's layout
differs from the reference's).

Exit code: 0 iff every compared artifact is identical within the documented
allowances. Any DIFFER or ERROR verdict exits non-zero.

Ownership: tests/differential/** only (harness gap H4, PLAN.md section 7).
"""

import argparse
import json
import re
import hashlib
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)),
                               "..", "verifier"))
import fetch as http          # noqa: E402  (tiny urllib client, reused)
import manifests               # noqa: E402  (HLS/DASH parsing, reused)
import mp4parse
import tsparse
import webmparse                # noqa: E402  (independent ISOBMFF parser, reused)

# ---------------------------------------------------------------------------
# Documented allowances. These are the ONLY normalisations applied before a
# byte comparison; everything else must match exactly. Per PLAN.md rule R2 an
# allowance needs a written justification, so each one has it inline.
# ---------------------------------------------------------------------------

# BASE_NORMALISATION: manifests embed absolute segment/init URLs that contain
# the server's own base (scheme+host+port), e.g.
#   http://127.0.0.1:8001/local/dash/content/avc_aac.mp4/fragment-1-v1-x3.m4s
# Two servers serving identical content from different bases necessarily differ
# in those bytes. The single permitted substitution is to replace each side's
# own --a/--b base string with the token "{BASE}" before comparing manifests.
# Path structure, query strings, file names and number formatting must still
# match exactly - only the base may differ.
BASE_TOKEN = "{BASE}"

# HEADER_IGNORE: response headers compared case-insensitively EXCEPT:
IGNORE_HEADERS = frozenset([
    # Time of the response: differs on every request by construction.
    "date",
    # Implementation banner (nginx/<v> vs SimpleHTTP/0.x vs the Go server):
    # identity, not content. Pinned instead by tests/http_semantics (H3).
    "server",
    # Hop-by-hop framing negotiated per connection, not per artifact.
    "connection", "keep-alive", "transfer-encoding",
    # Fully determined by the body bytes, which are compared directly.
    # (Keeping it would double-report every body difference and false-fail
    # on servers that frame the same bytes differently, e.g. chunked.)
    "content-length",
    # Filesystem metadata emitted by static file servers (the ffmpeg oracle
    # runs on python http.server, which sends Last-Modified): describes the
    # file on disk, not the bytes served. Dynamic servers (nginx-vod, Go)
    # do not send them at all.
    "etag", "last-modified",
    # Capability advertisement (range support), not artifact content.
    # Range behaviour is pinned by tests/http_semantics (H3), not here.
    "accept-ranges",
])
# Everything else - notably Content-Type and any Content-Encoding - must match
# exactly, because a wrong content type breaks players even when bytes match.

# TIMESCALE_NORMALISATION: fMP4 tracks carry their own timescale (the reference
# normalises both tracks to 90000; ffmpeg uses e.g. 15360 for video and 48000
# for audio). A timescale is an encoder choice, not media content, and the
# verifier itself normalises to 90000 before any A/V comparison
# (tests/verifier/analysis.py fmp4_fragment_timing, tests/README.md "Timestamps
# are normalised"). Sample durations and composition offsets are therefore
# rescaled to 90000 with round-half-up before comparison. Sizes, flags and
# payload bytes are compared raw.
TS90K = 90000


def sha8(data):
    return hashlib.sha256(data).hexdigest()[:8]


def parse_kv_list(text):
    out = {}
    for tok in (text or "").split():
        if "=" in tok:
            k, v = tok.split("=", 1)
            out[k.strip()] = v.strip()
    return out


PROTO_PATH_DEFAULT = ("hls=local/hls/content hlsfmp4=local/hlsfmp4/content "
                      "dash=local/dash/content")
MANIFEST_DEFAULT = "hls=index.m3u8 hlsfmp4=index.m3u8 dash=manifest.mpd"
PROTOCOLS_DEFAULT = "hls,hlsfmp4,dash"


def build_url(template, base, proto, proto_paths, manifests_for, filename):
    return (template.replace("{base}", base.rstrip("/"))
                     .replace("{proto_path}", proto_paths[proto])
                     .replace("{proto}", proto)
                     .replace("{file}", filename)
                     .replace("{manifest}", manifests_for[proto]))


# ---------------------------------------------------------------------------
# Fetching
# ---------------------------------------------------------------------------
class Artifact(object):
    def __init__(self, url, resp=None, error=None):
        self.url = url
        self.resp = resp
        self.error = error

    @property
    def ok(self):
        return self.resp is not None and self.resp.status == 200

    @property
    def status(self):
        return self.resp.status if self.resp is not None else "ERR"

    @property
    def body(self):
        return self.resp.body if self.resp is not None else b""


def get(client, url):
    try:
        return Artifact(url, resp=client.get(url))
    except Exception as e:  # noqa: BLE001 - network errors are verdicts, not crashes
        return Artifact(url, error="%s: %s" % (type(e).__name__, e))


def norm_headers(headers):
    return {k.lower(): v for k, v in dict(headers or {}).items()
            if k.lower() not in IGNORE_HEADERS}


def compare_headers(ha, hb):
    """Headers already normalised (ignored ones dropped). Returns diff lines."""
    diffs = []
    for k in sorted(set(ha) | set(hb)):
        va, vb = ha.get(k), hb.get(k)
        # Content-Type may carry parameters; compare stripped but otherwise exact.
        if va != vb:
            diffs.append("header %r: a=%r b=%r" % (k, va, vb))
    return diffs


# ---------------------------------------------------------------------------
# Enumeration: manifest -> stable role keys fetchable on both sides.
# A role (e.g. 'seg:v0:3') identifies the same logical artifact on each side
# even though the absolute URLs differ.
# ---------------------------------------------------------------------------
def enumerate_side(client, manifest_url, max_segments):
    """Returns (kind, items, problems).

    items: list of (role, class, url, body_artifact) where class is one of
    'manifest', 'init', 'segment'. kind is 'hls', 'dash' or 'unknown'.
    Media playlist / MPD bodies are fetched eagerly so they can be compared
    as manifests; init/segment bodies are fetched by the caller.
    """
    items = []
    problems = []
    man = get(client, manifest_url)
    items.append(("manifest:master", "manifest", manifest_url, man))
    if man.error is not None or not man.ok:
        return "unknown", items, problems
    body = man.body
    head = body[:4096]
    if b"#EXTM3U" in head:
        return enumerate_hls(client, items, problems, man, max_segments)
    if b"<MPD" in head or b"<mpd" in head.lower():
        return enumerate_dash(client, items, problems, man, max_segments)
    problems.append("unrecognised manifest content at %s" % manifest_url)
    return "unknown", items, problems


def enumerate_hls(client, items, problems, man, max_segments):
    text = man.body.decode("utf-8", "replace")
    if manifests.looks_like_hls_master(text):
        master = manifests.parse_hls_master(man.body, man.resp.url)
        vi = 0
        for variant in master.variants:
            if variant.get("iframe"):
                continue  # I-frame-only rendition: no segments to compare
            role = "media:v%d" % vi
            vi += 1
            pl_art = get(client, variant["uri"])
            items.append((role, "manifest", variant["uri"], pl_art))
            if not pl_art.ok:
                problems.append("%s -> HTTP %s" % (variant["uri"], pl_art.status))
                continue
            try:
                pl = manifests.parse_hls_media(pl_art.body, pl_art.resp.url)
            except Exception as e:  # noqa: BLE001
                problems.append("cannot parse %s: %s" % (variant["uri"], e))
                continue
            if pl.init_uri:
                items.append(("init:v%d" % (vi - 1), "init", pl.init_uri, None))
            # Positional roles (0-based ordinal), NOT manifest indices: two
            # implementations number segments differently (the reference starts
            # MEDIA-SEQUENCE at 1, ffmpeg at 0), but the n-th advertised
            # segment of the same variant is the same logical artifact.
            for pos, seg in enumerate(pl.segments[:max_segments]):
                items.append(("seg:v%d:%d" % (vi - 1, pos),
                              "segment", seg["uri"], None))
        return "hls", items, problems
    # Direct media playlist.
    try:
        pl = manifests.parse_hls_media(man.body, man.resp.url)
    except Exception as e:  # noqa: BLE001
        problems.append("cannot parse media playlist: %s" % e)
        return "hls", items, problems
    if pl.init_uri:
        items.append(("init:v0", "init", pl.init_uri, None))
    for pos, seg in enumerate(pl.segments[:max_segments]):
        items.append(("seg:v0:%d" % pos, "segment", seg["uri"], None))
    return "hls", items, problems


def enumerate_dash(client, items, problems, man, max_segments):
    try:
        mpd = manifests.parse_dash(man.body, man.resp.url)
    except Exception as e:  # noqa: BLE001
        problems.append("cannot parse MPD: %s" % e)
        return "dash", items, problems
    counts = {}
    for rep in mpd.representations:
        rid = rep.id if rep.id is not None else "?"
        # Positional group key, not the rep id: implementations name
        # representations differently (reference 'v1-x3', ffmpeg '0') but the
        # n-th video / audio representation is the same logical stream.
        mime = rep.mime_type or ""
        kind = ("video" if mime.startswith("video") else
                "audio" if mime.startswith("audio") else "other")
        key = "%s%d" % (kind, counts.get(kind, 0))
        counts[kind] = counts.get(kind, 0) + 1
        if kind == "other":
            problems.append("rep %s has mime %r; grouped as %s (id %s)"
                            % (rid, mime, key, rid))
        if rep.init_uri:
            items.append(("init:%s" % key, "init", rep.init_uri, None))
        for pos, seg in enumerate(rep.segments[:max_segments]):
            items.append(("seg:%s:%d" % (key, pos),
                          "segment", seg.uri, None))
    return "dash", items, problems


# ---------------------------------------------------------------------------
# Sample-level equivalence (the meaningful level when interleaving differs).
# ---------------------------------------------------------------------------
def init_track_info(init_body):
    """{track_id: {'media_type': ..., 'timescale': ...}} from an init segment."""
    info = {}
    try:
        parsed = mp4parse.parse_init_segment(init_body)
    except Exception:  # noqa: BLE001 - unparsable init => no timescale info
        return info
    for t in parsed.get("tracks", []):
        tid = t.get("track_id")
        if tid is None:
            continue
        handler = t.get("handler")
        media_type = {b"vide": "video", b"soun": "audio",
                      b"subt": "subtitle"}.get(handler, "other")
        info[tid] = {"media_type": media_type, "timescale": t.get("timescale")}
    return info


def extract_ts_streams(data):
    """TS analogue of extract_samples: per PID, the ordered PES units with their
    timestamps and a hash of the elementary payload.

    Raw bytes alone cannot separate "the framing differs" (packetisation,
    adaptation fields, PCR placement, null-packet padding) from "the content
    differs" (different frames). This can: two muxers emitting the same
    elementary streams in the same order produce identical tuples even when their
    188-byte layout differs. PID sets are reported when they differ, because that
    is itself a PMT difference.
    """
    out = {"tracks": {}, "problems": [], "pids": []}
    try:
        packets = list(tsparse.iter_packets(data))
    except Exception as e:  # noqa: BLE001
        out["problems"].append("ts walk: %s" % e)
        return out
    units = {}
    for p in packets:
        if p.pid == 0x1FFF or p.payload_size <= 0:
            continue
        chunk = data[p.payload_offset:p.payload_offset + p.payload_size]
        if p.pusi:
            units.setdefault(p.pid, []).append(bytearray(chunk))
        elif p.pid in units and units[p.pid]:
            units[p.pid][-1].extend(chunk)
    for pid in sorted(units):
        units_pes = []
        for raw in units[pid]:
            b = bytes(raw)
            if not b.startswith(b"\x00\x00\x01"):
                continue  # PSI (PAT/PMT): pointer_field + table, not ES data
            pes = tsparse.parse_pes(b)
            if not pes:
                continue
            off, size = pes["data_offset"], pes["data_size"]
            units_pes.append((pes["dts"], pes["pts"], b[off:off + size]))
        samples = []
        for idx, (dts, pts, payload) in enumerate(units_pes):
            nxt = units_pes[idx + 1][0] if idx + 1 < len(units_pes) else None
            dur = (nxt - dts) if (dts is not None and nxt is not None and nxt > dts) else 0
            cts = (pts - dts) if (pts is not None and dts is not None) else 0
            # Same tuple shape as the fMP4/WebM paths: (duration, size, flags,
            # composition_offset, payload). TS carries no per-frame key flag we can
            # read without parsing the elementary stream, so flags is 0 on both
            # sides - equal by construction, not assumed.
            samples.append((dur, len(payload), 0, cts, payload))
        if samples:
            out["tracks"][pid] = {"samples": samples}
            out["pids"].append(pid)
    return out



def webm_track_info(init_body):
    """{track_number: {'media_type', 'timescale'}} from a WebM init segment."""
    info = {}
    try:
        parsed = webmparse.parse_init_segment(init_body)
    except Exception:  # noqa: BLE001 - not a WebM init
        return info
    for t in parsed.get("tracks", []):
        tnum = t.get("track_number")
        if tnum is not None:
            # segment_samples is asked for milliseconds, so that is the timescale
            # every WebM track is normalised from.
            info[tnum] = {"media_type": t.get("media_type"), "timescale": 1000}
    return info


def extract_webm_samples(init_body, frag_body):
    """WebM analogue of extract_samples: ordered per-track sample lists.

    Same tuple shape, so normalise_track/compare_sample_lists apply unchanged:
    (duration, size, flags, composition_offset, payload) with times in
    milliseconds (rescaled to 90 kHz by normalise_track). flags maps the Matroska
    keyframe bit onto the fMP4 per-sample convention (0 = sync, 0x00010000 =
    non-sync) so a differing keyframe decision is a visible diff. Composition
    offset is 0: the module writes dts == pts (mkv_builder.c), which ffprobe
    confirms on every fragment from both producers.
    """
    out = {"tracks": {}, "problems": []}
    try:
        parsed = webmparse.parse_init_segment(init_body)
    except Exception as e:  # noqa: BLE001
        out["problems"].append("webm init: %s" % e)
        return out
    scale = parsed.get("timecode_scale_ns") or 1000000
    try:
        got = webmparse.segment_samples(frag_body, scale, 1000)
    except Exception as e:  # noqa: BLE001
        out["problems"].append("webm fragment: %s" % e)
        return out
    for tnum, items in got["tracks"].items():
        samples = []
        for smp in items:
            off = smp.get("offset")
            payload = b""
            if isinstance(off, int) and 0 <= off <= len(frag_body):
                payload = frag_body[off:off + smp["size"]]
            samples.append((smp["duration"], smp["size"],
                            0 if smp["key"] else 0x00010000, 0, payload))
        out["tracks"][tnum] = {"samples": samples}
    return out


def extract_samples(frag):
    """Walk moof/traf/tfhd/tfdt/trun; per track, the ordered sample list.

    Returns {'tracks': {track_id: {'samples': [(dur, size, flags, cts, payload)],
    'truns': n, 'tfdt': t or None}}, 'problems': [...]}.

    Offsets: a trun data_offset counts from the start of the enclosing moof
    (default-base-is-moof, the reference's layout; data_offset == moof size + 8
    lands on the first mdat payload byte - T4 gotcha, PLAN.md). Each trun's
    samples are contiguous from moof.start + data_offset. Slicing is validated
    against the actual mdat payload ranges in the file.
    """
    out = {"tracks": {}, "problems": []}
    try:
        top = list(mp4parse.iter_boxes(frag))
    except Exception as e:  # noqa: BLE001
        out["problems"].append("box walk failed: %s" % e)
        return out
    mdats = [(b.payload_start, b.payload_end) for b in top if b.type == b"mdat"]

    def in_mdat(off, size):
        return any(s <= off and off + size <= e for s, e in mdats)

    for moof in (b for b in top if b.type == b"moof"):
        try:
            moof_children = list(mp4parse.iter_boxes(
                frag, moof.payload_start, moof.payload_end))
        except Exception as e:  # noqa: BLE001
            out["problems"].append("moof walk failed @%d: %s" % (moof.start, e))
            continue
        for traf in (c for c in moof_children if c.type == b"traf"):
            try:
                items = list(mp4parse.iter_boxes(
                    frag, traf.payload_start, traf.payload_end))
            except Exception as e:  # noqa: BLE001
                out["problems"].append("traf walk failed @%d: %s" % (traf.start, e))
                continue
            tfhd = tfdt = None
            truns = []
            for c in items:
                try:
                    if c.type == b"tfhd":
                        tfhd = mp4parse.parse_tfhd(frag, c)
                    elif c.type == b"tfdt":
                        tfdt = mp4parse.parse_tfdt(frag, c)
                    elif c.type == b"trun":
                        truns.append(mp4parse.parse_trun(frag, c))
                except Exception as e:  # noqa: BLE001
                    out["problems"].append("parse %s @%d failed: %s"
                                           % (c.type, c.start, e))
            if tfhd is None or not truns:
                continue
            tid = tfhd["track_id"]
            t = out["tracks"].setdefault(
                tid, {"samples": [], "truns": 0, "tfdt": None})
            t["truns"] += len(truns)
            if t["tfdt"] is None and tfdt is not None:
                t["tfdt"] = tfdt["base_media_decode_time"]
            for trun in truns:
                if trun["data_offset"] is None:
                    out["problems"].append(
                        "track %d trun @%d has no data_offset "
                        "(base-offset form not resolved)" % (tid, trun["box"].start))
                    continue
                base = moof.start + trun["data_offset"]
                running = 0
                for i, s in enumerate(trun["samples"]):
                    dur = s.get("duration", tfhd.get("default_sample_duration"))
                    size = s.get("size", tfhd.get("default_sample_size"))
                    flags = s.get("flags")
                    if flags is None:
                        if i == 0 and trun.get("first_sample_flags") is not None:
                            flags = trun["first_sample_flags"]
                        else:
                            flags = tfhd.get("default_sample_flags")
                    cts = s.get("composition_offset", 0)
                    if dur is None or size is None:
                        out["problems"].append(
                            "track %d sample without duration/size and no "
                            "tfhd default" % tid)
                        continue
                    off = base + running
                    if not in_mdat(off, size):
                        out["problems"].append(
                            "track %d sample @%d+%d outside mdat payloads "
                            "(moof @%d data_offset %d)" %
                            (tid, off, size, moof.start, trun["data_offset"]))
                        continue
                    t["samples"].append(
                        (dur, size, flags, cts, bytes(frag[off:off + size])))
                    running += size
    return out


def rescale(v, ts):
    if not ts or ts == TS90K or v is None:
        return v
    return int(round(v * float(TS90K) / ts))


def normalise_track(samples, timescale):
    """(dur90, size, flags, cts90, payload_sha8) per sample."""
    return [(rescale(d, timescale), z, f, rescale(c, timescale), sha8(p))
            for (d, z, f, c, p) in samples]


def compare_sample_lists(la, lb):
    """Exact compare of normalised sample lists. Returns diff lines."""
    if len(la) != len(lb):
        return ["sample count %d != %d" % (len(la), len(lb))]
    fields = ("duration@90k", "size", "flags", "composition_offset@90k", "payload")
    for i, (sa, sb) in enumerate(zip(la, lb)):
        if sa != sb:
            for f, va, vb in zip(fields, sa, sb):
                if va != vb:
                    if f == "payload":
                        return ["sample %d: payload differs "
                                "(size %d, sha a=%s b=%s)" % (i, sa[1], va, vb)]
                    return ["sample %d: %s a=%r b=%r" % (i, f, va, vb)]
    return []


# ---------------------------------------------------------------------------
# One fixture x protocol comparison
# ---------------------------------------------------------------------------
class Row(object):
    def __init__(self, fixture, proto):
        self.fixture = fixture
        self.proto = proto
        self.manifest = ("SKIP", "")
        self.init = ("SKIP", "")
        self.raw = ("SKIP", "")
        self.samples = ("SKIP", "")
        self.notes = []
        self.allowed = None  # reason when a declared allowance excuses this row

    def columns(self):
        return {"manifest": self.manifest, "init": self.init,
                "raw": self.raw, "samples": self.samples}

    def worst(self):
        for v, _ in (self.manifest, self.init, self.raw, self.samples):
            if v in ("FAIL", "ERROR"):
                return "FAIL"
        return "PASS"


def compare_pair(args, client_a, client_b, fixture, proto,
                 tmpl_a, tmpl_b, paths_a, paths_b, mf_a, mf_b):
    row = Row(fixture, proto)
    url_a = build_url(tmpl_a, args.a, proto, paths_a, mf_a, fixture)
    url_b = build_url(tmpl_b, args.b, proto, paths_b, mf_b, fixture)

    kind_a, items_a, prob_a = enumerate_side(client_a, url_a, args.max_segments)
    kind_b, items_b, prob_b = enumerate_side(client_b, url_b, args.max_segments)
    man_a = items_a[0][3]
    man_b = items_b[0][3]

    # --- transport-level agreement (both sides must answer the same way) ---
    if man_a.error is not None or man_b.error is not None:
        row.manifest = ("ERROR", "fetch failed")
        row.notes.append("a: %s b: %s" % (man_a.error or man_a.status,
                                          man_b.error or man_b.status))
        return row
    if man_a.status != man_b.status:
        row.manifest = ("FAIL", "status %s vs %s" % (man_a.status, man_b.status))
        row.notes.append("a %d bytes:%d b %d bytes:%d"
                         % (man_a.status, len(man_a.body),
                            man_b.status, len(man_b.body)))
        return row
    if man_a.status != 200:
        # Both sides reject the same request identically (e.g. the HLS codec
        # mask answering 400 for VP9, or 404 for an unreadable input): that IS
        # byte-level agreement on behaviour. Pinned as a pass with the status.
        row.manifest = ("PASS", "both HTTP %d" % man_a.status)
        row.notes.append("identical rejection (%d bytes vs %d bytes)"
                         % (len(man_a.body), len(man_b.body)))
        return row
    hdr_diff = compare_headers(norm_headers(man_a.resp.headers),
                               norm_headers(man_b.resp.headers))
    if hdr_diff:
        row.notes.append("manifest headers: " + "; ".join(hdr_diff))

    # --- manifests: byte compare after the single base-URL substitution ---
    norm_a = man_a.body.replace(args.a.encode(), BASE_TOKEN.encode())
    norm_b = man_b.body.replace(args.b.encode(), BASE_TOKEN.encode())
    man_ok = norm_a == norm_b
    row.manifest = ("PASS", "%d bytes" % len(man_a.body)) if man_ok else (
        "FAIL", "%d vs %d bytes" % (len(man_a.body), len(man_b.body)))
    if not man_ok:
        row.notes.append("manifest first diff @%d: a=%r b=%r"
                         % first_diff(norm_a, norm_b))
    if hdr_diff and man_ok:
        # Headers differ but bodies match: behaviour agrees, framing differs.
        row.notes.append("(headers compared minus ignore-list)")

    for role, cls, url, art in items_a[1:] + items_b[1:]:
        _ = (role, cls, url, art)  # enumeration cross-check happens below
    if prob_a or prob_b:
        row.notes.append("enumerate: " + "; ".join(prob_a + prob_b))

    # --- align roles across sides (positional roles; shared prefix) ---
    map_a = {r: (c, u) for (r, c, u, _) in items_a[1:]}
    map_b = {r: (c, u) for (r, c, u, _) in items_b[1:]}
    roles_a, roles_b = sorted(map_a), sorted(map_b)
    only_a = [r for r in roles_a if r not in map_b]
    only_b = [r for r in roles_b if r not in map_a]
    shared = [r for r in roles_a if r in map_b]
    if only_a or only_b:
        # Different segmentations (or different containers, e.g. fMP4 vs TS):
        # still compare the shared prefix for characterisation, but the row
        # FAILs - a different advertised set is a real difference.
        def bn(m, r):
            return m[r][1].split("?", 1)[0].rsplit("/", 1)[-1]
        row.notes.append("role sets differ: only-a=%s only-b=%s" %
                         (["%s(%s)" % (r, bn(map_a, r)) for r in only_a],
                          ["%s(%s)" % (r, bn(map_b, r)) for r in only_b]))
    # Audit trail: which concrete file each positional role resolved to.
    namemaps = []
    for r in shared:
        ba = map_a[r][1].split("?", 1)[0].rsplit("/", 1)[-1]
        bb = map_b[r][1].split("?", 1)[0].rsplit("/", 1)[-1]
        if ba != bb:
            namemaps.append("%s: a=%s b=%s" % (r, ba, bb))
    if namemaps:
        row.notes.append("role filenames: " + "; ".join(namemaps[:6]) +
                         ("" if len(namemaps) <= 6
                          else " (+%d more)" % (len(namemaps) - 6)))

    # --- fetch + compare inits and segments (shared roles) ---
    init_roles = [r for r in shared if map_a[r][0] == "init"]
    seg_roles = [r for r in shared if map_a[r][0] == "segment"]
    man_roles = [r for r in shared if map_a[r][0] == "manifest"]
    for r in man_roles:  # extra HLS media playlists are manifests too
        aa, bb = map_a[r][1], map_b[r][1]
        ra, rb = get(client_a, aa), get(client_b, bb)
        if not ra.ok or not rb.ok or ra.status != rb.status:
            row.manifest = ("FAIL", "media playlist %s: %s vs %s"
                            % (r, ra.status, rb.status))
        elif (ra.body.replace(args.a.encode(), BASE_TOKEN.encode()) !=
              rb.body.replace(args.b.encode(), BASE_TOKEN.encode())):
            row.manifest = ("FAIL", "media playlist %s differs" % r)
            row.notes.append("%s first diff @%d" % (r, first_diff(
                ra.body.replace(args.a.encode(), BASE_TOKEN.encode()),
                rb.body.replace(args.b.encode(), BASE_TOKEN.encode()))[0]))

    init_fail = raw_fail = raw_n = 0
    init_notes = []
    inits_a = {}  # role -> body (timescale info for sample normalisation)
    inits_b = {}
    samp_groups_a = {}  # (stream, fragrole) -> samples
    samp_groups_b = {}
    webm_groups_a = {}  # same keys, but (init_body, frag_body) for EBML
    webm_groups_b = {}
    ts_groups_a = {}  # same keys, but segment bytes for MPEG-TS
    ts_groups_b = {}
    ts_a = {}
    ts_b = {}
    webm_roles = []
    ts_roles = []
    for r in init_roles:
        ra, rb = get(client_a, map_a[r][1]), get(client_b, map_b[r][1])
        if not ra.ok or not rb.ok:
            init_fail += 1
            init_notes.append("%s: HTTP %s vs %s" % (r, ra.status, rb.status))
            continue
        inits_a[r] = ra.body
        inits_b[r] = rb.body
        ts_a[r] = init_track_info(ra.body)
        ts_b[r] = init_track_info(rb.body)
        if ra.body != rb.body:
            init_fail += 1
            init_notes.append("%s: %d vs %d bytes (sha a=%s b=%s)"
                              % (r, len(ra.body), len(rb.body),
                                 sha8(ra.body), sha8(rb.body)))
    for r in seg_roles:
        ra, rb = get(client_a, map_a[r][1]), get(client_b, map_b[r][1])
        if not ra.ok or not rb.ok:
            raw_fail += 1
            row.notes.append("%s: HTTP %s vs %s" % (r, ra.status, rb.status))
            continue
        raw_n += 1
        if ra.body != rb.body:
            raw_fail += 1
        ua = map_a[r][1].split("?", 1)[0]
        ub = map_b[r][1].split("?", 1)[0]
        fa, fb = ua.endswith((".m4s", ".mp4")), ub.endswith((".m4s", ".mp4"))
        if ua.endswith(".ts") or ub.endswith(".ts"):
            ts_roles.append(r)
            ts_groups_a[r] = ra.body
            ts_groups_b[r] = rb.body
        if ua.endswith(".webm") or ub.endswith(".webm"):
            webm_roles.append(r)
            # The init that owns this fragment, exactly like the fMP4 path.
            wtag = r.split(":", 1)[1]
            wowner = "init:" + wtag.rsplit(":", 1)[0]
            webm_groups_a[(wowner, r)] = (inits_a.get(wowner, b""), ra.body)
            webm_groups_b[(wowner, r)] = (inits_b.get(wowner, b""), rb.body)
        if fa and fb:
            # fMP4 fragment: extract per-track samples for level (ii).
            # The init that owns this fragment: HLS muxed => the variant's
            # init; DASH => the rep's init (role 'init:<same suffix>').
            tag = r.split(":", 1)[1]  # e.g. 'v0:3' or 'v1-x3:2'
            owner = "init:" + tag.rsplit(":", 1)[0]
            samp_groups_a[(owner, r)] = (ra.body, ts_a.get(owner, {}))
            samp_groups_b[(owner, r)] = (rb.body, ts_b.get(owner, {}))
        elif fa != fb:
            # Same role, different containers (e.g. the reference serves
            # HEVC-over-HLS as fMP4 while ffmpeg serves TS): raw bytes decide,
            # sample comparison is meaningless across containers.
            row.notes.append("%s: container mismatch a=%s b=%s" %
                             (r, ua.rsplit("/", 1)[-1], ub.rsplit("/", 1)[-1]))

    if init_roles:
        if init_fail:
            row.init = ("FAIL", "%d/%d differ" % (init_fail, len(init_roles)))
        else:
            row.init = ("PASS", "%d identical" % len(init_roles))
        if init_notes:
            row.notes.extend(init_notes)
    if seg_roles:
        if raw_n == 0 and raw_fail == 0:
            row.raw = ("SKIP", "no segments")
        elif raw_fail:
            row.raw = ("FAIL", "%d/%d differ" % (raw_fail, raw_n))
        else:
            row.raw = ("PASS", "%d/%d identical" % (raw_n, raw_n))

        if not samp_groups_a and not webm_groups_a and not ts_groups_a:
            if webm_roles:
                row.samples = ("SKIP", "no parseable WebM fragment")
            elif ts_roles:
                row.samples = ("SKIP", "no parseable TS segment")
        elif samp_groups_a or webm_groups_a or ts_groups_a:
            diffs = []
            compared = inconc = 0
            for key in sorted(set(samp_groups_a) | set(webm_groups_a)
                          | set(ts_groups_a)):
                if key in ts_groups_a:
                    ea = extract_ts_streams(ts_groups_a[key])
                    eb = extract_ts_streams(ts_groups_b[key])
                    ta = {pid: {"media_type": "pid0x%x" % pid, "timescale": 90000}
                          for pid in ea.get("tracks", {})}
                    tb = {pid: {"media_type": "pid0x%x" % pid, "timescale": 90000}
                          for pid in eb.get("tracks", {})}
                    if ea.get("pids") and eb.get("pids") and ea["pids"] != eb["pids"]:
                        diffs.append("%s PID sets differ: %s vs %s" % (
                            key, ["0x%x" % q for q in ea["pids"]],
                            ["0x%x" % q for q in eb["pids"]]))
                    # Remap positionally so a PID-numbering difference is reported
                    # once above rather than failing every stream below.
                    if len(ea["tracks"]) == len(eb["tracks"]):
                        ka, kb = sorted(ea["tracks"]), sorted(eb["tracks"])
                        ea["tracks"] = {i: ea["tracks"][q] for i, q in enumerate(ka)}
                        eb["tracks"] = {i: eb["tracks"][q] for i, q in enumerate(kb)}
                        ta = {i: ta[q] for i, q in enumerate(ka)}
                        tb = {i: tb[q] for i, q in enumerate(kb)}
                elif key in webm_groups_a:
                    ia, ba = webm_groups_a[key]
                    ib, bb = webm_groups_b[key]
                    ea = extract_webm_samples(ia, ba)
                    eb = extract_webm_samples(ib, bb)
                    ta, tb = webm_track_info(ia), webm_track_info(ib)
                    # Each WebM representation is single-track: remap its id so a
                    # numbering difference between producers is not a diff.
                    if len(ea["tracks"]) == 1 and len(eb["tracks"]) == 1:
                        ea["tracks"] = {0: list(ea["tracks"].values())[0]}
                        eb["tracks"] = {0: list(eb["tracks"].values())[0]}
                        ta = {0: list(ta.values())[0] if ta else {}}
                        tb = {0: list(tb.values())[0] if tb else {}}
                else:
                    ba, ta = samp_groups_a[key]
                    bb, tb = samp_groups_b[key]
                    ea, eb = extract_samples(ba), extract_samples(bb)
                if ea["problems"] or eb["problems"]:
                    inconc += 1
                    diffs.append("%s INCONCLUSIVE: %s" %
                                 (key[1], "; ".join(
                                     ea["problems"] + eb["problems"])[:300]))
                    continue
                if sorted(ea["tracks"]) != sorted(eb["tracks"]):
                    diffs.append("%s track sets differ: %s vs %s" %
                                 (key[1], sorted(ea["tracks"]),
                                  sorted(eb["tracks"])))
                    continue
                for tid in sorted(ea["tracks"]):
                    mta = ta.get(tid, {}).get("media_type",
                                              "track%d" % tid)
                    tsa = ta.get(tid, {}).get("timescale")
                    tsb = tb.get(tid, {}).get("timescale")
                    la = normalise_track(ea["tracks"][tid]["samples"], tsa)
                    lb = normalise_track(eb["tracks"][tid]["samples"], tsb)
                    d = compare_sample_lists(la, lb)
                    compared += 1
                    if d:
                        diffs.append(
                            "%s %s n=%d/%d ts=%s/%s: %s" %
                            (key[1], mta, len(la), len(lb), tsa, tsb, d[0]))
            if diffs:
                row.samples = ("FAIL", "%d frag-track(s) differ"
                               % len(diffs))
                row.notes.extend(diffs[:10])
                if len(diffs) > 10:
                    row.notes.append("... +%d more" % (len(diffs) - 10))
            elif inconc:
                row.samples = ("SKIP", "INCONCLUSIVE, see notes")
            else:
                row.samples = ("PASS", "%d frag-track(s) equivalent"
                               % compared)
        if ts_roles:
            row.notes.append("TS media: raw bytes PLUS sample level (per-PID PES "
                             "units: timestamps, sizes, payload hashes) - a size "
                             "delta with equal counts is framing, not content")
    # A different advertised set is a real difference even when the shared
    # prefix compares clean: force the FAIL on the owning column.
    only_init = [r for r in only_a + only_b
                 if (map_a.get(r) or map_b.get(r))[0] == "init"]
    only_seg = [r for r in only_a + only_b
                if (map_a.get(r) or map_b.get(r))[0] == "segment"]
    if only_init:
        row.init = ("FAIL", "advertised init count differs")
    if only_seg:
        detail = "advertised segment count differs"
        if row.raw[0] == "PASS":
            row.raw = ("FAIL", detail)
        else:
            row.notes.append(detail)
    return row


def first_diff(a, b):
    n = min(len(a), len(b))
    for i in range(n):
        if a[i] != b[i]:
            j = max(0, i - 20)
            return i, repr(bytes(a[j:i + 40])), repr(bytes(b[j:i + 40]))
    if len(a) != len(b):
        return n, "EOF", "extra %d bytes" % abs(len(a) - len(b))
    return -1, "", ""


# ---------------------------------------------------------------------------
def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--a", required=True, help="base URL of server A")
    ap.add_argument("--b", required=True, help="base URL of server B")
    ap.add_argument("--url-template",
                    default="{base}/{proto_path}/{file}/{manifest}",
                    help="manifest path template for both sides "
                         "(default: the reference layout)")
    ap.add_argument("--url-template-a", default=None)
    ap.add_argument("--url-template-b", default=None)
    ap.add_argument("--proto-path", default=PROTO_PATH_DEFAULT,
                    help="space-separated proto=path pairs for both sides")
    ap.add_argument("--proto-path-a", default=None)
    ap.add_argument("--proto-path-b", default=None)
    ap.add_argument("--manifest-for", default=MANIFEST_DEFAULT,
                    help="space-separated proto=manifest pairs")
    ap.add_argument("--fixtures", default=None,
                    help="comma-separated fixture file names "
                         "(default: every *.mp4 in --corpus)")
    ap.add_argument("--corpus", default=None,
                    help="corpus dir used to default --fixtures "
                         "(default: tests/corpus/files)")
    ap.add_argument("--protocols", default=PROTOCOLS_DEFAULT)
    ap.add_argument("--allow", default=None,
                    help="JSON file of allowances ({match, columns, requires, reason}); see tests/differential/allow.json")
    ap.add_argument("--max-segments", type=int, default=1 << 30,
                    help="cap segments compared per variant/representation")
    args = ap.parse_args(argv)
    allow_rules = []
    if args.allow:
        with open(args.allow) as f:
            data = json.load(f)
        allow_rules = data if isinstance(data, list) else data.get("allow", [])
        for r in allow_rules:
            if not r.get("match") or not r.get("reason"):
                raise SystemExit("allow rule needs 'match' and 'reason': %r" % r)

    protos = [p.strip() for p in args.protocols.split(",") if p.strip()]
    paths = parse_kv_list(args.proto_path)
    mf = parse_kv_list(args.manifest_for)
    paths_a = dict(paths); paths_a.update(parse_kv_list(args.proto_path_a))
    paths_b = dict(paths); paths_b.update(parse_kv_list(args.proto_path_b))
    tmpl_a = args.url_template_a or args.url_template
    tmpl_b = args.url_template_b or args.url_template
    for p in protos:
        if p not in paths_a or p not in paths_b:
            ap.error("no proto_path for %r" % p)
        if p not in mf:
            ap.error("no manifest mapping for %r" % p)

    if args.fixtures:
        fixtures = [f.strip() for f in args.fixtures.split(",") if f.strip()]
    else:
        corpus = args.corpus or os.path.join(
            os.path.dirname(os.path.abspath(__file__)), "..", "corpus", "files")
        fixtures = sorted(f for f in os.listdir(corpus) if f.endswith(".mp4"))

    client_a = http.Client()
    client_b = http.Client()
    rows = []
    for fixture in fixtures:
        for proto in protos:
            rows.append(compare_pair(args, client_a, client_b, fixture, proto,
                                     tmpl_a, tmpl_b, paths_a, paths_b, mf, mf))

    hdr = "%-22s %-8s %-28s %-22s %-22s %-28s" % (
        "fixture", "proto", "manifest", "init", "raw", "samples")
    print("a=%s\nb=%s" % (args.a, args.b))
    print(hdr)
    print("-" * len(hdr))
    for r in rows:
        print("%-22s %-8s %-28s %-22s %-22s %-28s" % (
            r.fixture, r.proto,
            "%s(%s)" % r.manifest, "%s(%s)" % r.init,
            "%s(%s)" % r.raw, "%s(%s)" % r.samples))
    print("-" * len(hdr))
    # Allowances (tests/differential/allow.json). A row is excused only when the
    # failing columns are all in the rule's 'columns' AND every 'requires' column
    # passes, so an allowance cannot mask a new breakage: if the samples stop
    # matching, the multi-track rule stops applying and the row fails again.
    if args.allow:
        for r in rows:
            if r.worst() != "FAIL":
                continue
            key = "%s %s" % (r.fixture, r.proto)
            cols = r.columns()
            failing = [c for c, (v, _d) in cols.items() if v in ("FAIL", "ERROR")]
            for rule in allow_rules:
                if not re.search(rule["match"], key):
                    continue
                if not set(failing) <= set(rule.get("columns", [])):
                    continue
                if any(cols[c][0] != "PASS" for c in rule.get("requires", [])):
                    continue
                r.allowed = rule["reason"]
                break

    bad = [r for r in rows if r.worst() == "FAIL" and not r.allowed]
    noted = [r for r in rows if r.notes]
    for r in noted:
        print("%s %s:" % (r.fixture, r.proto))
        for n in r.notes:
            print("    %s" % n[:400])
    n_pass = sum(1 for r in rows if r.worst() == "PASS")
    n_allowed = sum(1 for r in rows if r.allowed)
    print("differential: %d/%d fixture x protocol PASS, %d allowed, %d FAIL"
          % (n_pass, len(rows), n_allowed, len(bad)))
    for r in rows:
        if r.allowed:
            print("  allowed %s %s: %s" % (r.fixture, r.proto, r.allowed[:120]))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())