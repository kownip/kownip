"""
Minimal, dependency-free EBML/Matroska parser used by the test verifier.

Design rule: this must stay INDEPENDENT of the Go implementation. It is a
second opinion, written from the spec, not a port of anything. If it shared
code with the server under test, a bug in that code would hide itself.

Only what the verifier needs:
  * EBML element iteration (VInt IDs and sizes, unknown-size elements that
    run to the end of the enclosing scope)
  * Segment > Info (TimecodeScale, Duration) and Tracks (TrackNumber,
    TrackType, CodecID, DefaultDuration, CodecPrivate, CodecDelay,
    Video/Audio dimensions)
  * Cluster (Timecode, SimpleBlock / BlockGroup with signed relative
    timecodes, keyframe flags and lacing)
  * per-track sample lists in the shape analysis.py consumes:
    {"dts", "pts", "duration", "size", "key"}

Structural rules relied on (Matroska spec: https://www.matroska.org and
RFC 8794 "EBML"; module writer: vod/mkv/mkv_builder.c):

  * Integers are big-endian; element IDs keep the VInt length-marker bit,
    data sizes strip it (ebml.c: ebml_read_num, remove_first_bit).
  * A data size whose value bits are all 1 means "unknown": the element runs
    to the end of the enclosing scope. ffmpeg's WebM DASH init segment uses
    an unknown-size Segment; the reference writer always uses known sizes
    (mkv_builder.c: ebml_write_num_8 / ebml_master_update_size).
  * Unknown element IDs are skipped by size (same as ebml.c: unknown specs
    are skipped, never errors).
  * Void (0xEC) and CRC-32 (0xBF) carry no timing information and are
    skipped, not treated as errors. A float Duration of NaN means "unknown
    duration" and is reported as None, not an error.
  * A media fragment is a bare Cluster, not wrapped in a Segment: the
    reference emits Cluster + ClusterTimecode + one SimpleBlock per frame
    (mkv_builder.c: mkv_builder_frame_writer_init,
    mkv_builder_write_clear_frame_header). Track number is always 1,
    lacing is never used, BlockGroup is never used - but the parser handles
    BlockGroup (ReferenceBlock => not a key frame, mkv_format.c key rule)
    and all four lacing types because ffmpeg's muxer is allowed them.
  * A SimpleBlock/Block timecode is a SIGNED int16 of *presentation* time
    relative to the Cluster timecode (mkv_builder.c: relative_pts =
    relative_dts + pts_delay, rescaled to milliseconds). The DASH-WebM codec
    set (VP8/VP9/AV1/Vorbis/Opus) carries no composition offsets - measured
    on every oracle and reference fragment, pts == dts - so decode time is
    taken as equal to presentation time and documented as such. If block
    timecodes ever run backwards within a track (reorder, never observed
    from either producer), the affected durations fall back to the
    dominant delta.
  * TimecodeScale for media fragments comes from the init segment's Info
    (the reference writes 1,000,000 ns, i.e. millisecond timecodes,
    mkv_builder.c: MKV_TIMESCALE). A file with no TimecodeScale defaults to
    1,000,000 per the Matroska spec (the module's own *reader* rejects such
    files instead, mkv_format.c:729-734 - we follow the spec, not the bug).
"""

import struct

EBML_MAGIC = b"\x1a\x45\xdf\xa3"

