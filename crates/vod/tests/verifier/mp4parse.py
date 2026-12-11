"""
Minimal, dependency-free MP4/ISOBMFF parser used by the test verifier.

Design rule: this must stay INDEPENDENT of the Go implementation. It is a
second opinion, written from the spec, not a port of anything. If it shared
code with the server under test, a bug in that code would hide itself.

Only what the verifier needs:
  * box iteration (32-bit and 64-bit sizes, size==0 "to end of buffer")
  * trun / sidx / tfhd / tfdt / tkhd / mdhd / hdlr / stsd
  * an init-segment summary (track id -> handler, timescale, sample entry)
"""

import struct

# Boxes whose payload is itself a list of boxes.
CONTAINERS = {
    b"moov", b"trak", b"mdia", b"minf", b"stbl", b"edts", b"mvex",
    b"moof", b"traf", b"udta", b"dinf", b"sinf", b"mfra", b"skip",
}


class Box:
    __slots__ = ("type", "start", "size", "header_size", "payload_start", "payload_end")

    def __init__(self, type_, start, size, header_size):
        self.type = type_
        self.start = start              # offset of the size field
        self.size = size                # total size including header
        self.header_size = header_size  # 8 or 16
        self.payload_start = start + header_size
        self.payload_end = start + size

    @property
    def payload_size(self):
        return self.end_of_box - self.payload_start

    @property
    def end_of_box(self):
        return self.start + self.size

    def __repr__(self):
        return "Box(%s @%d size=%d)" % (
            self.type.decode("latin1") if isinstance(self.type, bytes) else self.type,
            self.start, self.size)


def u16(b, off):
    return struct.unpack_from(">H", b, off)[0]


def u32(b, off):
    return struct.unpack_from(">L", b, off)[0]


def s32(b, off):
    return struct.unpack_from(">l", b, off)[0]


def u64(b, off):
    return struct.unpack_from(">Q", b, off)[0]


def iter_boxes(buf, start=0, end=None, stop_on_partial=True):
    """Yield Box objects. With stop_on_partial, a box whose declared size runs
    past `end` is yielded (so callers can report "truncated") and then we stop."""
    if end is None:
        end = len(buf)
    pos = start
    while pos + 8 <= end:
        size = u32(buf, pos)
        type_ = bytes(buf[pos + 4:pos + 8])
        header = 8
        if size == 1:
            if pos + 16 > end:
                if stop_on_partial:
                    return
                raise ValueError("truncated 64-bit size at %d" % pos)
            size = u64(buf, pos + 8)
            header = 16
        elif size == 0:
            size = end - pos
        if size < header:
            return
        box = Box(type_, pos, size, header)
        yield box
        if pos + size > end:
            if stop_on_partial:
                return
            raise ValueError("box %s overflows buffer" % type_)
        pos += size


def children(buf, box):
    return list(iter_boxes(buf, box.payload_start, min(box.payload_end, len(buf))))


def find_path(buf, path, start=0, end=None):
    """path is like b'moov/trak/mdia/hdlr' -> list of matching boxes."""
    parts = [p.encode() if isinstance(p, str) else p for p in path.split("/")]
    boxes = list(iter_boxes(buf, start, end))
    for depth, part in enumerate(parts):
        matches = [b for b in boxes if b.type == part]
        if depth == len(parts) - 1:
            return matches
        nxt = []
        for b in matches:
            nxt.extend(children(buf, b))
        boxes = nxt
        if not boxes:
            return []
    return []


def parse_full_box(buf, box):
    """version + flags of a FullBox payload."""
    p = box.payload_start
    version = buf[p]
    flags = int.from_bytes(bytes(buf[p + 1:p + 4]), "big")
    return version, flags


def parse_trun(buf, box):
    """Sample table run. Returns dict with per-sample fields for whichever
    flags are present (ISO/IEC 14496-12 section 8.8.8)."""
    p = box.payload_start
    version, flags = parse_full_box(buf, box)
    out = {
        "version": version, "flags": flags,
        "sample_count": u32(buf, p + 4),
        "data_offset": None, "first_sample_flags": None,
        "samples": [], "box": box,
    }
    q = p + 8
    if flags & 0x000001:
        out["data_offset"] = s32(buf, q)
        q += 4
    if flags & 0x000004:
        out["first_sample_flags"] = u32(buf, q)
        q += 4
    for _ in range(out["sample_count"]):
        s = {}
        if flags & 0x000100:
            s["duration"] = u32(buf, q); q += 4
        if flags & 0x000200:
            s["size"] = u32(buf, q); q += 4
        if flags & 0x000400:
            s["flags"] = u32(buf, q); q += 4
        if flags & 0x000800:
            cts = s32(buf, q) if version == 1 else u32(buf, q)
            q += 4
            s["composition_offset"] = cts
        out["samples"].append(s)
    out["consumed"] = q - box.payload_start
    return out


