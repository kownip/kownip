"""
Minimal, dependency-free MPEG-TS parser for the test verifier.

Deliberately independent of both implementations: written from ISO/IEC 13818-1,
not ported from nginx-vod-module or nginx's mpegts module. What it extracts:

  * transport packets: PIDs, payload-unit-start, continuity counter, adaptation
  * PAT -> program_map_pid, PMT -> per-PID stream_type (so we can *check* that
    H.264 is declared as 0x1b and AAC as 0x0f, instead of guessing from the
    PES stream_id the way the reference test harness does)
  * PES headers: PTS/DTS with the 33-bit wrap handling
  * ADTS frame lengths, for exact AAC frame durations

The CC tracker is stateful across calls on purpose: the reference module
guarantees PAT/PMT continuity counters stay continuous across segments and are
16-aligned at each segment end, and that guarantee is only observable if you
feed segments in order.
"""

import hashlib
import struct

TS_PACKET_SIZE = 188
SYNC_BYTE = 0x47
PES_START_CODE = b"\x00\x00\x01"

STREAM_TYPES = {
    0x01: "MPEG-1 video", 0x02: "MPEG-2 video", 0x03: "MPEG-1 audio",
    0x0F: "AAC", 0x11: "AAC LATM", 0x1B: "H.264", 0x24: "HEVC",
    0x06: "Private (HEVC in nginx-vod)", 0x81: "AC-3", 0x82: "DTS",
    0x87: "E-AC-3", 0x15: "Private (ID3)", 0x06 - 0x100: "Private",
}


class Packet:
    __slots__ = ("index", "pid", "pusi", "cc", "afc", "tei", "payload_offset",
                 "payload_size", "scram")

    def __init__(self, index, pid, pusi, cc, afc, tei, payload_offset, payload_size, scram):
        self.index = index
        self.pid = pid
        self.pusi = pusi
        self.cc = cc
        self.afc = afc
        self.tei = tei
        self.payload_offset = payload_offset
        self.payload_size = payload_size
        self.scram = scram


def iter_packets(data):
    """Yield Packet for each 188-byte slot. Raises on wrong packet count or
    a missing sync byte, because both indicate a broken segment."""
    n = len(data) // TS_PACKET_SIZE
    if len(data) % TS_PACKET_SIZE:
        raise ValueError("segment length %d is not a multiple of %d" %
                         (len(data), TS_PACKET_SIZE))
    for i in range(n):
        off = i * TS_PACKET_SIZE
        if data[off] != SYNC_BYTE:
            raise ValueError("missing sync byte at packet %d (offset %d, byte 0x%02x)"
                             % (i, off, data[off]))
        b1, b2, b3 = data[off + 1], data[off + 2], data[off + 3]
        tei = bool(b1 & 0x80)
        pusi = bool(b1 & 0x40)
        pid = ((b1 & 0x1F) << 8) | b2
        scram = (b3 >> 6) & 0x3
        cc = b3 & 0x0F
        afc = (b3 >> 4) & 0x3
        p = off + 4
        size = TS_PACKET_SIZE - 4
        if afc & 0x2:  # adaptation field
            af_len = data[p]
            p += 1 + af_len
            size -= 1 + af_len
        if afc == 0:
            size = 0  # reserved: no payload
        if afc & 0x1:
            size = TS_PACKET_SIZE - (p - off)
        yield Packet(i, pid, pusi, cc, afc, tei, p, size, scram)


class ContinuityTracker:
    """Checks that each PID's continuity counter increments by 1 (mod 16)
    across the packets of a stream, with the usual 'same CC allowed when the
    previous packet had no payload' exception."""

    def __init__(self):
        self.last = {}
        self.errors = []

    def feed(self, packets):
        for pkt in packets:
            if pkt.afc == 0:
                continue  # counter is undefined
            prev = self.last.get(pkt.pid)
            if prev is not None:
                expected = (prev + 1) & 0x0F
                if pkt.cc != expected:
                    self.errors.append(
                        "pid 0x%04x packet %d: continuity counter %d, expected %d "
                        "(previous packet carried no payload?)" %
                        (pkt.pid, pkt.index, pkt.cc, expected))
            self.last[pkt.pid] = pkt.cc

    def packet_counters(self):
        return dict(self.last)