# Element IDs (Matroska spec; the subset mkv_defs.h names, plus the EBML
# header and the index/skip elements any real file can contain).
ID_EBML = 0x1A45DFA3
ID_DOCTYPE = 0x4282
ID_SEGMENT = 0x18538067
ID_SEEKHEAD = 0x114D9B74
ID_SEEK = 0x4DBB
ID_SEEKID = 0x53AB
ID_SEEKPOSITION = 0x53AC
ID_INFO = 0x1549A966
ID_TIMECODESCALE = 0x2AD7B1
ID_DURATION = 0x4489
ID_MUXINGAPP = 0x4D80
ID_WRITINGAPP = 0x5741
ID_TRACKS = 0x1654AE6B
ID_TRACKENTRY = 0xAE
ID_TRACKNUMBER = 0xD7
ID_TRACKUID = 0x73C5
ID_TRACKTYPE = 0x83
ID_CODECID = 0x86
ID_CODECPRIVATE = 0x63A2
ID_CODECNAME = 0x258688
ID_DEFAULTDURATION = 0x23E383
ID_CODECDELAY = 0x56AA
ID_SEEKPREROLL = 0x56BB
ID_VIDEO = 0xE0
ID_PIXELWIDTH = 0xB0
ID_PIXELHEIGHT = 0xBA
ID_AUDIO = 0xE1
ID_SAMPLINGFREQ = 0xB5
ID_CHANNELS = 0x9F
ID_BITDEPTH = 0x6264
ID_CLUSTER = 0x1F43B675
ID_CLUSTERTIMECODE = 0xE7
ID_SIMPLEBLOCK = 0xA3
ID_BLOCKGROUP = 0xA0
ID_BLOCK = 0xA1
ID_BLOCKDURATION = 0x9B
ID_REFERENCEBLOCK = 0xFB
ID_CODECSTATE = 0xA4
ID_DISCARDPADDING = 0x75A2
ID_CUES = 0x1C53BB6B
ID_VOID = 0xEC
ID_CRC32 = 0xBF

TRACK_TYPE_VIDEO = 1
TRACK_TYPE_AUDIO = 2

DEFAULT_TIMECODE_SCALE_NS = 1000000  # Matroska spec default


class Element:
    __slots__ = ("id", "start", "size", "header_size",
                 "payload_start", "payload_end")

    def __init__(self, id_, start, size, header_size, buf_len):
        self.id = id_
        self.start = start            # offset of the ID's first byte
        self.size = size              # payload size, or None when unknown
        self.header_size = header_size
        self.payload_start = start + header_size
        # Unknown size runs to the end of the enclosing scope; iter_elements
        # passes the scope end as buf_len, so payload_end is always usable.
        self.payload_end = (start + header_size + size
                            if size is not None else buf_len)

    @property
    def payload_size(self):
        return self.payload_end - self.payload_start

    def __repr__(self):
        return "Element(0x%X @%d size=%s)" % (self.id, self.start, self.size)


def _vint_length(first):
    """Length of a VInt (ID or size) from its first byte: 1 + leading zeros."""
    if first == 0:
        return None  # no valid VInt starts with a zero byte
    n = 0
    mask = 0x80
    while not (first & mask):
        n += 1
        mask >>= 1
    return n + 1


def read_vint_id(buf, pos):
    """Read an EBML ID at pos. Returns (id, length); the length-marker bit
    is part of the ID value. Raises ValueError on truncation."""
    first = buf[pos]
    length = _vint_length(first)
    if length is None or length > 4:  # spec: IDs are at most 4 bytes
        raise ValueError("bad EBML ID at %d (first byte 0x%02x)" % (pos, first))
    if pos + length > len(buf):
        raise ValueError("truncated EBML ID at %d" % pos)
    value = 0
    for i in range(length):
        value = (value << 8) | buf[pos + i]
    return value, length


def read_vint_size(buf, pos):
    """Read an EBML data size at pos. Returns (size, length) where size is
    None for the unknown-size marker (all value bits 1). The length-marker
    bit is stripped. Raises ValueError on truncation."""
    first = buf[pos]
    length = _vint_length(first)
    if length is None or length > 8:
        raise ValueError("bad EBML size at %d (first byte 0x%02x)" % (pos, first))
    if pos + length > len(buf):
        raise ValueError("truncated EBML size at %d" % pos)
    value = first & (0xFF >> length)  # strip the length marker
    for i in range(1, length):
        value = (value << 8) | buf[pos + i]
    if value == (1 << (7 * length)) - 1:
        return None, length  # unknown size: to end of enclosing scope
    return value, length


