"""
Timing analysis and the correctness checks.

This is the heart of the quality gate. For each downloaded segment we derive,
per elementary stream, {start_dts, start_pts, end_dts, end_pts}, and then assert
two properties that together catch nearly every remuxing bug:

  1. in-stream continuity - segment N's start must equal segment N-1's end
     (within THRESHOLD ticks). Catches bad durations, lost frames, gaps.
  2. cross-stream A/V sync - at the same segment index, video and audio starts
     must agree. Catches a wrong pts_delay sign, a bad initial timestamp, or a
     video/audio range mismatch.

Timestamps are normalised to a common timescale (default 90000, like the
reference implementation) so one threshold works for HLS and DASH alike.
"""

import hashlib

import tsparse
import mp4parse
import webmparse

DEFAULT_TIMESCALE = 90000
DEFAULT_THRESHOLD = 10          # ticks at 90kHz == 0.111 ms

VIDEO_STREAM_TYPES = {0x01, 0x02, 0x1B, 0x24, 0x06, 0x10, 0x1E, 0x20, 0x21, 0x23}
AUDIO_STREAM_TYPES = {0x03, 0x04, 0x0F, 0x11, 0x81, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87}
PRIVATE_STREAM_TYPES = {0x15, 0x06 - 100}


class FragmentTiming:
    __slots__ = ("url", "index", "key", "media_type", "start_dts", "start_pts",
                 "end_dts", "end_pts", "source", "sample_count", "notes",
                 "frame_duration", "exact_duration", "min_pts", "max_pts",
                 "pts_looks_absolute", "declared_duration", "merge_slack",
                 "samples")

    def __init__(self, url, index, key, media_type, start_dts, start_pts,
                 end_dts, end_pts, source, sample_count=0, notes="",
                 frame_duration=0, exact_duration=False, merge_slack=0):
        self.url = url
        self.index = index
        self.key = key
        self.media_type = media_type
        self.start_dts = start_dts
        self.start_pts = start_pts
        self.end_dts = end_dts
        self.end_pts = end_pts
        self.source = source
        self.sample_count = sample_count
        self.notes = notes
        self.frame_duration = frame_duration
        self.min_pts = start_pts
        self.max_pts = end_pts
        # Per-sample fingerprints for the golden comparator (None when a parser
        # does not produce them): {"dts", "pts", "sizes", "keys", "hashes"},
        # each a comma-separated string in decode order (dts and pts on the
        # common timescale; keys are 1/0; hashes are 8 hex digits of the
        # sample's sha256).
        self.samples = None
        # Duration the manifest promises for this fragment (HLS EXTINF or DASH
        # S@d / SegmentList@duration), in seconds. Attached per fragment rather
        # than in a map keyed by segment index, because several DASH
        # representations - and several HLS variants - use the same indices.
        self.declared_duration = None
        # nginx-vod re-bases composition offsets per fragment (its fragments
        # carry PARSE_FLAG_INITIAL_PTS_DELAY), so PTS values are not comparable
        # across fragments - only DTS is absolute. We detect the shape rather
        # than assume it: if a fragment's first sample has a PTS at or after
        # its DTS, its PTS values are usable in cross-fragment comparisons.
        self.pts_looks_absolute = True
        # True when the segment end was computed from parsed frame headers
        # (ADTS / AC-3 sync frames / Opus granules / trun durations). False when
        # it was extrapolated from timestamps, which is only accurate to about
        # one frame - and the checks tolerate that difference explicitly
        # instead of pretending it does not exist.
        self.exact_duration = exact_duration
        # Merge slack for the coverage check (ticks): adjacent fragment
        # intervals whose split is at most this wide are treated as
        # contiguous. Zero for every existing path (exact tiling). WebM sets
        # two timestamp quanta: millisecond-quantised timecodes cannot tile
        # exactly, and a true-zero gap can read up to ~2 quanta wide, while
        # a real hole is at least a frame. Derived from the container's
        # TimecodeScale, not tuned.
        self.merge_slack = merge_slack

    def as_dict(self):
        """Explicit serialisation.

        vars()/__dict__ cannot work here: FragmentTiming uses __slots__ (it is
        allocated once per fragment per stream, so the memory matters). Listing
        the fields explicitly also pins the JSON schema that the goldens and the
        progress scoreboard consume, so adding a field is a deliberate act.
        """
        return {
            "url": self.url,
            "index": self.index,
            "key": self.key,
            "media_type": self.media_type,
            "source": self.source,
            "start_dts": self.start_dts,
            "start_pts": self.start_pts,
            "min_pts": self.min_pts,
            "max_pts": self.max_pts,
            "end_dts": self.end_dts,
            "end_pts": self.end_pts,
            "sample_count": self.sample_count,
            "frame_duration": self.frame_duration,
            "exact_duration": self.exact_duration,
            "pts_looks_absolute": self.pts_looks_absolute,
            "declared_duration": self.declared_duration,
            "merge_slack": self.merge_slack,
            "notes": self.notes,
        }

    def __repr__(self):
        return ("FragmentTiming(%s idx=%s %s dts=%s..%s pts=%s..%s)" %
                (self.key, self.index, self.media_type, self.start_dts,
                 self.end_dts, self.start_pts, self.end_pts))


