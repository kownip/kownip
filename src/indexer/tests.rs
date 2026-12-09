use super::*;
use crate::platform::secrets::Secret;
use crate::release::Protocol;

const CAPS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<caps>
  <server version="1.0" title="Example Indexer" />
  <limits max="200" default="75" />
  <searching>
    <search available="yes" supportedParams="q" />
    <tv-search available="yes" supportedParams="q,tvdbid,season,ep" />
    <movie-search available="yes" supportedParams="q, imdbid ,TMDBID" />
    <audio-search available="no" supportedParams="q" />
  </searching>
  <categories>
    <category id="2000" name="Movies">
      <subcat id="2040" name="HD" />
      <subcat id="2045" name="UHD" />
    </category>
    <category id="5000" name="TV">
      <subcat id="5040" name="HD" />
    </category>
    <category id="junk" name="Broken" />
  </categories>
</caps>"#;

const NEWZNAB: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:atom="http://www.w3.org/2005/Atom" xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/">
<channel>
  <title>example</title>
  <newznab:response offset="0" total="3" />
  <item>
    <title>The.Movie.2021.1080p.WEB-DL.DDP5.1.H.264-GRP</title>
    <guid isPermaLink="true">https://indexer.example/details/abc123</guid>
    <link>https://indexer.example/getnzb/abc123.nzb&amp;i=1&amp;r=key</link>
    <comments>https://indexer.example/details/abc123#comments</comments>
    <pubDate>Tue, 14 Nov 2023 22:13:20 +0000</pubDate>
    <category>Movies &gt; HD</category>
    <enclosure url="https://indexer.example/getnzb/abc123.nzb&amp;i=1&amp;r=key" length="4294967296" type="application/x-nzb" />
    <newznab:attr name="category" value="2000" />
    <newznab:attr name="category" value="2040" />
    <newznab:attr name="size" value="4294967296" />
    <newznab:attr name="grabs" value="17" />
    <newznab:attr name="imdb" value="0133093" />
    <newznab:attr name="tmdbid" value="603" />
  </item>
  <item>
    <title>No.Link.Item</title>
    <guid>nolink</guid>
  </item>
  <item>
    <title>   </title>
    <link>https://indexer.example/getnzb/untitled.nzb</link>
  </item>
  <item>
    <title>The.Show.S01E02.720p.HDTV.x264-GRP</title>
    <link>https://indexer.example/getnzb/def456.nzb</link>
    <size>1073741824</size>
    <newznab:attr name="tvdbid" value="81189" />
  </item>
</channel>
</rss>"#;

const TORZNAB: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:torznab="http://torznab.com/schemas/2015/feed">
<channel>
  <item>
    <title>The.Movie.2021.2160p.UHD.BluRay.x265-GRP</title>
    <guid>https://tracker.example/t/1</guid>
    <link>https://tracker.example/dl/1.torrent</link>
    <pubDate>Tue, 14 Nov 2023 22:13:20 GMT</pubDate>
    <enclosure url="https://tracker.example/dl/1.torrent" length="0" type="application/x-bittorrent" />
    <torznab:attr name="size" value="60000000000" />
    <torznab:attr name="seeders" value="12" />
    <torznab:attr name="leechers" value="3" />
    <torznab:attr name="infohash" value="ABCDEF0123456789ABCDEF0123456789ABCDEF01" />
    <torznab:attr name="downloadvolumefactor" value="0" />
    <torznab:attr name="uploadvolumefactor" value="2" />
    <torznab:attr name="tag" value="internal" />
    <torznab:attr name="imdbid" value="tt0133093" />
  </item>
  <item>
    <title>Magnet.Only.2020.1080p.WEB-DL-GRP</title>
    <torznab:attr name="magneturl" value="magnet:?xt=urn:btih:0123456789abcdef0123456789ABCDEF01234567&amp;dn=x" />
    <torznab:attr name="seeders" value="4" />
    <torznab:attr name="peers" value="9" />
    <torznab:attr name="downloadvolumefactor" value="0.5" />
  </item>
</channel>
</rss>"#;

