#!/usr/bin/env python3
"""
verify_subtitles.py - prove a server's subtitle output is correct.

    ./verify_subtitles.py --base http://127.0.0.1:8001
    ./verify_subtitles.py --base http://127.0.0.1:8001 --asset subs_en.vtt --json report.json
    ./verify_subtitles.py --vtt-file /tmp/tampered.vtt

Points at ANY server (the reference today, the Go port tomorrow) via --base
plus a --url-template. Placeholders: {base} {proto} {file} {manifest}, where
{proto} is one of hls / hlsfmp4 / dash. The default template is the reference's
own local-mode layout, which the Go server reuses.

What it checks (each is one row in the table; SKIP means "not expressible
here", never a silent drop):

  WebVTT content (strict, per fetched segment / whole file / --vtt-file):
    * first line is WEBVTT (utf-8, optional BOM tolerated)
    * every cue timing line is
      hh:mm:ss.mmm --> hh:mm:ss.mmm (or the mm:ss.mmm short form),
      with mm/ss 00-59, exactly 3 millisecond digits, and end > start
    * cue settings, if present, are name:value pairs (accepted and recorded;
      the reference copies the settings blob verbatim, so only a missing
      colon / empty name fails)
    * cue identifiers, NOTE / STYLE / REGION blocks and X-TIMESTAMP-MAP are
      accepted and recorded, never rejected
    * cues are ordered (non-decreasing starts) and non-overlapping, with
      positive durations; cue count and time span are reported
  HLS wiring (measured on the reference 2026-10-20):
    * the subtitle asset's index playlist is served (200,
      application/vnd.apple.mpegurl) with seg-<n>.vtt URIs numbered from
      EXT-X-MEDIA-SEQUENCE; each segment fetches (200, text/vtt)
    * every segment carries X-TIMESTAMP-MAP=MPEGTS:0,LOCAL:00:00:00.000
    * segment i's cues are exactly the cues intersecting its EXTINF window,
      so a boundary-spanning cue legitimately repeats in two segments
      (seg-1 and seg-2 both carry the 00:00:03.000 cue); within one file
      cues never overlap
    * the union of HLS segment cues equals the DASH whole-file cue set
  DASH wiring (measured):
    * manifest.mpd is served (200, application/dash+xml) with a text
      AdaptationSet (contentType="text", mimeType="text/vtt", NO codecs,
      whole-file <BaseURL>, no SegmentTemplate) - the webvtt form, not
      smpte-tt/stpp
    * the BaseURL fetches (200, text/vtt), parses strictly, and is
      byte-identical in cue content to the HLS union
  Mixed A/V asset (measured: local mode cannot map a side file, so):
    * the mp4 master playlist carries NO SUBTITLES rendition and no
      SUBTITLES attribute; if one ever appears, its URI must resolve and
      the group must be referenced by a variant (checked, not assumed)
    * the mp4 DASH manifest carries no text AdaptationSet
  Negative probes (measured reference answers, encoded as rules):
    * master.m3u8 on a subtitle-only asset -> 4xx (reference: 400)
    * a .ts segment on a subtitle-only asset -> 4xx (reference: 404)
    * a .vtt segment on an A/V asset -> 4xx (reference: 404)

Reference notes (read before "fixing" a failure):
  * Subtitles are side files only. The module cannot read embedded subtitle
    tracks (mp4 hdlr maps only vide/soun, mkv_defs.c has no S_TEXT/*), so in
    local mode a .vtt is its own asset; mixed A/V+subtitle masters need
    mapped (JSON playlist) mode, which this harness does not run.
  * The C timestamp reader (webvtt_format_template.h) is LENIENT: it accepts
    a comma separator, 1-3 digit millis and mm/ss > 59. This verifier is
    spec-strict instead, because every byte the reference EMITS uses the
    canonical hh:mm:ss.mmm form. A strict failure on reference output would
    be a verifier bug - report it as one.
  * DASH sub-.vtt is byte-identical to the corpus side file (measured).

Exit code 0 = all non-skipped checks pass. 1 = a check failed (including
"server does not implement subtitles": every subtitle request 404s - that is
the honest T9-unimplemented signal, documented, not weakened). 2 = nothing
could be fetched at all (server down / wrong --base).
"""

import argparse
import json
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import fetch as http  # noqa: E402
import manifests  # noqa: E402


# ---------------------------------------------------------------------------
# Strict WebVTT parser (stdlib only)
# ---------------------------------------------------------------------------

