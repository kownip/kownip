use std::collections::HashMap;
use std::io::Write as _;

use sha2::{Digest, Sha256};

use super::chapters::{from_media_info, kind_of};
use super::check::{check, Reject};
use super::eval::{self, Diffs, Harness};
use super::introdb::{self, Index};
use super::plex::{self, Item, ItemKind, Marker, MossFile, PathMap};
use super::resolve::resolve;
use super::{store, Candidate, Kind, Segment, Source};
use crate::platform::db::dbtest::open_test_db;

pub(super) const DUR: i64 = 2_700_000;

fn cand(source: Source, kind: Kind, start: i64, end: Option<i64>, conf: f64) -> Candidate {
    Candidate::new(source, kind, start, end, conf)
}

fn of_kind(segs: &[Segment], kind: Kind) -> Vec<&Segment> {
    segs.iter().filter(|s| s.kind == kind).collect()
}

// ---- resolver order ----

#[test]
fn manual_beats_chapter() {
    let c = vec![
        cand(Source::Chapter, Kind::Intro, 5_000, Some(60_000), 0.9),
        cand(Source::Manual, Kind::Intro, 1_000, Some(2_000), 1.0),
    ];
    let r = resolve(&c, DUR, &[], &[]);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].source, Source::Manual);
}

#[test]
fn chapter_beats_agreement() {
    let c = vec![
        cand(Source::Fingerprint, Kind::Intro, 10_000, Some(70_000), 0.7),
        cand(Source::Introdb, Kind::Intro, 12_000, Some(71_000), 0.6),
        cand(Source::Chapter, Kind::Intro, 9_000, Some(69_000), 0.9),
    ];
    let r = resolve(&c, DUR, &[], &[]);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].source, Source::Chapter);
}

#[test]
fn agreement_beats_lone_detection_and_keeps_the_detection_edges() {
    let c = vec![
        cand(Source::Visual, Kind::Intro, 200_000, Some(260_000), 0.95),
        cand(Source::Fingerprint, Kind::Intro, 10_000, Some(70_000), 0.7),
        cand(Source::Introdb, Kind::Intro, 12_000, Some(71_000), 0.6),
    ];
    let r = resolve(&c, DUR, &[], &[]);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].source, Source::Fingerprint);
    assert_eq!((r[0].start_ms, r[0].end_ms), (10_000, Some(70_000)));
    assert!((r[0].confidence - 0.8).abs() < 1e-9);
}

#[test]
fn detection_beats_community() {
    let c = vec![
        cand(Source::Introdb, Kind::Intro, 300_000, Some(360_000), 1.0),
        cand(Source::Fingerprint, Kind::Intro, 10_000, Some(70_000), 0.5),
    ];
    let r = resolve(&c, DUR, &[], &[]);
    assert_eq!(r[0].source, Source::Fingerprint);
}

#[test]
fn the_most_confident_community_source_wins_without_agreement() {
    let c = vec![
        cand(Source::Introdb, Kind::Intro, 10_000, Some(70_000), 0.6),
        cand(Source::Theintrodb, Kind::Intro, 100_000, Some(160_000), 0.9),
    ];
    let r = resolve(&c, DUR, &[], &[]);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].source, Source::Theintrodb);
}

#[test]
fn plex_is_never_resolved_and_never_counts_as_agreement() {
    let only_plex = vec![cand(Source::Plex, Kind::Intro, 10_000, Some(70_000), 0.8)];
    assert!(resolve(&only_plex, DUR, &[], &[]).is_empty());

    let with_community = vec![
        cand(Source::Plex, Kind::Intro, 10_000, Some(70_000), 0.8),
        cand(Source::Introdb, Kind::Intro, 11_000, Some(70_000), 0.6),
    ];
    let r = resolve(&with_community, DUR, &[], &[]);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].source, Source::Introdb);
    assert!((r[0].confidence - 0.6).abs() < 1e-9, "no agreement boost");
}

#[test]
fn a_candidate_that_fails_the_check_is_not_shown() {
    let c = vec![cand(
        Source::Introdb,
        Kind::Credits,
        1_900_000,
        Some(2_000_000),
        1.0,
    )];
    assert!(resolve(&c, DUR, &[], &[]).is_empty());
}

#[test]
fn locked_segments_are_kept_and_their_kind_not_resolved() {
    let locked = Segment {
        kind: Kind::Intro,
        start_ms: 1_000,
        end_ms: Some(31_000),
        is_final: false,
        source: Source::Manual,
        confidence: 1.0,
        locked: true,
    };
    let c = vec![
        cand(Source::Chapter, Kind::Intro, 5_000, Some(60_000), 0.9),
        cand(Source::Chapter, Kind::Credits, 2_600_000, None, 0.9),
    ];
    let r = resolve(&c, DUR, &[], std::slice::from_ref(&locked));
    assert_eq!(of_kind(&r, Kind::Intro), vec![&locked]);
    assert_eq!(of_kind(&r, Kind::Credits).len(), 1);
}

