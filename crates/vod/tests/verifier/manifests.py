"""
Manifest parsing for the test verifier: HLS (master + media) and DASH (MPD).

Scope is deliberately narrow - enough to enumerate the segments a player would
download, in order, with the metadata the player needs (init segment, timescale,
segment number). Anything the verifier asserts on later (TARGETDURATION,
EXT-X-MAP, template expansion) is captured here so the checks live in one place.
"""

import re
import xml.etree.ElementTree as ET
from urllib.parse import urljoin


# ---------------------------------------------------------------------------
# URL helpers
# ---------------------------------------------------------------------------
def resolve(base_url, url):
    """Resolve a possibly relative playlist URL against the playlist's URL.

    Uses urljoin semantics: relative names resolve against the *directory* of
    the base, so 'seg001.ts' next to 'index.m3u8' lands in the same folder.
    """
    if not url:
        return url
    if url.startswith("http://") or url.startswith("https://"):
        return url
    return urljoin(base_url, url)


def join_url(base, url):
    """Join a base URL (possibly with a query string) and a relative URL."""
    if not url:
        return base
    if url.startswith("http://") or url.startswith("https://"):
        return url
    return urljoin(base, url)


def basename(url):
    path = url.split("?", 1)[0]
    return path.rsplit("/", 1)[-1]


# ---------------------------------------------------------------------------
# HLS
# ---------------------------------------------------------------------------
class HlsMediaPlaylist:
    def __init__(self):
        self.target_duration = None
        self.version = None
        self.media_sequence = None
        self.playlist_type = None
        self.independent_segments = None
        self.has_endlist = False
        self.init_uri = None
        self.segments = []          # [{index, duration, uri, discontinuity, byte_range}]
        self.subtitles = []         # from the master
        self.duration = 0.0
        self.warnings = []

    @property
    def segment_count(self):
        return len(self.segments)


def parse_hls_media(data, base_url):
    pl = HlsMediaPlaylist()
    text = data.decode("utf-8", "replace") if isinstance(data, bytes) else data
    cur = None
    lines = [l.strip() for l in text.splitlines()]
    for line in lines:
        if not line:
            continue
        if line.startswith("#EXT-X-TARGETDURATION:"):
            pl.target_duration = int(line.split(":", 1)[1])
        elif line.startswith("#EXT-X-VERSION:"):
            pl.version = int(line.split(":", 1)[1])
        elif line.startswith("#EXT-X-MEDIA-SEQUENCE:"):
            pl.media_sequence = int(line.split(":", 1)[1])
        elif line.startswith("#EXT-X-PLAYLIST-TYPE:"):
            pl.playlist_type = line.split(":", 1)[1]
        elif line.startswith("#EXT-X-INDEPENDENT-SEGMENTS"):
            pl.independent_segments = True
        elif line.startswith("#EXT-X-ENDLIST"):
            pl.has_endlist = True
        elif line.startswith("#EXT-X-MAP:"):
            m = re.search(r'URI="([^"]+)"', line)
            if m:
                pl.init_uri = resolve(base_url, m.group(1))
        elif line.startswith("#EXT-X-DISCONTINUITY"):
            if cur is not None:
                cur["discontinuity"] = True
        elif line.startswith("#EXTINF:"):
            dur = float(line.split(":", 1)[1].split(",", 1)[0])
            cur = {"index": len(pl.segments), "duration": dur, "uri": None,
                   "discontinuity": False, "byte_range": None}
        elif line.startswith("#EXT-X-BYTERANGE:"):
            if cur is not None:
                cur["byte_range"] = line.split(":", 1)[1]
        elif line.startswith("#"):
            continue
        else:
            if cur is None:
                continue
            cur["uri"] = resolve(base_url, line)
            cur["index"] += pl.media_sequence if pl.media_sequence else 0
            pl.segments.append(cur)
            pl.duration += cur["duration"]
            cur = None
    return pl


