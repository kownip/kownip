//! Box walker, moov discovery helpers and the trak atom tree. Port of
//! vod/mp4/mp4_format.c (258 lines, the reader), vod/mp4/mp4_parser.c (3566
//! lines) and vod/mp4/mp4_parser_base.c (703 lines, validation/iterators); box
//! names and atom structs are in vod/mp4/mp4_defs.h. Regular (chunk-table) MP4
//! only: there is NO fragmented-MP4 input path anywhere in the reference
//! parser, so a file whose samples live in moofs is detected and rejected (see
//! ERR_FRAGMENTED).

use crate::error::Error;
use crate::media;

/// FormatID and DemuxerName identify this demuxer (FORMAT_ID_MP4,
/// vod/media_format.h:156-162 and the "mp4" name in mp4_format,
/// vod/mp4/mp4_format.c:249-258).
pub const DEMUXER_NAME: &str = "mp4"; // mirrors vod_string("mp4") in mp4_format

/// Ports atom_info_t (vod/mp4/mp4_parser_base.h:10-15): one box header plus its
/// payload. ptr-header_size is the box start, used for verbatim raw-atom copies
/// (mp4_parser.c:29-33 set_raw_atom).
///
/// Deviation (structural): the Go keeps slices into the walked buffer. Rust
/// keeps offsets into the top-level buffer the walk started from (the moov, or
/// the head buffer), so an atom needs no borrow and can be stored next to the
/// buffer that owns it. `start` is absolute within that buffer.
#[derive(Clone, Copy, Debug, Default)]
pub struct AtomInfo {
    /// 4CC as raw bytes, e.g. "moov".
    pub name: [u8; 4],
    /// False for an atom that was never found (Go's nil payload).
    pub present: bool,
    /// The payload is the box contents after the header, clamped to the walked
    /// buffer. `size` is the DECLARED payload size, which may run past the
    /// buffer in best-effort mode (giant mdat); see `overflow`.
    pub size: u64,
    /// Box start offset within the top-level buffer.
    pub start: usize,
    /// 8 or 16.
    pub hdr_size: usize,
    /// Length of the clamped payload.
    pub payload_len: usize,
    pub overflow: bool,
}

impl AtomInfo {
    pub fn present(&self) -> bool {
        self.present
    }

    /// The box payload, from the buffer the atom was walked in.
    pub fn payload<'a>(&self, buf: &'a [u8]) -> &'a [u8] {
        if !self.present {
            return &[];
        }
        &buf[self.start + self.hdr_size..self.start + self.hdr_size + self.payload_len]
    }

    pub fn name_str(&self) -> &str {
        // Names are raw bytes; compare against ASCII literals only.
        std::str::from_utf8(&self.name).unwrap_or("")
    }

    pub fn is(&self, name: &[u8; 4]) -> bool {
        &self.name == name
    }

    /// The whole box, header included (`walkBuf[start : start+hdrSize+size]`).
    pub fn raw<'a>(&self, buf: &'a [u8]) -> &'a [u8] {
        &buf[self.start..self.start + self.hdr_size + self.size as usize]
    }
}

sentinel!(
    /// Quits a box walk cleanly. The C overloads VOD_BAD_DATA for this
    /// (mp4_parser_find_atom_callback returns VOD_BAD_DATA "just to quit the
    /// loop, not really an error", mp4_parser.c:249); Rust uses an explicit
    /// sentinel so a real validation failure can never be mistaken for a match.
    pub ERR_STOP_WALK, "mp4: stop walk"
);