def iter_elements(buf, start=0, end=None):
    """Yield Element objects. A truncated element ends iteration (same
    contract as mp4parse.iter_boxes with stop_on_partial): callers that need
    the tail report "no decodable clusters" rather than crashing. Void and
    CRC-32 elements are yielded like any other; callers skip them."""
    if end is None:
        end = len(buf)
    pos = start
    while pos < end:
        if pos + 1 > len(buf):
            return
        try:
            id_, id_len = read_vint_id(buf, pos)
            size, size_len = read_vint_size(buf, pos + id_len)
        except (ValueError, IndexError):
            return
        header = id_len + size_len
        if size is not None and pos + header + size > end:
            return  # declared size runs past the scope: truncated
        yield Element(id_, pos, size, header, end)
        if size is None:
            return  # unknown size consumed the rest of the scope
        if header + size == 0:
            return
        pos += header + size


def children(buf, el):
    return list(iter_elements(buf, el.payload_start, el.payload_end))


def puint(buf, off, size):
    return int.from_bytes(bytes(buf[off:off + size]), "big", signed=False)


def pint(buf, off, size):
    return int.from_bytes(bytes(buf[off:off + size]), "big", signed=True)


def pfloat(buf, off, size):
    """Big-endian IEEE754 (Matroska is big-endian, ebml.c byte-swaps FLOAT).
    Returns None for unknown lengths; NaN passes through (callers treat NaN
    Duration as unknown, not as an error)."""
    if size == 0:
        return 0.0
    if size == 4:
        return struct.unpack_from(">f", bytes(buf), off)[0]
    if size == 8:
        return struct.unpack_from(">d", bytes(buf), off)[0]
    return None


def pstring(buf, off, size):
    raw = bytes(buf[off:off + size])
    return raw.split(b"\x00")[0].decode("ascii", "replace")


def is_ebml(buf):
    return bytes(buf[:4]) == EBML_MAGIC


def looks_like_webm(buf):
    """Cheap sniff for a WebM init segment, media fragment or file: the
    first element is an EBML header, a Segment or a Cluster. Media
    fragments start with a Cluster (no EBML header), so testing only the
    header magic would reject every media segment."""
    try:
        id_, _ = read_vint_id(buf, 0)
    except (ValueError, IndexError):
        return False
    return id_ in (ID_EBML, ID_SEGMENT, ID_CLUSTER)


# ---------------------------------------------------------------------------
# init segment: EBML header + Segment > Info + Tracks
# ---------------------------------------------------------------------------
def parse_info(buf, start, end):
    """Info payload -> {"timecode_scale_ns", "duration_ms"}. Missing
    TimecodeScale defaults per the Matroska spec; NaN Duration is unknown."""
    info = {"timecode_scale_ns": DEFAULT_TIMECODE_SCALE_NS,
            "duration_ms": None}
    for el in iter_elements(buf, start, end):
        if el.id == ID_TIMECODESCALE and el.payload_size >= 1:
            info["timecode_scale_ns"] = puint(buf, el.payload_start,
                                             el.payload_size)
        elif el.id == ID_DURATION and el.payload_size in (0, 4, 8):
            dur = pfloat(buf, el.payload_start, el.payload_size)
            if dur is not None and dur == dur:  # not NaN
                info["duration_ms"] = dur
        # MuxingApp/WritingApp/DateUTC/Title carry no timing: skipped.
    if not info["timecode_scale_ns"]:
        # A zero TimecodeScale is unusable (the module's reader rejects it,
        # mkv_format.c:729-734); fall back to the spec default rather than
        # dividing by zero.
        info["timecode_scale_ns"] = DEFAULT_TIMECODE_SCALE_NS
    return info