class HlsMasterPlaylist:
    def __init__(self):
        self.variants = []   # [{uri, bandwidth, avg_bandwidth, codecs, resolution, frame_rate}]
        self.media = []      # [{type, group_id, name, language, uri, is_default, autoselect, channels}]


ATTR_RE = re.compile(r'([A-Z0-9-]+)=("[^"]*"|[^,]*)')


def parse_hls_attributes(text):
    return {k: v.strip('"') for k, v in ATTR_RE.findall(text)}


def looks_like_hls_master(text):
    return "EXT-X-STREAM-INF" in text or ("#EXTM3U" in text and "#EXT-X-TARGETDURATION" not in text)


def parse_hls_master(data, base_url):
    m = HlsMasterPlaylist()
    text = data.decode("utf-8", "replace") if isinstance(data, bytes) else data
    pending = None
    for raw in text.splitlines():
        line = raw.strip()
        if not line:
            continue
        if line.startswith("#EXT-X-STREAM-INF:"):
            pending = parse_hls_attributes(line.split(":", 1)[1])
        elif line.startswith("#EXT-X-MEDIA:"):
            attrs = parse_hls_attributes(line.split(":", 1)[1])
            if "URI" in attrs:
                attrs["uri"] = resolve(base_url, attrs["URI"])
            m.media.append(attrs)
        elif line.startswith("#EXT-X-I-FRAME-STREAM-INF:"):
            attrs = parse_hls_attributes(line.split(":", 1)[1])
            if "URI" in attrs:
                attrs["uri"] = resolve(base_url, attrs["URI"])
            attrs["iframe"] = True
            m.variants.append(attrs)
        elif line.startswith("#"):
            continue
        elif pending is not None:
            pending["uri"] = resolve(base_url, line)
            m.variants.append(pending)
            pending = None
    return m


# ---------------------------------------------------------------------------
# DASH
# ---------------------------------------------------------------------------
def _tag(elem):
    return elem.tag.split("}")[-1]


def _find(elem, name):
    for child in elem.iter():
        if _tag(child) == name:
            return child
    return None


# DASH template identifiers, optionally with a printf-style format specifier,
# e.g. $Number$, $Number%05d$ (ffmpeg emits the latter).
TEMPLATE_RE = re.compile(r"\$([A-Za-z]+)(%0?\d*d)?\$")


def _format_with_spec(value, spec):
    if not spec:
        return str(value)
    try:
        return spec % value          # e.g. "%05d" % 12 -> "00012"
    except TypeError:
        return str(value)


def expand_template(template, number=None, representation_id=None, bandwidth=None,
                    time=None, extra=None):
    """ISO/IEC 23009-1 DASH template identifier expansion."""
    if template is None:
        return None
    values = {
        "RepresentationID": representation_id,
        "Number": number,
        "Bandwidth": bandwidth,
        "Time": time,
    }
    values.update(extra or {})

    def repl(match):
        name, spec = match.group(1), match.group(2)
        if name == "$$" or name not in values or values[name] is None:
            return match.group(0)
        return _format_with_spec(values[name], spec)

    return TEMPLATE_RE.sub(repl, template)


class DashSegment:
    def __init__(self, index, uri, duration=None):
        self.index = index
        self.uri = uri
        self.duration = duration      # seconds, when the manifest states it


class DashRepresentation:
    def __init__(self):
        self.id = None
        self.mime_type = None
        self.codecs = None
        self.bandwidth = None
        self.width = None
        self.height = None
        self.frame_rate = None
        self.audio_sampling_rate = None
        self.init_uri = None
        self.segments = []            # [DashSegment]
        self.timescale = None
        self.start_number = None
        self.duration = None          # SegmentTemplate @duration (in timescale units)
        self.content_type = None
        self.lang = None
        self.label = None
        self.base_url = None