#[test]
fn a_locked_kind_with_no_segment_stays_empty() {
    let c = vec![
        cand(Source::Chapter, Kind::Intro, 5_000, Some(60_000), 0.9),
        cand(Source::Chapter, Kind::Credits, 2_600_000, None, 0.9),
    ];
    let r = resolve(&c, DUR, &[Kind::Intro], &[]);
    assert!(of_kind(&r, Kind::Intro).is_empty());
    assert_eq!(of_kind(&r, Kind::Credits).len(), 1);
}

#[test]
fn exactly_one_credits_block_is_final() {
    let c = vec![
        cand(
            Source::Introdb,
            Kind::Credits,
            2_500_000,
            Some(2_550_000),
            0.9,
        ),
        cand(Source::Introdb, Kind::Credits, 2_650_000, None, 0.9),
    ];
    let r = resolve(&c, DUR, &[], &[]);
    let credits = of_kind(&r, Kind::Credits);
    assert_eq!(credits.len(), 2);
    assert!(!credits[0].is_final);
    assert!(credits[1].is_final);
}

// ---- file check ----

#[test]
fn check_rejects_out_of_range_and_empty_spans() {
    let at_end = cand(Source::Introdb, Kind::Intro, DUR, None, 1.0);
    assert_eq!(check(&at_end, DUR, &[]), Err(Reject::OutOfRange));
    let negative = cand(Source::Introdb, Kind::Intro, -1, Some(10), 1.0);
    assert_eq!(check(&negative, DUR, &[]), Err(Reject::OutOfRange));
    let past = cand(Source::Introdb, Kind::Intro, 0, Some(DUR + 1_001), 1.0);
    assert_eq!(check(&past, DUR, &[]), Err(Reject::OutOfRange));
    let empty = cand(Source::Introdb, Kind::Intro, 5_000, Some(5_000), 1.0);
    assert_eq!(check(&empty, DUR, &[]), Err(Reject::Empty));
}

#[test]
fn check_clamps_an_end_within_the_slack() {
    let c = cand(Source::Introdb, Kind::Intro, 0, Some(DUR + 500), 1.0);
    assert_eq!(check(&c, DUR, &[]).unwrap().end_ms, Some(DUR));
}

#[test]
fn check_scales_a_pal_speed_up() {
    let reference = (DUR as f64 * 23.976 / 25.0).round() as i64;
    let mut c = cand(Source::Aniskip, Kind::Intro, 100_000, Some(190_000), 1.0);
    c.ref_duration_ms = Some(reference);
    let got = check(&c, DUR, &[]).unwrap();
    assert!(
        (got.start_ms - 104_271).abs() <= 2,
        "start {}",
        got.start_ms
    );
    assert!(
        (got.end_ms.unwrap() - 198_115).abs() <= 2,
        "end {:?}",
        got.end_ms
    );

    // And the other way: a PAL file, the reference timed on the film.
    let film = (DUR as f64 * 25.0 / 23.976).round() as i64;
    c.ref_duration_ms = Some(film);
    let got = check(&c, DUR, &[]).unwrap();
    assert!((got.start_ms - 95_904).abs() <= 2, "start {}", got.start_ms);
}

#[test]
fn check_rejects_another_cut_and_accepts_the_same_cut() {
    let mut c = cand(Source::Aniskip, Kind::Intro, 100_000, Some(190_000), 1.0);
    c.ref_duration_ms = Some(2_600_000);
    assert_eq!(check(&c, DUR, &[]), Err(Reject::DifferentCut));
    c.ref_duration_ms = Some(DUR + 1_500);
    assert_eq!(check(&c, DUR, &[]).unwrap().start_ms, 100_000);
}

#[test]
fn check_rejects_a_community_credits_gap_unless_a_post_credits_scene_covers_it() {
    let credits = cand(
        Source::Introdb,
        Kind::Credits,
        2_000_000,
        Some(2_100_000),
        1.0,
    );
    assert_eq!(
        check(&credits, DUR, std::slice::from_ref(&credits)),
        Err(Reject::CreditsGap)
    );

    let post = cand(Source::Introdb, Kind::PostCredits, 2_102_000, None, 1.0);
    let all = vec![credits.clone(), post];
    assert!(check(&credits, DUR, &all).is_ok());

    // The file's own chapter is not held to the rule.
    let chapter = cand(
        Source::Chapter,
        Kind::Credits,
        2_000_000,
        Some(2_100_000),
        0.9,
    );
    assert!(check(&chapter, DUR, std::slice::from_ref(&chapter)).is_ok());

    // Nor is an earlier credits block of a source that has a later one.
    let later = cand(Source::Introdb, Kind::Credits, 2_650_000, None, 1.0);
    let both = vec![credits.clone(), later];
    assert!(check(&credits, DUR, &both).is_ok());
}

// ---- chapters ----

