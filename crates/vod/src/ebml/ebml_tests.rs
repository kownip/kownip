use super::*;
use std::cell::{Cell, RefCell};

// VInt vectors: first byte's MSB position sets the length (ebml.c:55-97).
#[test]
fn read_num_lengths() {
    struct Tc {
        name: &'static str,
        buf: Vec<u8>,
        max_size: usize,
        strip_bit: bool,
        want: u64,
        want_bytes: usize,
    }
    let cases = vec![
        // IDs keep the marker bit (remove_first_bit=0).
        Tc {
            name: "id-1byte",
            buf: vec![0xA3],
            max_size: 4,
            strip_bit: false,
            want: 0xA3,
            want_bytes: 1,
        },
        Tc {
            name: "id-4byte",
            buf: vec![0x1A, 0x45, 0xDF, 0xA3],
            max_size: 4,
            strip_bit: false,
            want: 0x1A45DFA3,
            want_bytes: 4,
        },
        // Sizes strip it (remove_first_bit=1).
        Tc {
            name: "size-1byte",
            buf: vec![0xA3],
            max_size: 8,
            strip_bit: true,
            want: 0x23,
            want_bytes: 1,
        },
        Tc {
            name: "size-value-1",
            buf: vec![0x81],
            max_size: 8,
            strip_bit: true,
            want: 0x01,
            want_bytes: 1,
        },
        Tc {
            name: "size-2byte",
            buf: vec![0x40, 0x2A],
            max_size: 8,
            strip_bit: true,
            want: 0x2A,
            want_bytes: 2,
        },
        Tc {
            name: "size-8byte",
            buf: vec![0x01, 0x00, 0x00, 0x00, 0x00, 0x30, 0xDB, 0xB1],
            max_size: 8,
            strip_bit: true,
            want: 0x30DBB1,
            want_bytes: 8,
        },
    ];
    for tc in cases {
        let mut c = Cursor::over(&tc.buf);
        let (got, n) = c
            .read_num(tc.max_size, tc.strip_bit)
            .unwrap_or_else(|e| panic!("{}: ReadNum: {e}", tc.name));
        assert!(
            got == tc.want && n == tc.want_bytes,
            "{}: got ({got:x}, {n}), want ({:x}, {})",
            tc.name,
            tc.want,
            tc.want_bytes
        );
    }
}

#[test]
fn read_num_limits() {
    // A 4-byte ID read with max_size 4 is fine; with 3 it fails (ebml.c:74-79).
    let b = [0x1A, 0x45, 0xDF, 0xA3];
    let mut c = Cursor {
        buf: &b,
        pos: 0,
        end: 4,
    };
    let e = c.read_num(3, false).unwrap_err();
    assert!(e.is(&ERR_BAD_DATA), "expected ErrBadData, got {e}");
    // Truncated input fails.
    let b = [0x1A, 0x45];
    let mut c = Cursor {
        buf: &b,
        pos: 0,
        end: 2,
    };
    let e = c.read_num(4, false).unwrap_err();
    assert!(e.is(&ERR_BAD_DATA), "expected ErrBadData, got {e}");
}

#[test]
fn unknown_size() {
    // is_unknown_size takes the marker-stripped value: 1-byte 0xFF strips to
    // 0x7F, 8-byte 0x01+0xFF*7 strips to 2^56-1 (ebml.h:8).
    assert!(
        is_unknown_size(0x7F, 1),
        "stripped 0x7F/1 should be unknown"
    );
    assert!(
        is_unknown_size(0xFFFFFFFFFFFFFF, 8),
        "8-byte all-ones should be unknown"
    );
    assert!(!is_unknown_size(0x30DBB1, 8), "0x30DBB1/8 should be known");
    // Unknown size consumes the rest of the scope (ebml.c:115-118).
    let b = [0xFF, 1, 2, 3];
    let mut c = Cursor {
        buf: &b,
        pos: 0,
        end: 4,
    };
    assert_eq!(c.read_size(false).unwrap(), 3);
    // Known size larger than the scope fails without truncate (ebml.c:131-134).
    let b = [0x8A, 1, 2];
    let mut c = Cursor {
        buf: &b,
        pos: 0,
        end: 3,
    };
    let e = c.read_size(false).unwrap_err();
    assert!(e.is(&ERR_BAD_DATA), "expected ErrBadData, got {e}");
    // ... and clamps with truncate (EBML_TRUNCATE_SIZE, ebml.c:125-129).
    let mut c = Cursor {
        buf: &b,
        pos: 0,
        end: 3,
    };
    assert_eq!(c.read_size(true).unwrap(), 2);
}

#[test]
fn float() {
    // Duration 12000.0 as big-endian float64 (ebml.c:154: Matroska is big-endian).
    let b = [0x40, 0xC7, 0x70, 0x00, 0x00, 0x00, 0x00, 0x00];
    let c = Cursor {
        buf: &b,
        pos: 0,
        end: 8,
    };
    assert_eq!(c.read_float(8).unwrap(), 12000.0);
    // float32 round-trips through the same byte-swap.
    let bits = 1.5f32.to_bits();
    let buf = [
        (bits >> 24) as u8,
        (bits >> 16) as u8,
        (bits >> 8) as u8,
        bits as u8,
    ];
    let c = Cursor {
        buf: &buf,
        pos: 0,
        end: 4,
    };
    assert_eq!(c.read_float(4).unwrap(), 1.5);
    // Size 0 yields 0; anything else is bad data (ebml.c:162,189-193).
    let c = Cursor {
        buf: &[],
        pos: 0,
        end: 0,
    };
    assert_eq!(c.read_float(0).unwrap(), 0.0);
    let e = c.read_float(2).unwrap_err();
    assert!(e.is(&ERR_BAD_DATA), "expected ErrBadData, got {e}");
}