#[test]
fn caps_are_read() {
    let caps = parse_caps(CAPS).unwrap();
    assert_eq!(caps.server_title.as_deref(), Some("Example Indexer"));
    assert_eq!(caps.limit_max, Some(200));
    assert_eq!(caps.limit_default, Some(75));
    assert!(caps.search.supports("q"));
    assert!(caps.tv_search.supports("tvdbid"));
    assert!(caps.tv_search.supports("ep"));
    assert!(!caps.tv_search.supports("imdbid"));
    assert_eq!(caps.movie_search.params, ["q", "imdbid", "tmdbid"]);
    assert_eq!(caps.categories.len(), 2, "the junk category is skipped");
    assert_eq!(caps.categories[0].id, 2000);
    assert_eq!(caps.categories[0].subcategories[1].id, 2045);
    assert_eq!(caps.categories[1].subcategories[0].name, "HD");
}

#[test]
fn a_mode_that_is_not_available_supports_nothing() {
    let caps = parse_caps(
        r#"<caps><searching><search available="no" supportedParams="q"/></searching></caps>"#,
    )
    .unwrap();
    assert!(!caps.search.supports("q"));
    assert!(!caps.movie_search.supports("q"), "a missing mode is off");
}

#[test]
fn newznab_items_are_read() {
    let items = parse_results(NEWZNAB).unwrap();
    assert_eq!(items.len(), 2, "no-link and untitled items are skipped");
    let movie = &items[0];
    assert_eq!(movie.title, "The.Movie.2021.1080p.WEB-DL.DDP5.1.H.264-GRP");
    assert_eq!(movie.guid, "https://indexer.example/details/abc123");
    assert_eq!(
        movie.download_url.as_deref(),
        Some("https://indexer.example/getnzb/abc123.nzb&i=1&r=key")
    );
    assert_eq!(
        movie.info_url.as_deref(),
        Some("https://indexer.example/details/abc123#comments")
    );
    assert_eq!(movie.published, Some(Timestamp(1_700_000_000_000)));
    assert_eq!(movie.size, Some(4_294_967_296));
    assert_eq!(movie.grabs, Some(17));
    assert_eq!(movie.categories, [2000, 2040]);
    assert_eq!(movie.imdb_id.as_deref(), Some("tt0133093"));
    assert_eq!(movie.tmdb_id, Some(603));
    assert!(movie.flags.is_empty());

    let show = &items[1];
    assert_eq!(show.guid, "https://indexer.example/getnzb/def456.nzb");
    assert_eq!(show.size, Some(1_073_741_824), "from <size>");
    assert_eq!(show.tvdb_id, Some(81189));
}

#[test]
fn torznab_items_are_read() {
    let items = parse_results(TORZNAB).unwrap();
    assert_eq!(items.len(), 2);
    let t = &items[0];
    assert_eq!(t.size, Some(60_000_000_000), "attr wins over length 0");
    assert_eq!(t.seeders, Some(12));
    assert_eq!(t.peers, Some(15), "seeders plus leechers");
    assert_eq!(
        t.info_hash.as_deref(),
        Some("abcdef0123456789abcdef0123456789abcdef01")
    );
    assert_eq!(t.flags, ["internal", "freeleech", "doubleupload"]);
    assert_eq!(t.imdb_id.as_deref(), Some("tt0133093"));

    let m = &items[1];
    assert_eq!(m.download_url, None);
    assert_eq!(
        m.magnet_url.as_deref(),
        Some("magnet:?xt=urn:btih:0123456789abcdef0123456789ABCDEF01234567&dn=x")
    );
    assert_eq!(
        m.guid,
        m.magnet_url.clone().unwrap(),
        "the magnet is the guid"
    );
    assert_eq!(
        m.info_hash.as_deref(),
        Some("0123456789abcdef0123456789abcdef01234567"),
        "the hash comes from the magnet"
    );
    assert_eq!(m.peers, Some(9));
    assert_eq!(m.flags, ["halfleech"]);
}