#[test]
fn chapter_names_map_to_kinds() {
    let cases: &[(&str, Option<Kind>)] = &[
        ("Intro", Some(Kind::Intro)),
        ("Opening Credits", Some(Kind::Intro)),
        ("OP", Some(Kind::Intro)),
        ("OP2", Some(Kind::Intro)),
        ("Opening 1", Some(Kind::Intro)),
        ("Chapter 2: Opening", Some(Kind::Intro)),
        ("Previously on Breaking Bad", Some(Kind::Recap)),
        ("Recap", Some(Kind::Recap)),
        ("End Credits", Some(Kind::Credits)),
        ("ED", Some(Kind::Credits)),
        ("Ending", Some(Kind::Credits)),
        ("Post-Credits Scene", Some(Kind::PostCredits)),
        ("Next Episode Preview", Some(Kind::Preview)),
        ("Preview", Some(Kind::Preview)),
        ("Chapter 3", None),
        ("Opening Night", None),
        ("Editorial", None),
        ("00:07:18.438", None),
        ("", None),
    ];
    for (title, want) in cases {
        assert_eq!(kind_of(title), *want, "{title:?}");
    }
}

#[test]
fn chapters_from_media_info() {
    let json = serde_json::json!({
        "duration_ms": DUR,
        "extra": { "chapters": [
            { "edition": 1, "start_ms": 0, "end_ms": 8_008, "title": "Recap" },
            { "edition": 1, "start_ms": 8_008, "end_ms": 50_000, "title": "OP" },
            { "edition": 1, "start_ms": 50_000, "end_ms": 90_000, "title": "OP" },
            { "edition": 1, "start_ms": 90_000, "title": "Part A" },
            { "edition": 1, "start_ms": 2_500_000, "title": "Credits" },
            { "edition": 1, "start_ms": 2_650_000, "title": "Preview", "hidden": true },
            { "edition": 2, "start_ms": 1_000, "end_ms": 2_000, "title": "Intro" }
        ]}
    })
    .to_string();
    let got: Vec<(Kind, i64, Option<i64>, bool)> = from_media_info(&json)
        .into_iter()
        .map(|c| (c.kind, c.start_ms, c.end_ms, c.is_final))
        .collect();
    assert_eq!(
        got,
        vec![
            (Kind::Recap, 0, Some(8_008), false),
            (Kind::Intro, 8_008, Some(90_000), false),
            (Kind::Credits, 2_500_000, None, true),
        ]
    );
}

#[test]
fn unnamed_chapters_and_bad_json_give_nothing() {
    let json = r#"{"extra":{"chapters":[{"start_ms":0,"end_ms":8008,"title":"00:00:00.000"}]}}"#;
    assert!(from_media_info(json).is_empty());
    assert!(from_media_info("not json").is_empty());
    assert!(from_media_info("{}").is_empty());
}

// ---- IntroDB export ----

const EXPORT: &str =
    "imdb_id,is_movie,season,episode,segment,start_ms,end_ms,confidence,submission_count,updated_at
tt0944947,f,1,1,outro,3631500,3699500,1.000,2,2026-09-24T12:12:20Z
tt0944947,f,1,1,intro,436000,536000,0.900,3,2026-09-24T12:12:20Z
tt0944947,f,1,2,post-credits,3500000,,0.500,1,2026-09-24T12:12:20Z
tt0020821,t,0,0,outro,4341718,4348576,1.000,1,2026-09-24T12:12:20Z
tt0944947,f,1,3,something_new,1,2,1.000,1,2026-09-24T12:12:20Z
";

#[test]
fn export_parses_and_indexes() {
    let rows = introdb::parse_csv(EXPORT).unwrap();
    assert_eq!(rows.len(), 4, "the unknown segment is skipped");
    let index = Index::new(rows);
    let ep = index.episode("tt0944947", 1, 1);
    assert_eq!(ep.len(), 2);
    assert_eq!(ep[0].kind, Kind::Credits);
    assert_eq!(
        (ep[1].kind, ep[1].start_ms, ep[1].end_ms),
        (Kind::Intro, 436_000, Some(536_000))
    );
    assert_eq!(ep[1].submission_count, 3);
    let post = index.episode("tt0944947", 1, 2);
    assert_eq!((post[0].kind, post[0].end_ms), (Kind::PostCredits, None));
    assert_eq!(index.movie("tt0020821").len(), 1);
    assert!(index.episode("tt0944947", 1, 3).is_empty());
    let c = ep[1].candidate();
    assert_eq!(c.source, Source::Introdb);
    assert!((c.confidence - 0.9).abs() < 1e-9);
}

#[test]
fn export_rejects_a_bad_header_and_a_bad_row() {
    assert!(introdb::parse_csv("a,b,c\n").is_err());
    let bad = EXPORT.replace("3631500", "x");
    let e = introdb::parse_csv(&bad).unwrap_err().to_string();
    assert!(e.contains("line 2"), "{e}");
}

#[test]
fn export_gz_and_sha256() {
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(EXPORT.as_bytes()).unwrap();
    let gz = enc.finish().unwrap();
    assert_eq!(introdb::parse_gz(&gz).unwrap().len(), 4);

    let sum: String = Sha256::digest(&gz)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let manifest = serde_json::json!({ "files": [
        { "name": "segmentless.csv.gz", "sha256": "00" },
        { "name": "segments.csv.gz", "sha256": sum }
    ]})
    .to_string();
    assert!(introdb::verify_sha256(&gz, &manifest, "segments.csv.gz").is_ok());
    assert!(introdb::verify_sha256(b"other", &manifest, "segments.csv.gz").is_err());
    assert!(introdb::verify_sha256(&gz, &manifest, "missing.csv.gz").is_err());
}