def _pack_samples(samples, timescale=None):
    """[(dts, pts, size, key, sha8)] -> the compact column form stored in goldens."""
    if not samples:
        return None
    cols = list(zip(*samples))
    return {"dts": ",".join(str(int(v)) for v in cols[0]),
            "pts": ",".join(str(int(v)) for v in cols[1]),
            "sizes": ",".join(str(v) for v in cols[2]),
            "keys": "".join(str(v) for v in cols[3]),
            "hashes": ",".join(cols[4])}


# ---------------------------------------------------------------------------
# MPEG-TS
# ---------------------------------------------------------------------------
def ts_media_type(stream_id, seg):
    """Label a stream using the PMT declaration for its PID.

    Guessing from the stream_id convention (0xE0-0xEF = video) works for the
    reference implementation but would silently mislabel any server that picks
    different stream ids - which is exactly the kind of assumption that makes a
    test pass for the wrong reason. Use the PMT, and fall back to sniffing the
    elementary stream when the PMT only says "private" (ffmpeg declares both
    VP9 and Opus as stream_type 0x06).
    """
    pid = seg.stream_pids.get(stream_id)
    stream_type = None
    if pid is not None:
        for entry in seg.pmt_entries:
            if entry["pid"] == pid:
                stream_type = entry["stream_type"]
                break
    es_type = seg.es_types.get(stream_id)
    if es_type in ("opus", "ac3", "aac"):
        return "audio", stream_type
    if stream_type in VIDEO_STREAM_TYPES:
        return "video", stream_type
    if stream_type in AUDIO_STREAM_TYPES:
        return "audio", stream_type
    if 0xE0 <= stream_id <= 0xEF:
        return "video", None
    if 0xC0 <= stream_id <= 0xDF:
        return "audio", None
    return "other", stream_type


def _dominant_value(values):
    """Most common value in a list (used for per-sample durations)."""
    values = [v for v in values if v]
    if not values:
        return None
    counts = {}
    for v in values:
        counts[v] = counts.get(v, 0) + 1
    best = max(counts.items(), key=lambda kv: kv[1])
    return float(best[0]) if best[1] >= 2 else float(sum(values) / len(values))


def _dominant_delta(dtss):
    """Estimate one frame duration from a list of decode timestamps.

    The MEAN is wrong for variable-frame-rate content: a single long frame
    inflates it, and the last frame's duration then gets over-estimated (we
    saw a false 11ms "discontinuity" on a VFR stream). The MODE - the most
    common delta - recovers the nominal frame duration and is correct for both
    CFR and VFR-with-occasional-long-frames.
    """
    if len(dtss) < 2:
        return None
    deltas = [dtss[i + 1] - dtss[i] for i in range(len(dtss) - 1)]
    deltas = [d for d in deltas if d > 0]
    if not deltas:
        return None
    counts = {}
    for d in deltas:
        counts[d] = counts.get(d, 0) + 1
    best = max(counts.items(), key=lambda kv: kv[1])
    if best[1] < 2:                      # no repeat -> fall back to the mean
        return sum(deltas) / float(len(deltas))
    return float(best[0])