#[test]
fn master_walk_skips_unknown() {
    // Info with TimecodeScale=1000000, an unknown Void element, and Duration.
    // Unknown IDs are skipped safely by size (ebml.c:304-335 + ParseSingle).
    let buf = [
        0x2A, 0xD7, 0xB1, 0x83, 0x0F, 0x42, 0x40, // TimecodeScale=1000000
        0xEC, 0x84, 0x00, 0x00, 0x00, 0x00, // Void (unknown to this table), size 4
        0x44, 0x89, 0x88, 0x40, 0xC7, 0x70, 0x00, 0x00, 0x00, 0x00, 0x00, // Duration=12000.0
    ];
    let timescale = Cell::new(0u64);
    let duration = Cell::new(0f64);
    let mut specs = vec![
        Spec::uint(0x2AD7B1, |v| timescale.set(v.uint)),
        Spec::float(0x4489, |v| duration.set(v.float)),
    ];
    let mut c = Cursor::over(&buf);
    c.parse_master(&mut specs).expect("ParseMaster");
    assert!(
        timescale.get() == 1000000 && duration.get() == 12000.0,
        "got ({}, {})",
        timescale.get(),
        duration.get()
    );
}

#[test]
fn parse_header() {
    // Minimal EBML header with doctype "matroska", from the corpus files' shape.
    let mut buf: Vec<u8> = vec![
        0x1A, 0x45, 0xDF, 0xA3, 0xA3, // EBML header, size 0x23=35
        0x42, 0x86, 0x81, 0x01, // EBMLVersion=1
        0x42, 0xF7, 0x81, 0x01, // EBMLReadVersion=1
        0x42, 0xF2, 0x81, 0x04, // EBMLMaxIDLength=4
        0x42, 0xF3, 0x81, 0x08, // EBMLMaxSizeLength=8
        0x42, 0x82, 0x88, // DocType
    ];
    buf.extend_from_slice(b"matroska");
    buf.extend_from_slice(&[
        0x42, 0x87, 0x81, 0x02, // DocTypeVersion=2
        0x42, 0x85, 0x81, 0x02, // DocTypeReadVersion=2
    ]);
    {
        let mut c = Cursor::over(&buf);
        let h = c.parse_header().expect("ParseHeader");
        assert_eq!(std::str::from_utf8(h.doc_type).unwrap(), "matroska");
    }
    // Version > 1 is rejected (ebml.c:371-380).
    buf[9] = 0x02;
    let mut c = Cursor::over(&buf);
    let e = c.parse_header().unwrap_err();
    assert!(e.is(&ERR_BAD_DATA), "expected ErrBadData, got {e}");
}

// ReadElementHeader reads id and size without the payload: a 4-byte id with a
// 1-byte size, an 8-byte unknown size, and a header cut short.
#[test]
fn read_element_header_cases() {
    let h = read_element_header(&[0x1F, 0x43, 0xB6, 0x75, 0x84, 0x00, 0x00, 0x01, 0x02])
        .expect("Cluster header");
    assert!(
        h.id == 0x1F43B675 && h.size == 4 && !h.unknown && h.len == 5,
        "Cluster header = {h:?}, want id 0x1F43B675 size 4 len 5"
    );

    let h = read_element_header(&[
        0x18, 0x53, 0x80, 0x67, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    ])
    .expect("unknown-size Segment header");
    assert!(
        h.unknown && h.len == 12,
        "Segment header = {h:?}, want unknown size, len 12"
    );

    let e = read_element_header(&[0x1F, 0x43, 0xB6]).unwrap_err();
    assert!(
        e.is(&ERR_BAD_DATA),
        "truncated header error = {e}, want ErrBadData"
    );
}

// FuzzEBML seeds, run as plain tests: any input must parse or fail with
// ErrBadData — a panic, a hang, or any other error class fails the run.
fn fuzz_one(data: &[u8]) {
    let n = Cell::new(0usize);
    let nr = &n;
    let mut specs = vec![
        Spec::uint(0x2AD7B1, |v| nr.set(nr.get().wrapping_add(v.uint as usize))),
        Spec::float(0x4489, |_| nr.set(nr.get() + 1)),
        Spec::string(0x86, |v| nr.set(nr.get() + v.str.len())),
        Spec::binary(0x63A2, |v| nr.set(nr.get() + v.str.len())),
        Spec::master(0xAE, vec![Spec::uint(0xD7, |_| nr.set(nr.get() + 1))]),
        Spec::custom(0xBB, |c, end| {
            nr.set(nr.get() + (end - c.pos));
            Ok(())
        }),
    ];
    let mut c = Cursor::over(data);
    if let Err(e) = c.parse_master(&mut specs) {
        assert!(e.is(&ERR_BAD_DATA), "undocumented error class: {e}");
    }
    let _ = RefCell::new(0);
}

#[test]
fn fuzz_ebml_seeds() {
    fuzz_one(&[0x2A, 0xD7, 0xB1, 0x83, 0x0F, 0x42, 0x40]);
    fuzz_one(&[0x1A, 0x45, 0xDF, 0xA3, 0xA3]);
    fuzz_one(&[0xFF, 0xFF, 0xFF, 0xFF]);
}