// ---- Plex database ----

fn plex_fixture() -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        r#"
CREATE TABLE metadata_items (id INTEGER PRIMARY KEY, parent_id INTEGER, metadata_type INTEGER, "index" INTEGER);
CREATE TABLE tags (id INTEGER PRIMARY KEY, tag TEXT, tag_type INTEGER);
CREATE TABLE taggings (id INTEGER PRIMARY KEY, metadata_item_id INTEGER, tag_id INTEGER, text TEXT,
  time_offset INTEGER, end_time_offset INTEGER, extra_data TEXT);
CREATE TABLE media_items (id INTEGER PRIMARY KEY, metadata_item_id INTEGER, duration INTEGER, deleted_at INTEGER);
CREATE TABLE media_parts (id INTEGER PRIMARY KEY, media_item_id INTEGER, file TEXT, size INTEGER,
  duration INTEGER, deleted_at INTEGER);

INSERT INTO metadata_items VALUES (1, NULL, 2, 1), (2, 1, 3, 1),
  (3, 2, 4, 1), (4, 2, 4, 2), (5, 2, 4, 3), (6, 2, 4, 4), (7, 2, 4, 5), (8, 2, 4, 6),
  (10, NULL, 1, NULL);
INSERT INTO tags VALUES (100, 'imdb://tt0944947', 314), (101, '', 12), (102, 'imdb://tt0133093', 314);
INSERT INTO taggings (metadata_item_id, tag_id, text, time_offset, end_time_offset, extra_data) VALUES
  (1, 100, NULL, NULL, NULL, NULL),
  (1, 100, NULL, NULL, NULL, NULL),
  (10, 102, NULL, NULL, NULL, NULL),
  (3, 101, 'intro', 10000, 70000, '{"pv:version":"5"}'),
  (3, 101, 'intro', 10000, 70000, '{"pv:version":"5"}'),
  (3, 101, 'credits', 2500000, 2550000, '{"pv:version":"4"}'),
  (3, 101, 'credits', 2600000, 2640000, '{"pv:final":"1","pv:version":"4"}'),
  (4, 101, 'intro', 5000, 60000, NULL),
  (5, 101, 'credits', 1000, 2000, 'pv%3Afinal=1&pv%3Aversion=4'),
  (6, 101, 'intro', 1, 2, NULL),
  (7, 101, 'intro', 3000, 33000, NULL),
  (8, 101, 'intro', 3000, 33000, NULL),
  (10, 101, 'credits', 6000000, 6300000, '{"pv:final":"1"}');
INSERT INTO media_items VALUES (1, 3, 2700000, NULL), (2, 4, 2700000, NULL), (3, 5, 2700000, NULL),
  (4, 6, 2700000, NULL), (5, 7, 2700000, NULL), (6, 8, 2700000, NULL), (7, 10, 6400000, NULL);
INSERT INTO media_parts (media_item_id, file, size, duration, deleted_at) VALUES
  (1, '/data/tv/Show/S01E01.mkv', 1000, 2700000, NULL),
  (1, '/data/tv/Show/old.mkv', 1000, 2700000, 12345),
  (2, '/data/tv/Show/S01E02.mkv', 2000, 2700000, NULL),
  (3, '', 3000, 2700000, NULL),
  (4, '/data/tv/Show/S01E04.mkv', 4000, 2700000, NULL),
  (5, '/data/tv/Show/Cafe' || char(769) || '.mkv', 5000, NULL, NULL),
  (6, '/data/tv/Show/missing.mkv', 6000, 2700000, NULL),
  (7, '/data/tv/Show/S01E04.mkv', 4000, 6400000, NULL);
"#,
    )
    .unwrap();
    conn
}

#[test]
fn plex_reader_finds_items_markers_and_ids() {
    let items = plex::read_conn(&plex_fixture()).unwrap();
    assert_eq!(items.len(), 7, "six episodes and one movie");
    let ep = items.iter().find(|i| i.id == 3).unwrap();
    assert_eq!(ep.kind, ItemKind::Episode);
    assert_eq!(ep.imdb_ids, vec!["tt0944947".to_string()]);
    assert_eq!((ep.season, ep.episode), (Some(1), Some(1)));
    assert_eq!(ep.markers.len(), 3, "the duplicate intro row is dropped");
    assert_eq!(ep.parts.len(), 1, "the deleted part is skipped");
    let finals: Vec<bool> = ep.markers.iter().map(|m| m.is_final).collect();
    assert_eq!(finals, vec![false, false, true]);
    let url_encoded = items.iter().find(|i| i.id == 5).unwrap();
    assert!(url_encoded.markers[0].is_final);
    let movie = items.iter().find(|i| i.id == 10).unwrap();
    assert_eq!(movie.kind, ItemKind::Movie);
    assert_eq!(movie.imdb_ids, vec!["tt0133093".to_string()]);
    let nfc = items.iter().find(|i| i.id == 7).unwrap();
    assert_eq!(
        nfc.parts[0].duration_ms,
        Some(2_700_000),
        "falls back to the item duration"
    );
}