def ts_fragment_timing(url, data, seg, timescale=DEFAULT_TIMESCALE):
    out = []
    for stream_id, entries in seg.timestamps.items():
        dtss = [e[0] for e in entries if e[0] is not None]
        ptss = [e[1] for e in entries if e[1] is not None]
        if not dtss:
            continue
        media_type, _ = ts_media_type(stream_id, seg)
        start_dts = min(dtss)
        start_pts = min(ptss) if ptss else start_dts

        # exact end when we know the per-frame duration
        notes = ""
        frame_duration = 0
        exact = False
        if media_type == "audio" and stream_id in seg.adts:
            frames = seg.adts[stream_id]
            sample_rate = frames[0][2] or 48000
            per_frame = 1024 * timescale / sample_rate
            end_dts = start_dts + len(frames) * per_frame
            frame_duration = per_frame
            exact = True
            notes = "end_dts from %d ADTS frames @%dHz" % (len(frames), sample_rate)
        elif media_type == "audio" and stream_id in seg.ac3:
            # Count AC-3 sync frames, then derive the frame duration from the
            # timestamps themselves: one PES unit carries several frames, so
            # (PES delta) / (frames per PES unit) is the real frame duration.
            # No bitrate or frmsizecod table needed, and it self-calibrates.
            frames_per_unit = seg.ac3_frames_per_unit.get(stream_id) or 1.0
            total_frames = len(seg.ac3[stream_id])
            delta = _dominant_delta(sorted(dtss))
            if delta and frames_per_unit > 0:
                frame_duration = delta / frames_per_unit
                end_dts = start_dts + total_frames * frame_duration
                exact = True
                notes = ("end_dts from %d AC-3 sync frames, %.2f frames per PES "
                         "unit" % (total_frames, frames_per_unit))
            else:
                end_dts = start_dts
                notes = "AC-3 frames seen but no usable timestamps"
        elif media_type == "audio" and stream_id in seg.granules:
            # Opus: timestamps arrive per ~100ms PES unit, but the Ogg granule
            # position counts decoded 48kHz samples exactly.
            first, last = seg.granules[stream_id]
            samples = last - first
            frame_duration = 960 * timescale / 48000.0     # Opus: 20ms
            end_dts = start_dts + samples * timescale / 48000.0
            exact = True
            notes = "end_dts from %d Opus samples (Ogg granule)" % samples
        else:
            # works for video and for audio we have no frame-header parser for
            # (AC-3 rides in private_stream_1 with 1536-sample frames)
            dominant = _dominant_delta(sorted(dtss))
            if dominant is None:
                end_dts = start_dts
                frame_duration = 0
                notes = "single frame in segment"
            else:
                end_dts = max(dtss) + dominant
                frame_duration = dominant
                notes = ("end_dts extrapolated (last dts + dominant delta %.0f) - "
                         "no frame parser for this codec in TS" % dominant)

        # The last frame *presents* for one frame duration beyond its PTS, so
        # the presentation end is the last PTS plus that duration. Using plain
        # max(pts) would report a false discontinuity on any content with
        # B-frame reordering, because the reorder depth varies per segment.
        last_duration = end_dts - max(dtss)
        end_pts = (max(ptss) if ptss else end_dts) + last_duration

        ft = FragmentTiming(
            url=url, index=-1, key="ts:0x%02x" % stream_id, media_type=media_type,
            start_dts=start_dts, start_pts=start_pts, end_dts=end_dts,
            end_pts=end_pts, source="ts", sample_count=len(dtss), notes=notes,
            frame_duration=frame_duration, exact_duration=exact)
        ft.min_pts = min(ptss) if ptss else start_dts
        ft.max_pts = max(ptss) if ptss else end_dts
        ft.samples = _pack_samples(seg.samples.get(stream_id), timescale=None)
        out.append(ft)
    return out


