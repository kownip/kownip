#!/usr/bin/env python3
"""inject.py - fault injection for verifier mutation testing (stdlib only).

Takes a known-good HLS artifact directory (media playlist + segments, e.g.
tests/oracle/ffmpeg/avc_aac.mp4/ts/ or .../fmp4/), copies it to a temp dir,
corrupts the copy with ONE fault, serves it over HTTP on an ephemeral port,
and runs tests/verifier/verify_timing.py against it.

Usage:
    inject.py --artifact <dir> --proto ts|fmp4 --fault <name>
              --result-json <path> [--keep <dir>] [--verifier <path>]

Exit code: 0 unless the harness itself fails (copy/serve/verify infra error).
The PASS/FAIL verdict is computed by run.sh from --result-json, which holds:
  {fault, proto, artifact, expected, accept_any, observed, verifier_exit, log}

Faults (each targets one verifier check; expected "kind" strings are the
exact strings from tests/verifier/analysis.py and verify_timing.py):

  TS (+ fmp4 where noted):
    gap          shift seg002 timestamps +1s -> "in-stream DTS gap (missing media)"
    overlap      shift seg002 timestamps back 10 frames
                 -> "in-stream DTS overlap beyond pre-roll"
    overlap1     shift seg002 back exactly 1 frame -> verifier must stay CLEAN
                 (pre-roll is legitimate; negative control)
    nonmonotonic shift seg001 timestamps back past seg000's start
                 -> "non-monotonic DTS" (plus the overlap check)
    missing      delete seg001 -> "advertised segment is not served"
    avshift      shift only the AUDIO stream of seg001 +1s
                 -> "A/V coverage gap" and/or "A/V segment end misalignment"
    ccerror      (TS only) corrupt one continuity-counter nibble
                 -> "TS continuity counter error"
    nopat        (TS only) zero the payload of every PAT packet
                 -> "no PAT in TS segment"
    fragdur      (fMP4 only) set last video sample duration of seg002 to
                 ~0.99s (the reference MKV bug shape: 89100 ticks @90kHz)
                 -> "fragment duration disagrees with the manifest"
    ptsspan      (fMP4 only) add +2s to the last video sample's composition
                 offset in seg001 so max(pts)-min(pts) no longer matches the
                 decode span -> "PTS span does not match DTS span in fragment"
    none         no mutation (control: verifier must exit 0)
"""

import argparse
import functools
import http.server
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import threading

HERE = os.path.dirname(os.path.abspath(__file__))
DEFAULT_VERIFIER = os.path.normpath(os.path.join(HERE, "..", "verifier",
                                                 "verify_timing.py"))

TS_PACKET = 188
TS_SYNC = 0x47
PTS_MOD = 1 << 33

# Every error "kind" the verifier can emit (exact strings from
# tests/verifier/analysis.py and verify_timing.py). Observed kinds are found
# by scanning the verifier's stdout for these strings.
KNOWN_KINDS = [
    "in-stream DTS gap (missing media)",
    "in-stream DTS overlap beyond pre-roll",
    "PTS span does not match DTS span in fragment",
    "in-stream PTS gap (missing media)",
    "A/V coverage gap",
    "A/V segment end misalignment",
    "A/V segment start misalignment",
    "A/V total duration mismatch",
    "non-monotonic DTS",
    "fragment duration disagrees with the manifest",
    "advertised segment is not served",
    "no PAT in TS segment",
    "no PMT in TS segment",
    "TS continuity counter error",
]
# fault -> (list of expected kinds, accept_any). accept_any=True means any ONE
# of the listed kinds is sufficient (documented in README).
# The webm faults reuse the exact same kind strings: the WebM path feeds the
# same checks as ts/fMP4, and the catalogue proves it per check class. There
# is deliberately no webm ptsspan: with a single clock (pts == dts for every
# sample - the DASH-WebM codec set carries no composition offsets) the PTS
# span and the DTS span are algebraically identical, so that check is vacuous
# on WebM and no isolated injection exists for it.
EXPECTATIONS = {
    "gap": (["in-stream DTS gap (missing media)"], False),
    "overlap": (["in-stream DTS overlap beyond pre-roll"], False),
    "overlap1": ([], False),  # negative control: expect NO errors at all
    "nonmonotonic": (["non-monotonic DTS"], False),
    "missing": (["advertised segment is not served"], False),
    "avshift": (["A/V coverage gap", "A/V segment end misalignment"], True),
    "ccerror": (["TS continuity counter error"], False),
    "nopat": (["no PAT in TS segment"], False),
    "fragdur": (["fragment duration disagrees with the manifest"], False),
    "ptsspan": (["PTS span does not match DTS span in fragment"], False),
    "none": ([], False),  # control: expect NO errors at all
}