class DashManifest:
    def __init__(self):
        self.type = None
        self.timescale = 1000
        self.media_presentation_duration = None
        self.minimum_update_period = None
        self.periods = []             # [{id, start, duration, representations}]
        self.representations = []     # flattened
        self.base_urls = []

    @property
    def segment_groups(self):
        """Group segments by (base url) so A/V sync can be compared per time."""
        return {}


def parse_dash(data, base_url):
    root = ET.fromstring(data.decode("utf-8", "replace") if isinstance(data, bytes) else data)
    mpd = DashManifest()
    mpd.type = root.get("type")
    mpd.media_presentation_duration = _parse_iso_duration(
        root.get("mediaPresentationDuration"))
    mpd.minimum_update_period = root.get("minimumUpdatePeriod")

    for period in (c for c in root if _tag(c) == "Period"):
        p_info = {"id": period.get("id"), "start": period.get("start"),
                  "duration": period.get("duration"), "representations": []}
        base = join_url(base_url, "")
        for child in period:
            name = _tag(child)
            if name == "BaseURL":
                base = join_url(base, (child.text or "").strip())
            elif name in ("AdaptationSet", "Representation"):
                for rep in _dash_reps(child, base, period):
                    p_info["representations"].append(rep)
                    mpd.representations.append(rep)
        mpd.periods.append(p_info)
    return mpd