# ---------------------------------------------------------------------------
# fMP4 (HLS EXT-X-MAP + DASH)
# ---------------------------------------------------------------------------
def fmp4_fragment_timing(url, data, track_map=None, index=-1,
                        timescale=DEFAULT_TIMESCALE, key_prefix=""):
    """track_map: {track_id: {'media_type': 'video'|'audio', 'timescale': N}}.

    Each fMP4 track has its OWN timescale (ffmpeg uses 15360 for video and
    48000 for audio), so tfdt/trun values are rescaled to a common timescale
    before anything is compared. Skipping that step makes every A/V comparison
    meaningless - which is exactly the kind of silent test bug that lets a real
    desync through.
    """
    track_map = track_map or {}
    out = []
    sidx = None
    for box in mp4parse.iter_boxes(data):
        if box.type == b"sidx":
            sidx = mp4parse.parse_sidx(data, box)
            break

    for moof in (b for b in mp4parse.iter_boxes(data) if b.type == b"moof"):
        seq = None
        for child in mp4parse.iter_boxes(data, moof.payload_start, moof.payload_end):
            if child.type == b"mfhd" and child.payload_end - child.payload_start >= 8:
                seq = mp4parse.u32(data, child.payload_start + 4)
        for traf in (c for c in mp4parse.iter_boxes(data, moof.payload_start, moof.payload_end)
                     if c.type == b"traf"):
            tfhd = tfdt = None
            truns = []
            for c in mp4parse.iter_boxes(data, traf.payload_start, traf.payload_end):
                if c.type == b"tfhd":
                    tfhd = mp4parse.parse_tfhd(data, c)
                elif c.type == b"tfdt":
                    tfdt = mp4parse.parse_tfdt(data, c)
                elif c.type == b"trun":
                    truns.append(mp4parse.parse_trun(data, c))
            if tfhd is None or not truns:
                continue
            track_id = tfhd["track_id"]
            info = track_map.get(track_id, {})
            media_type = info.get("media_type", "other")
            track_timescale = info.get("timescale") or timescale

            def rescale(v):
                if track_timescale == timescale:
                    return v
                return int(round(v * float(timescale) / track_timescale))

            start_dts = rescale(tfdt["base_media_decode_time"] if tfdt else 0)
            dts = start_dts
            end_pts = start_dts
            start_pts = start_dts
            durations = []
            # A traf may hold SEVERAL trun boxes: nginx-vod splits a track's
            # samples into interleaved runs (14 truns per track for a 4s
            # segment in the reference output), each with its own data_offset.
            # Reading only the first trun under-reports samples and durations.
            sample_count = 0
            first_sample_seen = False
            min_pts_sample = None
            max_pts_sample = None
            packed = []
            base = tfhd.get("base_data_offset", moof.start)
            run_dts = start_dts
            for trun in truns:
                at = base + (trun["data_offset"] or 0)
                for si, s in enumerate(trun["samples"]):
                    size = s.get("size", tfhd.get("default_sample_size") or 0)
                    if "flags" in s:
                        sflags = s["flags"]
                    elif si == 0 and trun["first_sample_flags"] is not None:
                        sflags = trun["first_sample_flags"]
                    else:
                        sflags = tfhd.get("default_sample_flags") or 0
                    sdur = rescale(s.get("duration", tfhd.get("default_sample_duration") or 0))
                    cts = s.get("composition_offset")
                    packed.append((run_dts, run_dts + (rescale(cts) if cts is not None else 0),
                                   size, 0 if sflags & 0x10000 else 1,
                                   hashlib.sha256(data[at:at + size]).hexdigest()[:8]))
                    run_dts += sdur
                    at += size
            for trun in truns:
                for s in trun["samples"]:
                    dur = rescale(s.get("duration",
                                        tfhd.get("default_sample_duration") or 0))
                    cts = s.get("composition_offset")
                    pts = dts + rescale(cts) if cts is not None else dts
                    if not first_sample_seen:
                        start_pts = pts
                        first_sample_seen = True
                    if pts + dur > end_pts:
                        end_pts = pts + dur
                    if min_pts_sample is None or pts < min_pts_sample:
                        min_pts_sample = pts
                    if max_pts_sample is None or pts > max_pts_sample:
                        max_pts_sample = pts
                    durations.append(dur)
                    dts += dur
                    sample_count += 1
            dominant = _dominant_value(durations) or 0
            key = "mp4:%d" % track_id if not key_prefix else "mp4:%s:%d" % (key_prefix, track_id)
            ft = FragmentTiming(
                url=url, index=index,
                # DASH gives every Representation its own track numbering, and
                # every init segment starts at track_ID 1 - so the
                # representation id has to be part of the key, or video and
                # audio collapse into one bogus "stream".
                key=key,
                media_type=media_type, start_dts=start_dts, start_pts=start_pts,
                end_dts=dts, end_pts=end_pts, source="fmp4",
                sample_count=sample_count,
                notes="track_timescale=%d sequence_number=%s truns=%d default-base-is-moof=%s" %
                      (track_timescale, seq, len(truns), tfhd["default_base_is_moof"]),
                frame_duration=dominant, exact_duration=True)
            ft.samples = _pack_samples(packed)
            ft.min_pts = min_pts_sample if min_pts_sample is not None else start_pts
            ft.max_pts = max_pts_sample if max_pts_sample is not None else end_pts
            # per-fragment rebasing shows up as a first sample whose PTS sits
            # below the fragment's own DTS by more than the frame duration
            ft.pts_looks_absolute = start_pts >= start_dts - (dominant or 1)
            out.append(ft)

    if sidx is not None and out:
        # sidx.earliest_presentation_time is the earliest PTS across the segment
        earliest_pts = min(f.start_pts for f in out)
        for f in out:
            if f.start_pts == earliest_pts:
                f.notes += " sidx.earliest_presentation_time=%d sidx.timescale=%d" % (
                    sidx["earliest_presentation_time"], sidx["timescale"])
    return out


