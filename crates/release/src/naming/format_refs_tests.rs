use super::{nameable, Config, FormatRef};

fn config() -> Config {
    Config {
        movie_file: "{Movie Title} {Custom Format:HDR} {[Custom Formats:-HDR,DV]}".into(),
        standard_episode: "{Series Title} {Custom Formats:hdr, Atmos}".into(),
        ..Config::default()
    }
}

#[test]
fn the_refs_list_every_named_format_with_its_pattern() {
    let refs = config().format_refs();
    let got: Vec<(&str, &str)> = refs.iter().map(|r| (r.field, r.name.as_str())).collect();
    assert_eq!(
        got,
        [
            ("standard_episode", "hdr"),
            ("standard_episode", "Atmos"),
            ("movie_file", "HDR"),
            ("movie_file", "HDR"),
            ("movie_file", "DV"),
        ]
    );
    assert!(config().names_format("Hdr"));
    assert!(!config().names_format("HDR10"));
    assert_eq!(
        Config::default().format_refs(),
        Vec::<FormatRef>::new(),
        "the defaults name no format"
    );
}

#[test]
fn a_rename_rewrites_every_ref_and_keeps_the_rest() {
    let mut c = config();
    assert!(c.rename_format("HDR", "HDR10 Plus"));
    assert_eq!(
        c.movie_file,
        "{Movie Title} {Custom Format:HDR10 Plus} {[Custom Formats:-HDR10 Plus,DV]}"
    );
    assert_eq!(
        c.standard_episode,
        "{Series Title} {Custom Formats:HDR10 Plus,Atmos}"
    );
    assert!(!c.names_format("HDR"));
    // A name no pattern uses changes nothing.
    assert!(!c.rename_format("Remux", "Remux 2"));
}

#[test]
fn only_names_the_token_grammar_reads_are_nameable() {
    for ok in ["HDR", "DV HDR10", "x265+", "Not-Remux", "4K"] {
        assert!(nameable(ok), "{ok}");
    }
    for bad in ["", "DV/HDR", "A,B", "-HDR", "HDR-", "Café", " HDR"] {
        assert!(!nameable(bad), "{bad}");
    }
}
