use std::any::Any;
use std::io::Read;

use super::atoms::*;
use crate::error::Error;
use crate::media::{self, MetadataReader, ReadRequest, ERR_AGAIN, ERR_NOT_THIS_FORMAT};

// Metadata part indexes, port of the MP4_METADATA_PART_* enum
// (vod/mp4/mp4_format.h:8-12).
pub const META_PART_FTYP: usize = 0;
pub const META_PART_MOOV: usize = 1;
pub const META_PART_COUNT: usize = 2;

/// Caps the moov box, mirroring the max_moov_size config checked in
/// mp4_metadata_reader_read (vod/mp4/mp4_format.c:202-208, "moov size %uD
/// exceeds the max"). The reference's MOOV_TOO_BIG mutant declares ~500MB; real
/// moovs are KBs.
pub const MAX_MOOV_SIZE_DEFAULT: u64 = 64 << 20;

/// Ports mp4_reader_identify_callback + mp4_metadata_reader_init
/// (vod/mp4/mp4_format.c:23-77): the first buffer must contain an ftyp, moov or
/// mdat box, else VOD_NOT_FOUND (ERR_NOT_THIS_FORMAT) so the caller can try the
/// next demuxer.
/// port of mp4_reader_identify_callback/mp4_metadata_reader_init (vod/mp4/mp4_format.c:23)
pub fn identify(buf: &[u8]) -> bool {
    let mut found = false;
    let _ = walk_atoms(buf, 0, false, |a| match &a.name {
        b"ftyp" | b"moov" | b"mdat" => {
            found = true;
            Err(ERR_STOP_WALK.clone())
        }
        _ => Ok(()),
    });
    found
}