# ---------------------------------------------------------------------------
# WebM (DASH init + Cluster fragments)
# ---------------------------------------------------------------------------
def webm_fragment_timing(url, data, track_map=None, index=-1,
                         timescale=DEFAULT_TIMESCALE, key_prefix="",
                         timecode_scale_ns=webmparse.DEFAULT_TIMECODE_SCALE_NS,
                         mime_hint=None, tail_durations=None):
    """track_map: {track_number: {'media_type': 'video'|'audio',
    'timescale': N}} where 'timescale' is the native track timecode unit
    (1000 for millisecond TimecodeScale output). Cluster/Block timecodes are
    rescaled to the common `timescale` before anything is compared - the
    same normalisation the fMP4 path applies, for the same reason.

    tail_durations: optional {track_number: ticks} overriding the last
    sample's duration. The caller derives it from the stream's own
    same-track deltas across all its fragments (a track's frame duration is
    a stream property); without it a lone-frame tail fragment would measure
    a zero duration. Interior samples always use local decode-order diffs.

    Each WebM fragment carries a single track (the reference muxes one
    track per representation, mkv_builder.c: track number fixed to 1), so
    unlike fMP4 there is no cross-track skew inside a fragment. Ends are
    estimated from decode-order deltas (Matroska has no per-frame duration
    field), so exact_duration is False exactly like the TS-video path:
    millisecond timecode quantisation makes a tighter tolerance a
    false-alarm generator, not a stricter check.
    """
    track_map = track_map or {}
    tail_durations = tail_durations or {}
    out = []
    try:
        parsed = webmparse.segment_samples(
            data, timecode_scale_ns=timecode_scale_ns, timescale=timescale)
    except ValueError:
        return out
    # One TimecodeScale quantum in output ticks (90 for ms scale @90kHz).
    quantum = webmparse.rescale_ticks(1, timecode_scale_ns, timescale)
    for track_number, samples in sorted(parsed["tracks"].items()):
        if not samples:
            continue
        info = track_map.get(track_number, {})
        media_type = info.get("media_type")
        if media_type in (None, "other"):
            # Init segment unreadable or track type missing: fall back to
            # the CodecID prefix, then the representation mime type.
            media_type = webmparse.media_type_for_track(
                {"track_type": None, "codec_id": info.get("codec_id")},
                mime_hint)
        tail = tail_durations.get(track_number)
        if tail:
            samples[-1]["duration"] = tail
        durations = [s["duration"] for s in samples]
        dominant = _dominant_value(durations) or 0
        start_dts = samples[0]["dts"]
        start_pts = samples[0]["pts"]
        end_dts = samples[-1]["dts"] + samples[-1]["duration"]
        end_pts = max(s["pts"] + s["duration"] for s in samples)
        min_pts = min(s["pts"] for s in samples)
        max_pts = max(s["pts"] for s in samples)
        key = ("webm:%d" % track_number if not key_prefix
               else "webm:%s:%d" % (key_prefix, track_number))
        ft = FragmentTiming(
            url=url, index=index, key=key,
            media_type=media_type, start_dts=start_dts, start_pts=start_pts,
            end_dts=end_dts, end_pts=end_pts, source="webm",
            sample_count=len(samples),
            notes=("timecode_scale_ns=%d clusters=%d"
                   % (parsed["scale_ns"], parsed["clusters"])),
            frame_duration=dominant, exact_duration=False,
            merge_slack=2 * max(quantum, 1))
        ft.min_pts = min_pts
        ft.max_pts = max_pts
        # First-block timecodes sit at the Cluster timecode for both
        # producers (no per-fragment PTS rebasing in the WebM path), so PTS
        # reads absolute unless a fragment proves otherwise.
        ft.pts_looks_absolute = start_pts >= start_dts - (dominant or 1)
        out.append(ft)
    return out


# ---------------------------------------------------------------------------
# checks
# ---------------------------------------------------------------------------
def _gcd(a, b):
    while b:
        a, b = b, a % b
    return a


def timestamp_granularity(timings):
    """GCD of all decode deltas - the resolution the timestamps are expressed in.

    MPEG-TS timestamps are nominally 90kHz, but muxers legitimately round PTS
    values to milliseconds (ffmpeg does this for VP9), which makes 90-tick
    steps. Asserting a 10-tick threshold on such a stream fails on quantisation,
    not on a real defect, so the in-stream tolerance has to respect the
    granularity the container actually carries.
    """
    deltas = []
    by_key = {}
    for t in timings:
        by_key.setdefault(t.key, []).append(t)
    for key, items in by_key.items():
        items = sorted(items, key=lambda x: x.index)
        for a, b in zip(items, items[1:]):
            d = b.start_dts - a.start_dts
            if d > 0:
                deltas.append(d)
    g = 0
    for d in deltas[:200]:
        g = _gcd(g, d)
    return g or 1


