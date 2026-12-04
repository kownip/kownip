use std::collections::HashSet;

use super::*;

#[test]
fn a_code_has_its_length_and_only_alphabet_symbols() {
    let alphabet = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    for len in [0, 1, 10, 200] {
        let c = code(alphabet, len);
        assert_eq!(c.len(), len);
        assert!(c.bytes().all(|b| alphabet.contains(&b)), "{c}");
    }
    let odd = b"abcdefg";
    let c = code(odd, 500);
    assert!(c.bytes().all(|b| odd.contains(&b)), "{c}");
    assert_eq!(c.bytes().collect::<HashSet<_>>().len(), odd.len());
}

#[test]
fn a_uuid_is_version_4_with_the_rfc_variant() {
    let mut seen = HashSet::new();
    for _ in 0..100 {
        let id = uuid_v4();
        assert_eq!(id.len(), 36, "{id}");
        let groups: Vec<&str> = id.split('-').collect();
        assert_eq!(
            groups.iter().map(|g| g.len()).collect::<Vec<_>>(),
            [8, 4, 4, 4, 12],
            "{id}"
        );
        assert!(
            id.chars()
                .all(|c| c == '-' || matches!(c, '0'..='9' | 'a'..='f')),
            "{id}"
        );
        assert_eq!(&id[14..15], "4", "{id}");
        assert!(matches!(&id[19..20], "8" | "9" | "a" | "b"), "{id}");
        assert!(seen.insert(id));
    }
}

#[test]
fn hex_and_bytes_have_their_length() {
    assert_eq!(hex(16).len(), 32);
    assert!(hex(16).chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
    assert_eq!(hex(0), "");
    assert_ne!(bytes::<32>(), [0u8; 32]);
}