# WebM faults apply to the DASH artifact (manifest.mpd + init + chunks under
# tests/oracle/ffmpeg/vp9_opus.mp4/dash). Surgery is one in-place integer
# rewrite per fault (same encoded length, so no size field moves):
#   gap          last video chunk Cluster timecode +1000ms
#                -> "in-stream DTS gap (missing media)"
#   overlap1     last video chunk Cluster timecode back exactly 1 video frame
#                (33ms) -> verifier must stay CLEAN
#   nonmonotonic swap Cluster timecodes of the last two video chunks
#                -> "non-monotonic DTS" (plus gap/overlap cascades)
#   missing      delete the last video chunk
#                -> "advertised segment is not served"
#   avshift      middle audio chunk Cluster timecode +1000ms
#                -> "A/V coverage gap" and/or "A/V segment end misalignment"
#   fragdur      last block timecode of the last video chunk +990ms (the
#                reference MKV bug shape, ~1s on the tail frame)
#                -> "fragment duration disagrees with the manifest"
#   none         no mutation (control: verifier must exit 0)
WEBM_EXPECTATIONS = {
    "gap": (["in-stream DTS gap (missing media)"], False),
    "overlap1": ([], False),  # negative control: expect NO errors at all
    "nonmonotonic": (["non-monotonic DTS"], False),
    "missing": (["advertised segment is not served"], False),
    "avshift": (["A/V coverage gap", "A/V segment end misalignment"], True),
    "fragdur": (["fragment duration disagrees with the manifest"], False),
    "none": ([], False),  # control: expect NO errors at all
}


# --------------------------------------------------------------------------
# MPEG-TS byte surgery
# --------------------------------------------------------------------------