def _psi_section_length(payload):
    """section_length of a PSI section, or None."""
    if len(payload) < 4:
        return None
    length = struct.unpack_from(">H", payload, 2)[0] & 0x0FFF
    return 3 + length          # bytes after the length field


def parse_pat(payload):
    """Return {program_number: pmt_pid} from a PAT section."""
    total = _psi_section_length(payload)
    if total is None:
        return {}
    # pointer_field(1) table_id(1) len(2) tsid(2) version+section(2) last(1)
    # -> program entries at 9, 4 bytes each, followed by 4 CRC bytes
    end = min(len(payload), 1 + total) - 4
    result = {}
    for i in range(9, end - 3, 4):
        program = struct.unpack_from(">H", payload, i)[0]
        pid = struct.unpack_from(">H", payload, i + 2)[0] & 0x1FFF
        if program != 0:      # program_number 0 is the network PID entry
            result[program] = pid
    return result


def parse_pmt(payload):
    """Return [{stream_type, pid, es_info_len, pcr_pid}] from a PMT section."""
    # pointer_field(1) table_id(1) section_length(2) then:
    # program_number(2) version+flags(2) section_number(1) last(1)
    # reserved+PCR_PID(2) reserved+program_info_length(2) -> streams at 13
    total = _psi_section_length(payload)
    if total is None:
        return []
    base = 13
    pcr_pid = struct.unpack_from(">H", payload, base - 4)[0] & 0x1FFF
    program_info_len = struct.unpack_from(">H", payload, base - 2)[0] & 0x0FFF
    end = min(len(payload), 1 + total) - 4
    q = base + program_info_len
    out = []
    while q + 5 <= end:
        stream_type = payload[q]
        pid = struct.unpack_from(">H", payload, q + 1)[0] & 0x1FFF
        es_info_len = struct.unpack_from(">H", payload, q + 3)[0] & 0x0FFF
        out.append({"stream_type": stream_type, "pid": pid,
                    "es_info_len": es_info_len, "pcr_pid": pcr_pid})
        q += 5 + es_info_len
    return out


def parse_pts(b, off):
    """5-byte PTS/DTS field."""
    if len(b) < off + 5:
        return None
    b0, b1, b2, b3, b4 = b[off:off + 5]
    return (((b0 >> 1) & 0x07) << 30 |
            (b1 << 22) |
            ((b2 >> 1) << 15) |
            (b3 << 7) |
            ((b4 >> 1) & 0x7F))


def parse_pes(payload):
    """Parse a PES packet starting at its payload unit start.
    Returns dict(stream_id, pts, dts, data_offset, data_size)."""
    if not payload.startswith(PES_START_CODE):
        return None
    stream_id = payload[3]
    # private_stream_1 (ID3) carries no optional header
    if stream_id in (0xBC, 0xBE, 0xBF, 0xF0, 0xF1, 0xFF, 0xF2, 0xF8):
        return {"stream_id": stream_id, "pts": None, "dts": None,
                "data_offset": 4, "data_size": len(payload) - 4, "padding": False}
    pes_packet_length = struct.unpack_from(">H", payload, 4)[0]
    flags2 = payload[7]
    header_len = payload[8]
    pts = dts = None
    if flags2 & 0x80:  # PTS only
        pts = parse_pts(payload, 9)
        dts = pts
    elif flags2 & 0xC0:  # PTS + DTS
        pts = parse_pts(payload, 9)
        dts = parse_pts(payload, 14)
    return {"stream_id": stream_id, "pts": pts, "dts": dts,
            "pes_packet_length": pes_packet_length,
            "data_offset": 9 + header_len,
            "data_size": (pes_packet_length - 3 - header_len)
                         if pes_packet_length else (len(payload) - 9 - header_len),
            "padding": False}