def check_stream_continuity(timings, threshold=DEFAULT_THRESHOLD,
                            timescale=DEFAULT_TIMESCALE, preroll_frames=4):
    """Every stream must flow continuously from one segment to the next.

    Three invariants, deliberately different in the two directions:

      * a GAP (segment N+1 starts after segment N ended) loses media: only
        tolerated up to the timestamp granularity;
      * an OVERLAP (segment N+1 starts before segment N ended) is legitimate
        decode pre-roll - a fragment may repeat the reference frames that the
        next fragment needs to be independently decodable. Allowed up to a few
        frames, flagged beyond that;
      * cross-fragment PTS continuity is only checked when the muxer keeps PTS
        absolute. nginx-vod re-bases composition offsets per fragment, so its
        PTS values are not comparable across fragments (its fragments carry an
        initial-pts-delay offset). Asserting on them would report a "desync"
        that no player sees. Instead we verify the within-fragment invariant
        that must hold either way: max(pts) - min(pts) matches the fragment's
        own decode span.
    """
    errors = []
    granularity = timestamp_granularity(timings)
    effective = max(threshold, granularity)
    by_stream = {}
    for t in timings:
        by_stream.setdefault((t.key, t.source), {})[t.index] = t

    for (key, source), segments in sorted(by_stream.items()):
        if len(segments) < 2:
            continue
        indexes = sorted(segments)
        previous = None
        for idx in indexes:
            cur = segments[idx]
            if previous is not None:
                stream_tol = effective
                if not cur.exact_duration:
                    # Estimated end: only trustworthy to about one frame.
                    stream_tol = max(effective, int(cur.frame_duration or 0))
                preroll = max(int((cur.frame_duration or 0) * preroll_frames),
                              granularity)

                gap = cur.start_dts - previous.end_dts
                if gap > stream_tol:
                    errors.append({
                        "kind": "in-stream DTS gap (missing media)",
                        "stream": key, "segment": cur.index,
                        "gap": gap, "gap_seconds": gap / float(timescale),
                        "threshold": stream_tol,
                        "expected": previous.end_dts, "actual": cur.start_dts,
                        "url": cur.url, "previous_url": previous.url,
                    })
                elif gap < -preroll:
                    errors.append({
                        "kind": "in-stream DTS overlap beyond pre-roll",
                        "stream": key, "segment": cur.index,
                        "gap": gap, "gap_seconds": gap / float(timescale),
                        "threshold": -preroll,
                        "expected": previous.end_dts, "actual": cur.start_dts,
                        "url": cur.url, "previous_url": previous.url,
                    })

                # Within-fragment PTS span must match the decode span, within
                # the reorder depth: with B-frames the PTS of the last decoded
                # frame can sit up to a few frames past the last DTS, so the
                # presentation span legitimately exceeds the decode span.
                pts_span = cur.max_pts - cur.min_pts
                dts_span = cur.end_dts - cur.start_dts
                span_tolerance = max(stream_tol, preroll)
                span_error = abs(pts_span - dts_span)
                # Video only: reorder is what makes the presentation span
                # differ from the decode span. For audio the frame-header
                # count (ADTS / AC-3 / Opus granules) is authoritative and is
                # *more* accurate than the PES timestamps, so comparing them
                # would only report the difference between two valid sources.
                if cur.media_type == "video" and span_error > span_tolerance:
                    errors.append({
                        "kind": "PTS span does not match DTS span in fragment",
                        "stream": key, "segment": cur.index,
                        "pts_span": pts_span, "dts_span": dts_span,
                        "gap": pts_span - dts_span,
                        "gap_seconds": (pts_span - dts_span) / float(timescale),
                        "threshold": span_tolerance,
                        "url": cur.url,
                    })

                # cross-fragment PTS continuity, only when PTS is absolute.
                # The fragment is presented from its EARLIEST pts, which is not
                # its first sample's: in an open GOP the key frame is decoded
                # first but leading pictures are presented before it.
                if cur.exact_duration and cur.pts_looks_absolute and previous.pts_looks_absolute:
                    pts_gap = cur.min_pts - previous.end_pts
                    if pts_gap > stream_tol:
                        errors.append({
                            "kind": "in-stream PTS gap (missing media)",
                            "stream": key, "segment": cur.index,
                            "gap": pts_gap, "gap_seconds": pts_gap / float(timescale),
                            "threshold": stream_tol,
                            "expected": previous.end_pts, "actual": cur.min_pts,
                            "url": cur.url, "previous_url": previous.url,
                        })
            previous = cur
    return errors


def _merge_intervals(timings):
    """Merge a stream's fragment intervals into contiguous coverage spans.

    Intervals whose split is within the stream's merge slack are treated as
    contiguous. The slack is zero for every exact-tiling path (fMP4, TS),
    so their behaviour is unchanged; WebM carries two timestamp quanta
    (see FragmentTiming.merge_slack), because millisecond-quantised
    timecodes cannot tile exactly while a real hole is at least a frame.
    """
    spans = sorted((t.start_dts, t.end_dts) for t in timings if t.end_dts > t.start_dts)
    slack = max([getattr(t, "merge_slack", 0) or 0 for t in timings] + [0])
    merged = []
    for start, end in spans:
        if merged and start <= merged[-1][1] + slack:
            merged[-1][1] = max(merged[-1][1], end)
        else:
            merged.append([start, end])
    return merged