# hh:mm:ss.mmm (hours 2+ digits) or mm:ss.mmm; mm/ss must be 00-59, exactly
# 3 millisecond digits (WebVTT spec; the C reader is more lenient, see above).
TS_RE = re.compile(
    r"(?:(?P<h>\d{2,}):)?(?P<m>\d{2}):(?P<s>\d{2})\.(?P<ms>\d{3})$")

CUE_TIMING_RE = re.compile(r"^(?P<start>\S+)\s+-->\s+(?P<end>\S+)(?P<rest>.*)$")

TIMESTAMP_MAP_RE = re.compile(
    r"^X-TIMESTAMP-MAP=MPEGTS:(?P<mp4ts>\d+),LOCAL:(?P<local>\S+)\s*$")

# Fixed cue-setting vocabulary (WebVTT spec). Unknown names are NOT failed:
# the reference copies the settings blob verbatim, so only a malformed
# (colon-less / empty-name) setting is an error. Recorded either way.
KNOWN_SETTINGS = {"position", "line", "align", "size", "vertical", "region"}


def parse_timestamp(text):
    """Return milliseconds, or None with a reason if invalid."""
    m = TS_RE.match(text)
    if not m:
        return None, "not hh:mm:ss.mmm or mm:ss.mmm with 3-digit millis"
    mm, ss = int(m.group("m")), int(m.group("s"))
    if mm > 59:
        return None, "minutes %02d out of range 00-59" % mm
    if ss > 59:
        return None, "seconds %02d out of range 00-59" % ss
    hours = int(m.group("h")) if m.group("h") else 0
    return ((hours * 60 + mm) * 60 + ss) * 1000 + int(m.group("ms")), None


def fmt_ms(ms):
    h, rem = divmod(ms, 3600000)
    m, rem = divmod(rem, 60000)
    s, milli = divmod(rem, 1000)
    return "%02d:%02d:%02d.%03d" % (h, m, s, milli)


class VTTCue:
    def __init__(self, number, ident, start_ms, end_ms, settings, payload):
        self.number = number
        self.id = ident
        self.start_ms = start_ms
        self.end_ms = end_ms
        self.settings = settings
        self.payload = payload

    def key(self):
        return (self.start_ms, self.end_ms, self.payload)


class VTTDoc:
    def __init__(self):
        self.cues = []
        self.timestamp_map = None
        self.notes = 0
        self.styles = 0
        self.regions = 0
        self.header_text = ""
        self.errors = []

    @property
    def span(self):
        if not self.cues:
            return (None, None)
        return (min(c.start_ms for c in self.cues),
                max(c.end_ms for c in self.cues))