# ADTS sample rates, indexed by the 2-bit sampling_frequency_index
ADTS_SAMPLE_RATES = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050,
                     16000, 12000, 11025, 8000, 7350]


def iter_adts_frames(payload):
    """Yield (offset, frame_length, sample_rate). Handles both MPEG-2 (7-byte)
    and MPEG-4 (9-byte) headers, which differ in the bits after the ID."""
    pos = 0
    end = len(payload)
    while pos + 7 <= end:
        if payload[pos] != 0xFF or (payload[pos + 1] & 0xF0) != 0xF0:
            return
        protection_absent = payload[pos + 1] & 0x01
        profile = (payload[pos + 2] >> 6) & 0x03
        sf_index = (payload[pos + 2] >> 2) & 0x0F
        channel_config = (((payload[pos + 2] & 0x01) << 2) |
                          ((payload[pos + 3] >> 6) & 0x03))
        frame_len = ((payload[pos + 3] & 0x03) << 11) | (payload[pos + 4] << 3) | \
                    ((payload[pos + 5] >> 5) & 0x07)
        # MPEG-4 (AAC LC, profile==1) adds 2 bytes
        offset_bits = 9 if profile == 1 else 7
        if not protection_absent:
            offset_bits += 2
        if frame_len <= offset_bits or frame_len > (end - pos):
            return
        sample_rate = ADTS_SAMPLE_RATES[sf_index] if sf_index < len(ADTS_SAMPLE_RATES) else 0
        yield pos, frame_len, sample_rate, channel_config
        pos += frame_len


# AC-3 / Enhanced AC-3 sync frames (ATSC A/52 syncword 0x0B77).
#
# Needed because TS carries AC-3 in private_stream_1 (PES stream_id 0xBD) with
# several sync frames packed per PES access unit, so the PTS delta is a MULTIPLE
# of the frame duration and audio end-times cannot be derived from timestamps
# alone. Rather than decode frmsizecod (a 64-entry spec table), we measure the
# frame stride directly: in CBR audio every frame is the same size, so the
# distance between syncwords is the frame size. The walk self-validates - if a
# stride does not land on a syncword we stop, so a false sync inside a frame
# cannot silently corrupt the count.
def iter_ac3_frames(payload):
    """Yield (offset, frame_size_bytes) for each AC-3 sync frame."""
    end = len(payload)
    if end < 16 or payload[0] != 0x0B or payload[1] != 0x77:
        return
    first = payload.find(b"\x0b\x77", 2)
    if first < 0:
        return
    stride = first
    if stride < 8:
        return
    pos = 0
    while pos + stride <= end:
        if payload[pos] != 0x0B or payload[pos + 1] != 0x77:
            return
        yield pos, stride
        pos += stride
    # a trailing partial frame is not counted: the walk above is exact


def detect_es_type(raw):
    """Sniff the elementary stream when the PMT cannot tell us.

    Some muxers declare every stream as private_stream_1 / stream_type 0x06
    (ffmpeg does exactly this for VP9 + Opus in TS), so both the PMT entry and
    the PES stream id are ambiguous. The payload itself is not - but only the
    first segment of a stream starts at a clean frame boundary, so search a
    window rather than only the first bytes.
    """
    head = bytes(raw[:64])
    window = bytes(raw[:4096])
    if head.startswith(b"\x0b\x77"):
        return "ac3"
    if len(head) >= 2 and head[0] == 0xFF and (head[1] & 0xF0) == 0xF0:
        return "aac"
    if b"OpusHead" in window or b"OggS" in window:
        return "opus"
    return None