def parse_track_entry(buf, start, end):
    track = {"track_number": None, "track_uid": None, "track_type": None,
             "codec_id": None, "codec_private": b"",
             "default_duration_ns": None, "codec_delay_ns": None,
             "width": None, "height": None,
             "sample_rate": None, "channels": None}
    for el in iter_elements(buf, start, end):
        ps, pz = el.payload_start, el.payload_size
        if el.id == ID_TRACKNUMBER and pz >= 1:
            track["track_number"] = puint(buf, ps, pz)
        elif el.id == ID_TRACKUID and pz >= 1:
            track["track_uid"] = puint(buf, ps, pz)
        elif el.id == ID_TRACKTYPE and pz >= 1:
            track["track_type"] = puint(buf, ps, pz)
        elif el.id == ID_CODECID:
            track["codec_id"] = pstring(buf, ps, pz)
        elif el.id == ID_CODECPRIVATE:
            track["codec_private"] = bytes(buf[ps:ps + pz])
        elif el.id == ID_DEFAULTDURATION and pz >= 1:
            track["default_duration_ns"] = puint(buf, ps, pz)
        elif el.id == ID_CODECDELAY and pz >= 1:
            track["codec_delay_ns"] = puint(buf, ps, pz)
        elif el.id == ID_VIDEO:
            for sub in iter_elements(buf, ps, ps + pz):
                if sub.id == ID_PIXELWIDTH and sub.payload_size >= 1:
                    track["width"] = puint(buf, sub.payload_start,
                                           sub.payload_size)
                elif sub.id == ID_PIXELHEIGHT and sub.payload_size >= 1:
                    track["height"] = puint(buf, sub.payload_start,
                                            sub.payload_size)
        elif el.id == ID_AUDIO:
            for sub in iter_elements(buf, ps, ps + pz):
                if sub.id == ID_SAMPLINGFREQ and sub.payload_size in (4, 8):
                    track["sample_rate"] = pfloat(buf, sub.payload_start,
                                                 sub.payload_size)
                elif sub.id == ID_CHANNELS and sub.payload_size >= 1:
                    track["channels"] = puint(buf, sub.payload_start,
                                              sub.payload_size)
        # FlagEnabled/FlagDefault/FlagLacing/Language/Name/SeekPreRoll/
        # ContentEncodings carry no timing: skipped.
    return track


def media_type_for_track(track, mime_hint=None):
    if track.get("track_type") == TRACK_TYPE_VIDEO:
        return "video"
    if track.get("track_type") == TRACK_TYPE_AUDIO:
        return "audio"
    codec = (track.get("codec_id") or "")
    if codec.startswith("V_"):
        return "video"
    if codec.startswith("A_"):
        return "audio"
    if mime_hint:
        if mime_hint.startswith("video/"):
            return "video"
        if mime_hint.startswith("audio/"):
            return "audio"
    return "other"


def codec_short_name(codec_id):
    """Matroska CodecID -> short name for log lines (mkv_defs.c table)."""
    table = {"V_VP8": "vp8", "V_VP9": "vp9", "V_AV1": "av1",
             "V_MPEG4/ISO/AVC": "avc", "V_MPEGH/ISO/HEVC": "hevc",
             "A_OPUS": "opus", "A_VORBIS": "vorbis", "A_AAC": "aac",
             "A_AC3": "ac3", "A_EAC3": "eac3", "A_MPEG/L3": "mp3",
             "A_FLAC": "flac", "A_DTS": "dts"}
    return table.get(codec_id, codec_id)