#[test]
fn plex_importer_matches_by_path_size_and_duration() {
    let items = plex::read_conn(&plex_fixture()).unwrap();
    let moss = |id: &str, path: &str, size: i64, dur: i64| MossFile {
        file_id: id.into(),
        path: path.into(),
        size,
        duration_ms: Some(dur),
    };
    let files = vec![
        moss("f1", "/mnt/media/tv/Show/S01E01.mkv", 1000, 2_700_400),
        moss("f2", "/mnt/media/tv/Show/S01E02.mkv", 2001, 2_700_000),
        moss("f4", "/mnt/media/tv/Show/S01E04.mkv", 4000, 2_700_000),
        moss("f5", "/mnt/media/tv/Show/Caf\u{e9}.mkv", 5000, 2_700_000),
    ];
    let maps = vec![PathMap::parse("/data/tv=/mnt/media/tv").unwrap()];
    let (found, stats) = plex::match_files(&items, &files, &maps);
    assert_eq!(
        stats,
        plex::Stats {
            parts: 7,
            empty_path: 1,
            duplicate_path: 2,
            unmatched: 1,
            matched: 2,
            stale: 1,
        }
    );
    let f1 = found.iter().find(|f| f.file_id == "f1").unwrap();
    assert_eq!(f1.candidates.len(), 3);
    assert!(f1.candidates.iter().all(
        |c| c.source == Source::Plex && (c.confidence - plex::MATCHED_CONFIDENCE).abs() < 1e-9
    ));
    assert!(f1.candidates[2].is_final);
    let f2 = found.iter().find(|f| f.file_id == "f2").unwrap();
    assert!((f2.candidates[0].confidence - plex::STALE_CONFIDENCE).abs() < 1e-9);
    assert!(
        found.iter().any(|f| f.file_id == "f5"),
        "NFD path matches NFC"
    );
    assert!(
        !found.iter().any(|f| f.file_id == "f4"),
        "a path two items claim is skipped"
    );
}

// ---- harness ----

fn item(id: i64, imdb: &[&str], ep: i64, markers: Vec<Marker>) -> Item {
    Item {
        id,
        kind: ItemKind::Episode,
        imdb_ids: imdb.iter().map(|s| s.to_string()).collect(),
        season: Some(1),
        episode: Some(ep),
        markers,
        parts: Vec::new(),
    }
}

fn marker(kind: Kind, start: i64, end: i64, is_final: bool) -> Marker {
    Marker {
        kind,
        start_ms: start,
        end_ms: Some(end),
        is_final,
    }
}

fn harness() -> Harness {
    let items = vec![
        item(
            1,
            &["tt1"],
            1,
            vec![
                marker(Kind::Intro, 10_000, 70_000, false),
                marker(Kind::Credits, 2_500_000, 2_550_000, false),
                marker(Kind::Credits, 2_600_000, 2_640_000, true),
            ],
        ),
        item(2, &["tt1"], 2, vec![]),
        item(3, &["tt1"], 3, vec![marker(Kind::Intro, 0, 30_000, false)]),
        item(4, &[], 4, vec![marker(Kind::Intro, 0, 30_000, false)]),
        Item {
            kind: ItemKind::Movie,
            ..item(5, &["tt9"], 0, vec![marker(Kind::Credits, 1, 2, true)])
        },
    ];
    let csv = "imdb_id,is_movie,season,episode,segment,start_ms,end_ms,confidence,submission_count,updated_at
tt1,f,1,1,intro,12000,71000,1,1,x
tt1,f,1,1,outro,2640000,2700000,1,1,x
tt1,f,1,2,intro,5000,50000,1,1,x
";
    Harness::new(&items, &Index::new(introdb::parse_csv(csv).unwrap()))
}

#[test]
fn harness_coverage_pairs_and_gold() {
    let h = harness();
    assert_eq!(h.episodes, 3);
    let intro = &h.coverage[&Kind::Intro];
    assert_eq!((intro.plex, intro.introdb, intro.either), (2, 2, 3));
    let credits = &h.coverage[&Kind::Credits];
    assert_eq!((credits.plex, credits.introdb, credits.either), (1, 1, 1));
    assert_eq!(h.pairs.len(), 2, "intro, and the final credits block only");
    let key = ("tt1".to_string(), 1, 1);
    assert_eq!(
        h.gold.get(&(key.clone(), Kind::Intro)),
        Some(&(11_000, Some(70_500)))
    );
    assert!(
        !h.gold.contains_key(&(key, Kind::Credits)),
        "40 s apart is not gold"
    );
    let (start, _) = h.agreement(Kind::Intro);
    let start = start.unwrap();
    assert_eq!(start.n, 1);
    assert!((start.median_s - 2.0).abs() < 1e-9);
    assert!((start.within_2s - 1.0).abs() < 1e-9);

    let report = eval::report(&h);
    assert!(
        report.contains("| Episodes with an intro | 2 (66.7%) | 2 (66.7%) | 3 (100.0%) |"),
        "{report}"
    );
}