sentinel!(
    /// Ports VOD_BAD_DATA: malformed input, HTTP 404 class. VOD_BAD_DATA
    /// surfaces as HTTP 404 in the reference (VOD_BAD_DATA -> 404 mapping,
    /// ngx_http_vod_module error handling); keep one sentinel so the mapping
    /// stays total.
    pub ERR_BAD_DATA, "mp4: bad data"
);
sentinel!(
    /// Ports VOD_BAD_REQUEST: a request the reference refuses before parsing
    /// (HTTP 400). Its one use today is the track-count guard
    /// (mp4_parser.c:2953), which returns VOD_BAD_REQUEST even though the file is
    /// also malformed - measured from the C, not inferred.
    pub ERR_BAD_REQUEST, "mp4: bad request"
);
sentinel!(
    /// Ports the "no moof reader" fact (CONTEXT.md section 2.3): fragmented-MP4
    /// input is detected and rejected, HTTP 404 class.
    pub ERR_FRAGMENTED, "mp4: fragmented MP4 (moof) input is not supported"
);

/// `fmt.Errorf("%w: ...", ErrBadData, ...)`.
macro_rules! bad_data {
    ($($arg:tt)*) => {
        $crate::error::Error::wrap(
            format!("{}: {}", $crate::mp4::atoms::ERR_BAD_DATA.message(), format!($($arg)*)),
            &$crate::mp4::atoms::ERR_BAD_DATA,
        )
    };
}
pub(crate) use bad_data;

/// bounds every frame-table allocation loop, mirroring
/// media_parse_params_t.max_frame_count. The reference's own STTS test trips at
/// ~1M ("initial alloc size 1000001 exceeds the max frame count").
pub const MAX_FRAME_COUNT_DEFAULT: u32 = 1_000_000;

pub fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}
pub fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}
pub fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

/// Ports parse_le32 (vod/read_stream.h:8). Box sizes are BE32 but box types /
/// 4CCs are LE32 (mp4_parser.c:2470 reads stsd format with parse_le32).
pub fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

/// Ports vod_div_ceil (vod/common.h:16).
pub fn div_ceil(x: u64, y: u64) -> u64 {
    x.wrapping_add(y).wrapping_sub(1) / y
}

/// Ports mp4_parser_parse_atoms (vod/mp4/mp4_parser_base.c:5-97): 8-byte header
/// (size BE32, type raw), size 1 -> 16-byte 64-bit header, size 0 -> extends to
/// end of buffer. `validate_full` selects the two modes: true errors on
/// truncated boxes (used inside moov, where everything must be present), false
/// makes a best-effort pass (used at file head where boxes hug giant mdats).
///
/// `base` is the offset of `buf` within the top-level buffer; atoms report
/// absolute starts.
///
/// Deviation (structural, not behavioural): where the C returns VOD_BAD_DATA
/// after invoking the callback on an overflowing box in best-effort mode, this
/// returns Ok — all three best-effort callers (identify, ftyp capture, moov
/// location) ignore the return code and only use the advanced position, so the
/// observable behaviour is identical.
pub fn walk_atoms(
    buf: &[u8],
    base: usize,
    validate_full: bool,
    mut f: impl FnMut(&AtomInfo) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut pos: usize = 0;
    while pos + 8 <= buf.len() {
        let mut size = be32(&buf[pos..pos + 4]) as u64;
        let name = [buf[pos + 4], buf[pos + 5], buf[pos + 6], buf[pos + 7]];
        let mut hdr: usize = 8;
        if size == 1 {
            // port of mp4_parser_base.c:28-45: size 1 => 64-bit size follows.
            if pos + 16 > buf.len() {
                if !validate_full {
                    return Ok(());
                }
                return Err(bad_data!(
                    "atom size is 1 but there is not enough room for the 64 bit size"
                ));
            }
            size = be64(&buf[pos + 8..pos + 16]);
            hdr = 16;
        }
        if size == 0 {
            // port of mp4_parser_base.c:49-53: size 0 => extends to EOF.
            size = (buf.len() - pos) as u64;
        }
        if size < hdr as u64 {
            // port of mp4_parser_base.c:56-64: BAD_DATA in both modes.
            return Err(bad_data!(
                "atom size {} is less than the atom header size {}",
                size,
                hdr
            ));
        }
        let payload_size = size - hdr as u64;
        let remain = (buf.len() - (pos + hdr)) as u64;
        let payload_len = payload_size.min(remain) as usize;
        let overflow = remain < payload_size;
        let a = AtomInfo {
            name,
            present: true,
            size: payload_size,
            start: base + pos,
            hdr_size: hdr,
            payload_len,
            overflow,
        };
        f(&a)?;
        if overflow {
            if validate_full {
                return Err(bad_data!(
                    "atom size {} overflows the input stream size {}",
                    payload_size,
                    buf.len() - (pos + hdr)
                ));
            }
            return Ok(());
        }
        pos += hdr + payload_size as usize;
    }
    Ok(())
}