impl Demuxer {
    /// Ports mp4_metadata_reader_init (vod/mp4/mp4_format.c:40-77): format
    /// identification, then arm the moov-finder state (MAX_MOOV_START_READS = 4
    /// probes past mdat).
    pub fn init_metadata_reader_impl(
        &self,
        buf: &[u8],
        max_metadata_size: u64,
    ) -> Result<Box<dyn MetadataReader>, Error> {
        if !identify(buf) {
            return Err(ERR_NOT_THIS_FORMAT.clone());
        }
        let mut max_moov = max_metadata_size;
        if max_moov == 0 {
            max_moov = MAX_MOOV_SIZE_DEFAULT;
        }
        Ok(Box::new(Mp4MetadataReader {
            max_moov_size: max_moov,
            moov_start_reads: media::MAX_MOOV_START_READS as i64,
            state: MrState::Header,
            ftyp: Vec::new(),
            moov_size: 0,
            saw_moof: false,
        }))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MrState {
    /// Locating moov, may need follow-up reads.
    Header,
    /// Moov located, reading its body.
    Data,
}

/// Ports mp4_read_metadata_state_t + mp4_metadata_reader_read
/// (vod/mp4/mp4_format.c:14-21,80-247).
pub struct Mp4MetadataReader {
    max_moov_size: u64,
    moov_start_reads: i64,
    state: MrState,
    /// Captured ftyp payload (brand check for the mp42 quirk).
    ftyp: Vec<u8>,
    moov_size: u64,
    /// Top-level moof seen: fragmented input, reject.
    saw_moof: bool,
}

pub fn scan_saw_moof(buf: &[u8]) -> bool {
    let mut saw = false;
    let _ = walk_atoms(buf, 0, false, |a| {
        if a.is(b"moof") {
            saw = true;
            return Err(ERR_STOP_WALK.clone());
        }
        Ok(())
    });
    saw
}

/// Reports whether [off, off+size) fits inside buf WITHOUT overflow. A 64-bit
/// atom size can be arbitrarily large: the fuzz corpus produced
/// 0x8b00000000000000 for a 16-byte file, and `off+int64(size)` then wraps
/// negative, so a naive `off+size <= len(buf)` guard passes and the subsequent
/// slice panics with a negative bound (measured: reader.go ftyp capture, "slice
/// bounds out of range [:-8417174720030429136]"). Comparing size against
/// len(buf) FIRST keeps the subtraction safe.
pub fn atom_within(buf: &[u8], off: i64, size: i64) -> bool {
    size >= 0 && off >= 0 && size <= buf.len() as i64 && off <= buf.len() as i64 - size
}

type ReadOut = (Vec<Vec<u8>>, ReadRequest, Result<(), Error>);

fn fail(e: Error) -> ReadOut {
    (Vec::new(), ReadRequest::default(), Err(e))
}

impl Mp4MetadataReader {
    /// Ports mp4_metadata_reader_read (vod/mp4/mp4_format.c:80-247).
    /// port of mp4_metadata_reader_read (vod/mp4/mp4_format.c:80)
    /// It returns the [ftyp, moov] parts on success, or (req, ERR_AGAIN) when the
    /// caller must perform another read first. moov discovery: a direct hit for
    /// faststart files, else up to MAX_MOOV_START_READS follow-up reads past mdat
    /// using its DECLARED size (find_atom's scan_end runs past the buffer on
    /// overflow, exactly like context->ptr in the C).
    pub fn read_metadata_impl(&mut self, offset: u64, buf: &[u8]) -> ReadOut {
        if scan_saw_moof(buf) {
            self.saw_moof = true;
        }
        if self.state == MrState::Data {
            // port of mp4_format.c:94-108: the whole moov must be present now.
            if (buf.len() as u64) < self.moov_size {
                return fail(bad_data!(
                    "buffer size {} is smaller than moov size {}",
                    buf.len(),
                    self.moov_size
                ));
            }
            return self.finish(buf, 0, self.moov_size);
        }

        if self.ftyp.is_empty() {
            // port of mp4_format.c:110-146: capture ftyp when fully present. A
            // missing/incomplete ftyp is only a debug log in the C ("ftyp atom
            // not found") — parsing continues. size is uint64 here; a value above
            // MaxInt64 converts negative, and atom_within rejects negative, so the
            // conversion cannot hide an overflow.
            let (off, size, _) = find_atom(buf, b"ftyp");
            if size > 0 && atom_within(buf, off, size as i64) {
                self.ftyp = buf[off as usize..(off + size as i64) as usize].to_vec();
            }
        }

        // port of mp4_format.c:148-160 (mp4_parser_get_moov_atom_info,
        // mp4_parser.c:3010-3028). find_atom never reports walk errors, like the
        // C's "not checking the result ... since we always stop the enumeration".
        let (moov_off, moov_size, scan_end) = find_atom(buf, b"moov");
        if scan_end < 0 {
            return fail(bad_data!("failed to parse any atoms"));
        }
        if moov_size == 0 {
            // port of mp4_format.c:162-188: moov not found in this buffer.
            if scan_end < buf.len() as i64 {
                return fail(bad_data!(
                    "moov start offset {} is smaller than the buffer size {}",
                    scan_end,
                    buf.len()
                ));
            }
            if self.moov_start_reads <= 0 {
                return fail(bad_data!("exhausted all moov read attempts"));
            }
            self.moov_start_reads -= 1;
            return (
                Vec::new(),
                ReadRequest {
                    offset: offset.wrapping_add(scan_end as u64),
                    size: 0,
                    flags: 0,
                },
                Err(ERR_AGAIN.clone()),
            );
        }
        self.moov_size = moov_size;

        // port of mp4_format.c:193-199: moov fully present already (faststart).
        if atom_within(buf, moov_off, moov_size as i64) {
            return self.finish(buf, moov_off, moov_size);
        }

        // port of mp4_format.c:201-215.
        if moov_size > self.max_moov_size {
            return fail(bad_data!(
                "moov size {} exceeds the max {}",
                moov_size,
                self.max_moov_size
            ));
        }
        self.state = MrState::Data;
        (
            Vec::new(),
            ReadRequest {
                offset: offset.wrapping_add(moov_off as u64),
                size: moov_size,
                flags: 0,
            },
            Err(ERR_AGAIN.clone()),
        )
    }

    /// Ports the done: label (vod/mp4/mp4_format.c:217-246): slice the moov
    /// payload, inflate a cmov if needed, reject fragmented input, and hand over
    /// the parts.
    /// port of mp4_metadata_reader_read done-label (vod/mp4/mp4_format.c:217)
    fn finish(&self, buf: &[u8], moov_off: i64, moov_size: u64) -> ReadOut {
        let mut moov = &buf[moov_off as usize..(moov_off as u64 + moov_size) as usize];
        let uncomp = match uncompress_moov(moov, self.max_moov_size) {
            Ok(u) => u,
            Err(e) => return fail(e),
        };
        if let Some((plain, inner_off, inner_size)) = &uncomp {
            moov = &plain[*inner_off as usize..(*inner_off as u64 + *inner_size) as usize];
        }
        if self.saw_moof {
            return fail(ERR_FRAGMENTED.clone());
        }
        (
            vec![self.ftyp.clone(), moov.to_vec()],
            ReadRequest::default(),
            Ok(()),
        )
    }
}

impl MetadataReader for Mp4MetadataReader {
    fn read_metadata(&mut self, offset: u64, buf: &[u8]) -> ReadOut {
        self.read_metadata_impl(offset, buf)
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Go's zlib.NewReader header check (compress/zlib/reader.go): the two header
/// bytes, then the optional preset dictionary id. Returns the Go error text.
fn zlib_header_check(data: &[u8]) -> Result<(), String> {
    if data.len() < 2 {
        return Err("unexpected EOF".to_string());
    }
    let h = ((data[0] as u32) << 8) | data[1] as u32;
    if (data[0] & 0x0f) != 8 || data[0] >> 4 > 7 || h % 31 != 0 {
        return Err("zlib: invalid header".to_string());
    }
    if data[1] & 0x20 != 0 {
        if data.len() < 6 {
            return Err("unexpected EOF".to_string());
        }
        if be32(&data[2..6]) != 1 {
            return Err("zlib: invalid dictionary".to_string());
        }
    }
    Ok(())
}

/// Ports mp4_parser_uncompress_moov (vod/mp4/mp4_parser.c:3444-3566): moov ->
/// cmov -> {dcom, cmvd}; dcom must be zlib, cmvd carries the uncompressed size;
/// inflate and re-find moov in the result. A non-compressed moov returns
/// Ok(None); otherwise (inflated buffer, moov payload offset, moov payload size).
pub fn uncompress_moov(
    moov: &[u8],
    max_moov_size: u64,
) -> Result<Option<(Vec<u8>, i64, u64)>, Error> {
    let mut cmov: Option<AtomInfo> = None;
    let _ = walk_atoms(moov, 0, true, |a| {
        if a.is(b"cmov") {
            cmov = Some(*a);
            return Err(ERR_STOP_WALK.clone());
        }
        Ok(())
    });
    let cmov = match cmov {
        None => return Ok(None),
        Some(c) => c,
    };
    let cmov_payload = cmov.payload(moov);
    let mut dcom: Option<&[u8]> = None;
    let mut cmvd: Option<&[u8]> = None;
    walk_atoms(cmov_payload, 0, true, |a| {
        match &a.name {
            b"dcom" => dcom = Some(a.payload(cmov_payload)),
            b"cmvd" => cmvd = Some(a.payload(cmov_payload)),
            _ => {}
        }
        Ok(())
    })?;
    let (dcom, cmvd) = match (dcom, cmvd) {
        (Some(d), Some(c)) => (d, c),
        // port of mp4_parser.c:3478-3482: corrupt cmov fails later in trak
        // parsing; here it is a non-compressed passthrough.
        _ => return Ok(None),
    };
    if dcom.len() < 4 {
        return Err(bad_data!(
            "uncompress_moov: dcom atom size {} too small",
            dcom.len()
        ));
    }
    if &dcom[..4] != b"zlib" {
        return Err(bad_data!(
            "uncompress_moov: dcom type {} is not zlib",
            crate::gofmt::quote_bytes(&dcom[..4])
        ));
    }
    if cmvd.len() < 4 {
        return Err(bad_data!(
            "uncompress_moov: cmvd atom size {} too small",
            cmvd.len()
        ));
    }
    let alloc_size = be32(&cmvd[..4]) as u64;
    if alloc_size > max_moov_size {
        return Err(bad_data!(
            "uncompress_moov: moov size {} exceeds the max {}",
            alloc_size,
            max_moov_size
        ));
    }
    if let Err(msg) = zlib_header_check(&cmvd[4..]) {
        return Err(bad_data!("uncompress_moov: zlib open failed: {}", msg));
    }
    // Go accepts a preset dictionary whose checksum matches the empty
    // dictionary. Decode the equivalent stream without FDICT; flate2's
    // default backend otherwise rejects all preset dictionaries.
    let compressed = &cmvd[4..];
    let normalized;
    let compressed = if compressed[1] & 0x20 != 0 {
        let cmf = compressed[0];
        let mut flags = compressed[1] & 0xc0;
        let remainder = (((cmf as u16) << 8) | flags as u16) % 31;
        flags |= ((31 - remainder) % 31) as u8;
        normalized = [vec![cmf, flags], compressed[6..].to_vec()].concat();
        normalized.as_slice()
    } else {
        compressed
    };
    let mut zr = flate2::read::ZlibDecoder::new(compressed);
    let mut plain = vec![0u8; alloc_size as usize];
    if let Err(e) = zr.read_exact(&mut plain) {
        let msg = if e.kind() == std::io::ErrorKind::UnexpectedEof {
            "unexpected EOF".to_string()
        } else {
            "flate: corrupt input before offset 0".to_string()
        };
        return Err(bad_data!("uncompress_moov: uncompress failed: {}", msg));
    }
    let (off, size, _) = find_atom(&plain, b"moov");
    if size == 0 {
        return Err(bad_data!("uncompress_moov: failed to find moov atom"));
    }
    Ok(Some((plain, off, size)))
}

#[cfg(test)]
mod zlib_header_tests {
    use super::zlib_header_check;

    #[test]
    fn accepts_go_empty_preset_dictionary() {
        use std::io::Write;
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        let plain = b"\0\0\0\x10moov\0\0\0\x08free";
        encoder.write_all(plain).unwrap();
        let mut compressed = encoder.finish().unwrap();
        let cmf = compressed[0];
        let mut flags = (compressed[1] & 0xc0) | 0x20;
        flags |= ((31 - (((cmf as u16) << 8 | flags as u16) % 31)) % 31) as u8;
        compressed[1] = flags;
        compressed.splice(2..2, 1u32.to_be_bytes());
        let make_box = |name: &[u8; 4], payload: &[u8]| {
            let mut result = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
            result.extend_from_slice(name);
            result.extend_from_slice(payload);
            result
        };
        let mut cmvd = (plain.len() as u32).to_be_bytes().to_vec();
        cmvd.extend(compressed);
        let mut children = make_box(b"dcom", b"zlib");
        children.extend(make_box(b"cmvd", &cmvd));
        let cmov = make_box(b"cmov", &children);
        let (result, off, size) = super::uncompress_moov(&cmov, 100).unwrap().unwrap();
        assert_eq!(result, plain);
        assert_eq!((off, size), (8, 8));
    }

    #[test]
    fn rejects_window_sizes_larger_than_go_accepts() {
        // The checksum is valid, but CINFO=8 exceeds the zlib window limit.
        assert_eq!(
            zlib_header_check(&[0x88, 0x1c]).unwrap_err(),
            "zlib: invalid header"
        );
        assert!(zlib_header_check(&[0x78, 0x9c]).is_ok());
    }
}