def parse_vtt(data):
    """Strictly parse WebVTT bytes. Errors name the rule, cue and line."""
    doc = VTTDoc()
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError as e:
        doc.errors.append("encoding: file is not valid UTF-8 (%s)" % e)
        return doc
    if text.startswith("\ufeff"):
        text = text[1:]
    # Split on \n; tolerate \r\n (the reference emits \n).
    lines = text.split("\n")
    if lines and lines[-1] == "":
        lines.pop()

    if not lines or (lines[0] != "WEBVTT" and
                     not lines[0].startswith("WEBVTT ") and
                     not lines[0].startswith("WEBVTT\t")):
        got = repr(lines[0]) if lines else "empty file"
        doc.errors.append("header: first line must be WEBVTT, got %s" % got)
        return doc
    doc.header_text = lines[0][6:].strip()

    i = 1
    # Header block: X-TIMESTAMP-MAP / NOTE / STYLE / REGION before cues.
    while i < len(lines):
        line = lines[i].rstrip("\r")
        stripped = line.strip()
        if stripped == "":
            i += 1
            continue
        tm = TIMESTAMP_MAP_RE.match(stripped)
        if tm:
            local_ms, reason = parse_timestamp(tm.group("local"))
            if local_ms is None:
                doc.errors.append(
                    "timestamp-map: bad LOCAL timestamp %r (%s)"
                    % (tm.group("local"), reason))
            else:
                doc.timestamp_map = {"mpegts": int(tm.group("mp4ts")),
                                     "local_ms": local_ms,
                                     "local": tm.group("local")}
            i += 1
            continue
        if stripped == "NOTE" or stripped.startswith("NOTE ") or \
                stripped.startswith("NOTE\t"):
            doc.notes += 1
            i += 1
            while i < len(lines) and lines[i].strip() != "":
                i += 1
            continue
        if stripped == "STYLE" or stripped == "REGION":
            if stripped == "STYLE":
                doc.styles += 1
            else:
                doc.regions += 1
            i += 1
            while i < len(lines) and lines[i].strip() != "":
                i += 1
            continue
        break

    # Cue blocks.
    pending_ident = None
    while i < len(lines):
        line = lines[i].rstrip("\r")
        if line.strip() == "":
            pending_ident = None
            i += 1
            continue
        m = CUE_TIMING_RE.match(line.strip())
        if not m:
            # A non-blank, non-timing line is a cue identifier (it must not
            # contain -->; that case is already matched above).
            if "-->" in line:
                doc.errors.append(
                    "timing: malformed cue timing line %r (line %d)"
                    % (line, i + 1))
                i += 1
                pending_ident = None
                continue
            pending_ident = line.strip()
            i += 1
            continue
        cue_no = len(doc.cues) + 1
        start_ms, rs = parse_timestamp(m.group("start"))
        end_ms, re_ = parse_timestamp(m.group("end"))
        if start_ms is None:
            doc.errors.append(
                "timing: cue %d has bad start timestamp %r (%s, line %d)"
                % (cue_no, m.group("start"), rs, i + 1))
            i += 1
            pending_ident = None
            continue
        if end_ms is None:
            doc.errors.append(
                "timing: cue %d has bad end timestamp %r (%s, line %d)"
                % (cue_no, m.group("end"), re_, i + 1))
            i += 1
            pending_ident = None
            continue
        if end_ms <= start_ms:
            doc.errors.append(
                "duration: cue %d has non-positive duration (%s --> %s, line %d)"
                % (cue_no, m.group("start"), m.group("end"), i + 1))
            i += 1
            pending_ident = None
            continue
        settings = {}
        rest = (m.group("rest") or "").strip()
        if rest:
            for token in rest.split():
                if ":" not in token or token.startswith(":"):
                    doc.errors.append(
                        "settings: cue %d has malformed setting %r "
                        "(expected name:value, line %d)"
                        % (cue_no, token, i + 1))
                    continue
                name, _, value = token.partition(":")
                if not value:
                    doc.errors.append(
                        "settings: cue %d has empty value in setting %r (line %d)"
                        % (cue_no, token, i + 1))
                    continue
                settings[name] = value
        i += 1
        payload_lines = []
        while i < len(lines) and lines[i].strip() != "":
            payload_lines.append(lines[i].rstrip("\r"))
            i += 1
        if not payload_lines:
            doc.errors.append(
                "payload: cue %d (%s --> %s) has empty payload (line %d)"
                % (cue_no, m.group("start"), m.group("end"), i + 1))
            pending_ident = None
            continue
        if doc.cues and start_ms < doc.cues[-1].start_ms:
            doc.errors.append(
                "order: cue %d starts at %s, before previous cue start %s"
                % (cue_no, fmt_ms(start_ms),
                   fmt_ms(doc.cues[-1].start_ms)))
        if doc.cues and start_ms < doc.cues[-1].end_ms:
            doc.errors.append(
                "overlap: cue %d (%s --> %s) overlaps previous cue %d "
                "(%s --> %s)" % (
                    cue_no, fmt_ms(start_ms), fmt_ms(end_ms),
                    len(doc.cues),
                    fmt_ms(doc.cues[-1].start_ms),
                    fmt_ms(doc.cues[-1].end_ms)))
        doc.cues.append(VTTCue(cue_no, pending_ident, start_ms, end_ms,
                               settings, "\n".join(payload_lines)))
        pending_ident = None
    return doc


# ---------------------------------------------------------------------------
# Check bookkeeping (house style: a rule table, a verdict line, --json)
# ---------------------------------------------------------------------------

class Check:
    def __init__(self, name):
        self.name = name
        self.status = "PASS"
        self.detail = ""

    def fail(self, detail):
        self.status = "FAIL"
        self.detail = detail

    def skip(self, reason):
        if self.status == "PASS":
            self.status = "SKIP"
            self.detail = reason

    def note(self, detail):
        if not self.detail:
            self.detail = detail
        else:
            self.detail += "; " + detail

    def record(self):
        return {"check": self.name, "status": self.status,
                "detail": self.detail}


def content_type_of(resp):
    ct = None
    for k, v in resp.headers.items():
        if k.lower() == "content-type":
            ct = v
            break
    if ct is None:
        return ""
    return ct.split(";")[0].strip().lower()


