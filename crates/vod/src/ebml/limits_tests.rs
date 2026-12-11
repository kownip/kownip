use super::*;

// TestElementSizeCaps pins the per-type size caps from ebml_max_sizes[]
// (vod/mkv/ebml.c:31-38), enforced in ebml_parse_element
// (vod/mkv/ebml.c:222-234): UINT/FLOAT 8, STRING 16MB, BINARY 256MB, MASTER
// uncapped. Every violation is VOD_BAD_DATA (HTTP 404).
//
// The over-cap cases use a cursor whose End runs past the backing buffer so
// the size passes the scope check and reaches the cap check without a 16MB
// allocation; the controls use small real buffers and parse for real.

// 8-byte VInt size encoding of v (marker-stripped value == v).
fn size8(v: u64) -> Vec<u8> {
    vec![
        0x01,
        (v >> 48) as u8,
        (v >> 40) as u8,
        (v >> 32) as u8,
        (v >> 24) as u8,
        (v >> 16) as u8,
        (v >> 8) as u8,
        v as u8,
    ]
}

#[test]
fn element_size_caps_string_over() {
    let b = size8(MAX_STRING_SIZE + 1);
    let mut c = Cursor {
        buf: &b,
        pos: 0,
        end: 1 << 30,
    };
    let mut s = Spec::typed(0x86, Type::String);
    let e = c.parse_element(Some(&mut s)).unwrap_err();
    assert!(
        e.is(&ERR_BAD_DATA),
        "16MB+1 string: expected ErrBadData, got {e}"
    );
}

#[test]
fn element_size_caps_string_at() {
    let mut buf = vec![0xE4u8]; // 1-byte size 100
    buf.extend_from_slice(&[0u8; 100]);
    let got = std::cell::Cell::new(0usize);
    let mut c = Cursor::over(&buf);
    let mut s = Spec::string(0x86, |v| got.set(v.str.len()));
    c.parse_element(Some(&mut s))
        .expect("100B string must parse");
    assert_eq!(got.get(), 100);
}

#[test]
fn element_size_caps_binary_over() {
    let b = size8(MAX_BINARY_SIZE + 1);
    let mut c = Cursor {
        buf: &b,
        pos: 0,
        end: 1 << 31,
    };
    let mut s = Spec::typed(0x63A2, Type::Binary);
    let e = c.parse_element(Some(&mut s)).unwrap_err();
    assert!(
        e.is(&ERR_BAD_DATA),
        "256MB+1 binary: expected ErrBadData, got {e}"
    );
}

#[test]
fn element_size_caps_uint_over() {
    let b = [0x89]; // 1-byte size 9
    let mut c = Cursor {
        buf: &b,
        pos: 0,
        end: 100,
    };
    let mut s = Spec::typed(0xD7, Type::Uint);
    let e = c.parse_element(Some(&mut s)).unwrap_err();
    assert!(
        e.is(&ERR_BAD_DATA),
        "9-byte uint: expected ErrBadData, got {e}"
    );
}

#[test]
fn element_size_caps_uint_at() {
    let buf = [0x88, 1, 2, 3, 4, 5, 6, 7, 8]; // 1-byte size 8
    let got = std::cell::Cell::new(0u64);
    let mut c = Cursor::over(&buf);
    let mut s = Spec::uint(0xD7, |v| got.set(v.uint));
    c.parse_element(Some(&mut s))
        .expect("8-byte uint must parse");
    assert_eq!(got.get(), 0x0102030405060708);
}

#[test]
fn element_size_caps_float_over() {
    let b = [0x89]; // 1-byte size 9
    let mut c = Cursor {
        buf: &b,
        pos: 0,
        end: 100,
    };
    let mut s = Spec::typed(0x4489, Type::Float);
    let e = c.parse_element(Some(&mut s)).unwrap_err();
    assert!(
        e.is(&ERR_BAD_DATA),
        "9-byte float: expected ErrBadData, got {e}"
    );
}

#[test]
fn element_size_caps_float_at() {
    let mut buf = vec![0x88]; // 1-byte size 8
    buf.extend(12000.0f64.to_be_bytes());
    let got = std::cell::Cell::new(0f64);
    let mut c = Cursor::over(&buf);
    let mut s = Spec::float(0x4489, |v| got.set(v.float));
    c.parse_element(Some(&mut s))
        .expect("8-byte float must parse");
    assert_eq!(got.get(), 12000.0);
}