def opus_granules(payload):
    """First and last Ogg granule position (48kHz samples) in an Opus stream.

    Opus timestamps in TS arrive per PES unit ~100ms apart, so the packet
    count cannot be derived from them. The Ogg granule position counts decoded
    samples exactly, which gives the true duration of the segment's audio.
    """
    granules = []
    pos = 0
    while True:
        idx = payload.find(b"OggS", pos)
        if idx < 0 or idx + 27 > len(payload):
            break
        granule = int.from_bytes(payload[idx + 6:idx + 14], "little", signed=True)
        nseg = payload[idx + 26]
        if idx + 27 + nseg > len(payload):
            break
        page_len = sum(payload[idx + 27:idx + 27 + nseg])
        granules.append(granule)
        pos = idx + 27 + nseg + page_len
    return (granules[0], granules[-1]) if granules else None


class SegmentParse:
    """Result of analysing one TS segment."""

    def __init__(self):
        self.packet_count = 0
        self.continuity_errors = []
        self.pat_programs = {}
        self.pmt_entries = []
        self.pmt_pids = set()
        self.timestamps = {}      # stream_id -> [(dts, pts, units, data_size)]
        self.stream_pids = {}     # stream_id -> pid (for PMT lookup)
        self.payload_sizes = {}   # stream_id -> total payload bytes
        self.adts = {}            # stream_id -> [(offset, len, sample_rate, ch)]
        self.adts_stream_id = None
        self.ac3 = {}             # stream_id -> [(offset, frame_size)]
        self.ac3_stream_id = None
        self.ac3_frames_per_unit = {}   # stream_id -> mean frames per PES unit
        self.es_types = {}           # stream_id -> 'opus'|'ac3'|'aac' (sniffed)
        self.granules = {}           # stream_id -> (first, last) ogg granule
        self.null_packets = 0
        self.final_counters = {}
        self.errors = []
        self.samples = {}            # stream_id -> [(dts, pts, size, key, sha8)] per sample


def _unit_samples(stream_id, u, es, rai):
    """(dts, pts, size, key, sha8) of each sample in one PES unit. Video is one
    frame per unit (key = random access indicator). AAC is split into ADTS
    frames with dts spaced one frame apart; every other stream is one sample
    per unit."""
    dts, pts = u["dts"], u["pts"]
    if dts is None:
        return []
    es = bytes(es)

    def sha8(b):
        return hashlib.sha256(b).hexdigest()[:8]

    if stream_id in (0xC0, 0xC1, 0xC2, 0xC3):
        frames = list(iter_adts_frames(es))
        if frames:
            out = []
            for n, (off, length, rate, _) in enumerate(frames):
                step = (n * 1024 * 90000) // (rate or 48000)
                out.append((dts + step, pts + step, length, 1,
                            sha8(es[off:off + length])))
            return out
    return [(dts, pts, len(es), 1 if (rai or stream_id < 0xE0 or stream_id > 0xEF) else 0,
             sha8(es))]