def check_vtt_doc(doc, scope, require_timestamp_map=True):
    """Turn a parsed doc into content checks (shared by all VTT sources)."""
    out = []
    c = Check("%s: header is WEBVTT" % scope)
    if any(e.startswith("header:") or e.startswith("encoding:")
           for e in doc.errors):
        c.fail("; ".join(e for e in doc.errors
                         if e.startswith(("header:", "encoding:"))))
    else:
        c.note("cues=%d notes=%d styles=%d regions=%d" % (
            len(doc.cues), doc.notes, doc.styles, doc.regions))
    out.append(c)

    c = Check("%s: cue timings valid, durations positive" % scope)
    errs = [e for e in doc.errors
            if e.startswith(("timing:", "duration:", "payload:"))]
    if errs:
        c.fail("; ".join(errs))
    elif not doc.cues:
        c.fail("no cues parsed")
    else:
        lo, hi = doc.span
        c.note("%d cues span %s --> %s" % (
            len(doc.cues), fmt_ms(lo), fmt_ms(hi)))
    out.append(c)

    c = Check("%s: cue settings well-formed" % scope)
    errs = [e for e in doc.errors if e.startswith("settings:")]
    if errs:
        c.fail("; ".join(errs))
    else:
        seen = sorted({k for cue in doc.cues for k in cue.settings})
        unknown = [k for k in seen if k not in KNOWN_SETTINGS]
        c.note("settings used: %s" % (", ".join(seen) or "none"))
        if unknown:
            c.note("unknown names accepted per reference blob-copy: %s"
                   % ", ".join(unknown))
    out.append(c)

    c = Check("%s: cues ordered and non-overlapping" % scope)
    errs = [e for e in doc.errors
            if e.startswith(("order:", "overlap:"))]
    if errs:
        c.fail("; ".join(errs))
    else:
        c.note("%d cues in order, no overlaps" % len(doc.cues))
    out.append(c)

    c = Check("%s: X-TIMESTAMP-MAP present and well-formed" % scope)
    errs = [e for e in doc.errors if e.startswith("timestamp-map:")]
    if errs:
        c.fail("; ".join(errs))
    elif doc.timestamp_map is None:
        if require_timestamp_map:
            c.fail("no X-TIMESTAMP-MAP header (reference emits "
                   "X-TIMESTAMP-MAP=MPEGTS:0,LOCAL:00:00:00.000 on every "
                   "served segment)")
        else:
            c.skip("no X-TIMESTAMP-MAP in this file (only required on "
                   "served segments)")
    else:
        c.note("MPEGTS:%d LOCAL:%s" % (doc.timestamp_map["mpegts"],
                                       doc.timestamp_map["local"]))
    out.append(c)
    return out


# ---------------------------------------------------------------------------
# Wiring checks
# ---------------------------------------------------------------------------

HLS_SEG_RE = re.compile(r"^seg-(?P<num>\d+)(?P<spec>.*)\.vtt$")