def parse_sidx(buf, box):
    p = box.payload_start
    version, flags = parse_full_box(buf, box)
    out = {"version": version, "flags": flags, "refs": [], "box": box}
    q = p + 4
    out["reference_id"] = u32(buf, q); q += 4
    out["timescale"] = u32(buf, q); q += 4
    if version == 0:
        out["earliest_presentation_time"] = u32(buf, q); q += 4
        out["first_offset"] = u32(buf, q); q += 4
    else:
        out["earliest_presentation_time"] = u64(buf, q); q += 8
        out["first_offset"] = u64(buf, q); q += 8
    q += 2  # reserved
    count = u16(buf, q); q += 2
    for _ in range(count):
        ref = {
            "reference_size": u32(buf, q),
            "subsegment_duration": u32(buf, q + 4),
            "starts_with_sap": u32(buf, q + 8) >> 31,
            "sap_type": (u32(buf, q + 8) >> 28) & 0x7,
            "sap_delta_time": u32(buf, q + 8) & 0x0FFFFFFF,
        }
        q += 12
        out["refs"].append(ref)
    return out


def parse_tfhd(buf, box):
    """ISO/IEC 14496-12 section 8.8.7: track_ID comes FIRST, then the
    optional base_data_offset / sample_description_index / default_* fields."""
    p = box.payload_start
    version, flags = parse_full_box(buf, box)
    out = {"version": version, "flags": flags,
           "default_base_is_moof": bool(flags & 0x020000),
           "track_id": None, "sample_description_index": None,
           "default_sample_duration": None, "default_sample_size": None,
           "default_sample_flags": None, "box": box}
    q = p + 4
    out["track_id"] = u32(buf, q)
    q += 4
    if flags & 0x000001:
        out["base_data_offset"] = u64(buf, q); q += 8
    if flags & 0x000002:
        out["sample_description_index"] = u32(buf, q); q += 4
    if flags & 0x000008:
        out["default_sample_duration"] = u32(buf, q); q += 4
    if flags & 0x000010:
        out["default_sample_size"] = u32(buf, q); q += 4
    if flags & 0x000020:
        out["default_sample_flags"] = u32(buf, q); q += 4
    if flags & 0x010000:
        out["duration_is_empty"] = True
    return out


def parse_tfdt(buf, box):
    version, flags = parse_full_box(buf, box)
    p = box.payload_start + 4
    return {"version": version,
            "base_media_decode_time": u64(buf, p) if version == 1 else u32(buf, p)}


def parse_trak_summary(buf, trak):
    """Pull the handful of fields we assert on out of one trak box."""
    info = {"track_id": None, "handler": None, "timescale": None,
            "duration": None, "sample_entry": None, "width": None,
            "height": None, "channels": None, "language": None}

    for b in children(buf, trak):
        if b.type == b"tkhd":
            version = buf[b.payload_start]
            info["track_id"] = u32(buf, b.payload_start + (20 if version == 1 else 12))
        elif b.type == b"mdia":
            for m in children(buf, b):
                if m.type == b"mdhd":
                    version = buf[m.payload_start]
                    base = m.payload_start + 4
                    if version == 1:
                        info["timescale"] = u32(buf, base + 16)
                        info["duration"] = u64(buf, base + 20)
                    else:
                        info["timescale"] = u32(buf, base + 8)
                        info["duration"] = u32(buf, base + 12)
                    lang = u16(buf, base + (28 if version == 1 else 20))
                    # ISO-639-2 packed: 5 bits each, 0x55C0 == 'und'
                    c1 = ((lang >> 10) & 0x1F) + 0x60
                    c2 = ((lang >> 5) & 0x1F) + 0x60
                    c3 = (lang & 0x1F) + 0x60
                    info["language"] = "%c%c%c" % (c1, c2, c3)
                elif m.type == b"hdlr":
                    info["handler"] = bytes(buf[m.payload_start + 8:m.payload_start + 12])
                elif m.type == b"minf":
                    for st in children(buf, m):
                        if st.type == b"stbl":
                            for sd in children(buf, st):
                                if sd.type == b"stsd":
                                    e = sd.payload_start + 8  # v/f + entry_count
                                    if e + 8 <= sd.payload_end:
                                        fmt = bytes(buf[e + 4:e + 8])
                                        info["sample_entry"] = fmt
                                        if fmt in (b"avc1", b"avc3", b"hvc1", b"hev1",
                                                   b"vp09", b"av01", b"vp08"):
                                            info["width"] = u16(buf, e + 32)
                                            info["height"] = u16(buf, e + 34)
                                        elif fmt in (b"mp4a", b"ac-3", b"ec-3", b"Opus",
                                                     b"fLaC", b".mp3"):
                                            info["channels"] = u16(buf, e + 24)
    return info


def parse_init_segment(buf):
    """ftyp + moov summary of an init segment."""
    out = {"brands": [], "tracks": [], "has_mvex": False, "boxes": []}
    for b in iter_boxes(buf):
        out["boxes"].append(b.type)
        if b.type == b"ftyp":
            out["major_brand"] = bytes(buf[b.payload_start:b.payload_start + 4])
            out["brands"] = [bytes(buf[i:i + 4])
                             for i in range(b.payload_start + 8, b.payload_end - 3, 4)]
        elif b.type == b"moov":
            for m in children(buf, b):
                if m.type == b"mvex":
                    out["has_mvex"] = True
                elif m.type == b"trak":
                    out["tracks"].append(parse_trak_summary(buf, m))
    return out