def parse_init_segment(buf, mime_hint=None):
    """An init segment: EBML header + Segment > Info + Tracks (single track;
    the reference writes exactly one TrackEntry per init, mkv_builder.c:
    mkv_write_tracks). Returns {"timecode_scale_ns", "duration_ms",
    "doctype", "tracks"}. Raises ValueError when the bytes are not an EBML
    init segment."""
    if not is_ebml(buf):
        raise ValueError("not EBML (missing 0x1A45DFA3 magic)")
    top = list(iter_elements(buf))
    if len(top) < 2 or top[0].id != ID_EBML:
        raise ValueError("EBML header not first")
    seg = None
    for el in top[1:]:
        if el.id == ID_SEGMENT:
            seg = el
            break
        # Anything before the Segment (should not happen) is skipped.
    if seg is None:
        raise ValueError("no Segment in init segment")
    out = {"timecode_scale_ns": DEFAULT_TIMECODE_SCALE_NS,
           "duration_ms": None, "doctype": None, "tracks": []}
    for el in children(buf, top[0]):
        if el.id == ID_DOCTYPE:
            out["doctype"] = pstring(buf, el.payload_start, el.payload_size)
    for el in children(buf, seg):
        if el.id == ID_INFO:
            out.update(parse_info(buf, el.payload_start, el.payload_end))
        elif el.id == ID_TRACKS:
            for entry in children(buf, el):
                if entry.id == ID_TRACKENTRY:
                    t = parse_track_entry(buf, entry.payload_start,
                                          entry.payload_end)
                    t["media_type"] = media_type_for_track(t, mime_hint)
                    out["tracks"].append(t)
        # SeekHead/Void/Cues/Chapters/Tags/Attachments carry no timing here.
    return out


# ---------------------------------------------------------------------------
# clusters: Timecode + SimpleBlock / BlockGroup
# ---------------------------------------------------------------------------
def _parse_lace_sizes(payload, pos, end, lace_type):
    """Byte sizes of each lace within one block. lace_type 0 (no lacing) is
    one lace of the remainder. Xiph/fixed follow the Matroska spec; EBML
    lacing per RFC 8794 section on lace coding (first size unsigned, the rest
    signed offsets biased by 2^(7n-1)-1). Neither the reference writer (one
    SimpleBlock per frame, lace bits 0) nor ffmpeg's WebM DASH muxer emits
    lacing, so the EBML-lacing branch is validated by construction only."""
    if lace_type == 0:
        return [end - pos], pos
    if pos + 1 > end:
        raise ValueError("truncated lace count")
    count = payload[pos]  # total laces minus one
    pos += 1
    total = count + 1
    if lace_type == 1:  # Xiph: sizes as 0xFF-continued runs, last = remainder
        sizes = []
        for _ in range(total - 1):
            size = 0
            while True:
                if pos >= end:
                    raise ValueError("truncated Xiph lace size")
                b = payload[pos]
                pos += 1
                size += b
                if b != 0xFF:
                    break
            sizes.append(size)
        used = sum(sizes)
        sizes.append((end - pos) - used)
        return sizes, pos
    if lace_type == 2:  # fixed-size: even split, remainder on the last lace
        rest = end - pos
        each = rest // total
        sizes = [each] * total
        sizes[-1] += rest - each * total
        return sizes, pos
    # lace_type == 3: EBML lacing
    sizes = []
    first, n = read_vint_size(payload, pos)
    if first is None:
        raise ValueError("unknown size in EBML lacing")
    pos += n
    sizes.append(first)
    for _ in range(total - 2):
        raw, n = read_vint_size(payload, pos)
        if raw is None:
            raise ValueError("unknown size in EBML lacing")
        pos += n
        bias = (1 << (7 * n - 1)) - 1
        sizes.append(sizes[-1] + raw - bias)
    used = sum(sizes)
    sizes.append((end - pos) - used)
    return sizes, pos