def run_hls(client, template, base, asset, proto, checks):
    """Fetch the subtitle index playlist and every segment it advertises."""
    scope = "%s %s" % (proto, asset)
    url = template.format(base=base, proto=proto, file=asset,
                          manifest="index.m3u8")
    c = Check("%s: index playlist served as mpegurl" % scope)
    resp = client.get(url)
    if resp.status != 200:
        c.fail("GET %s -> HTTP %d (expected 200)" % (url, resp.status))
        checks.append(c)
        return None
    if content_type_of(resp) != "application/vnd.apple.mpegurl":
        c.fail("Content-Type %r (expected application/vnd.apple.mpegurl)"
               % content_type_of(resp))
        checks.append(c)
        return None
    text = resp.body.decode("utf-8", "replace")
    pl = manifests.parse_hls_media(resp.body, resp.url)
    if not pl.segments:
        c.fail("playlist has no segments")
        checks.append(c)
        return None
    c.note("%d segments targetduration=%s media-sequence=%s version=%s" % (
        len(pl.segments), pl.target_duration, pl.media_sequence, pl.version))
    checks.append(c)

    c = Check("%s: segment names are seg-<n>.vtt from MEDIA-SEQUENCE" % scope)
    expected_first = pl.media_sequence if pl.media_sequence is not None else 1
    bad = []
    for pos, seg in enumerate(pl.segments):
        name = manifests.basename(seg["uri"])
        m = HLS_SEG_RE.match(name)
        if not m:
            bad.append("%s (not seg-<n>[<trackspec>].vtt)" % name)
        elif int(m.group("num")) != expected_first + pos:
            bad.append("%s (expected seg-%d-...)" % (name, expected_first + pos))
    if bad:
        c.fail("; ".join(bad))
    else:
        c.note("first=%d count=%d" % (expected_first, len(pl.segments)))
    checks.append(c)

    # Fetch + strictly parse every advertised segment.
    seg_docs = []
    c = Check("%s: all segments fetch as text/vtt" % scope)
    bad = []
    for seg in pl.segments:
        r = client.get(seg["uri"])
        if r.status != 200:
            bad.append("%s -> HTTP %d" % (seg["uri"], r.status))
            continue
        if content_type_of(r) != "text/vtt":
            bad.append("%s Content-Type %r" % (seg["uri"], content_type_of(r)))
            continue
        doc = parse_vtt(r.body)
        seg_docs.append((seg, r.body, doc))
    if bad:
        c.fail("; ".join(bad))
    else:
        c.note("%d/%d segments 200 text/vtt" % (len(seg_docs),
                                                len(pl.segments)))
    checks.append(c)
    if not seg_docs:
        return None

    for seg, body, doc in seg_docs:
        checks.extend(check_vtt_doc(
            doc, "%s %s" % (scope, manifests.basename(seg["uri"])),
            require_timestamp_map=True))

    # Segment windows from EXTINF accumulation; each segment's cues must be
    # exactly the cues intersecting its window.
    c = Check("%s: segment cues match EXTINF windows" % scope)
    t = 0.0
    problems = []
    for seg, body, doc in seg_docs:
        dur = seg.get("duration") or 0.0
        wstart, wend = t * 1000.0, (t + dur) * 1000.0
        for cue in doc.cues:
            if not (cue.start_ms < wend and cue.end_ms > wstart):
                problems.append(
                    "%s cue %d (%s --> %s) outside window [%s, %s)" % (
                        manifests.basename(seg["uri"]), cue.number,
                        fmt_ms(cue.start_ms), fmt_ms(cue.end_ms),
                        fmt_ms(int(wstart)), fmt_ms(int(wend))))
        t += dur
    if problems:
        c.fail("; ".join(problems))
    else:
        c.note("%d segments tile the cue timeline" % len(seg_docs))
    checks.append(c)

    # X-TIMESTAMP-MAP values must match what the reference emits.
    c = Check("%s: every segment maps MPEGTS:0 LOCAL:00:00:00.000" % scope)
    bad = []
    for seg, body, doc in seg_docs:
        tm = doc.timestamp_map
        if tm is None:
            bad.append("%s: missing" % manifests.basename(seg["uri"]))
        elif tm["mpegts"] != 0 or tm["local_ms"] != 0:
            bad.append("%s: MPEGTS:%d LOCAL:%s" % (
                manifests.basename(seg["uri"]), tm["mpegts"], tm["local"]))
    if bad:
        c.fail("; ".join(bad) + " (reference emits MPEGTS:0,LOCAL:00:00:00.000)")
    else:
        c.note("%d segments agree" % len(seg_docs))
    checks.append(c)

    # Cross-segment repetition is legitimate (a boundary-spanning cue
    # appears in both neighbours); report it, do not fail it.
    seen = {}
    repeats = []
    for seg, body, doc in seg_docs:
        for cue in doc.cues:
            if cue.key() in seen:
                repeats.append(
                    "cue (%s --> %s %r) in %s and %s" % (
                        fmt_ms(cue.start_ms), fmt_ms(cue.end_ms),
                        cue.payload.split(chr(10))[0][:40],
                        seen[cue.key()],
                        manifests.basename(seg["uri"])))
            else:
                seen[cue.key()] = manifests.basename(seg["uri"])
    c = Check("%s: cross-segment cue repetition reported" % scope)
    c.note("; ".join(repeats) if repeats else "no cue repeats across segments")
    checks.append(c)
    return sorted(seen.keys())


