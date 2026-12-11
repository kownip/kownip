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