#[test]
fn harness_scores_a_source() {
    let h = harness();
    let k = |e: i64| ("tt1".to_string(), 1, e);
    let cands = vec![
        (
            k(1),
            cand(Source::Fingerprint, Kind::Intro, 11_500, Some(70_000), 1.0),
        ),
        (
            k(3),
            cand(Source::Fingerprint, Kind::Intro, 0, Some(30_000), 1.0),
        ),
        (
            k(2),
            cand(Source::Fingerprint, Kind::Credits, 1_000, Some(2_000), 1.0),
        ),
    ];
    let scores = h.score(&cands);
    let intro = &scores[&Kind::Intro];
    assert_eq!((intro.gold, intro.missed, intro.unknown), (1, 0, 0));
    assert!((intro.start.as_ref().unwrap().within_2s - 1.0).abs() < 1e-9);
    let credits = &scores[&Kind::Credits];
    assert_eq!((credits.gold, credits.missed, credits.unknown), (0, 0, 1));

    let d = eval::disagreements(&h, &[("native".into(), cands)], 10);
    assert!(d.starts_with("Disagreements over 5 s: 1 "), "{d}");
    assert!(
        d.contains("| tt1 S01E01 | Credits | 2600.0-2640.0 s | 2640.0-2700.0 s | - |"),
        "{d}"
    );
}

#[test]
fn harness_scores_only_covered_seasons() {
    let h = harness();
    let other = vec![(
        ("tt1".to_string(), 2, 1),
        cand(Source::Fingerprint, Kind::Intro, 0, Some(30_000), 1.0),
    )];
    let intro = &h.score(&other)[&Kind::Intro];
    assert_eq!(
        (intro.gold, intro.missed),
        (0, 0),
        "season 1 was not scanned"
    );
    assert_eq!(h.score(&[])[&Kind::Intro].gold, 0);
}

#[test]
fn skip_end_runs_through_a_post_credits_scene() {
    let items = vec![item(
        1,
        &["tt1"],
        1,
        vec![marker(Kind::Credits, 1_246_000, 1_318_000, true)],
    )];
    let csv = "imdb_id,is_movie,season,episode,segment,start_ms,end_ms,confidence,submission_count,updated_at
tt1,f,1,1,outro,1246500,1318000,1,1,x
";
    let h = Harness::new(&items, &Index::new(introdb::parse_csv(csv).unwrap()));
    let k = ("tt1".to_string(), 1, 1);
    let mut credits = cand(
        Source::Fingerprint,
        Kind::Credits,
        1_246_496,
        Some(1_276_796),
        1.0,
    );
    credits.is_final = true;
    let post = cand(
        Source::Fingerprint,
        Kind::PostCredits,
        1_276_796,
        Some(1_318_496),
        0.5,
    );
    let sc = &h.score(&[(k.clone(), credits.clone()), (k, post)])[&Kind::Credits];
    assert_eq!(sc.gold, 1);
    assert_eq!(
        sc.end.as_ref().unwrap().within_5s,
        0.0,
        "the music ends 41 s early"
    );
    assert_eq!(sc.skip_end.as_ref().unwrap().within_5s, 1.0);
}

#[test]
fn score_skips_gold_from_another_release() {
    let mut first = item(
        1,
        &["tt1"],
        1,
        vec![marker(Kind::Intro, 10_000, 70_000, false)],
    );
    first.parts = vec![plex::Part {
        path: "/a.mkv".into(),
        size: 1,
        duration_ms: Some(1_300_000),
    }];
    let csv = "imdb_id,is_movie,season,episode,segment,start_ms,end_ms,confidence,submission_count,updated_at
tt1,f,1,1,intro,11000,71000,1,1,x
";
    let h = Harness::new(&[first], &Index::new(introdb::parse_csv(csv).unwrap()));
    let k = ("tt1".to_string(), 1, 1);
    let cands = vec![(
        k.clone(),
        cand(Source::Fingerprint, Kind::Intro, 75_000, Some(130_000), 1.0),
    )];
    let text =
        eval::candidates_csv_with_durations(&cands, &HashMap::from([(k.clone(), 1_365_000)]));
    let durations = eval::parse_durations(&text);
    assert_eq!(durations.get(&k), Some(&1_365_000));
    assert_eq!(
        eval::parse_candidates_csv(&text, Source::Fingerprint).unwrap(),
        cands
    );
    let other = &h.score_files(&cands, &durations)[&Kind::Intro];
    assert_eq!((other.gold, other.other_release), (0, 1));
    let same = &h.score_files(&cands, &HashMap::from([(k, 1_301_000)]))[&Kind::Intro];
    assert_eq!((same.gold, same.other_release), (1, 0));
}