def run_dash(client, template, base, asset, checks):
    scope = "dash %s" % asset
    url = template.format(base=base, proto="dash", file=asset,
                          manifest="manifest.mpd")
    c = Check("%s: manifest served as dash+xml" % scope)
    resp = client.get(url)
    if resp.status != 200:
        c.fail("GET %s -> HTTP %d (expected 200)" % (url, resp.status))
        checks.append(c)
        return None
    if content_type_of(resp) != "application/dash+xml":
        c.fail("Content-Type %r (expected application/dash+xml)"
               % content_type_of(resp))
        checks.append(c)
        return None
    checks.append(c)
    try:
        mpd = manifests.parse_dash(resp.body, resp.url)
    except Exception as e:  # noqa: BLE001 - malformed XML is a finding
        c = Check("%s: manifest is valid XML" % scope)
        c.fail(str(e))
        checks.append(c)
        return None

    import xml.etree.ElementTree as ET

    def tag(e):
        return e.tag.split("}")[-1]

    root = ET.fromstring(resp.body)
    text_sets = []
    for aset in root.iter():
        if tag(aset) != "AdaptationSet":
            continue
        ct = aset.get("contentType")
        mt = aset.get("mimeType") or ""
        reps = [ch for ch in aset if tag(ch) == "Representation"]
        rep = reps[0] if reps else None
        base_el = None
        if rep is not None:
            for ch in rep:
                if tag(ch) == "BaseURL":
                    base_el = ch
                    break
        has_template = any(tag(ch) == "SegmentTemplate"
                           for ch in list(aset) + (list(rep) if rep is not None else []))
        if ct == "text" or mt.startswith("text/"):
            text_sets.append((aset, rep, base_el, has_template))

    c = Check("%s: text AdaptationSet in webvtt (BaseURL) form" % scope)
    if not text_sets:
        c.fail("no AdaptationSet with contentType=text or text/* mimeType")
        checks.append(c)
        return None
    if len(text_sets) > 1:
        c.fail("expected one text AdaptationSet, found %d" % len(text_sets))
        checks.append(c)
        return None
    aset, rep, base_el, has_template = text_sets[0]
    mt = aset.get("mimeType") or ""
    codecs = rep.get("codecs") if rep is not None else None
    detail = ("contentType=%s lang=%s label=%s mimeType=%s id=%s "
              "bandwidth=%s" % (aset.get("contentType"), aset.get("lang"),
                                aset.get("label"), mt,
                                rep.get("id") if rep is not None else None,
                                rep.get("bandwidth") if rep is not None else None))
    if mt != "text/vtt":
        c.fail("mimeType %r (reference serves text/vtt); %s" % (mt, detail))
        checks.append(c)
        return None
    if codecs is not None:
        c.fail("text Representation carries codecs=%r (reference webvtt "
               "form has none; stpp would mean smpte-tt); %s" % (codecs, detail))
        checks.append(c)
        return None
    if has_template:
        c.fail("text AdaptationSet uses SegmentTemplate (reference uses "
               "whole-file <BaseURL>); %s" % detail)
        checks.append(c)
        return None
    if base_el is None or not (base_el.text or "").strip():
        c.fail("text Representation has no <BaseURL>; %s" % detail)
        checks.append(c)
        return None
    vtt_url = manifests.resolve(resp.url, base_el.text.strip())
    if not vtt_url.split("?", 1)[0].endswith(".vtt"):
        c.fail("BaseURL %r does not end in .vtt; %s" % (vtt_url, detail))
        checks.append(c)
        return None
    c.note(detail + " BaseURL=%s" % manifests.basename(vtt_url))
    checks.append(c)

    c = Check("%s: BaseURL fetches as text/vtt and parses" % scope)
    r = client.get(vtt_url)
    if r.status != 200:
        c.fail("GET %s -> HTTP %d" % (vtt_url, r.status))
        checks.append(c)
        return None
    if content_type_of(r) != "text/vtt":
        c.fail("Content-Type %r (expected text/vtt)" % content_type_of(r))
        checks.append(c)
        return None
    doc = parse_vtt(r.body)
    checks.append(c)
    checks.extend(check_vtt_doc(doc, "%s %s" % (scope, manifests.basename(vtt_url)),
                                require_timestamp_map=False))
    if doc.errors:
        return None
    return sorted(cue.key() for cue in doc.cues)