def parse_simple_block(payload, start, end):
    """One SimpleBlock/Block payload -> {"track", "tc" (signed, relative),
    "key", "lace_sizes", "data_start"}. Layout (Matroska spec, and
    mkv_builder.c: track VInt | int16 timecode | uint8 flags | laced frames):
    key bit is 0x80 of flags; lace type is bits 1-2."""
    track, n = read_vint_size(payload, start)
    if track is None:
        raise ValueError("unknown-size track number in block")
    pos = start + n
    if pos + 3 > end:
        raise ValueError("truncated block header")
    tc = struct.unpack_from(">h", bytes(payload), pos)[0]
    flags = payload[pos + 2]
    pos += 3
    key = bool(flags & 0x80)
    lace_type = (flags & 0x06) >> 1
    lace_sizes, data_start = _parse_lace_sizes(payload, pos, end, lace_type)
    return {"track": track, "tc": tc, "key": key, "lace_type": lace_type,
            "lace_sizes": lace_sizes, "data_start": data_start}


def parse_cluster(buf, el):
    """A Cluster element -> {"timecode" (absolute, track-timescale units),
    "samples": [{track, tc (signed, relative), key, size}]}. One sample per
    lace; laces of a block share its timecode. Void/CRC-32/SilentTracks are
    skipped. Raises ValueError on malformed block headers."""
    cluster_tc = None
    samples = []
    for sub in children(buf, el):
        if sub.id == ID_CLUSTERTIMECODE and sub.payload_size >= 1:
            cluster_tc = puint(buf, sub.payload_start, sub.payload_size)
        elif sub.id == ID_SIMPLEBLOCK:
            blk = parse_simple_block(buf, sub.payload_start, sub.payload_end)
            off = blk["data_start"]
            for size in blk["lace_sizes"]:
                samples.append({"track": blk["track"], "tc": blk["tc"],
                                "key": blk["key"], "size": size,
                                "offset": off})
                off += size
        elif sub.id == ID_BLOCKGROUP:
            block = None
            duration = None
            key = True
            for bsub in children(buf, sub):
                if bsub.id == ID_BLOCK and block is None:
                    block = parse_simple_block(buf, bsub.payload_start,
                                               bsub.payload_end)
                elif bsub.id == ID_REFERENCEBLOCK:
                    # Presence of any ReferenceBlock => not a key frame
                    # (mkv_format.c key rule for BlockGroup).
                    key = False
                elif bsub.id == ID_BLOCKDURATION and bsub.payload_size >= 1:
                    duration = puint(buf, bsub.payload_start,
                                     bsub.payload_size)
                # CodecState/BlockAdditions/DiscardPadding/Slices: noted,
                # not needed for DTS timing.
            if block is not None:
                off = block["data_start"]
                for size in block["lace_sizes"]:
                    samples.append({"track": block["track"], "tc": block["tc"],
                                    "key": key, "size": size, "offset": off,
                                    "block_duration": duration})
                    off += size
        # Void / CRC-32 / Position / PrevSize: no timing, skipped.
    if cluster_tc is None:
        raise ValueError("Cluster at %d has no Timecode" % el.start)
    return {"timecode": cluster_tc, "samples": samples,
            "start": el.start}


def rescale_ticks(abs_tc, scale_ns, timescale):
    """Track-timecode units -> `timescale` ticks, round half away from zero.

    Integer math is exact in the cases that matter: with the reference
    writer's scale (1,000,000 ns) and the verifier timescale (90000),
    ticks = ms * 90 with no remainder. The sign split keeps negatives exact
    instead of flooring them (Python // floors).
    """
    num = abs(abs_tc) * scale_ns * timescale
    mag = (num + 500000000) // 1000000000
    return mag if abs_tc >= 0 else -mag


def _dominant(values):
    """Most common value (mode); mean when nothing repeats. Same rule as
    analysis._dominant_value, duplicated so this module stays standalone."""
    values = [v for v in values if v]
    if not values:
        return None
    counts = {}
    for v in values:
        counts[v] = counts.get(v, 0) + 1
    best = max(counts.items(), key=lambda kv: kv[1])
    if best[1] >= 2:
        return best[0]
    return sum(values) / float(len(values))