#[test]
fn diffs_median_of_an_even_count() {
    let d = Diffs::of(&[3_000, 1_000]).unwrap();
    assert!((d.median_s - 2.0).abs() < 1e-9);
    assert!(Diffs::of(&[]).is_none());
}

#[test]
fn candidates_csv_round_trips() {
    let key = ("tt1".to_string(), 2, 3);
    let mut c = cand(Source::Fingerprint, Kind::Credits, 1_000, None, 1.0);
    c.is_final = true;
    let text = eval::candidates_csv(&[(key.clone(), c.clone())]);
    let back = eval::parse_candidates_csv(&text, Source::Fingerprint).unwrap();
    assert_eq!(back, vec![(key, c)]);
}

// ---- store ----

pub(super) async fn seed(db: &crate::platform::db::Db, media_info: &str) {
    for sql in [
        "INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES ('lib', 'TV', 'shows', '/media/tv', 0)",
        "INSERT INTO series (id, library_id, title, sort_title, added_at, updated_at) VALUES ('ser', 'lib', 'Show', 'show', 0, 0)",
        "INSERT INTO seasons (id, series_id, number, added_at, updated_at) VALUES ('sea', 'ser', 1, 0, 0)",
        "INSERT INTO episodes (id, season_id, series_id, number, title, added_at, updated_at) VALUES ('ep', 'sea', 'ser', 1, 'One', 0, 0)",
        "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES ('series', 'ser', 'imdb', 'tt0944947')",
    ] {
        db.execute(sql).await.unwrap();
    }
    db.query(
        "INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, version, \
         duration_ms, media_info, added_at) VALUES ('f1', 'episode', 'ep', 'lib', 'Show/S01E01.mkv', 1000, 0, 'v1', ?, ?, 0)",
    )
    .bind(DUR)
    .bind(media_info)
    .execute(db)
    .await
    .unwrap();
}

