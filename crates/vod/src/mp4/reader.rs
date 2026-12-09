use std::any::Any;
use std::{ffi::OsStr, io::Read, os::unix::ffi::OsStrExt};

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
/// exceeds the max"). ffmpeg writes about 13 bytes for a frame: the moov of 24
/// hours with 60 fps video and three AAC tracks has 230 to 290 MB.
pub const MAX_MOOV_SIZE_DEFAULT: u64 = 512 << 20;
/// Caps a moov that is stored compressed: 64 KB can inflate to this.
const MAX_INFLATED_MOOV_SIZE: u64 = 64 << 20;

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
/// atom size can be arbitrarily large (the fuzz corpus produced
/// 0x8b00000000000000 for a 16-byte file), so `off + size` can wrap. Comparing
/// size against len(buf) FIRST keeps the subtraction safe.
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
                    offset: offset + scan_end as u64,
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
                offset: offset + moov_off as u64,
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
        let uncomp = match uncompress_moov(moov, self.max_moov_size.min(MAX_INFLATED_MOOV_SIZE)) {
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
            "uncompress_moov: dcom type {:?} is not zlib",
            OsStr::from_bytes(&dcom[..4])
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
    // One byte over the size shows a longer stream, and makes the decoder reach
    // the checksum of a correct one.
    let mut plain = Vec::new();
    flate2::read::ZlibDecoder::new(&cmvd[4..])
        .take(alloc_size + 1)
        .read_to_end(&mut plain)
        .map_err(|e| bad_data!("uncompress_moov: uncompress failed: {}", e))?;
    if plain.len() as u64 != alloc_size {
        return Err(bad_data!(
            "uncompress_moov: the data does not have the declared size {}",
            alloc_size
        ));
    }
    let (off, size, _) = find_atom(&plain, b"moov");
    if size == 0 {
        return Err(bad_data!("uncompress_moov: failed to find moov atom"));
    }
    if !atom_within(&plain, off, size as i64) {
        return Err(bad_data!(
            "uncompress_moov: moov size {} is over the uncompressed size {}",
            size,
            plain.len()
        ));
    }
    Ok(Some((plain, off, size)))
}

#[cfg(test)]
mod uncompress_tests {
    use super::*;
    use crate::mkv::repack::zlib;

    const PLAIN: &[u8] = b"\0\0\0\x10moov\0\0\0\x08free";

    fn uncompress(size: u32, stream: &[u8]) -> Result<Option<(Vec<u8>, i64, u64)>, Error> {
        let atom = |name: &[u8; 4], payload: &[u8]| {
            let size = (payload.len() as u32 + 8).to_be_bytes();
            [&size, &name[..], payload].concat()
        };
        let cmvd = [&size.to_be_bytes(), stream].concat();
        let children = [atom(b"dcom", b"zlib"), atom(b"cmvd", &cmvd)].concat();
        uncompress_moov(&atom(b"cmov", &children), 1 << 20)
    }

    fn refused(size: u32, stream: &[u8]) -> bool {
        uncompress(size, stream).is_err_and(|e| e.is(&ERR_BAD_DATA))
    }

    #[test]
    fn reads_a_whole_stream() {
        let size = PLAIN.len() as u32;
        let want = Some((PLAIN.to_vec(), 8, 8));
        let mut stream = zlib(PLAIN);
        assert_eq!(uncompress(size, &stream).unwrap(), want);
        stream.extend(b"trailing");
        assert_eq!(uncompress(size, &stream).unwrap(), want);
    }

    #[test]
    fn refuses_a_wrong_size() {
        let stream = zlib(PLAIN);
        let size = PLAIN.len() as u32;
        for wrong in [0, 1, size - 1, size + 1, 1 << 20, (1 << 20) + 1, u32::MAX] {
            assert!(refused(wrong, &stream), "{wrong}");
        }
        let bomb = zlib(&vec![0; 8 << 20]);
        assert!(refused(size, &bomb));
        assert!(refused(1 << 20, &bomb));
    }

    #[test]
    fn refuses_an_inner_moov_that_runs_past_the_data() {
        for plain in [
            &b"\0\0\0\x11moov\0\0\0\x08free"[..],
            b"\0\0\0\x01moov\x7f\xff\xff\xff\xff\xff\xff\xff",
            b"\0\0\0\x01moov\xff\xff\xff\xff\xff\xff\xff\xff",
        ] {
            assert!(refused(plain.len() as u32, &zlib(plain)), "{plain:?}");
        }
    }

    #[test]
    fn refuses_a_damaged_stream() {
        let stream = zlib(PLAIN);
        let size = PLAIN.len() as u32;
        for end in 0..stream.len() {
            assert!(refused(size, &stream[..end]), "cut at {end}");
        }
        let mut checksum = stream.clone();
        *checksum.last_mut().unwrap() ^= 1;
        assert!(refused(size, &checksum));
        // A window over 32 KiB, and a preset dictionary.
        for header in [[0x88, 0x1c], [0x78, 0xbb]] {
            let bad = [&header, &stream[2..]].concat();
            assert!(refused(size, &bad), "{header:x?}");
        }
    }
}