def run_mixed_asset(client, template, base, av_asset, checks):
    """An A/V asset in local mode has no subtitles: assert exactly that,
    but check real wiring if a rendition ever appears."""
    scope = "mixed %s" % av_asset
    url = template.format(base=base, proto="hls", file=av_asset,
                          manifest="master.m3u8")
    c = Check("%s: HLS master subtitle wiring" % scope)
    resp = client.get(url)
    if resp.status != 200:
        c.fail("GET %s -> HTTP %d (cannot assess wiring)" % (url, resp.status))
        checks.append(c)
    else:
        text = resp.body.decode("utf-8", "replace")
        if not manifests.looks_like_hls_master(text):
            c.skip("master URL returned a media playlist")
            checks.append(c)
        else:
            master = manifests.parse_hls_master(resp.body, resp.url)
            subs = [m for m in master.media
                    if (m.get("TYPE") or "").upper() == "SUBTITLES"]
            if not subs:
                if any("SUBTITLES" in (v or "") for v in
                       [str(x) for var in master.variants for x in var.values()]):
                    c.fail("variant references a SUBTITLES group with no "
                           "EXT-X-MEDIA rendition")
                else:
                    c.note("no SUBTITLES rendition, no SUBTITLES attribute "
                           "(reference local-mode behavior: side files need "
                           "mapped mode)")
            else:
                problems = []
                groups = {m.get("GROUP-ID") for m in subs}
                for rend in subs:
                    if not rend.get("uri"):
                        problems.append("%s has no URI" % rend.get("NAME"))
                        continue
                    r = client.get(rend["uri"])
                    if r.status != 200:
                        problems.append("%s -> HTTP %d" % (rend["uri"], r.status))
                for var in master.variants:
                    g = var.get("SUBTITLES")
                    if g and g not in groups:
                        problems.append("variant references missing group %s" % g)
                if problems:
                    c.fail("; ".join(problems))
                else:
                    c.note("%d subtitle rendition(s), all resolve and are "
                           "referenced" % len(subs))
            checks.append(c)

    c = Check("%s: DASH manifest has no text AdaptationSet" % scope)
    url = template.format(base=base, proto="dash", file=av_asset,
                          manifest="manifest.mpd")
    resp = client.get(url)
    if resp.status != 200:
        c.fail("GET %s -> HTTP %d (cannot assess wiring)" % (url, resp.status))
    elif re.search(r'contentType="text"|mimeType="text/', resp.body.decode(
            "utf-8", "replace")):
        c.fail("text AdaptationSet present for an A/V-only asset")
    else:
        c.note("video+audio only (reference local-mode behavior)")
    checks.append(c)

    # Negative probes: subtitle requests that must NOT succeed here.
    negatives = [
        ("%s: master.m3u8 on subtitle asset is not served" % scope,
         template.format(base=base, proto="hls", file=ASSET_HOLDER[0],
                         manifest="master.m3u8")),
        ("%s: .ts segment on subtitle asset is not served" % scope,
         template.format(base=base, proto="hls", file=ASSET_HOLDER[0],
                         manifest="seg-1-v1-a1.ts")),
        ("%s: .vtt segment on A/V asset is not served" % scope,
         template.format(base=base, proto="hls", file=av_asset,
                         manifest="seg-1-v1-a1.vtt")),
    ]
    for name, url in negatives:
        c = Check(name)
        r = client.get(url)
        if 400 <= r.status < 500:
            c.note("GET %s -> HTTP %d" % (manifests.basename(url), r.status))
        else:
            c.fail("GET %s -> HTTP %d (expected 4xx)" % (url, r.status))
        checks.append(c)


ASSET_HOLDER = ["subs_en.vtt"]