#[tokio::test]
async fn store_imports_resolves_and_drops_stale_rows() {
    let db = open_test_db().await;
    let info = serde_json::json!({ "extra": { "chapters": [
        { "start_ms": 0, "end_ms": 60_000, "title": "Intro" },
        { "start_ms": 60_000, "title": "Part A" }
    ]}})
    .to_string();
    seed(&db, &info).await;

    assert_eq!(store::import_chapters(&db).await.unwrap(), 1);
    let index = Index::new(introdb::parse_csv(EXPORT).unwrap());
    assert_eq!(store::import_introdb(&db, &index).await.unwrap(), 1);

    let files = store::episode_files(&db).await.unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].file.path, "/media/tv/Show/S01E01.mkv");
    assert_eq!(files[0].key, ("tt0944947".to_string(), 1, 1));

    let segs = store::resolve_file(&db, "f1").await.unwrap();
    let intro = of_kind(&segs, Kind::Intro);
    assert_eq!(intro.len(), 1);
    assert_eq!(
        intro[0].source,
        Source::Chapter,
        "chapter beats a community intro"
    );
    // IntroDB's outro (3631.5 s) is past this 2700 s file: rejected.
    assert!(of_kind(&segs, Kind::Credits).is_empty());
    assert_eq!(store::segments(&db, "f1").await.unwrap().len(), segs.len());

    let exported = store::export_episode_candidates(&db, Source::Introdb)
        .await
        .unwrap();
    assert_eq!(exported.len(), 2);

    // A locked row of the current key survives a re-resolve.
    db.query(
        "INSERT INTO media_segments (id, file_id, content_key, kind, start_ms, end_ms, is_final, source, \
         confidence, locked, updated_at) VALUES ('m1', 'f1', ?, 'recap', 0, 5000, ?, 'manual', 1, ?, 0)",
    )
    .bind(super::content_key(1000, DUR))
    .bind(false)
    .bind(true)
    .execute(&db)
    .await
    .unwrap();
    let segs = store::resolve_file(&db, "f1").await.unwrap();
    assert!(segs.iter().any(|s| s.kind == Kind::Recap && s.locked));
    assert_eq!(store::segments(&db, "f1").await.unwrap().len(), segs.len());

    // A new file at the same path (other size) makes every row stale.
    db.execute("UPDATE video_files SET size = 2000 WHERE id = 'f1'")
        .await
        .unwrap();
    assert!(store::resolve_file(&db, "f1").await.unwrap().is_empty());
    assert!(store::segments(&db, "f1").await.unwrap().is_empty());
    assert!(store::export_episode_candidates(&db, Source::Introdb)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn manual_edits_lock_their_kind_and_unlock_restores_the_sources() {
    let db = open_test_db().await;
    let info = serde_json::json!({ "extra": { "chapters": [
        { "start_ms": 0, "end_ms": 60_000, "title": "Intro" },
        { "start_ms": 60_000, "title": "Part A" }
    ]}})
    .to_string();
    seed(&db, &info).await;
    store::import_chapters(&db).await.unwrap();
    store::resolve_file(&db, "f1").await.unwrap();

    // An admin moves the intro: manual and locked; a re-resolve keeps it.
    let span = store::Span {
        start_ms: 2_000,
        end_ms: Some(50_000),
        is_final: false,
    };
    assert!(store::check_spans(std::slice::from_ref(&span), DUR).is_ok());
    let segs = store::set_manual(&db, "f1", Kind::Intro, &[span], "admin")
        .await
        .unwrap()
        .expect("file");
    let intro = of_kind(&segs, Kind::Intro);
    assert_eq!(intro.len(), 1);
    assert_eq!(
        (intro[0].start_ms, intro[0].source, intro[0].locked),
        (2_000, Source::Manual, true)
    );
    let segs = store::resolve_file(&db, "f1").await.unwrap();
    assert_eq!(of_kind(&segs, Kind::Intro)[0].start_ms, 2_000);
    let key = super::content_key(1000, DUR);
    assert_eq!(
        store::locked_kinds(&db, "f1", &key).await.unwrap(),
        [Kind::Intro]
    );

    // Cleared by hand: the chapter intro stays hidden.
    let segs = store::set_manual(&db, "f1", Kind::Intro, &[], "admin")
        .await
        .unwrap()
        .unwrap();
    assert!(of_kind(&segs, Kind::Intro).is_empty());
    assert!(of_kind(&store::resolve_file(&db, "f1").await.unwrap(), Kind::Intro).is_empty());

    // Unlock: back to the chapter.
    let segs = store::unlock(&db, "f1", Kind::Intro)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(of_kind(&segs, Kind::Intro)[0].source, Source::Chapter);
    assert!(store::locked_kinds(&db, "f1", &key)
        .await
        .unwrap()
        .is_empty());
    assert!(store::candidates(&db, "f1")
        .await
        .unwrap()
        .iter()
        .all(|c| c.candidate.source != Source::Manual));

    // Lock as is: a new chapter candidate no longer changes it.
    let segs = store::lock(&db, "f1", Kind::Intro, "admin")
        .await
        .unwrap()
        .unwrap();
    assert!(of_kind(&segs, Kind::Intro)[0].locked);
    let moved = vec![cand(Source::Chapter, Kind::Intro, 9_000, Some(70_000), 0.9)];
    store::replace_candidates(&db, "f1", &key, Source::Chapter, &moved)
        .await
        .unwrap();
    let segs = store::resolve_file(&db, "f1").await.unwrap();
    assert_eq!(of_kind(&segs, Kind::Intro)[0].start_ms, 0);

    // A new file at the path makes the lock stale.
    db.execute("UPDATE video_files SET size = 2000 WHERE id = 'f1'")
        .await
        .unwrap();
    store::resolve_file(&db, "f1").await.unwrap();
    let rows = db
        .query("SELECT COUNT(*) AS n FROM segment_locks")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(rows.get::<i64>("n").unwrap(), 0);

    assert!(store::set_manual(&db, "nope", Kind::Intro, &[], "a")
        .await
        .unwrap()
        .is_none());
}

#[test]
fn admin_spans_must_fit_and_not_overlap() {
    let s = |a, b: Option<i64>, f| store::Span {
        start_ms: a,
        end_ms: b,
        is_final: f,
    };
    assert!(store::check_spans(&[s(0, None, true)], DUR).is_ok());
    assert!(store::check_spans(&[s(-1, Some(5), false)], DUR).is_err());
    assert!(store::check_spans(&[s(10, Some(5), false)], DUR).is_err());
    assert!(store::check_spans(&[s(0, Some(DUR + 1), false)], DUR).is_err());
    assert!(store::check_spans(&[s(0, Some(10), false), s(5, Some(20), false)], DUR).is_err());
    assert!(store::check_spans(&[s(0, Some(10), true), s(20, Some(30), true)], DUR).is_err());
}

#[test]
fn community_covers_needs_every_kind_to_pass_the_check() {
    use super::check::community_covers;
    let intro = cand(Source::Introdb, Kind::Intro, 60_000, Some(90_000), 1.0);
    let credits = cand(Source::Theintrodb, Kind::Credits, 2_600_000, None, 1.0);
    let both = [Kind::Intro, Kind::Credits];
    assert!(community_covers(
        &[intro.clone(), credits.clone()],
        DUR,
        &both
    ));
    assert!(
        !community_covers(std::slice::from_ref(&intro), DUR, &both),
        "no credits"
    );
    assert!(
        community_covers(std::slice::from_ref(&credits), DUR, &[Kind::Credits]),
        "a movie"
    );
    // Credits that end 10 min before the end (another cut) fail the check.
    let early = cand(
        Source::Introdb,
        Kind::Credits,
        2_000_000,
        Some(2_100_000),
        1.0,
    );
    assert!(!community_covers(&[intro.clone(), early], DUR, &both));
    // Timed on another release (not a PAL speed-up).
    let mut other = credits.clone();
    other.ref_duration_ms = Some(DUR - 60_000);
    assert!(!community_covers(&[intro.clone(), other], DUR, &both));
    // Detection is not community data.
    let native = cand(Source::Fingerprint, Kind::Credits, 2_600_000, None, 1.0);
    assert!(!community_covers(&[intro, native], DUR, &both));
}