def check_coverage(timings, timescale=DEFAULT_TIMESCALE, tolerance=None):
    """A/V coverage over wall-clock time - the alignment-agnostic A/V check.

    Each stream becomes a set of covered intervals [dts, dts+duration); every
    stream must cover the same stretch of the presentation. This works whether
    or not the streams are cut into the same segments, which matters because
    DASH does NOT require segment alignment (ffmpeg's own DASH output for our
    HEVC corpus file has 2 video segments against 3 audio ones, and comparing
    them per index reports a 4-second "desync" that does not exist).

    It still catches what matters: a lost frame or GOP leaves a hole in one
    stream's coverage, and a wrong pts_delay shifts one stream relative to the
    other.
    """
    if tolerance is None:
        tolerance = 2 * max([t.frame_duration for t in timings if t.frame_duration] or [0])
    by_stream = {}
    for t in timings:
        by_stream.setdefault((t.key, t.source, t.media_type), []).append(t)

    errors = []
    av = {k: v for k, v in by_stream.items() if k[2] in ("video", "audio")}
    if not any(k[2] == "video" for k in av) or not any(k[2] == "audio" for k in av):
        return errors

    merged = {k: _merge_intervals(v) for k, v in av.items()}
    if not all(merged.values()):
        return errors
    start = min(spans[0][0] for spans in merged.values() if spans)
    end = min(spans[-1][1] for spans in merged.values() if spans)

    step = timescale          # walk the timeline one second at a time
    t = start
    while t < end:
        window_end = min(t + step, end)
        uncovered = []
        for key, spans in merged.items():
            if not any(s - tolerance <= t and window_end <= e + tolerance
                       for s, e in spans):
                uncovered.append(key)
        # A window no stream covers is the tail of the presentation, not an
        # error. A window some streams cover and others do not is a real hole.
        if uncovered and len(uncovered) < len(merged):
            covered_by = [k for k in merged if k not in uncovered]
            errors.append({
                "kind": "A/V coverage gap",
                "time_ticks": t,
                "time_seconds": t / float(timescale),
                "gap": tolerance,
                "gap_seconds": tolerance / float(timescale),
                "missing": ", ".join("%s/%s" % (k[0], k[2]) for k in uncovered),
                "covered_by": ", ".join("%s/%s" % (k[0], k[2]) for k in covered_by) or "nothing",
            })
        t += step
    return errors


def check_av_alignment(timings, threshold=DEFAULT_THRESHOLD, timescale=DEFAULT_TIMESCALE,
                      start_tolerance_frames=2, sample_rate=48000):
    def frame_tolerance(streams):
        """Tolerance derived from the streams themselves.

        An AAC frame is 21.3ms but an AC-3 frame is 32ms, so a hardcoded
        assumption produces false alarms on one codec or the other. Use the
        largest observed frame duration instead.
        """
        durations = [s.frame_duration for s in streams if s.frame_duration]
        if durations:
            return max(threshold, int(round(start_tolerance_frames * max(durations))))
        return max(threshold, int(round(timescale * 1024.0 / sample_rate * start_tolerance_frames)))

    """The real A/V check, in two parts.

    Per-segment *starts* are only loosely meaningful: a segmenter cuts video on
    a frame boundary and audio on an audio-frame boundary, so the two starts can
    legitimately differ by up to ~1.5 audio frames (32ms for AAC/48k). That is
    cut-point quantisation, not desync, and asserting on it produces false
    alarms - including against ffmpeg's own output.

    So we assert on the quantity that actually must agree:
      * the *end* of every stream at a given segment index (all streams must
        have covered the same wall-clock time by the end of segment N), and
      * the cumulative span of each stream (total covered duration).
    Both are invariant to where the cut points fall. The per-segment start gap
    is still reported, but only when it exceeds two audio frames, which is
    beyond quantisation and indicates a genuine misalignment.
    """
    errors = []
    by_index = {}
    for t in timings:
        by_index.setdefault((t.index, t.source), []).append(t)

    # Per-index comparison is only meaningful when the streams are cut into the
    # same segments. HLS always is; DASH need not be - ffmpeg's own DASH
    # output for our HEVC corpus file has 2 video segments against 3 audio
    # ones. When they differ, the coverage check carries the load and these
    # checks would only produce false alarms.
    index_sets = {}
    for t in timings:
        if t.media_type in ("video", "audio"):
            index_sets.setdefault((t.source, t.media_type), set()).add(t.index)
    lengths = [len(v) for v in index_sets.values()]
    segment_aligned = len(set(lengths)) <= 1 if lengths else True

    for (idx, source), streams in sorted(by_index.items()):
        media_types = {s.media_type for s in streams}
        if "video" not in media_types or "audio" not in media_types:
            continue

        start_tolerance = frame_tolerance(streams)

        # (a) ends must converge: by the end of segment N every stream has
        #     covered the same amount of wall-clock time
        ends = [(s.end_dts, s) for s in streams]
        lo, hi = min(ends, key=lambda x: x[0]), max(ends, key=lambda x: x[0])
        gap = hi[0] - lo[0]
        end_tolerance = start_tolerance
        if segment_aligned and abs(gap) > end_tolerance:
            errors.append({
                "kind": "A/V segment end misalignment", "segment": idx,
                "gap": gap, "gap_seconds": gap / float(timescale),
                "threshold": end_tolerance,
                "min": lo[0], "min_key": lo[1].key, "min_url": lo[1].url,
                "max": hi[0], "max_key": hi[1].key, "max_url": hi[1].url,
            })

        # (b) per-segment start gap, only beyond cut-point quantisation
        starts = [(s.start_dts, s) for s in streams]
        lo, hi = min(starts, key=lambda x: x[0]), max(starts, key=lambda x: x[0])
        gap = hi[0] - lo[0]
        if segment_aligned and abs(gap) > start_tolerance:
            errors.append({
                "kind": "A/V segment start misalignment", "segment": idx,
                "gap": gap, "gap_seconds": gap / float(timescale),
                "threshold": start_tolerance,
                "min": lo[0], "min_key": lo[1].key, "min_url": lo[1].url,
                "max": hi[0], "max_key": hi[1].key, "max_url": hi[1].url,
            })

    # (c) cumulative span per stream must match at the last segment. Both
    #     streams end on a frame boundary, so they may differ by up to one
    #     audio frame at the tail - that is not desync.
    all_streams = [t for t in timings]
    total_tolerance = frame_tolerance(all_streams)
    spans = {}
    for t in timings:
        key = (t.key, t.source)
        cur = spans.get(key)
        if cur is None or t.end_dts > cur:
            spans[key] = t.end_dts
    by_source = {}
    for (key, source), value in spans.items():
        by_source.setdefault(source, []).append((key, value))
    for source, entries in by_source.items():
        if len(entries) < 2:
            continue
        lo = min(entries, key=lambda x: x[1])
        hi = max(entries, key=lambda x: x[1])
        gap = hi[1] - lo[1]
        if abs(gap) > total_tolerance:
            errors.append({
                "kind": "A/V total duration mismatch", "segment": "last",
                "gap": gap, "gap_seconds": gap / float(timescale),
                "threshold": total_tolerance,
                "min": lo[1], "min_key": lo[0], "max": hi[1], "max_key": hi[0],
            })
    return errors


