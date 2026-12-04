//! The RSS title index: what `TitleIndex::load` reads from the catalog.

use super::{Candidate, TitleIndex, TitleKind};
use crate::platform::db::dbtest;

async fn exec(db: &crate::platform::db::Db, sql: &str, args: &[&str]) {
    let mut q = db.query(sql);
    for a in args {
        q = q.bind(*a);
    }
    q.execute(db).await.unwrap();
}

type Shape = (
    TitleKind,
    String,
    Vec<String>,
    Option<u16>,
    Option<u32>,
    Option<u32>,
    Option<String>,
);

fn shape(c: &Candidate) -> Shape {
    let mut names: Vec<String> = c.names.iter().cloned().collect();
    names.sort();
    (
        c.kind.unwrap(),
        c.id.clone(),
        names,
        c.year,
        c.tmdb,
        c.tvdb,
        c.imdb.clone(),
    )
}

fn expected(
    kind: TitleKind,
    id: &str,
    names: &[&str],
    year: Option<u16>,
    tmdb: Option<u32>,
    tvdb: Option<u32>,
    imdb: Option<&str>,
) -> Shape {
    (
        kind,
        id.to_string(),
        names.iter().map(|n| n.to_string()).collect(),
        year,
        tmdb,
        tvdb,
        imdb.map(str::to_string),
    )
}

#[tokio::test]
async fn load_reads_titles_aliases_and_ids_in_a_fixed_order() {
    let test = dbtest::open_test_db().await;
    let db = test.db();
    exec(
        db,
        "INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES ('lib', 'Lib', 'movies', '/x', 0)",
        &[],
    )
    .await;
    for (id, kind, provider, provider_id, title, year) in [
        ("tm-m1", "movie", "tmdb", "100", "Meta One", Some(1999)),
        ("tm-s1", "series", "tmdb", "300", "Meta Show", Some(2010)),
        ("tm-s2", "series", "tvdb", "500", "Meta Two", None),
        ("tm-mu", "movie", "tmdb", "900", "Hidden Meta", None),
    ] {
        let mut q = db
            .query(
                "INSERT INTO titles_metadata (id, kind, provider, provider_id, title, year, fetched_at) \
                 VALUES (?, ?, ?, ?, ?, ?, 0)",
            )
            .bind(id)
            .bind(kind)
            .bind(provider)
            .bind(provider_id)
            .bind(title);
        q = q.bind(year);
        q.execute(db).await.unwrap();
    }
    for (id, title, year, meta, monitored, table) in [
        ("m1", "One", Some(2001), Some("tm-m1"), true, "movies"),
        ("m2", "Two", None, None, true, "movies"),
        ("mu", "Unmonitored", None, Some("tm-mu"), false, "movies"),
        ("s1", "Show One", None, Some("tm-s1"), true, "series"),
        ("s2", "Show Two", Some(2005), Some("tm-s2"), true, "series"),
        ("su", "Unmonitored Show", None, None, false, "series"),
    ] {
        db.query(&format!(
            "INSERT INTO {table} (id, library_id, title, sort_title, year, metadata_id, monitored, added_at, updated_at) \
             VALUES (?, 'lib', ?, ?, ?, ?, ?, 0, 0)"
        ))
        .bind(id)
        .bind(title)
        .bind(title)
        .bind(year)
        .bind(meta)
        .bind(monitored)
        .execute(db)
        .await
        .unwrap();
    }
    for (title_id, text) in [
        ("tm-m1", "Alias A"),
        ("tm-m1", "Alias B"),
        ("tm-s1", "Show Alias"),
        ("tm-mu", "Hidden Alias"),
    ] {
        exec(
            db,
            "INSERT INTO title_aliases (title_id, text) VALUES (?, ?)",
            &[title_id, text],
        )
        .await;
    }
    for (kind, owner, provider, value) in [
        ("movie", "m1", "tmdb", "111"),
        ("movie", "m1", "imdb", "tt1"),
        ("movie", "tm-m1", "tmdb", "222"),
        ("movie", "tm-m1", "imdb", "tt0"),
        ("movie", "tm-m1", "tvdb", "5"),
        ("movie", "m2", "tmdb", "333"),
        ("movie", "mu", "tmdb", "444"),
        ("movie", "tm-mu", "imdb", "tt9"),
        ("series", "s1", "tvdb", "400"),
        ("series", "tm-s1", "tvdb", "399"),
        ("series", "tm-s1", "imdb", "tt3"),
        ("series", "s2", "tmdb", "600"),
        ("series", "su", "tvdb", "700"),
        ("series", "m1", "tvdb", "800"),
    ] {
        exec(
            db,
            "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES (?, ?, ?, ?)",
            &[kind, owner, provider, value],
        )
        .await;
    }

    let index = TitleIndex::load(db).await.unwrap();
    let got: Vec<Shape> = index.titles.iter().map(shape).collect();
    assert_eq!(
        got,
        vec![
            expected(
                TitleKind::Movie,
                "m1",
                &["aliasa", "aliasb", "metaone", "one"],
                Some(2001),
                Some(100),
                Some(5),
                Some("tt0"),
            ),
            expected(
                TitleKind::Movie,
                "m2",
                &["two"],
                None,
                Some(333),
                None,
                None
            ),
            expected(
                TitleKind::Series,
                "s1",
                &["metashow", "showalias", "showone"],
                Some(2010),
                Some(300),
                Some(399),
                Some("tt3"),
            ),
            expected(
                TitleKind::Series,
                "s2",
                &["metatwo", "showtwo"],
                Some(2005),
                Some(600),
                Some(500),
                None,
            ),
        ]
    );
}