/// Ports mp4_parser_find_atom_callback + its users (mp4_parser.c:236-250,
/// mp4_parser_get_ftyp_atom_into:2991, mp4_parser_get_moov_atom_info:3011):
/// first top-level box with the given name. It returns the box payload offset
/// (relative to buf), the declared payload size, and the position the walk
/// advanced to. Like the C, the walk result code is irrelevant — only the
/// advanced position matters, which is how the declared mdat size lets the
/// reader jump past unread media data. `scan_end` is the position the walk
/// advanced to (possibly past the buffer on overflow), mirroring context->ptr in
/// the C; -1 when no atoms were parsed.
/// port of mp4_parser_find_atom_callback/mp4_parser_get_moov_atom_info (vod/mp4/mp4_parser.c:237)
pub fn find_atom(buf: &[u8], name: &[u8; 4]) -> (i64, u64, i64) {
    let mut payload_off: i64 = 0;
    let mut payload_size: u64 = 0;
    let mut scan_end: i64 = -1; // NULL in the C: no atoms parsed (mp4_parser.c:2997,3017)
    let mut found = false;
    let _ = walk_atoms(buf, 0, false, |a| {
        if &a.name != name {
            scan_end = a.start as i64 + a.hdr_size as i64 + a.size as i64;
            return Ok(());
        }
        payload_off = a.start as i64 + a.hdr_size as i64;
        payload_size = a.size;
        scan_end = payload_off + a.size as i64;
        found = true;
        Err(ERR_STOP_WALK.clone())
    });
    if !found {
        payload_size = 0;
    }
    (payload_off, payload_size, scan_end)
}

/// Collects the direct children of a container box payload. Boxes are walked
/// with full validation, mirroring the TRUE passed for walks inside moov (e.g.
/// mp4_parser.c:2719, mp4_parser_save_relevant_atoms_callback in
/// mp4_parser_base.c:119-125). `buf` is the top-level buffer and `within` the
/// container's payload span in it.
/// port of the moov-interior walks with validate_full_atom=TRUE (e.g. vod/mp4/mp4_parser.c:2719)
pub fn child_atoms(buf: &[u8], container: &AtomInfo) -> Result<Vec<AtomInfo>, Error> {
    let off = container.start + container.hdr_size;
    child_atoms_span(buf, off, container.payload_len)
}

/// [`child_atoms`] over a raw span of the top-level buffer.
pub fn child_atoms_span(buf: &[u8], off: usize, len: usize) -> Result<Vec<AtomInfo>, Error> {
    let mut out = Vec::new();
    walk_atoms(&buf[off..off + len], off, true, |a| {
        out.push(*a);
        Ok(())
    })?;
    Ok(out)
}