def check_monotonic_dts(timings):
    """DTS must never go backwards inside a stream."""
    errors = []
    by_stream = {}
    for t in timings:
        by_stream.setdefault(t.key, {})[t.index] = t
    for key, segments in sorted(by_stream.items()):
        indexes = sorted(segments)
        previous = None
        for idx in indexes:
            cur = segments[idx]
            if previous is not None and cur.start_dts < previous.start_dts:
                errors.append({
                    "kind": "non-monotonic DTS", "stream": key, "segment": cur.index,
                    "previous": previous.start_dts, "actual": cur.start_dts, "url": cur.url,
                })
            previous = cur
    return errors


def check_fragment_duration(timings, threshold=DEFAULT_THRESHOLD,
                            timescale=DEFAULT_TIMESCALE, frames=2):
    """The manifest promises a duration per segment; the fragment must honour it.

    Compared against the stream that DEFINES the segment boundary - video when
    the segment has video, otherwise audio. An audio fragment legitimately ends
    on its own frame boundary, which can sit ~4 audio frames (77ms) before the
    video/key-frame boundary that EXTINF describes (ffmpeg's own HLS-fMP4 for our
    HEVC file does exactly this), so comparing audio against EXTINF reports a
    discrepancy that no player sees. Video is where a wrong duration actually
    matters - and where the reference's MKV bug shows up (a 0.99s final frame
    against a 4.00s EXTINF, ~30 frames out).

    The per-stream tolerance is frame-aware for the residual boundary quantisation.
    """
    errors = []
    by_segment = {}
    for t in timings:
        if t.declared_duration is not None:
            by_segment.setdefault((t.source, t.index), []).append(t)

    for (source, idx), group in sorted(by_segment.items()):
        candidates = [t for t in group if t.media_type == "video"]
        if not candidates:
            candidates = [t for t in group if t.media_type == "audio"]
        for t in candidates:
            actual = (t.end_dts - t.start_dts) / float(timescale)
            tolerance = max(threshold / float(timescale),
                            frames * (t.frame_duration or 0) / float(timescale))
            if abs(actual - t.declared_duration) > tolerance:
                errors.append({
                    "kind": "fragment duration disagrees with the manifest",
                    "stream": t.key, "segment": idx, "media_type": t.media_type,
                    "declared_seconds": round(t.declared_duration, 4),
                    "actual_seconds": round(actual, 4),
                    "gap_seconds": round(actual - t.declared_duration, 4),
                    "tolerance_seconds": round(tolerance, 4),
                    "url": t.url,
                })
    return errors


def format_errors(errors, timescale=DEFAULT_TIMESCALE):
    lines = []
    for e in errors:
        head = e.get("kind", "error")
        if "gap" in e:
            head += " size=%s (%.4fs)" % (e["gap"], e.get("gap_seconds", 0.0))
        lines.append(head)
        for k in sorted(e):
            if k in ("kind", "gap", "gap_seconds"):
                continue
            lines.append("\t%s=%s" % (k, e[k]))
        lines.append("")
    return "\n".join(lines)