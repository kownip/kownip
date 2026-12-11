#!/usr/bin/env python3
"""
verify_grammar.py - assert the EXACT filename grammar the reference emits.

    ./verify_grammar.py http://127.0.0.1:8001/local/hls/content/avc_aac.mp4/index.m3u8
    ./verify_grammar.py http://127.0.0.1:8001/local/dash/content/avc_aac.mp4/manifest.mpd --json report.json

The reference builds every filename from a prefix + track-spec + extension
(ngx_http_vod_hls.c / ngx_http_vod_dash.c request tables, vod/manifest_utils.c,
vod/hls/m3u8_builder.c, vod/dash/dash_packager.c). This checker asserts that
grammar instead of trusting whatever a manifest happens to say, so a Go port
that invents its own naming fails loudly.

Rules (each reports expected vs actual, any failure exits non-zero):
  HLS media playlist filename:  master|index|iframes + trackspec + .m3u8
      trackspec = [-s<id>|-f<n>][-v<i+1>][-a<i+1>]  (manifest_utils.c)
      bare master.m3u8 / index.m3u8 / iframes.m3u8 (no trackspec) also accepted:
      the router parses an empty spec as "default tracks".
  HLS segment URI:  seg-<1-based>-<trackspec>.(ts|m4s|vtt)
  HLS init URI (EXT-X-MAP):  init-<trackspec>.mp4, or init-c<N>-<trackspec>.mp4
      with discontinuities (m3u8_clip_index "-c%uD").
  HLS fMP4: EXT-X-VERSION must be 6 when EXT-X-MAP is present.
  HLS extension binding: EXT-X-MAP present <=> fMP4 (.m4s segments + .mp4 init);
      without MAP, segments must be .ts (or .vtt for subtitle-only playlists).
  DASH MPD URL: manifest.mpd (optional trackspec tolerated: manifest-<spec>.mpd).
  DASH SegmentTemplate media/initialization templates: fragment- / init- prefixes
      with $Number$ / $RepresentationID$ and a .m4s/.mp4 (or .webm) extension.
  DASH expanded URLs: fragment-[i<N>-][c<N>-]<n>-<trackspec>.<ext> /
      init-[c<N>-]<trackspec>.<ext>, trackspec = [f<n>-][va]<idx+1>-x3
      (dash_packager.c; "-x3" is a hardcoded deployment leftover, kept for compat).
  1-based numbering: first seg index in the URL == EXT-X-MEDIA-SEQUENCE (HLS) /
      startNumber (DASH).

A master playlist input is recursed into: every referenced media playlist is
fetched and checked with the same rules.

Exit code 0 = all rules pass. Anything else = grammar mismatch.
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
# grammar, derived from the reference source
# ---------------------------------------------------------------------------

# [-s<seq-id> | -f<seq+1>]  (manifest_utils_append_tracks_spec; the -s id is an
# opaque sequence id string, the -f index is 1-based)
SEQ_SPEC = r"(?:-s[A-Za-z0-9_.]+|-f[1-9][0-9]*)?"
# [-v<i+1>]* [-a<i+1>]*  (1-based per-media-type track indexes)
TRACKS_SPEC = r"(?:-v[0-9]+)*(?:-a[0-9]+)*"

HLS_PLAYLIST_RE = re.compile(
    r"^(?P<prefix>master|index|iframes)(?P<spec>%s%s)?\.m3u8$" % (SEQ_SPEC, TRACKS_SPEC))

HLS_SEGMENT_RE = re.compile(
    r"^seg-(?P<num>[0-9]+)(?P<spec>%s%s)\.(?P<ext>ts|m4s|vtt)$" % (SEQ_SPEC, TRACKS_SPEC))

HLS_INIT_RE = re.compile(
    r"^init(?P<spec>(?:-c[1-9][0-9]*)?%s%s)\.mp4$" % (SEQ_SPEC, TRACKS_SPEC))

DASH_MPD_RE = re.compile(
    r"^manifest(?P<spec>%s%s(?:-x3)?)?\.mpd$" % (SEQ_SPEC, TRACKS_SPEC))

# DASH track spec: [f<n>-]v<idx+1>-x3 | [f<n>-]a<idx+1>-x3  (dash_packager.c)
DASH_TRACKSPEC = r"(?:f[1-9][0-9]*-)?[va][1-9][0-9]*-x3"
# clip spec c<idx+1>- (discontinuity mode), index shift i<N>- (dash_packager.c)
DASH_SEGMENT_RE = re.compile(
    r"^fragment-(?:(?P<shift>i[0-9]+)-)?(?:(?P<clip>c[1-9][0-9]*)-)?"
    r"(?P<num>[0-9]+)-(?P<spec>%s)\.(?P<ext>m4s|mp4|webm)$" % DASH_TRACKSPEC)
DASH_INIT_RE = re.compile(
    r"^init-(?:(?P<clip>c[1-9][0-9]*)-)?(?P<spec>%s)\.(?P<ext>mp4|webm)$" % DASH_TRACKSPEC)


class Rule:
    def __init__(self, name):
        self.name = name
        self.status = "PASS"
        self.details = []

    def fail(self, expected, actual):
        self.status = "FAIL"
        self.details.append("expected %s, got %s" % (expected, actual))

    def record(self):
        return {"rule": self.name, "status": self.status, "details": self.details}


def _basename(url):
    return url.split("?", 1)[0].rsplit("/", 1)[-1]


def check_hls_playlist_name(url, rules, scope):
    name = _basename(url)
    r = Rule("%s: playlist filename grammar" % scope)
    m = HLS_PLAYLIST_RE.match(name)
    if not m:
        r.fail("master|index|iframes + [-s|-f][-v][-a] + .m3u8", name)
    elif m.group("spec") and not re.search(r"-(s|f|v|a)", m.group("spec")):
        r.fail("non-empty trackspec with -s/-f/-v/-a tokens", name)
    rules.append(r)
    return r.status == "PASS"


def check_hls_media(text, media_url, rules, scope):
    pl = manifests.parse_hls_media(text.encode() if isinstance(text, str) else text,
                                   media_url)
    is_fmp4 = pl.init_uri is not None

    # --- EXT-X-VERSION vs EXT-X-MAP ---
    r = Rule("%s: EXT-X-VERSION is 6 when EXT-X-MAP is present" % scope)
    if is_fmp4 and pl.version != 6:
        r.fail("EXT-X-VERSION:6", "EXT-X-VERSION:%s" % pl.version)
    rules.append(r)

    # --- init URI grammar ---
    if is_fmp4:
        r = Rule("%s: init URI grammar (init-[c<N>-]<trackspec>.mp4)" % scope)
        name = _basename(pl.init_uri)
        if not HLS_INIT_RE.match(name):
            r.fail("init-<trackspec>.mp4", name)
        rules.append(r)

    # --- segment URI grammar + extension binding ---
    r = Rule("%s: segment URI grammar (seg-<n>-<trackspec>.[ts|m4s|vtt])" % scope)
    first_num = None
    for seg in pl.segments:
        name = _basename(seg["uri"])
        m = HLS_SEGMENT_RE.match(name)
        if not m:
            r.fail("seg-<1-based>-<trackspec>.(ts|m4s|vtt)", name)
            continue
        if first_num is None:
            first_num = int(m.group("num"))
        ext = m.group("ext")
        if is_fmp4 and ext != "m4s":
            r.fail("all segments .m4s (EXT-X-MAP present)", name)
        elif not is_fmp4 and ext == "m4s":
            r.fail("no .m4s segments without EXT-X-MAP", name)
    if not pl.segments:
        r.fail("at least one segment", "empty playlist")
    rules.append(r)

    # --- 1-based numbering vs EXT-X-MEDIA-SEQUENCE ---
    # Number extraction is deliberately loose (seg-N prefix only) so a broken
    # trackspec fails exactly one rule (the grammar one above), not two.
    r = Rule("%s: first segment index == EXT-X-MEDIA-SEQUENCE" % scope)
    first_num = None
    for seg in pl.segments:
        m = re.search(r"seg-([0-9]+)-", _basename(seg["uri"]))
        if m:
            first_num = int(m.group(1))
            break
    if pl.segments and first_num is not None:
        expected = pl.media_sequence if pl.media_sequence is not None else 1
        if first_num != expected:
            r.fail("seg-%d-... (MEDIA-SEQUENCE %s)" % (expected, expected),
                   "seg-%d-..." % first_num)
    rules.append(r)
    return pl


def check_dash_templates(raw_xml, rules, scope):
    import xml.etree.ElementTree as ET

    def tag(e):
        return e.tag.split("}")[-1]

    try:
        root = ET.fromstring(raw_xml)
    except ET.ParseError as e:
        r = Rule("%s: MPD is valid XML" % scope)
        r.fail("valid XML", str(e))
        rules.append(r)
        return
    for elem in root.iter():
        if tag(elem) != "SegmentTemplate":
            continue
        media = elem.get("media")
        init = elem.get("initialization")
        if media is not None:
            r = Rule("%s: SegmentTemplate media template grammar" % scope)
            base = _basename(media)
            if not base.startswith("fragment-"):
                r.fail("fragment-<...> template", media)
            elif "$Number$" not in media:
                r.fail("template containing $Number$", media)
            elif not re.search(r"\.(m4s|webm)$", base):
                r.fail("template ending .m4s/.webm", media)
            rules.append(r)
        if init is not None:
            r = Rule("%s: SegmentTemplate initialization template grammar" % scope)
            base = _basename(init)
            if not base.startswith("init-"):
                r.fail("init-<...> template", init)
            elif not re.search(r"\.(mp4|webm)$", base):
                r.fail("template ending .mp4/.webm", init)
            rules.append(r)


def check_dash(mpd, rules, scope):
    for rep in mpd.representations:
        if not rep.segments:
            continue
        webm = (rep.mime_type or "").endswith("webm")

        if rep.init_uri:
            r = Rule("%s rep %s: init URL grammar" % (scope, rep.id))
            name = _basename(rep.init_uri)
            m = DASH_INIT_RE.match(name)
            if not m:
                r.fail("init-[c<N>-]<trackspec>.(mp4|webm)", name)
            elif webm and m.group("ext") != "webm":
                r.fail("webm init (.webm) for %s" % rep.mime_type, name)
            elif not webm and m.group("ext") != "mp4":
                r.fail("mp4 init (.mp4) for %s" % rep.mime_type, name)
            rules.append(r)

        r = Rule("%s rep %s: segment URL grammar" % (scope, rep.id))
        for seg in rep.segments:
            name = _basename(seg.uri)
            m = DASH_SEGMENT_RE.match(name)
            if not m:
                r.fail("fragment-[i<N>-][c<N>-]<n>-<trackspec>.(m4s|webm)", name)
            elif webm and m.group("ext") != "webm":
                r.fail("webm segments (.webm) for %s" % rep.mime_type, name)
            elif not webm and m.group("ext") not in ("m4s",):
                r.fail("mp4 segments (.m4s) for %s" % rep.mime_type, name)
        rules.append(r)

        r = Rule("%s rep %s: first segment number == startNumber" % (scope, rep.id))
        first = _basename(rep.segments[0].uri)
        m = DASH_SEGMENT_RE.match(first)
        if m and int(m.group("num")) != rep.start_number:
            r.fail("fragment-%d-... (startNumber %d)" % (rep.start_number, rep.start_number),
                   "fragment-%s-..." % m.group("num"))
        rules.append(r)


def run(url, client):
    rules = []
    resp = client.get(url)
    if resp.status != 200:
        r = Rule("fetch manifest")
        r.fail("HTTP 200", "HTTP %d for %s" % (resp.status, url))
        rules.append(r)
        return rules
    text = resp.body.decode("utf-8", "replace")
    is_mpd = url.split("?", 1)[0].endswith(".mpd") or "<MPD" in text[:2000]

    if is_mpd:
        scope = "mpd %s" % _basename(url)
        r = Rule("MPD filename grammar (manifest.mpd)")
        if not DASH_MPD_RE.match(_basename(url)):
            r.fail("manifest.mpd", _basename(url))
        rules.append(r)
        check_dash_templates(resp.body.decode("utf-8", "replace"), rules, scope)
        mpd = manifests.parse_dash(resp.body, resp.url)
        check_dash(mpd, rules, scope)
    elif manifests.looks_like_hls_master(text):
        scope = "master %s" % _basename(url)
        check_hls_playlist_name(url, rules, scope)
        master = manifests.parse_hls_master(resp.body, resp.url)
        seen = set()
        for i, variant in enumerate(master.variants):
            if variant.get("iframe") and "uri" not in variant:
                continue
            vurl = variant.get("uri")
            if not vurl or vurl in seen:
                continue
            seen.add(vurl)
            vscope = "%s variant %d %s" % (scope, i, _basename(vurl))
            check_hls_playlist_name(vurl, rules, vscope)
            vresp = client.get(vurl)
            if vresp.status != 200:
                r = Rule("%s: media playlist fetch" % vscope)
                r.fail("HTTP 200", "HTTP %d" % vresp.status)
                rules.append(r)
                continue
            vtext = vresp.body.decode("utf-8", "replace")
            if manifests.looks_like_hls_master(vtext):
                continue
            check_hls_media(vtext, vresp.url, rules, vscope)
    else:
        scope = "media %s" % _basename(url)
        check_hls_playlist_name(url, rules, scope)
        check_hls_media(text, resp.url, rules, scope)
    return rules


def main():
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("url", help="master playlist, media playlist or MPD URL")
    ap.add_argument("--json", default=None, help="write the report as JSON here")
    ap.add_argument("--quiet", action="store_true",
                    help="only print the table and verdict")
    args = ap.parse_args()

    url = args.url
    if "://" not in url:
        import os.path
        url = "file://" + os.path.abspath(url)

    client = http.Client()
    rules = run(url, client)
    recs = [r.record() for r in rules]
    passed = sum(1 for r in recs if r["status"] == "PASS")
    failed = len(recs) - passed

    print("%-70s %-6s %s" % ("rule", "status", "detail"))
    for r in recs:
        detail = "; ".join(r["details"])
        print("%-70s %-6s %s" % (r["rule"], r["status"], detail))
    print("")
    if failed:
        print("GRAMMAR FAIL: %d/%d rules failed for %s" % (failed, len(recs), url))
    else:
        print("GRAMMAR PASS: %d/%d rules passed for %s" % (passed, len(recs), url))

    if args.json:
        with open(args.json, "w") as f:
            json.dump({"url": url, "rules": recs,
                       "passed": passed, "failed": failed}, f, indent=2)

    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