def _dash_reps(node, base, period):
    """Collect representations from a Representation or AdaptationSet element."""
    reps = []
    if _tag(node) == "Representation":
        candidates = [node]
    else:
        candidates = [c for c in node if _tag(c) == "Representation"]
    if not candidates:
        return reps

    # SegmentTemplate may live on the AdaptationSet or on the Representation
    tmpl = _find(node, "SegmentTemplate")
    tmpl_ms = _dash_template_from_node(tmpl)
    init_url = _dash_init_url(tmpl, base)

    for rep in candidates:
        rep_tmpl = _dash_template_from_node(_find(rep, "SegmentTemplate"))
        r = DashRepresentation()
        r.id = rep.get("id")
        r.mime_type = rep.get("mimeType")
        r.codecs = rep.get("codecs")
        r.bandwidth = rep.get("bandwidth")
        r.width = rep.get("width")
        r.height = rep.get("height")
        r.frame_rate = rep.get("frameRate")
        r.audio_sampling_rate = rep.get("audioSamplingRate")
        r.base_url = base
        r.content_type = rep.get("contentType")
        r.lang = rep.get("lang")
        r.label = rep.get("label")

        effective = dict(tmpl_ms)
        effective.update(rep_tmpl)
        r.timescale = int(effective.get("timescale", 1000))
        r.start_number = int(effective.get("startNumber", 1))
        r.duration = effective.get("duration")

        # init URL: the template may itself contain $RepresentationID$ /
        # $Bandwidth$, so it can only be expanded once the Representation is
        # known - not once per AdaptationSet.
        rep_tmpl_full = _find(rep, "SegmentTemplate") or tmpl
        init_tpl = rep_tmpl_full.get("initialization") if rep_tmpl_full is not None else None
        if not init_tpl and effective.get("initialization"):
            init_tpl = effective["initialization"]
        if init_tpl:
            r.init_uri = resolve(base, expand_template(
                init_tpl, number=r.start_number, representation_id=r.id,
                bandwidth=r.bandwidth))
        else:
            r.init_uri = init_url

        # SegmentList style
        seg_list = _find(rep, "SegmentList") or _find(node, "SegmentList")
        seg_template = _find(rep, "SegmentTemplate") or tmpl
        if seg_list is not None:
            r.timescale = int(seg_list.get("timescale", r.timescale))
            r.start_number = int(seg_list.get("startNumber", r.start_number))
            init = _find(seg_list, "Initialization")
            if init is not None and init.get("sourceURL"):
                r.init_uri = resolve(base, init.get("sourceURL"))
            idx = r.start_number
            sl_duration = seg_list.get("duration")
            for segurl in (c for c in seg_list if _tag(c) == "SegmentURL"):
                r.segments.append(DashSegment(
                    idx, resolve(base, segurl.get("media")),
                    (int(sl_duration) / float(r.timescale)) if sl_duration else None))
                idx += 1
        else:
            timeline = None
            if seg_template is not None:
                timeline = _find(seg_template, "SegmentTimeline")
            media_tmpl = None
            if seg_template is not None:
                media_tmpl = seg_template.get("media")
            if timeline is not None:
                # Expand <S t=... d=... r=.../> into explicit segment numbers.
                # Per ISO/IEC 23009-1 section 5.3.9.2, r is the number of
                # ADDITIONAL repetitions, so r=2 means three segments, and
                # r=-1 means "repeat until the next <S> or the end of Period".
                idx = r.start_number
                t = 0
                pending_t = None
                s_elements = [c for c in timeline if _tag(c) == "S"]
                for pos, s in enumerate(s_elements):
                    if s.get("t") is not None:
                        pending_t = int(s.get("t"))
                    if pending_t is not None:
                        t = pending_t
                        pending_t = None
                    d = int(s.get("d"))
                    rep_count = int(s.get("r", 0))
                    if rep_count < 0:
                        # repeat until the next <S> starts, else to Period end
                        if pos + 1 < len(s_elements):
                            next_t = int(s_elements[pos + 1].get("t", 0))
                            count = max(0, (next_t - t) // d)
                        else:
                            period_dur = _parse_iso_duration(
                                node.get("duration") or "")
                            count = int((period_dur * (r.timescale or 1000) - t) // d) \
                                if period_dur else 1
                        count = max(count, 1)
                    else:
                        count = rep_count + 1
                    for _ in range(count):
                        if media_tmpl:
                            uri = resolve(base, expand_template(
                                media_tmpl, number=idx, representation_id=r.id,
                                bandwidth=r.bandwidth, time=t))
                            r.segments.append(DashSegment(
                                idx, uri, d / float(r.timescale or 1000)))
                        idx += 1
                        t += d
            elif media_tmpl and r.duration:
                # fixed duration: we cannot know the count without the MPD
                # duration, so leave segments empty and let the caller expand
                for _ in range(_fixed_segment_count(mpd_hint=r, manifest=period)):
                    uri = resolve(base, expand_template(
                        media_tmpl, number=len(r.segments) + r.start_number,
                        representation_id=r.id, bandwidth=r.bandwidth))
                    r.segments.append(DashSegment(len(r.segments) + r.start_number, uri))
        reps.append(r)
    return reps


def _fixed_segment_count(mpd_hint, manifest):
    # SegmentTemplate@duration without a timeline: derive from Period duration
    try:
        dur = float(manifest.get("duration") or 0)
        if not dur:
            return 0
        timescale = float(mpd_hint.timescale or 1000)
        seg = float(mpd_hint.duration) / timescale
        return int(round((dur / max(seg, 1e-9))))
    except (TypeError, ValueError):
        return 0


def _dash_template_from_node(node):
    if node is None:
        return {}
    out = {}
    for key in ("timescale", "duration", "startNumber", "media", "initialization"):
        if node.get(key) is not None:
            out[key] = node.get(key)
    return out


def _dash_init_url(template, base):
    if template is None:
        return None
    init = template.get("initialization")
    if not init:
        return None
    return resolve(base, init)


ISO_DURATION_RE = re.compile(
    r"^P(?:(?P<days>\d+)D)?T?(?:(?P<hours>\d+)H)?(?:(?P<minutes>\d+)M)?"
    r"(?:(?P<seconds>\d+(?:\.\d+)?)S)?$")


def _parse_iso_duration(value):
    if not value:
        return None
    m = ISO_DURATION_RE.match(value.strip())
    if not m:
        return None
    parts = {k: float(v) for k, v in m.groupdict().items() if v}
    return (parts.get("days", 0) * 86400 + parts.get("hours", 0) * 3600 +
            parts.get("minutes", 0) * 60 + parts.get("seconds", 0))