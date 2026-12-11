//! Token grammar, truncation, number formats and token parsing.

use super::pattern::*;

#[test]
fn number_formats() {
    let cases: [(u32, Option<&str>, &str); 16] = [
        (6, None, "6"),
        (6, Some("0"), "6"),
        (6, Some("00"), "06"),
        (15, Some("0000"), "0015"),
        (123, Some("00"), "123"),
        (0, Some("#"), ""),
        (0, Some("0"), "0"),
        (5, Some("D3"), "005"),
        (5, Some("d"), "5"),
        (255, Some("X"), "FF"),
        (255, Some("x4"), "00ff"),
        (5, Some("G"), "5"),
        (5, Some("F1"), "5.0"),
        (1234, Some("N0"), "1,234"),
        (6, Some("#0"), "6"),
        (6, Some("0#"), "06"),
    ];
    for (v, f, want) in cases {
        assert_eq!(format_number(v, f), want, "{v} {f:?}");
    }
    assert_eq!(replace_number_token("{episode:00}", 6), "06");
    assert_eq!(replace_number_token("{season}", 6), "6");
}