/// Ports the relevant_atoms_trak tree (vod/mp4/mp4_parser.c:162-207):
///
/// ```text
/// trak: tkhd, [edts: elst], [udta: name], mdia: hdlr, mdhd, [minf: dinf,
///        stbl: stco|co64, stsc, stsz|stz2, stts, ctts, stss, stsd, saiz, senc]
/// ```
///
/// Everything else in the trak is skipped by parse. Absent optional atoms stay
/// default-valued (not present), like the C's vod_memzero'd struct.
#[derive(Clone, Copy, Debug, Default)]
pub struct TrakAtoms {
    pub stco: AtomInfo,
    pub stsc: AtomInfo,
    pub stsz: AtomInfo,
    pub stts: AtomInfo,
    pub ctts: AtomInfo,
    pub stss: AtomInfo,
    pub stsd: AtomInfo,
    pub saiz: AtomInfo,
    pub senc: AtomInfo,
    pub hdlr: AtomInfo,
    pub mdhd: AtomInfo,
    pub dinf: AtomInfo,
    pub elst: AtomInfo,
    pub tkhd: AtomInfo,
    pub udta_name: AtomInfo,
}

pub fn collect_trak_atoms(buf: &[u8], trak: &AtomInfo) -> Result<TrakAtoms, Error> {
    let mut t = TrakAtoms::default();
    let children = child_atoms(buf, trak)?;
    let mut mdia: Vec<AtomInfo> = Vec::new();
    let mut edts: Vec<AtomInfo> = Vec::new();
    let mut udta: Vec<AtomInfo> = Vec::new();
    for c in &children {
        match &c.name {
            b"tkhd" => t.tkhd = *c,
            b"mdia" => mdia.push(*c),
            b"edts" => edts.push(*c),
            b"udta" => udta.push(*c),
            // senc directly under trak, kept for backward compatibility
            // (mp4_parser.c:173 comment).
            b"senc" => t.senc = *c,
            _ => {}
        }
    }
    for u in &udta {
        let sub = child_atoms(buf, u)?;
        for c in &sub {
            if c.is(b"name") {
                // Task B1c: trak/udta/name is the text track's title (what
                // ffmpeg writes for -metadata:s:s:N title=...). Recorded here
                // because the metadata walk is the only place that sees it.
                t.udta_name = *c;
            }
        }
    }
    for m in &mdia {
        let sub = child_atoms(buf, m)?;
        let mut minf: Vec<AtomInfo> = Vec::new();
        for c in &sub {
            match &c.name {
                b"hdlr" => t.hdlr = *c,
                b"mdhd" => t.mdhd = *c,
                b"minf" => minf.push(*c),
                _ => {}
            }
        }
        for mi in &minf {
            let sub2 = child_atoms(buf, mi)?;
            let mut stbl: Vec<AtomInfo> = Vec::new();
            for c in &sub2 {
                match &c.name {
                    b"stbl" => stbl.push(*c),
                    b"dinf" => t.dinf = *c,
                    _ => {}
                }
            }
            for st in &stbl {
                let leaves = child_atoms(buf, st)?;
                for c in &leaves {
                    match &c.name {
                        b"stco" | b"co64" => t.stco = *c,
                        b"stsc" => t.stsc = *c,
                        b"stsz" | b"stz2" => t.stsz = *c,
                        b"stts" => t.stts = *c,
                        b"ctts" => t.ctts = *c,
                        b"stss" => t.stss = *c,
                        b"stsd" => t.stsd = *c,
                        b"saiz" => t.saiz = *c,
                        b"senc" => t.senc = *c,
                        _ => {}
                    }
                }
            }
        }
    }
    for e in &edts {
        let sub = child_atoms(buf, e)?;
        for c in &sub {
            if c.is(b"elst") {
                t.elst = *c;
            }
        }
    }
    Ok(t)
}

/// Mirrors media_format_t mp4_format (vod/mp4/mp4_format.c:249-258). The clipper
/// entry points in that vtable (mp4_clipper_parse_moov / mp4_clipper_build_header)
/// belong to the byte-range-download path, which is out of scope
/// (docs/port-map.md section 1c): only identify, moov location, basic metadata
/// and frame parsing are ported.
#[derive(Clone, Copy, Debug, Default)]
pub struct Demuxer;

impl Demuxer {
    /// Ports FORMAT_ID_MP4 (vod/media_format.h:156-162).
    pub fn id(&self) -> media::FormatId {
        media::FormatId::MP4
    }
}