#[test]
fn an_error_document_is_an_indexer_error() {
    let err = parse_results(r#"<error code="100" description="Incorrect user credentials"/>"#)
        .unwrap_err();
    assert_eq!(
        err,
        ParseError::Indexer {
            code: 100,
            description: "Incorrect user credentials".into()
        }
    );
    assert!(err.is_auth());
    let err = parse_caps(r#"<error code="300" description="Missing parameter"/>"#).unwrap_err();
    assert!(!err.is_auth());
    for code in [101, 102] {
        let err = parse_results(&format!(r#"<error code="{code}" description="x"/>"#)).unwrap_err();
        assert!(err.is_auth(), "code {code}");
    }
    let err = parse_results(r#"<error code="109" description="Invalid User Agent"/>"#).unwrap_err();
    assert!(!err.is_auth());
    assert_eq!(
        FetchError::from(err).to_string(),
        "indexer: error 109: Invalid User Agent"
    );
}

#[test]
fn bad_answers_are_refused() {
    assert!(matches!(parse_results("not xml"), Err(ParseError::Xml(_))));
    assert!(matches!(
        parse_results("<html><body>login</body></html>"),
        Err(ParseError::Unexpected(_))
    ));
    assert!(matches!(
        parse_results("<rss version=\"2.0\"/>"),
        Err(ParseError::Unexpected(_))
    ));
    assert!(matches!(
        parse_caps(NEWZNAB),
        Err(ParseError::Unexpected(_))
    ));
    assert_eq!(parse_results("<rss><channel/></rss>").unwrap(), vec![]);
}

#[test]
fn an_item_becomes_a_release() {
    let items = parse_results(NEWZNAB).unwrap();
    let now = Timestamp(1_700_000_000_000 + 90 * 60_000);
    let r = items[0].to_release(Protocol::Usenet, 3, now);
    assert_eq!(r.name, items[0].title);
    assert_eq!(r.size_bytes, Some(4_294_967_296));
    assert_eq!(r.indexer_priority, 3);
    assert_eq!(r.age_minutes, Some(90));
    assert_eq!(r.seeders, None);

    let items = parse_results(TORZNAB).unwrap();
    let r = items[0].to_release(Protocol::Torrent, 25, now);
    assert_eq!(r.seeders, Some(12));
    assert_eq!(r.peers, Some(15));
    assert_eq!(r.age_minutes, None, "torrents are not aged");
    assert_eq!(r.flags, ["internal", "freeleech", "doubleupload"]);
    assert_eq!(
        r.info_hash.as_deref(),
        Some("abcdef0123456789abcdef0123456789abcdef01")
    );
}

#[test]
fn kinds_round_trip() {
    for kind in IndexerKind::ALL {
        assert_eq!(IndexerKind::from_key(kind.key()), Some(kind));
    }
    assert_eq!(IndexerKind::from_key("rss"), None);
    assert_eq!(IndexerKind::Newznab.protocol(), Protocol::Usenet);
    assert_eq!(IndexerKind::Torznab.protocol(), Protocol::Torrent);
}

fn feed() -> Feed {
    Feed {
        base_url: "https://indexer.example/".into(),
        api_path: "api".into(),
        api_key: Secret::new("k3y"),
        categories: vec![2000, 2040],
        extra_query: None,
        // The tests point the base URL at a stub on loopback.
        base_local: true,
    }
}

#[test]
fn caps_url_has_no_search_params() {
    let url = search_url(&feed(), &Caps::default(), &Query::Caps, 0).unwrap();
    assert_eq!(url, "https://indexer.example/api?t=caps&apikey=k3y");
}

#[test]
fn a_movie_is_searched_by_the_ids_the_indexer_supports() {
    let caps = parse_caps(CAPS).unwrap();
    let query = Query::Movie {
        title: "The Movie".into(),
        year: Some(2021),
        imdb_id: Some("tt0133093".into()),
        tmdb_id: Some(603),
    };
    let url = search_url(&feed(), &caps, &query, 200).unwrap();
    assert_eq!(
        url,
        "https://indexer.example/api?t=movie&imdbid=0133093&tmdbid=603&cat=2000%2C2040\
         &extended=1&limit=100&offset=200&apikey=k3y"
    );

    // No usable id: a text search with the year.
    let mut caps_no_ids = caps.clone();
    caps_no_ids.movie_search.params = vec!["q".into()];
    let url = search_url(&feed(), &caps_no_ids, &query, 0).unwrap();
    assert!(url.contains("t=movie&q=The%20Movie%202021&"), "{url}");

    // No movie mode at all: plain search.
    caps_no_ids.movie_search.available = false;
    let url = search_url(&feed(), &caps_no_ids, &query, 0).unwrap();
    assert!(url.contains("t=search&q=The%20Movie%202021&"), "{url}");

    // Nothing at all.
    let empty = Caps::default();
    assert_eq!(
        search_url(&feed(), &empty, &query, 0),
        Err(UrlError::Unsupported)
    );
}

#[test]
fn an_episode_search_sends_season_and_episode() {
    let caps = parse_caps(CAPS).unwrap();
    let query = Query::Episode {
        title: "The Show".into(),
        tvdb_id: Some(81189),
        tmdb_id: Some(1396),
        imdb_id: Some("tt0903747".into()),
        season: Some(1),
        episode: Some(2),
        absolute: None,
    };
    let url = search_url(&feed(), &caps, &query, 0).unwrap();
    assert!(
        url.starts_with("https://indexer.example/api?t=tvsearch&tvdbid=81189&season=1&ep=2&"),
        "only tvdbid is supported: {url}"
    );

    let mut text_only = caps.clone();
    text_only.tv_search.available = false;
    let url = search_url(&feed(), &text_only, &query, 0).unwrap();
    assert!(url.contains("t=search&q=The%20Show%20S01E02&"), "{url}");

    let season = Query::Episode {
        title: "The Show".into(),
        tvdb_id: None,
        tmdb_id: None,
        imdb_id: None,
        season: Some(3),
        episode: None,
        absolute: None,
    };
    let url = search_url(&feed(), &caps, &season, 0).unwrap();
    assert!(url.contains("t=tvsearch&q=The%20Show&season=3&"), "{url}");

    // An anime episode's text search names the absolute number.
    let anime = Query::Episode {
        title: "The Show".into(),
        tvdb_id: None,
        tmdb_id: None,
        imdb_id: None,
        season: Some(1),
        episode: Some(5),
        absolute: Some(5),
    };
    let url = search_url(&feed(), &text_only, &anime, 0).unwrap();
    assert!(url.contains("t=search&q=The%20Show%2005&"), "{url}");
}

#[test]
fn url_details() {
    let mut f = feed();
    f.api_key = Secret::default();
    f.categories.clear();
    f.api_path = String::new();
    f.extra_query = Some("&attrs=poster".into());
    let url = search_url(&f, &Caps::default(), &Query::Recent, 0).unwrap();
    assert_eq!(
        url,
        "https://indexer.example/api?t=search&extended=1&limit=100&attrs=poster"
    );

    let caps = parse_caps(CAPS).unwrap();
    let url = search_url(&f, &caps, &Query::Text("a&b=c ü".into()), 0).unwrap();
    assert!(url.contains("q=a%26b%3Dc%20%C3%BC"), "{url}");

    for bad in [
        "indexer.example",
        "ftp://x",
        "https://",
        "https://x/?a=1",
        "http://a b",
    ] {
        f.base_url = bad.into();
        assert_eq!(
            search_url(&f, &caps, &Query::Caps, 0),
            Err(UrlError::BadBaseUrl),
            "{bad}"
        );
    }
}

#[tokio::test]
async fn indexer_calls_send_the_kownip_user_agent() {
    let server = crate::mock::http::FakeHttp::start(|_| {
        crate::mock::http::ok(r#"<error code="109" description="Invalid User Agent"/>"#)
    })
    .await;
    let feed = Feed {
        base_url: server.url(),
        ..feed()
    };
    let err = fetch_caps(&crate::indexer::Outbound::new(), &feed)
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), "indexer: error 109: Invalid User Agent");
    let seen = server.seen();
    assert_eq!(
        seen[0]
            .headers
            .get("user-agent")
            .and_then(|v| v.to_str().ok()),
        Some(crate::USER_AGENT)
    );
    assert!(crate::USER_AGENT.starts_with("kownip/"));
}

/// A result feed of `n` items numbered from `from`.
fn page_of(from: usize, n: usize) -> String {
    page_with_total(from, n, None)
}

/// As [`page_of`], with `<newznab:response>` giving `total` when set.
fn page_with_total(from: usize, n: usize, total: Option<usize>) -> String {
    let items: String = (from..from + n)
        .map(|i| {
            format!(
                "<item><title>Release.{i}.1080p-GRP</title><guid>g{i}</guid>\
                 <link>https://indexer.example/get/{i}</link></item>"
            )
        })
        .collect();
    let response = total
        .map(|t| format!(r#"<newznab:response offset="{from}" total="{t}"/>"#))
        .unwrap_or_default();
    format!(
        r#"<?xml version="1.0"?><rss version="2.0" xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel>{response}{items}</channel></rss>"#
    )
}

/// An indexer with `total` results that serves at most `per_page` a page,
/// whatever limit moss asks for.
async fn paged_indexer(total: usize, per_page: usize) -> crate::mock::http::FakeHttp {
    paged_indexer_with(total, per_page, false).await
}

/// As [`paged_indexer`]; with `tell`, each page says the total.
async fn paged_indexer_with(
    total: usize,
    per_page: usize,
    tell: bool,
) -> crate::mock::http::FakeHttp {
    crate::mock::http::FakeHttp::start(move |seen| {
        let offset: usize = seen.q("offset").parse().unwrap_or(0);
        let n = total.saturating_sub(offset).min(per_page);
        crate::mock::http::ok(page_with_total(offset, n, tell.then_some(total)))
    })
    .await
}

fn text_caps(limit_max: Option<u32>) -> Caps {
    Caps {
        limit_max,
        search: SearchMode {
            available: true,
            params: vec!["q".into()],
        },
        ..Caps::default()
    }
}

async fn read_pages(
    server: &crate::mock::http::FakeHttp,
    caps: &Caps,
    pages: u32,
) -> (Vec<IndexerRelease>, u32) {
    let feed = Feed {
        base_url: server.url(),
        ..feed()
    };
    let mut calls = 0;
    let items = fetch_results(
        &crate::indexer::Outbound::new(),
        &feed,
        caps,
        &Query::Text("release".into()),
        pages,
        &mut calls,
    )
    .await
    .unwrap();
    (items, calls)
}

fn offsets(server: &crate::mock::http::FakeHttp) -> Vec<String> {
    server
        .seen()
        .iter()
        .map(|s| s.q("offset").to_string())
        .collect()
}

#[tokio::test]
async fn without_a_caps_limit_paging_goes_on_while_pages_are_full() {
    // 50 a page although moss asks for 100, and no total: page 2 and 3 are
    // read, and the short third page ends it.
    let server = paged_indexer(120, 50).await;
    let (items, calls) = read_pages(&server, &text_caps(None), 5).await;
    assert_eq!(calls, 3);
    assert_eq!(offsets(&server), ["", "50", "100"]);
    assert_eq!(items.len(), 120);
    let guids: std::collections::HashSet<&str> = items.iter().map(|i| i.guid.as_str()).collect();
    assert_eq!(guids.len(), 120, "no result twice");
}

#[tokio::test]
async fn the_total_an_indexer_gives_ends_paging_exactly() {
    // 37 results, and the answer says so: one request.
    let server = paged_indexer_with(37, 50, true).await;
    let (items, calls) = read_pages(&server, &text_caps(None), 5).await;
    assert_eq!((items.len(), calls), (37, 1));
    // 120 at 50 a page: three requests, the last one short.
    let server = paged_indexer_with(120, 50, true).await;
    let (items, calls) = read_pages(&server, &text_caps(None), 5).await;
    assert_eq!((items.len(), calls), (120, 3));
    // 100 at 50 a page: two requests, not a third (empty) one.
    let server = paged_indexer_with(100, 50, true).await;
    let (items, calls) = read_pages(&server, &text_caps(None), 5).await;
    assert_eq!((items.len(), calls), (100, 2));
}

#[test]
fn the_total_is_read_from_the_response_element() {
    assert_eq!(parse_total(&page_with_total(0, 2, Some(37))), Some(37));
    assert_eq!(parse_total(&page_of(0, 2)), None);
    assert_eq!(parse_total("not xml"), None);
}

#[tokio::test]
async fn an_empty_page_ends_paging() {
    let server = paged_indexer(100, 50).await;
    let (items, calls) = read_pages(&server, &text_caps(None), 5).await;
    assert_eq!(items.len(), 100);
    assert_eq!(calls, 3, "the third page is empty");
}

#[tokio::test]
async fn paging_stays_within_the_page_budget() {
    let server = paged_indexer(500, 50).await;
    let (items, calls) = read_pages(&server, &text_caps(None), 2).await;
    assert_eq!(calls, 2);
    assert_eq!(items.len(), 100);
}

#[tokio::test]
async fn a_caps_limit_is_the_full_page() {
    // The caps say 40 a page: 40 is full, the next 40 too, 20 is short.
    let server = paged_indexer(100, 40).await;
    let (items, calls) = read_pages(&server, &text_caps(Some(40)), 5).await;
    assert_eq!(calls, 3);
    assert_eq!(offsets(&server), ["", "40", "80"]);
    assert!(server.seen().iter().all(|s| s.q("limit") == "40"));
    assert_eq!(items.len(), 100);
    // A page shorter than the caps limit ends paging at once.
    let server = paged_indexer(100, 30).await;
    let (items, calls) = read_pages(&server, &text_caps(Some(40)), 5).await;
    assert_eq!((items.len(), calls), (30, 1));
}

#[tokio::test]
async fn an_indexer_that_ignores_the_offset_is_read_once() {
    // The same 50 for every offset: the second page adds nothing new.
    let server =
        crate::mock::http::FakeHttp::start(|_| crate::mock::http::ok(page_of(0, 50))).await;
    let (items, calls) = read_pages(&server, &text_caps(None), 5).await;
    assert_eq!(calls, 2);
    assert_eq!(items.len(), 50, "each result once");
}

#[tokio::test]
async fn results_without_a_guid_are_kept_once_by_their_link() {
    // No guids, and the offset is ignored: the links tell the repeats.
    let page = || {
        let items: String = (0..50)
            .map(|i| {
                format!(
                    "<item><title>Release.{i}.1080p-GRP</title>\
                     <link>https://indexer.example/get/{i}</link></item>"
                )
            })
            .collect();
        format!(r#"<?xml version="1.0"?><rss version="2.0"><channel>{items}</channel></rss>"#)
    };
    let server = crate::mock::http::FakeHttp::start(move |_| crate::mock::http::ok(page())).await;
    let (items, calls) = read_pages(&server, &text_caps(None), 5).await;
    assert_eq!(calls, 2, "the second page adds nothing new");
    assert_eq!(items.len(), 50, "each result once");
    assert!(items
        .iter()
        .all(|i| Some(&i.guid) == i.download_url.as_ref()));
}

#[tokio::test]
async fn an_endless_answer_is_too_large_not_buffered() {
    // A chunked body that never ends: the read stops at the limit.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = axum::Router::new().fallback(|| async {
        let chunk = bytes::Bytes::from(vec![b'<'; 256 * 1024]);
        axum::body::Body::from_stream(futures_util::stream::repeat_with(move || {
            Ok::<_, std::convert::Infallible>(chunk.clone())
        }))
    });
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let feed = Feed {
        base_url: format!("http://127.0.0.1:{port}"),
        ..feed()
    };
    let err = fetch_caps(&crate::indexer::Outbound::new(), &feed)
        .await
        .unwrap_err();
    assert!(matches!(err, FetchError::TooLarge), "{err:?}");
}