def ts_packets(data):
    if len(data) % TS_PACKET:
        raise ValueError("not a whole number of TS packets: %d bytes"
                         % len(data))
    out = []
    for i in range(len(data) // TS_PACKET):
        off = i * TS_PACKET
        if data[off] != TS_SYNC:
            raise ValueError("missing sync byte at packet %d" % i)
        b1, b2, b3 = data[off + 1], data[off + 2], data[off + 3]
        pid = ((b1 & 0x1F) << 8) | b2
        pusi = bool(b1 & 0x40)
        afc = (b3 >> 4) & 0x3
        cc = b3 & 0x0F
        p = off + 4
        if afc & 0x2:
            af_len = data[p]
            p += 1 + af_len
        pay_off = p
        pay_len = off + TS_PACKET - p if (afc & 0x1) else 0
        out.append({"index": i, "off": off, "pid": pid, "pusi": pusi,
                    "afc": afc, "cc": cc, "pay_off": pay_off,
                    "pay_len": pay_len})
    return out


def encode_ts_clock(value, prefix):
    """Encode a 33-bit PTS/DTS value into 5 bytes with the given 4-bit prefix
    (0x2 = PTS-only, 0x3 = PTS of a PTS+DTS pair, 0x1 = DTS)."""
    value %= PTS_MOD
    return bytes([(prefix << 4) | (((value >> 30) & 0x07) << 1) | 0x01,
                  (value >> 22) & 0xFF,
                  (((value >> 15) & 0x7F) << 1) | 0x01,
                  (value >> 7) & 0xFF,
                  ((value & 0x7F) << 1) | 0x01])


def decode_ts_clock(payload, rel):
    b0, b1, b2, b3, b4 = payload[rel:rel + 5]
    return (((b0 >> 1) & 0x07) << 30 | (b1 << 22)
            | (((b2 >> 1) & 0x7F) << 15) | (b3 << 7) | ((b4 >> 1) & 0x7F))


def pes_clock_offsets(payload):
    """Locate PTS/DTS fields inside one PUSI payload. Returns a list of
    (offset_within_payload, is_dts) for the 5-byte clock fields."""
    if len(payload) < 14 or payload[0:3] != b"\x00\x00\x01":
        return []
    if payload[3] in (0xBC, 0xBE, 0xBF, 0xF0, 0xF1, 0xFF, 0xF2, 0xF8):
        return []
    if len(payload) < 9:
        return []
    flags2 = payload[7]
    out = []
    if flags2 & 0x80 and not (flags2 & 0x40):
        out.append((9, False))            # PTS only
    elif flags2 & 0xC0 == 0xC0:
        out.append((9, False))            # PTS of pair
        out.append((14, True))            # DTS of pair
    return out


def shift_ts_timestamps(data, delta, stream_ids=None):
    """Add `delta` 90kHz ticks (mod 2^33) to every PES PTS/DTS in the segment.
    stream_ids=None shifts all PES; otherwise only those stream ids."""
    buf = bytearray(data)
    for pkt in ts_packets(buf):
        if not pkt["pusi"] or pkt["pay_len"] <= 0:
            continue
        payload = bytes(buf[pkt["pay_off"]:pkt["pay_off"] + pkt["pay_len"]])
        if payload[0:3] != b"\x00\x00\x01":
            continue
        if stream_ids is not None and payload[3] not in stream_ids:
            continue
        clocks = pes_clock_offsets(payload)
        for rel, is_dts in clocks:
            cur = decode_ts_clock(payload, rel)
            prefix = 0x1 if is_dts else (0x3 if len(clocks) > 1 else 0x2)
            new = encode_ts_clock(cur + delta, prefix)
            a = pkt["pay_off"] + rel
            buf[a:a + 5] = new
    return bytes(buf)


def ts_pes_dts_list(data, stream_id):
    """All DTS values of one PES stream id, in packet order."""
    out = []
    for pkt in ts_packets(data):
        if not pkt["pusi"] or pkt["pay_len"] <= 0:
            continue
        payload = data[pkt["pay_off"]:pkt["pay_off"] + pkt["pay_len"]]
        if payload[0:3] != b"\x00\x00\x01" or payload[3] != stream_id:
            continue
        for rel, is_dts in pes_clock_offsets(payload):
            if is_dts:
                out.append(decode_ts_clock(payload, rel))
    return out


def dominant_delta(values):
    if len(values) < 2:
        return 3000
    deltas = [b - a for a, b in zip(values, values[1:]) if b - a > 0]
    if not deltas:
        return 3000
    counts = {}
    for d in deltas:
        counts[d] = counts.get(d, 0) + 1
    best, n = max(counts.items(), key=lambda kv: kv[1])
    if n < 2:
        return sum(deltas) / float(len(deltas))
    return float(best)


AUDIO_STREAM_IDS = set(list(range(0xC0, 0xE0)) + [0xBD])


def inject_ts(path, fault):
    data = open(path, "rb").read()
    if fault in ("gap", "overlap", "overlap1"):
        key = os.path.basename(path)
        # applied to seg002 by the driver; shift magnitude from video framing
        vids = ts_pes_dts_list(data, 0xE0)
        frame = dominant_delta(vids)
        delta = {"gap": 90000, "overlap": -10 * int(round(frame)),
                 "overlap1": -int(round(frame))}[fault]
        return shift_ts_timestamps(data, delta)
    if fault == "nonmonotonic":
        # applied to seg001 by the driver; move it before seg000's start.
        # The driver passes prev_start via sidecar; default: shift back 8s.
        delta = getattr(inject_ts, "nonmono_delta", -8 * 90000)
        return shift_ts_timestamps(data, delta)
    if fault == "avshift":
        return shift_ts_timestamps(data, 90000, AUDIO_STREAM_IDS)
    if fault == "ccerror":
        buf = bytearray(data)
        pkts = ts_packets(buf)
        by_pid = {}
        for p in pkts:
            if p["pay_len"] > 0 and (p["afc"] & 0x1):
                by_pid.setdefault(p["pid"], []).append(p)
        target = None
        for pid, lst in by_pid.items():
            if len(lst) >= 3 and pid != 0x1FFF:
                target = lst[1]
                break
        if target is None:
            raise RuntimeError("no PID with >= 3 payload packets for ccerror")
        off = target["off"] + 3
        buf[off] = (buf[off] & 0xF0) | ((target["cc"] + 7) & 0x0F)
        return bytes(buf)
    if fault == "nopat":
        buf = bytearray(data)
        n = 0
        for p in ts_packets(buf):
            if p["pid"] == 0x0000 and p["pay_len"] > 0:
                for i in range(p["pay_off"], p["pay_off"] + p["pay_len"]):
                    buf[i] = 0x00
                n += 1
        if not n:
            raise RuntimeError("no PAT packets found for nopat")
        return bytes(buf)
    raise ValueError("unknown TS fault %r" % fault)


# --------------------------------------------------------------------------
# fMP4 byte surgery (minimal box walker; independent of verifier/mp4parse)
# --------------------------------------------------------------------------

def u32(b, off):
    return struct.unpack_from(">L", b, off)[0]


def u64(b, off):
    return struct.unpack_from(">Q", b, off)[0]


def iter_boxes(buf, start=0, end=None):
    if end is None:
        end = len(buf)
    pos = start
    while pos + 8 <= end:
        size = u32(buf, pos)
        typ = bytes(buf[pos + 4:pos + 8])
        hdr = 8
        if size == 1:
            size = u64(buf, pos + 8)
            hdr = 16
        elif size == 0:
            size = end - pos
        if size < hdr or pos + size > end + 1:
            return
        yield (typ, pos, size, hdr)
        pos += size


def box_children(buf, pos, size, hdr):
    return list(iter_boxes(buf, pos + hdr, pos + size))


def find_trafs(buf):
    """Yield (moof_pos, moof_size, traf_pos, traf_size, track_id,
    tfdt_value_off, tfdt_size, tfdt_version, trun_info_list)."""
    for typ, mpos, msize, mhdr in iter_boxes(buf):
        if typ != b"moof":
            continue
        for ttyp, tpos, tsize, thdr in iter_boxes(buf, mpos + mhdr,
                                                 mpos + msize):
            if ttyp != b"traf":
                continue
            track_id = None
            tfdt_off = tfdt_sz = None
            tfdt_ver = 0
            truns = []
            for ctyp, cpos, csize, chdr in iter_boxes(
                    buf, tpos + thdr, tpos + tsize):
                pay = cpos + chdr
                if ctyp == b"tfhd":
                    track_id = u32(buf, pay + 4)
                elif ctyp == b"tfdt":
                    tfdt_ver = buf[pay]
                    if tfdt_ver == 1:
                        tfdt_off, tfdt_sz = pay + 4, 8
                    else:
                        tfdt_off, tfdt_sz = pay + 4, 4
                elif ctyp == b"trun":
                    truns.append((cpos, csize, chdr))
            yield {"moof": (mpos, msize, mhdr), "traf": (tpos, tsize, thdr),
                   "track_id": track_id, "tfdt": (tfdt_off, tfdt_sz, tfdt_ver),
                   "truns": truns,
                   "tfhd": parse_tfhd_defaults(buf, tpos, tsize, thdr)}


def parse_tfhd_defaults(buf, traf_pos, traf_size, traf_hdr):
    """Minimal tfhd parse: track_id + default_sample_duration (ISO 14496-12
    8.8.7: track_ID first, then base_data_offset / sdi / default-duration /
    default-size / default-flags). trun flag bits below follow the same
    spec section 8.8.8: 0x100 duration, 0x200 size, 0x400 flags, 0x800 cts."""
    for ctyp, cpos, csize, chdr in iter_boxes(buf, traf_pos + traf_hdr,
                                             traf_pos + traf_size):
        if ctyp != b"tfhd":
            continue
        pay = cpos + chdr
        flags = int.from_bytes(bytes(buf[pay + 1:pay + 4]), "big")
        out = {"track_id": u32(buf, pay + 4),
               "default_sample_duration": None}
        q = pay + 8
        if flags & 0x1:
            q += 8
        if flags & 0x2:
            q += 4
        if flags & 0x8:
            out["default_sample_duration"] = u32(buf, q)
            q += 4
        return out
    return {"track_id": None, "default_sample_duration": None}


def parse_trun_layout(buf, cpos, csize, chdr):
    """Sample-entry layout in SPEC order (duration, size, flags, cts).
    ISO/IEC 14496-12 8.8.8: 0x100 duration, 0x200 size, 0x400 flags,
    0x800 composition-offset. (An earlier revision of this tool had 0x100
    and 0x200 swapped, which made it read byte-sizes as durations.)"""
    pay = cpos + chdr
    flags = int.from_bytes(bytes(buf[pay + 1:pay + 4]), "big")
    n = u32(buf, pay + 4)
    q = pay + 8
    if flags & 0x1:
        data_off_pos = q
        q += 4
    else:
        data_off_pos = None
    if flags & 0x4:
        q += 4
    entry = []
    if flags & 0x100:
        entry.append(("duration", 4))
    if flags & 0x200:
        entry.append(("size", 4))
    if flags & 0x400:
        entry.append(("flags", 4))
    if flags & 0x800:
        entry.append(("cts", 4))
    esize = sum(s for _, s in entry)
    return {"flags": flags, "n": n, "entries_start": q, "entry": entry,
            "esize": esize, "data_off_pos": data_off_pos,
            "version": buf[pay]}


def init_timescales(init_path):
    """track_id -> timescale from the init segment."""
    buf = open(init_path, "rb").read()
    out = {}
    for typ, mpos, msize, mhdr in iter_boxes(buf):
        if typ != b"moov":
            continue
        for ttyp, tpos, tsize, thdr in iter_boxes(buf, mpos + mhdr,
                                                 mpos + msize):
            if ttyp != b"trak":
                continue
            tid, ts = None, None
            for ctyp, cpos, csize, chdr in iter_boxes(
                    buf, tpos + thdr, tpos + tsize):
                pay = cpos + chdr
                if ctyp == b"tkhd":
                    ver = buf[pay]
                    tid = u32(buf, pay + (20 if ver == 1 else 12))
                elif ctyp == b"mdia":
                    for mtyp, mmpos, mmsize, mmhdr in iter_boxes(
                            buf, pay, cpos + csize):
                        if mtyp == b"mdhd":
                            ver = buf[mmpos + mmhdr]
                            base = mmpos + mmhdr + 4
                            if ver == 1:
                                ts = u32(buf, base + 16)
                            else:
                                ts = u32(buf, base + 8)
            if tid is not None and ts:
                out[tid] = ts
    return out


def set_tfdt(buf, traf, new_value):
    off, sz, ver = traf["tfdt"]
    if off is None:
        raise RuntimeError("traf has no tfdt (track %s)" % traf["track_id"])
    if sz == 8:
        struct.pack_into(">Q", buf, off, new_value)
    else:
        struct.pack_into(">L", buf, off, new_value & 0xFFFFFFFF)


def get_tfdt(buf, traf):
    off, sz, ver = traf["tfdt"]
    if off is None:
        raise RuntimeError("traf has no tfdt (track %s)" % traf["track_id"])
    return u64(buf, off) if sz == 8 else u32(buf, off)


def trun_sample_durations(buf, traf, trun):
    """Per-sample durations: explicit trun values, else the tfhd default
    repeated (ffmpeg's fMP4 puts durations only in tfhd for most tracks)."""
    cpos, csize, chdr = trun
    lay = parse_trun_layout(buf, cpos, csize, chdr)
    has = [name for name, _ in lay["entry"]]
    if "duration" in has:
        off = [i for i, (nm, _) in enumerate(lay["entry"])
               if nm == "duration"][0]
        stride = lay["esize"]
        pre = sum(s for nm, s in lay["entry"][:off])
        return lay, [u32(buf, lay["entries_start"] + i * stride + pre)
                     for i in range(lay["n"])]
    default = (traf.get("tfhd") or {}).get("default_sample_duration")
    if default:
        return lay, [default] * lay["n"]
    return lay, []


def inject_fmp4(path, fault, init_path):
    data = bytearray(open(path, "rb").read())
    trafs = list(find_trafs(data))
    if not trafs:
        raise RuntimeError("no moof/traf in %s" % path)
    scales = init_timescales(init_path) if init_path else {}
    by_track = {t["track_id"]: t for t in trafs}

    if fault in ("gap", "overlap", "overlap1"):
        # applied to the last segment by the driver
        def first_dur(tid):
            traf = by_track[tid]
            _, dd = trun_sample_durations(data, traf, traf["truns"][0])
            if dd:
                return dd[0]
            return scales.get(tid, 90000) // 30  # ~1 frame fallback
        if fault == "gap":
            shifts = {tid: scales.get(tid, 90000) for tid in by_track}
        elif fault == "overlap":
            shifts = {tid: -10 * first_dur(tid) for tid in by_track}
        else:  # overlap1: exactly one frame back per track
            shifts = {tid: -first_dur(tid) for tid in by_track}
        for tid, traf in by_track.items():
            new_tfdt = int(get_tfdt(data, traf) + shifts[tid])
            if new_tfdt < 0:
                raise RuntimeError("shift underflows tfdt (track %s)" % tid)
            set_tfdt(data, traf, new_tfdt)
        return bytes(data)

    if fault == "nonmonotonic":
        # swapped with the sibling segment by the driver (needs two files);
        # placeholder never used directly.
        raise RuntimeError("nonmonotonic for fmp4 is handled at driver level")

    if fault == "avshift":
        audio_tids = [tid for tid in by_track if tid != 1]
        if not audio_tids:
            raise RuntimeError("no audio track found")
        for tid in audio_tids:
            set_tfdt(data, by_track[tid],
                     get_tfdt(data, by_track[tid]) + scales.get(tid, 48000))
        return bytes(data)

    if fault == "fragdur":
        # The reference MKV bug shape: the final sample of the last fragment
        # carries ~0.99s (89100 ticks @90kHz) instead of one frame. The video
        # trun here carries no per-sample durations (they live in the tfhd
        # default), so the trun is REBUILT with an explicit duration per
        # sample: default everywhere, 0.99s on the last sample.
        traf = by_track.get(1, trafs[0])
        ts = scales.get(traf["track_id"], 15360)
        lay, durs = trun_sample_durations(data, traf, traf["truns"][-1])
        if not durs:
            raise RuntimeError("no durations (trun or tfhd) for fragdur")
        new_durs = list(durs[:-1]) + [int(round(0.99 * ts))]
        return rebuild_trun(bytes(data), traf, traf["truns"][-1],
                            new_durations=new_durs)

    if fault == "ptsspan":
        # Add per-sample composition offsets (0x800) with the LAST video
        # sample pushed +2s, so max(pts)-min(pts) no longer matches the
        # decode span. Durations are untouched, so only the PTS-span check
        # can fire on this fragment.
        traf = by_track.get(1, trafs[0])
        ts = scales.get(traf["track_id"], 15360)
        return rebuild_trun(bytes(data), traf, traf["truns"][0],
                            cts_last_bump=2 * ts)

    raise ValueError("unknown fMP4 fault %r" % fault)


def rebuild_trun(data, traf, trun, new_durations=None, cts_last_bump=None):
    """Rebuild one trun box, optionally adding an explicit per-sample
    duration array (sets 0x100) and/or per-sample composition offsets
    (sets 0x800, all zero except the last sample += cts_last_bump).
    Fixes trun/traf/moof sizes and the data_offset of every trun at or
    after the edit point (mdat shifts by the growth)."""
    buf = bytearray(data)
    cpos, csize, chdr = trun
    lay = parse_trun_layout(buf, cpos, csize, chdr)
    pay = cpos + chdr
    n = lay["n"]
    old_present = [nm for nm, _ in lay["entry"]]
    # unpack old samples
    samples = []
    for i in range(n):
        s = {}
        q = lay["entries_start"] + i * lay["esize"]
        for nm, sz in lay["entry"]:
            s[nm] = u32(buf, q)
            q += sz
        samples.append(s)
    if new_durations is not None:
        if len(new_durations) != n:
            raise RuntimeError("duration array length mismatch")
        for s, d in zip(samples, new_durations):
            s["duration"] = d
    new_entry = [nm for nm in ("duration", "size", "flags", "cts")
                 if (nm in old_present
                     or (nm == "duration" and new_durations is not None)
                     or (nm == "cts" and cts_last_bump is not None))]
    new_flags = lay["flags"]
    if "duration" in new_entry:
        new_flags |= 0x100
    if "cts" in new_entry:
        new_flags |= 0x800
    new_esize = 4 * len(new_entry)
    growth = n * (new_esize - lay["esize"])
    head = (bytes([buf[pay]]) + new_flags.to_bytes(3, "big")
            + bytes(buf[pay + 4:lay["entries_start"]]))
    body = bytearray()
    for i, s in enumerate(samples):
        for nm in new_entry:
            if nm == "cts":
                cts = cts_last_bump if i == n - 1 else 0
                # trun version 1 uses s32 cts; version 0 uses u32
                body += struct.pack(">l" if lay["version"] == 1 else ">L",
                                    cts)
            else:
                body += struct.pack(">L", s.get(nm, 0))
    new_trun = struct.pack(">L", 8 + len(head) + len(body)) + b"trun" \
        + head + body
    assert len(new_trun) - csize == growth, (len(new_trun), csize, growth)
    buf[cpos:cpos + csize] = new_trun
    mpos, msize, mhdr = traf["moof"]
    tpos, tsize, thdr = traf["traf"]
    struct.pack_into(">L", buf, cpos, len(new_trun))
    struct.pack_into(">L", buf, tpos, tsize + growth)
    struct.pack_into(">L", buf, mpos, msize + growth)
    # data_offsets of truns at/after the edit point shift by growth
    for t2 in find_trafs(buf):
        for (cc2, _, ch2) in t2["truns"]:
            lay2 = parse_trun_layout(buf, cc2, u32(buf, cc2), ch2)
            if lay2["data_off_pos"] is not None and cc2 >= cpos:
                cur = struct.unpack_from(">l", buf, lay2["data_off_pos"])[0]
                struct.pack_into(">l", buf, lay2["data_off_pos"],
                                 cur + growth)
    return bytes(buf)


# --------------------------------------------------------------------------
# WebM byte surgery (minimal EBML walker; independent of verifier/webmparse,
# for the same reason the fMP4 surgery above does not import mp4parse: a bug
# shared between the injector and the verifier would hide itself)
# --------------------------------------------------------------------------

def webm_vint(buf, pos, keep_marker):
    """(value, length) of a VInt ID (keep_marker=True) or size at pos."""
    first = buf[pos]
    length = 1
    mask = 0x80
    while not (first & mask):
        length += 1
        mask >>= 1
        if length > 8:
            raise ValueError("bad VInt at %d" % pos)
    value = first if keep_marker else first & (0xFF >> length)
    for i in range(1, length):
        value = (value << 8) | buf[pos + i]
    return value, length


def webm_children(buf, start, end):
    """(id, payload_off, payload_size) for each child in [start, end)."""
    out = []
    pos = start
    while pos < end:
        id_, id_len = webm_vint(buf, pos, True)
        size, size_len = webm_vint(buf, pos + id_len, False)
        pay = pos + id_len + size_len
        if size is None or pay + size > end:
            raise ValueError("truncated element 0x%X at %d" % (id_, pos))
        out.append((id_, pay, size))
        pos = pay + size
    return out


def webm_cluster_tc(buf):
    """(value, value_off, value_len) of the first Cluster's Timecode."""
    if bytes(buf[:4]) != b"\x1f\x43\xb6\x75":
        raise ValueError("chunk does not start with a Cluster")
    _, size_len = webm_vint(buf, 4, False)
    for id_, pay, size in webm_children(buf, 4 + size_len, len(buf)):
        if id_ == 0xE7:  # Timecode
            value = int.from_bytes(bytes(buf[pay:pay + size]), "big")
            return value, pay, size
    raise ValueError("Cluster has no Timecode")


def webm_block_tc_offsets(buf):
    """File offsets of every SimpleBlock int16 timecode in the first
    Cluster, in file order. Layout: track VInt | int16 tc | uint8 flags."""
    if bytes(buf[:4]) != b"\x1f\x43\xb6\x75":
        raise ValueError("chunk does not start with a Cluster")
    _, size_len = webm_vint(buf, 4, False)
    offs = []
    for id_, pay, size in webm_children(buf, 4 + size_len, len(buf)):
        if id_ == 0xA3:  # SimpleBlock
            _, n = webm_vint(buf, pay, False)  # track number
            offs.append(pay + n)  # int16 timecode (always 2 bytes)
    if not offs:
        raise ValueError("Cluster has no SimpleBlocks")
    return offs


def webm_encode_uint(value):
    out = bytearray()
    while value:
        out.insert(0, value & 0xFF)
        value >>= 8
    return bytes(out) or b"\x00"


def webm_set_cluster_tc(buf, new_value):
    old, off, size = webm_cluster_tc(buf)
    enc = webm_encode_uint(new_value)
    if len(enc) != size:
        raise RuntimeError("timecode %d needs %d bytes, have %d" %
                           (new_value, len(enc), size))
    buf[off:off + size] = enc
    return old


def inject_webm(path, fault):
    data = bytearray(open(path, "rb").read())
    if fault == "gap":
        old, _, _ = webm_cluster_tc(data)
        webm_set_cluster_tc(data, old + 1000)
        return bytes(data)
    if fault == "overlap1":
        old, _, _ = webm_cluster_tc(data)
        new = old - 33  # exactly one video frame back (33ms dominant)
        if new < 0:
            raise RuntimeError("shift underflows the Cluster timecode")
        webm_set_cluster_tc(data, new)
        return bytes(data)
    if fault == "avshift":
        old, _, _ = webm_cluster_tc(data)
        webm_set_cluster_tc(data, old + 1000)
        return bytes(data)
    if fault == "fragdur":
        # The reference MKV bug shape: the tail frame carries ~1s instead of
        # one frame. The block timecode is a fixed int16, so the rewrite is
        # always in place.
        offs = webm_block_tc_offsets(data)
        cur = struct.unpack_from(">h", data, offs[-1])[0]
        struct.pack_into(">h", data, offs[-1], cur + 990)
        return bytes(data)
    if fault == "nonmonotonic":
        # swapped with the sibling chunk by the driver (needs two files);
        # placeholder never used directly.
        raise RuntimeError("nonmonotonic for webm is handled at driver level")
    raise ValueError("unknown WebM fault %r" % fault)


# --------------------------------------------------------------------------
# driver
# --------------------------------------------------------------------------

def fault_target(artifact_dir, fault, proto="ts"):
    """Which segment file a fault applies to (or None for playlist-level)."""
    files = sorted(os.listdir(artifact_dir))
    if proto == "webm":
        vids = [f for f in files if f.startswith("chunk-0-")]
        auds = [f for f in files if f.startswith("chunk-1-")]
        if fault == "missing":
            return vids[-1]
        if fault in ("gap", "overlap1", "fragdur", "nonmonotonic"):
            return vids[-1]
        if fault == "avshift":
            return auds[len(auds) // 2]
        return None
    if fault == "missing":
        segs = [f for f in files if f.startswith("seg")]
        return segs[1] if len(segs) > 1 else segs[0]
    if fault in ("gap", "overlap", "overlap1"):
        segs = [f for f in files if f.startswith("seg")]
        return segs[-1]
    if fault in ("nonmonotonic", "avshift", "ccerror", "nopat", "ptsspan"):
        segs = [f for f in files if f.startswith("seg")]
        return segs[len(segs) // 2]
    if fault == "fragdur":
        segs = [f for f in files if f.startswith("seg")]
        return segs[-1]
    return None


def apply_fault(workdir, proto, fault):
    target = fault_target(workdir, fault, proto)
    if fault == "none":
        return "no mutation (control)"
    if fault == "missing":
        os.remove(os.path.join(workdir, target))
        return "deleted %s" % target
    if proto == "webm":
        if fault == "nonmonotonic":
            files = sorted(f for f in os.listdir(workdir)
                           if f.startswith("chunk-0-"))
            prev = files[max(0, files.index(target) - 1)]
            pa, pb = (os.path.join(workdir, prev), os.path.join(workdir, target))
            da, db = bytearray(open(pa, "rb").read()), bytearray(
                open(pb, "rb").read())
            va, _, _ = webm_cluster_tc(da)
            vb, _, _ = webm_cluster_tc(db)
            webm_set_cluster_tc(da, vb)
            webm_set_cluster_tc(db, va)
            open(pa, "wb").write(da)
            open(pb, "wb").write(db)
            return "swapped Cluster timecode of %s <-> %s" % (prev, target)
        path = os.path.join(workdir, target)
        # NOTE: read the mutation BEFORE opening for write ("wb" truncates;
        # evaluating open() first would make inject_* read an empty file).
        mutated = inject_webm(path, fault)
        with open(path, "wb") as f:
            f.write(mutated)
        return "mutated %s (%s)" % (target, fault)
    if proto == "ts":
        path = os.path.join(workdir, target)
        if fault == "nonmonotonic":
            # move this segment before its predecessor's start: parse both
            files = sorted(f for f in os.listdir(workdir)
                           if f.startswith("seg"))
            prev = files[max(0, files.index(target) - 1)]
            a = ts_pes_dts_list(open(os.path.join(workdir, prev), "rb").read(),
                                0xE0)
            b = ts_pes_dts_list(open(path, "rb").read(), 0xE0)
            if a and b:
                inject_ts.nonmono_delta = (min(a) - 30000) - min(b)
        # NOTE: read the mutation BEFORE opening for write ("wb" truncates;
        # evaluating open() first would make inject_* read an empty file).
        mutated = inject_ts(path, fault)
        with open(path, "wb") as f:
            f.write(mutated)
        return "mutated %s (%s)" % (target, fault)
    # fmp4
    if fault == "nonmonotonic":
        files = sorted(f for f in os.listdir(workdir) if f.startswith("seg"))
        prev = files[max(0, files.index(target) - 1)]
        pa, pb = (os.path.join(workdir, prev), os.path.join(workdir, target))
        da, db = bytearray(open(pa, "rb").read()), bytearray(
            open(pb, "rb").read())
        ta = {t["track_id"]: t for t in find_trafs(da)}
        tb = {t["track_id"]: t for t in find_trafs(db)}
        for tid in ta:
            if tid in tb:
                va, vb = get_tfdt(da, ta[tid]), get_tfdt(db, tb[tid])
                set_tfdt(da, ta[tid], vb)
                set_tfdt(db, tb[tid], va)
        open(pa, "wb").write(da)
        open(pb, "wb").write(db)
        return "swapped tfdt of %s <-> %s" % (prev, target)
    init = None
    for f in os.listdir(workdir):
        if f.startswith("init"):
            init = os.path.join(workdir, f)
    path = os.path.join(workdir, target)
    mutated = inject_fmp4(path, fault, init)
    with open(path, "wb") as f:
        f.write(mutated)
    return "mutated %s (%s)" % (target, fault)


class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *a):
        pass


def main():
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--artifact", required=True,
                    help="dir with index.m3u8 + segments (+ init.mp4), "
                         "or a DASH dir (manifest.mpd + init + chunks) "
                         "for --proto webm")
    ap.add_argument("--proto", required=True, choices=["ts", "fmp4", "webm"])
    ap.add_argument("--fault", required=True, choices=sorted(EXPECTATIONS))
    ap.add_argument("--result-json", required=True)
    ap.add_argument("--keep", default=None,
                    help="keep the corrupted copy here instead of a temp dir")
    ap.add_argument("--verifier", default=DEFAULT_VERIFIER)
    args = ap.parse_args()

    if args.proto == "webm":
        expectations = WEBM_EXPECTATIONS
    else:
        expectations = EXPECTATIONS
    expected, accept_any = expectations[args.fault]
    workdir = args.keep or tempfile.mkdtemp(prefix="inject-%s-%s-"
                                            % (args.proto, args.fault))
    if args.keep:
        os.makedirs(workdir, exist_ok=True)
    for f in os.listdir(args.artifact):
        src = os.path.join(args.artifact, f)
        if os.path.isfile(src):
            shutil.copy2(src, os.path.join(workdir, f))
    what = apply_fault(workdir, args.proto, args.fault)

    handler = functools.partial(Quiet, directory=workdir)
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    port = server.server_address[1]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        if args.proto == "webm":
            url = "http://127.0.0.1:%d/manifest.mpd" % port
        else:
            url = "http://127.0.0.1:%d/index.m3u8" % port
        # NOTE: no --quiet (error details go through log(), which --quiet
        # suppresses) and no --json (--json crashes in the verifier itself:
        # vars() on a __slots__ class; see README). Kinds are parsed from
        # stdout by matching the exact kind strings.
        proc = subprocess.run(
            [sys.executable, args.verifier, url, "--full", "--max-segments",
             "12"],
            capture_output=True, text=True, timeout=120)
        out = proc.stdout + proc.stderr
        kinds = [k for k in KNOWN_KINDS if k in out]
        log = out[-3000:]
    finally:
        server.shutdown()
        thread.join()

    result = {"fault": args.fault, "proto": args.proto,
              "artifact": args.artifact, "mutation": what,
              "expected": expected, "accept_any": accept_any,
              "observed": sorted(set(kinds)),
              "observed_counts": {k: kinds.count(k) for k in sorted(set(kinds))},
              "verifier_exit": proc.returncode, "verifier_log": log}
    with open(args.result_json, "w") as f:
        json.dump(result, f, indent=2)
    print("fault=%s proto=%s mutation: %s" % (args.fault, args.proto, what))
    print("expected=%s observed=%s exit=%d" % (
        expected, result["observed"], proc.returncode))
    print(log[-1500:] if log else "")
    return 0


if __name__ == "__main__":
    sys.exit(main())