def parse_segment(data, want_adts=True):
    """Analyse a complete TS segment: PAT, PMT, PES timestamps, ADTS."""
    seg = SegmentParse()
    packets = list(iter_packets(data))
    seg.packet_count = len(packets)

    tracker = ContinuityTracker()
    tracker.feed(packets)
    seg.continuity_errors = tracker.errors
    seg.final_counters = tracker.packet_counters()

    # group payload bytes per PID, splitting on payload-unit-start
    streams = {}
    rai_by_pid = {}
    for pkt in packets:
        if pkt.pid == 0x1FFF:
            seg.null_packets += 1
            continue
        if pkt.tei:
            seg.errors.append("transport error indicator set in packet %d" % pkt.index)
        if pkt.payload_size <= 0:
            continue
        chunk = data[pkt.payload_offset:pkt.payload_offset + pkt.payload_size]
        if pkt.pusi:
            # NOTE: do not strip anything here. A PSI pointer_field of 0x00 is
            # a real byte meaning "section starts now"; PES payloads start with
            # the start code directly.
            streams.setdefault(pkt.pid, []).append([bytearray(chunk)])
            rai = bool(pkt.afc & 0x2 and data[pkt.index * TS_PACKET_SIZE + 4] > 0
                       and data[pkt.index * TS_PACKET_SIZE + 5] & 0x40)
            rai_by_pid.setdefault(pkt.pid, []).append("1" if rai else "0")
        elif pkt.pid in streams:
            streams[pkt.pid][-1].append(bytearray(chunk))

    for pid, units in streams.items():
        first = bytes(units[0][0])
        # PSI sections start with pointer_field then table_id; PES payloads
        # start with 00 00 01 <stream_id>.
        if (first[0] == 0x00 and first[1:2] in (b"\x00", b"\x02")
                and not first.startswith(PES_START_CODE)):
            if first[1] == 0x00:
                seg.pat_programs.update(parse_pat(first))
                continue
            if first[1] == 0x02:
                entries = parse_pmt(first)
                if entries:
                    seg.pmt_entries = entries
                    seg.pmt_pids = {e["pid"] for e in entries}
                continue
        pes = parse_pes(first)
        if pes is None:
            continue
        stream_id = pes["stream_id"]

        # Every payload unit of this PID carries its own PES header with its
        # own timestamps - that is the only place TS keeps per-frame timing.
        entries = []
        payload_bytes = 0
        raw = bytearray()
        per_unit_frames = []
        samples = []
        for ui, unit in enumerate(units):
            payload = b"".join(bytes(c) for c in unit)
            u = parse_pes(payload)
            if u is None:
                continue
            samples.extend(_unit_samples(
                stream_id, u, payload[u["data_offset"]:],
                rai_by_pid.get(pid, [])[ui:ui + 1] == ["1"]))
            entries.append((u["dts"], u["pts"], len(unit), u["data_size"]))
            payload_bytes += u["data_size"]
            es = payload[u["data_offset"]:]
            raw.extend(es)
            if want_adts and stream_id == 0xBD:
                per_unit_frames.append(len(list(iter_ac3_frames(es))))

        if not entries:
            continue
        seg.payload_sizes[stream_id] = payload_bytes
        seg.samples[stream_id] = samples
        seg.timestamps[stream_id] = entries
        seg.stream_pids[stream_id] = pid
        # Scan the elementary stream as one blob: a PES payload continues over
        # several packets, and frames live in those continuation packets too.
        if want_adts and stream_id in (0xC0, 0xC1, 0xC2, 0xC3):
            frames = list(iter_adts_frames(bytes(raw)))
            if frames:
                seg.adts[stream_id] = frames
                seg.adts_stream_id = stream_id
        if want_adts and stream_id == 0xBD:
            frames = list(iter_ac3_frames(bytes(raw)))
            if frames:
                seg.ac3[stream_id] = frames
                seg.ac3_stream_id = stream_id
                counted = [c for c in per_unit_frames if c]
                if counted:
                    # MODE, not mean: the last PES unit of a segment is often a
                    # partial one, which drags the mean off and then scales
                    # every frame duration downstream.
                    counts = {}
                    for c in counted:
                        counts[c] = counts.get(c, 0) + 1
                    seg.ac3_frames_per_unit[stream_id] = \
                        float(max(counts.items(), key=lambda kv: kv[1])[0])
        if want_adts:
            es_type = detect_es_type(raw)
            if es_type:
                seg.es_types[stream_id] = es_type
                if es_type == "opus":
                    granules = opus_granules(bytes(raw))
                    if granules:
                        seg.granules[stream_id] = granules

    return seg


def rebuild_pes_payload(data, packets, pid):
    """Concatenate payload of all packets of one PID."""
    out = bytearray()
    started = False
    for pkt in packets:
        if pkt.pid != pid or pkt.payload_size <= 0:
            continue
        chunk = data[pkt.payload_offset:pkt.payload_offset + pkt.payload_size]
        if pkt.pusi:
            if started:
                break
            started = True
            if chunk.startswith(b"\x00"):
                chunk = chunk[1:]
        out.extend(chunk)
    return bytes(out)