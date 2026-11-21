//! Cleaning helpers: CleanFilenameFixture (both apps), colon formats,
//! reserved device names, diacritics, byte truncation and the title helpers.

use super::clean::*;
use super::ColonFormat;

#[test]
fn clean_file_name_defaults() {
    let cases = [
        (
            "Law & Order: Criminal Intent - S10E07 - Icarus [HDTV-720p]",
            "Law & Order - Criminal Intent - S10E07 - Icarus [HDTV-720p]",
        ),
        (".hack s01e01", "hack s01e01"),
        (
            " Series Title - S01E01 - Episode Title",
            "Series Title - S01E01 - Episode Title",
        ),
        (
            "Series Title - S01E01 - Episode Title ",
            "Series Title - S01E01 - Episode Title",
        ),
        (
            "Mission: Impossible - no [HDTV-720p]",
            "Mission - Impossible - no [HDTV-720p]",
        ),
        (".45 (2006)", "45 (2006)"),
        (" The Movie Title", "The Movie Title"),
        ("The Movie Title ", "The Movie Title"),
        (" The Movie Title ", "The Movie Title"),
        ("a\\b/c<d>e?f*g|h\"i", "a+b+cde!f-ghi"),
        ("trailing dot.", "trailing dot."),
    ];
    for (input, want) in cases {
        assert_eq!(clean_file_name_default(input), want, "{input}");
        assert_eq!(
            clean_file_name(input, true, &ColonFormat::Smart),
            want,
            "{input}"
        );
    }
}

#[test]
fn colon_formats() {
    let cases = [
        (ColonFormat::Smart, "A - B-C"),
        (ColonFormat::Delete, "A BC"),
        (ColonFormat::Dash, "A- B-C"),
        (ColonFormat::SpaceDash, "A - B -C"),
        (ColonFormat::SpaceDashSpace, "A -  B - C"),
        (ColonFormat::Custom("꞉".into()), "A꞉ B꞉C"),
        (ColonFormat::Custom(String::new()), "A BC"),
    ];
    for (colon, want) in cases {
        assert_eq!(clean_file_name("A: B:C", true, &colon), want, "{colon:?}");
    }
    // Replace off: colons and bad characters are removed whatever the format.
    assert_eq!(
        clean_file_name("A: B:C?*", false, &ColonFormat::Dash),
        "A BC"
    );
}

#[test]
fn colon_codes_round_trip() {
    for code in 0..=5u8 {
        let c = ColonFormat::from_code(code, "x").unwrap();
        assert_eq!(c.code(), code);
    }
    assert_eq!(ColonFormat::from_code(6, ""), None);
    assert_eq!(ColonFormat::default(), ColonFormat::Smart);
}

#[test]
fn reserved_device_names() {
    let cases = [
        ("CON.S01E01", "CON_S01E01"),
        ("con.x", "con_x"),
        ("Com1.Sat", "Com1_Sat"),
        ("LPT9.a.b", "LPT9_a.b"),
        ("AUX.", "AUX_"),
        ("NUL.mkv", "NUL_mkv"),
        ("PRN.a", "PRN_a"),
        ("COM0.a", "COM0.a"),
        ("Console.a", "Console.a"),
        ("x.CON.a", "x.CON.a"),
    ];
    for (input, want) in cases {
        assert_eq!(replace_reserved_device_names(input), want, "{input}");
    }
}

#[test]
fn diacritics() {
    let cases = [
        ("Beyoncé", "Beyonce"),
        ("Ütopya", "Utopya"),
        ("Æon", "AEon"),
        ("Jæg", "Jaeg"),
        ("Øresund", "Oresund"),
        ("Straße", "Strasse"),
        ("좀비버스", "좀비버스"),
        ("Łódź", "Lodz"),
        ("plain", "plain"),
    ];
    for (input, want) in cases {
        assert_eq!(remove_diacritics(input), want, "{input}");
    }
}

#[test]
fn byte_truncation() {
    assert_eq!(truncate_bytes("hello", 10), "hello");
    assert_eq!(truncate_bytes("hello", 3), "hel");
    assert_eq!(truncate_bytes("héllo", 2), "h");
    assert_eq!(truncate_bytes("héllo", 3), "hé");
    assert_eq!(truncate_bytes("hello", -1), "");
    assert_eq!(truncate_bytes("좀비", 4), "좀");
    assert_eq!(utf16_len("좀비"), 2);
    assert_eq!(byte_count("좀비"), 6);
}

#[test]
fn separator_cleanup() {
    assert_eq!(collapse_separators("a..b--c__d  e"), "a.b-c_d e");
    assert_eq!(collapse_separators("a.-.b"), "a.-.b");
    assert_eq!(trim_trailing_separators("abc - ._"), "abc");
    assert_eq!(clean_folder_name(" .a..b. "), "a.b");
}

#[test]
fn title_helpers() {
    assert_eq!(title_the("the mist"), "mist, the");
    assert_eq!(title_the("Theodore"), "Theodore");
    assert_eq!(title_the_radarr(None), "");
    assert_eq!(title_the_radarr(Some(" ")), "");
    assert_eq!(clean_title_the_radarr(None), "");
    assert_eq!(title_year("Castle", 2009), "Castle (2009)");
    assert_eq!(title_year("Castle (2009)", 2010), "Castle (2009)");
    assert_eq!(title_year("Castle", 0), "Castle");
    assert_eq!(
        clean_title_the_year("The Flash (2014)", 2010),
        "Flash, The 2014"
    );
    assert_eq!(title_without_year("Castle (2009)"), "Castle ");
    assert_eq!(title_without_year("Castle (2009) x"), "Castle (2009) x");
    let first = [
        ("", ""),
        ("a", "A"),
        ("!", "_"),
        ("!!x", "_"),
        ("¡é", "E"),
        ("æ", "A"),
        ("3", "3"),
    ];
    for (input, want) in first {
        assert_eq!(title_first_character(input), want, "{input}");
    }
}

#[test]
fn clean_title_rules() {
    let cases = [
        ("Rock & Roll", "Rock and Roll"),
        ("a/b", "a b"),
        ("a - b", "a  b"),
        ("a = b", "a  b"),
        ("a @ b", "a  b"),
        ("@ start", "@ start"),
        ("end ?", "end "),
        ("what?", "what"),
        ("x, y", "x y"),
        ("Rock'n'Roll", "Rock'n'Roll"),
        ("It's", "It's"),
        ("It's here", "Its here"),
        ("you're it", "youre it"),
        ("they've it", "theyve it"),
        ("x:", "x"),
        ("{a}[b](c)", "abc"),
        ("a ^ b $ c", "a ^ b $ c"),
    ];
    for (input, want) in cases {
        assert_eq!(clean_title(input), want, "{input}");
    }
}
