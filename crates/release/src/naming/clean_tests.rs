//! Cleaning helpers: CleanFilenameFixture (both apps), colon formats,
//! reserved device names, diacritics, byte truncation and the title helpers.

use super::ColonFormat;

#[test]
fn colon_codes_round_trip() {
    for code in 0..=5u8 {
        let c = ColonFormat::from_code(code, "x").unwrap();
        assert_eq!(c.code(), code);
    }
    assert_eq!(ColonFormat::from_code(6, ""), None);
    assert_eq!(ColonFormat::default(), ColonFormat::Smart);
}