def segment_samples(buf, timecode_scale_ns=DEFAULT_TIMECODE_SCALE_NS,
                    timescale=90000):
    """All decodable samples in a WebM fragment (bare Cluster(s)) or a whole
    .webm file (EBML header + Segment). Returns {"tracks": {track_number:
    [samples]}, "clusters": N, "scale_ns": timecode_scale_ns} with sample
    times in `timescale` ticks:

      sample = {"dts", "pts", "duration", "size", "key", "offset"}

    `offset` is the absolute position of the frame payload inside `buf`, so a
    caller that needs the bytes (the differential runner compares payloads) can
    slice without re-walking the blocks.

    dts/pts are absolute (Cluster timecode + signed relative timecode).
    CodecDelay / DiscardPadding (Opus pre-skip trimming) are deliberately
    NOT subtracted: they are decoder-side trim instructions, while the
    container timeline the MPD describes - and the writer emits
    (mkv_builder.c writes rescale(relative_dts + pts_delay) with no delay
    compensation) - is raw. ffprobe subtracts the delay when displaying
    Opus timestamps, so cross-checks against ffprobe agree exactly on
    counts and within the CodecDelay (6.5 ms for the corpus Opus) on time;
    video agrees exactly.
    Durations come from same-track decode-order differences; the tail frame
    takes the track's dominant delta (the Matroska container has no per-frame
    duration field - CONTEXT.md section 2.1 - and the reference writer does
    not emit DefaultDuration, so the dominant delta is the honest estimate;
    analysis.py treats WebM ends as inexact, like the TS path). A
    non-positive difference (reorder, never observed from either producer)
    is replaced by the dominant delta.

    Raises ValueError when no Cluster decodes (caller turns that into a
    structural error, not a traceback).
    """
    clusters = []
    top = list(iter_elements(buf))
    if top and top[0].id == ID_EBML:
        for el in top[1:]:
            if el.id == ID_SEGMENT:
                for sub in children(buf, el):
                    if sub.id == ID_CLUSTER:
                        clusters.append(sub)
                # Info/Tracks/SeekHead/Cues/Void inside a full file: skipped.
                break
    elif len(top) == 1 and top[0].id == ID_SEGMENT:
        # A bare Segment wrapping clusters (no packager under test emits
        # this, but it costs nothing to accept).
        for sub in children(buf, top[0]):
            if sub.id == ID_CLUSTER:
                clusters.append(sub)
    else:
        clusters = [el for el in top if el.id == ID_CLUSTER]
    if not clusters:
        raise ValueError("no Cluster found (%d top-level elements)" % len(top))

    per_track = {}
    for cel in clusters:
        parsed = parse_cluster(buf, cel)
        for s in parsed["samples"]:
            abs_tc = parsed["timecode"] + s["tc"]  # signed: may be negative
            ticks = rescale_ticks(abs_tc, timecode_scale_ns, timescale)
            per_track.setdefault(s["track"], []).append(
                {"ticks": ticks, "size": s["size"], "key": s["key"],
                 "offset": s["offset"]})

    tracks = {}
    for track, items in per_track.items():
        diffs = [b["ticks"] - a["ticks"]
                 for a, b in zip(items, items[1:]) if b["ticks"] > a["ticks"]]
        tail = _dominant(diffs)
        if tail is None:
            tail = 0
        tail = int(round(tail))
        samples = []
        for i, it in enumerate(items):
            if i + 1 < len(items):
                dur = items[i + 1]["ticks"] - it["ticks"]
                if dur <= 0:
                    dur = tail  # reorder guard: never observed, documented
            else:
                dur = tail
            samples.append({"dts": it["ticks"], "pts": it["ticks"],
                            "duration": dur, "size": it["size"],
                            "key": 1 if it["key"] else 0,
                            "offset": it["offset"]})
        tracks[track] = samples
    return {"tracks": tracks, "clusters": len(clusters),
            "scale_ns": timecode_scale_ns}