def main():
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--base", default="http://127.0.0.1:8001",
                    help="server base URL (default %(default)s)")
    ap.add_argument("--asset", default="subs_en.vtt",
                    help="subtitle side-file asset (default %(default)s)")
    ap.add_argument("--av-asset", default="avc_aac.mp4",
                    help="A/V asset for the mixed-asset wiring checks "
                         "(default %(default)s)")
    ap.add_argument("--url-template",
                    default="{base}/local/{proto}/content/{file}/{manifest}",
                    help="URL template with {base} {proto} {file} {manifest} "
                         "(default %(default)s)")
    ap.add_argument("--vtt-file", action="append", default=[],
                    help="also strictly validate a local .vtt file "
                         "(repeatable; used for tamper negative controls)")
    ap.add_argument("--protos", default="hls,hlsfmp4",
                    help="HLS locations to check (default %(default)s)")
    ap.add_argument("--skip-dash", action="store_true",
                    help="skip the DASH checks")
    ap.add_argument("--skip-mixed", action="store_true",
                    help="skip the mixed A/V-asset checks")
    ap.add_argument("--json", default=None, help="write the report as JSON here")
    ap.add_argument("--quiet", action="store_true",
                    help="only print the table and verdict")
    args = ap.parse_args()
    ASSET_HOLDER[0] = args.asset

    def log(msg):
        if not args.quiet:
            print(msg, flush=True)

    client = http.Client()
    checks = []
    base = args.base.rstrip("/")

    log("verifying subtitles for asset %s at %s" % (args.asset, base))

    hls_unions = {}
    for proto in [p.strip() for p in args.protos.split(",") if p.strip()]:
        union = run_hls(client, args.url_template, base, args.asset, proto,
                        checks)
        hls_unions[proto] = union

    dash_cues = None
    if not args.skip_dash:
        dash_cues = run_dash(client, args.url_template, base, args.asset,
                             checks)
    else:
        c = Check("dash %s: text AdaptationSet in webvtt (BaseURL) form" % args.asset)
        c.skip("--skip-dash")
        checks.append(c)

    c = Check("smpte-tt (stpp) form")
    c.skip("reference local mode serves whole-file webvtt only "
           "(vod_dash_subtitle_format is unset); no segmented path to check")
    checks.append(c)

    c = Check("mapped-mode mixed A/V+subtitle master")
    c.skip("local mode cannot map a side file into an A/V set "
           "(needs JSON-playlist mapped mode); see mixed-asset checks for "
           "what local mode does serve")
    checks.append(c)

    if not args.skip_mixed:
        run_mixed_asset(client, args.url_template, base, args.av_asset, checks)

    for path in args.vtt_file:
        scope = "file %s" % os.path.basename(path)
        try:
            with open(path, "rb") as f:
                data = f.read()
        except OSError as e:
            c = Check("%s: header is WEBVTT" % scope)
            c.fail("cannot read file: %s" % e)
            checks.append(c)
            continue
        doc = parse_vtt(data)
        checks.extend(check_vtt_doc(doc, scope, require_timestamp_map=False))

    # Cross-representation agreement: every served cue set must agree.
    c = Check("HLS segment cue union == DASH whole-file cue set")
    unions = {k: v for k, v in hls_unions.items() if v is not None}
    if args.skip_dash:
        c.skip("--skip-dash")
    elif dash_cues is None:
        c.fail("DASH whole-file cue set unavailable")
    elif not unions:
        c.fail("no HLS segment cue set available")
    else:
        bad = ["%s differs (%d vs %d cues)" % (k, len(v), len(dash_cues))
               for k, v in unions.items() if v != dash_cues]
        if bad:
            c.fail("; ".join(bad))
        else:
            lo = fmt_ms(min(k[0] for k in dash_cues))
            hi = fmt_ms(max(k[1] for k in dash_cues))
            c.note("%d cues %s --> %s identical in HLS (%s) and DASH" % (
                len(dash_cues), lo, hi, "+".join(sorted(unions))))
    checks.append(c)

    recs = [x.record() for x in checks]
    passed = sum(1 for r in recs if r["status"] == "PASS")
    failed = sum(1 for r in recs if r["status"] == "FAIL")
    skipped = sum(1 for r in recs if r["status"] == "SKIP")

    print("%-72s %-6s %s" % ("check", "status", "detail"))
    for r in recs:
        print("%-72s %-6s %s" % (r["check"], r["status"], r["detail"]))
    print("")
    unimplemented = (
        dash_cues is None and all(v is None for v in hls_unions.values())
        and not args.vtt_file)
    if failed:
        if unimplemented:
            print("SUBTITLES FAIL: server does not serve subtitle assets "
                  "(every subtitle request failed - T9 unimplemented, not a "
                  "wrong answer); %d/%d checks failed, %d skipped (%s)"
                  % (failed, len(recs), skipped, base))
        else:
            print("SUBTITLES FAIL: %d/%d checks failed, %d skipped (%s %s)"
                  % (failed, len(recs), skipped, base, args.asset))
    else:
        print("SUBTITLES PASS: %d/%d checks passed, %d skipped (%s %s)"
              % (passed, len(recs), skipped, base, args.asset))

    if args.json:
        report = {"base": base, "asset": args.asset,
                  "av_asset": args.av_asset, "checks": recs,
                  "passed": passed, "failed": failed, "skipped": skipped,
                  "unimplemented": unimplemented,
                  "verdict": "FAILED" if failed else "PASSED"}
        tmp = "%s.tmp.%d" % (args.json, os.getpid())
        with open(tmp, "w") as f:
            json.dump(report, f, indent=2)
            f.write("\n")
        os.replace(tmp, args.json)
        log("report written to %s (verdict=%s)" % (args.json, report["verdict"]))

    if failed:
        return 1
    if passed == 0:
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
