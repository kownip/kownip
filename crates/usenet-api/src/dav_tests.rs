//! The jobs in the WebDAV share: what a PROPFIND lists, GET, HEAD and Range of
//! a download on disk, of an on-demand file and of an archive member, the
//! upload of an NZB, and who sees any of it.

use axum::body::Body;
use axum::response::Response;
use http::{header, StatusCode};

use moss_acquisition::clients::model::Mode;
use moss_download::usenet_testkit::{mkv, ARTICLE};

use crate::testing::{bytes, compressed, header, locked, post, Fixture};

const VIDEO: &str = "Show.S01E01.mkv";

/// A PROPFIND of `path` with `depth`: the status and, for a 207, each href with
/// its size (none for a folder).
async fn list(f: &Fixture, path: &str, depth: &str) -> (StatusCode, Vec<(String, Option<u64>)>) {
    let name = header::HeaderName::from_static("depth");
    let response = f.dav("PROPFIND", path, &[(name, depth)], "").await;
    let status = response.status();
    let text = String::from_utf8(bytes(response).await).expect("UTF-8");
    let between = |text: &str, from: &str, to: &str| {
        let (_, rest) = text.split_once(from)?;
        Some(rest.split_once(to)?.0.to_string())
    };
    let found = text.split("<D:response>").skip(1).map(|item| {
        let size = between(item, "<D:getcontentlength>", "</D:getcontentlength>");
        assert_eq!(size.is_none(), item.contains("<D:collection"), "{item}");
        (
            between(item, "<D:href>", "</D:href>").expect("href"),
            size.map(|size| size.parse().expect("size")),
        )
    });
    (status, found.collect())
}

/// What a PROPFIND of `path` with depth 1 lists.
async fn listed(f: &Fixture, path: &str) -> Vec<(String, Option<u64>)> {
    let (status, found) = list(f, path, "1").await;
    assert_eq!(status, StatusCode::MULTI_STATUS, "{path}");
    found
}

fn folder(href: &str) -> (String, Option<u64>) {
    (href.to_string(), None)
}

fn file(href: &str, size: usize) -> (String, Option<u64>) {
    (href.to_string(), Some(size as u64))
}

/// Uploads `nzb` to `path`.
async fn put(f: &Fixture, path: &str, nzb: &[u8]) -> StatusCode {
    f.dav("PUT", path, &[], nzb.to_vec()).await.status()
}

/// Uploads `nzb` as the job `name` of "tv" and waits for its end.
async fn add(f: &Fixture, name: &str, nzb: &[u8]) {
    let path = format!("/dav/nzbs/tv/{name}.nzb");
    assert_eq!(put(f, &path, nzb).await, StatusCode::CREATED);
    let jobs = f.jobs.all().await;
    let job = jobs.iter().find(|job| job.folder == name).expect("job");
    let job = f.settled(job.id()).await;
    assert!(job.is_complete(), "{:?}", job.entry.job.message);
}

/// The file at `path` is `data`, whole and in ranges, and a HEAD and bad ranges
/// answer as RFC 9110 says.
async fn serves(f: &Fixture, path: &str, data: &[u8]) {
    let get = |range: Option<String>| async move {
        let range: Vec<_> = range.iter().map(|r| (header::RANGE, r.as_str())).collect();
        f.dav("GET", path, &range, "").await
    };
    let whole = get(None).await;
    assert_eq!(whole.status(), StatusCode::OK, "{path}");
    assert_eq!(header(&whole, header::ACCEPT_RANGES), "bytes");
    assert_eq!(
        header(&whole, header::CONTENT_LENGTH),
        data.len().to_string()
    );
    assert_eq!(header(&whole, header::CONTENT_TYPE), "video/x-matroska");
    assert!(bytes(whole).await == data, "the whole of {path}");

    let end = data.len() - 1;
    for (asked, from, to) in [
        ("bytes=0-0".to_string(), 0, 0),
        (
            format!("bytes={}-{}", ARTICLE - 3, ARTICLE + 3),
            ARTICLE - 3,
            ARTICLE + 3,
        ),
        (format!("bytes={}-", end - 9), end - 9, end),
        ("bytes=-7".to_string(), end - 6, end),
        (format!("bytes=5-{}", data.len() * 2), 5, end),
    ] {
        let part = get(Some(asked.clone())).await;
        assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT, "{path} {asked}");
        assert_eq!(
            header(&part, header::CONTENT_RANGE),
            format!("bytes {from}-{to}/{}", data.len()),
        );
        assert!(bytes(part).await == data[from..=to], "{path} {asked}");
    }
    for past in [format!("bytes={}-", data.len()), "bytes=-0".to_string()] {
        let refused = get(Some(past.clone())).await;
        assert_eq!(
            refused.status(),
            StatusCode::RANGE_NOT_SATISFIABLE,
            "{past}"
        );
        assert_eq!(
            header(&refused, header::CONTENT_RANGE),
            format!("bytes */{}", data.len())
        );
    }
    let head = f.dav("HEAD", path, &[], "").await;
    assert_eq!(head.status(), StatusCode::OK);
    assert_eq!(
        header(&head, header::CONTENT_LENGTH),
        data.len().to_string()
    );
    assert!(bytes(head).await.is_empty());
}

#[tokio::test]
async fn an_on_demand_job_is_listed_and_streamed() {
    let data = mkv(5 * ARTICLE + 77);
    let (posted, nzb) = post(VIDEO, &data);
    let f = Fixture::new(Mode::OnDemand, posted.articles.clone()).await;
    add(&f, "Show.S01E01", &nzb).await;

    let root = listed(&f, "/dav/").await;
    for name in ["/dav/library/", "/dav/content/", "/dav/nzbs/"] {
        assert!(root.contains(&folder(name)), "{root:?}");
    }
    assert_eq!(
        listed(&f, "/dav/content/").await,
        [folder("/dav/content/"), folder("/dav/content/tv/")]
    );
    assert_eq!(
        listed(&f, "/dav/content/tv/").await,
        [
            folder("/dav/content/tv/"),
            folder("/dav/content/tv/Show.S01E01/")
        ]
    );
    let path = format!("/dav/content/tv/Show.S01E01/{VIDEO}");
    assert_eq!(
        listed(&f, "/dav/content/tv/Show.S01E01/").await,
        [
            folder("/dav/content/tv/Show.S01E01/"),
            file(&path, data.len())
        ]
    );
    assert_eq!(
        list(&f, &path, "0").await,
        (StatusCode::MULTI_STATUS, vec![file(&path, data.len())])
    );
    assert_eq!(
        list(&f, "/dav/content/tv/", "0").await.1,
        [folder("/dav/content/tv/")]
    );
    for missing in [
        "/dav/content/movies/",
        "/dav/content/tv/Other/",
        "/dav/content/tv/Show.S01E01/x",
    ] {
        assert_eq!(
            list(&f, missing, "1").await.0,
            StatusCode::NOT_FOUND,
            "{missing}"
        );
        assert_eq!(
            f.dav("GET", missing, &[], "").await.status(),
            StatusCode::NOT_FOUND
        );
    }
    serves(&f, &path, &data).await;
    assert!(!f.folder.path().join("tv").exists(), "nothing is written");
}

#[tokio::test]
async fn a_download_is_served_from_disk() {
    let data = mkv(3 * ARTICLE + 5);
    let (posted, nzb) = post(VIDEO, &data);
    let f = Fixture::new(Mode::Download, posted.articles.clone()).await;
    add(&f, "Show.S01E01", &nzb).await;
    let path = format!("/dav/content/tv/Show.S01E01/{VIDEO}");
    serves(&f, &path, &data).await;
    // The file on disk is the one that is served.
    let on_disk = f.folder.path().join("tv/Show.S01E01").join(VIDEO);
    assert_eq!(std::fs::read(&on_disk).expect("the file"), data);
    std::fs::remove_file(&on_disk).expect("remove");
    let gone = f.dav("GET", &path, &[], "").await;
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);
}

/// The job has no post list: its folder says what it holds.
#[tokio::test]
async fn an_unpacked_download_shows_the_files_of_its_folder() {
    let (first, second) = (mkv(5 * ARTICLE), mkv(3 * ARTICLE));
    let archive = compressed(&[
        ("Show.S01E01.mkv", &first),
        ("Extras/Show.S01E02.mkv", &second),
    ]);
    let (posted, nzb) = post("Show.S01.7z", &archive);
    let f = Fixture::new(Mode::Download, posted.articles.clone()).await;
    add(&f, "Show.S01", &nzb).await;
    let on_disk = f.folder.path().join("tv/Show.S01");
    #[cfg(unix)]
    std::os::unix::fs::symlink(f.folder.path(), on_disk.join("link")).expect("link");

    let root = "/dav/content/tv/Show.S01/";
    let (one, two) = (
        format!("{root}{VIDEO}"),
        format!("{root}Extras/Show.S01E02.mkv"),
    );
    assert_eq!(
        listed(&f, root).await,
        [
            folder(root),
            folder(&format!("{root}Extras/")),
            file(&one, first.len())
        ]
    );
    serves(&f, &one, &first).await;
    serves(&f, &two, &second).await;

    let history = f.sab(&[("mode", "history")]).await;
    let slot = &history["history"]["slots"][0];
    assert_eq!(slot["status"], "Completed");
    assert_eq!(slot["storage"], on_disk.display().to_string());
    assert_eq!(slot["bytes"], first.len() + second.len());

    // An import takes one away: the other is the same file as before.
    let tag = |answer: Response| header(&answer, header::ETAG).to_string();
    let before = tag(f.dav("HEAD", &one, &[], "").await);
    std::fs::remove_dir_all(on_disk.join("Extras")).expect("remove");
    assert_eq!(
        listed(&f, root).await,
        [folder(root), file(&one, first.len())]
    );
    assert_eq!(
        f.dav("GET", &two, &[], "").await.status(),
        StatusCode::NOT_FOUND
    );
    assert!(!before.is_empty());
    assert_eq!(tag(f.dav("HEAD", &one, &[], "").await), before);
}

#[tokio::test]
async fn the_password_in_the_name_of_an_upload_opens_the_post_and_is_not_listed() {
    let (archive, movie) = locked();
    let (posted, nzb) = post("a.7z", &archive);
    let f = Fixture::new(Mode::OnDemand, posted.articles.clone()).await;
    let named = "/dav/nzbs/tv/Show%7B%7Bsecret%7D%7D.nzb";
    assert_eq!(put(&f, named, &nzb).await, StatusCode::CREATED);
    assert_eq!(put(&f, named, &nzb).await, StatusCode::CONFLICT);
    let jobs = f.jobs.all().await;
    let job = f.settled(jobs[0].id()).await;
    assert!(job.is_complete(), "{:?}", job.entry.job.message);

    let clean = file("/dav/nzbs/tv/Show.nzb", nzb.len());
    assert_eq!(
        listed(&f, "/dav/nzbs/tv/").await,
        [folder("/dav/nzbs/tv/"), clean.clone()]
    );
    // The app that uploaded it finds it under its own name.
    assert_eq!(list(&f, named, "0").await.1, [clean]);
    assert_eq!(
        listed(&f, "/dav/content/tv/").await,
        [folder("/dav/content/tv/"), folder("/dav/content/tv/Show/")]
    );
    let got = f
        .dav("GET", "/dav/content/tv/Show/Movie.mkv", &[], "")
        .await;
    assert!(bytes(got).await == movie);
}

/// An archive `7zz a -mx0` made of `Show.S01E01.mkv`, which is `mkv(40000)`:
/// its header, the file, and the archive's directory.
fn seven_zip(member: &[u8]) -> Vec<u8> {
    const HEAD: &str = "377abcaf271c0004cea357f8409c0000000000005200000000000000209a23c8";
    const TAIL: &str = "010406000109c0409c00070b01000101000cc0409c00080a01a09b51d600000501190a00\
                        000000000000000000112100530068006f0077002e00530030003100450030003100\
                        2e006d006b00760000000000";
    let hex = |text: &str| -> Vec<u8> {
        let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
        let pairs = digits
            .chunks(2)
            .map(|pair| std::str::from_utf8(pair).expect("hex"));
        pairs
            .map(|pair| u8::from_str_radix(pair, 16).expect("hex"))
            .collect()
    };
    [hex(HEAD), member.to_vec(), hex(TAIL)].concat()
}

#[tokio::test]
async fn a_member_of_a_7z_is_served_as_its_own_bytes() {
    let member = mkv(40000);
    let (posted, nzb) = post("Show.S01E01.7z", &seven_zip(&member));
    let f = Fixture::new(Mode::OnDemand, posted.articles.clone()).await;
    add(&f, "Show.S01E01", &nzb).await;
    let path = format!("/dav/content/tv/Show.S01E01/{VIDEO}");
    assert_eq!(
        listed(&f, "/dav/content/tv/Show.S01E01/").await,
        [
            folder("/dav/content/tv/Show.S01E01/"),
            file(&path, member.len())
        ]
    );
    serves(&f, &path, &member).await;
}

#[tokio::test]
async fn an_uploaded_nzb_adds_a_job_and_is_listed_as_it_was_sent() {
    let (posted, nzb) = post(VIDEO, &mkv(ARTICLE));
    let f = Fixture::new(Mode::OnDemand, posted.articles.clone()).await;
    // A category is a folder before it has a job.
    assert_eq!(
        listed(&f, "/dav/nzbs/").await,
        [
            folder("/dav/nzbs/"),
            folder("/dav/nzbs/movies/"),
            folder("/dav/nzbs/tv/")
        ]
    );
    add(&f, "Show.S01E01", &nzb).await;
    assert_eq!(
        put(&f, "/dav/nzbs/Plain.nzb", &nzb).await,
        StatusCode::CREATED
    );
    let path = "/dav/nzbs/tv/Show.S01E01.nzb";
    assert_eq!(
        listed(&f, "/dav/nzbs/tv/").await,
        [folder("/dav/nzbs/tv/"), file(path, nzb.len())]
    );
    assert!(listed(&f, "/dav/nzbs/")
        .await
        .contains(&file("/dav/nzbs/Plain.nzb", nzb.len())));
    let got = f.dav("GET", path, &[], "").await;
    assert_eq!(got.status(), StatusCode::OK);
    assert_eq!(header(&got, header::CONTENT_TYPE), "application/x-nzb");
    assert_eq!(bytes(got).await, nzb);
    let head = f.dav("HEAD", path, &[], "").await;
    assert_eq!(header(&head, header::CONTENT_LENGTH), nzb.len().to_string());
    assert!(bytes(head).await.is_empty());

    // Sent again it is no second job, also with the name in other letters.
    for again in [path, "/dav/nzbs/tv/SHOW.S01E01.nzb"] {
        assert_eq!(put(&f, again, &nzb).await, StatusCode::CONFLICT);
    }
    assert_eq!(f.jobs.all().await.len(), 2);
    let jobs = f.jobs.all().await;
    let plain = jobs.iter().find(|job| job.folder == "Plain").expect("job");
    assert_eq!(plain.entry.job.category, "default");
}

#[tokio::test]
async fn an_upload_that_is_no_nzb_or_has_no_folder_adds_nothing() {
    let (_, nzb) = post(VIDEO, &mkv(ARTICLE));
    let f = Fixture::new(Mode::OnDemand, Vec::new()).await;
    for (path, body, status) in [
        (
            "/dav/nzbs/tv/a.nzb",
            &b"hello"[..],
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        ("/dav/nzbs/tv/a.nzb", b"", StatusCode::UNPROCESSABLE_ENTITY),
        ("/dav/nzbs/music/a.nzb", &nzb, StatusCode::CONFLICT),
        // kownip's own category.
        ("/dav/nzbs/kownip/a.nzb", &nzb, StatusCode::CONFLICT),
        // Everything else in the share is read-only.
        ("/dav/nzbs/tv/a.txt", &nzb, StatusCode::METHOD_NOT_ALLOWED),
        ("/dav/nzbs/.nzb", &nzb, StatusCode::METHOD_NOT_ALLOWED),
        (
            "/dav/nzbs/tv/deep/a.nzb",
            &nzb,
            StatusCode::METHOD_NOT_ALLOWED,
        ),
        (
            "/dav/content/tv/a.nzb",
            &nzb,
            StatusCode::METHOD_NOT_ALLOWED,
        ),
        ("/dav/library/a.nzb", &nzb, StatusCode::METHOD_NOT_ALLOWED),
        ("/dav/a.nzb", &nzb, StatusCode::METHOD_NOT_ALLOWED),
    ] {
        assert_eq!(put(&f, path, body).await, status, "{path}");
    }
    let part = [(header::CONTENT_RANGE, "bytes 0-4/10")];
    let answer = f.dav("PUT", "/dav/nzbs/tv/a.nzb", &part, nzb).await;
    assert_eq!(answer.status(), StatusCode::BAD_REQUEST);
    for method in ["DELETE", "MKCOL", "MOVE", "COPY", "PROPPATCH", "POST"] {
        let answer = f.dav(method, "/dav/nzbs/tv/a.nzb", &[], "").await;
        assert_eq!(answer.status(), StatusCode::METHOD_NOT_ALLOWED, "{method}");
    }
    assert!(f.jobs.all().await.is_empty());
}

#[tokio::test]
async fn the_job_folders_are_for_administrators() {
    let (posted, nzb) = post(VIDEO, &mkv(ARTICLE));
    let f = Fixture::new(Mode::OnDemand, posted.articles.clone()).await;
    add(&f, "Show.S01E01", &nzb).await;
    let video = format!("/dav/content/tv/Show.S01E01/{VIDEO}");
    let as_bob = |method: &'static str, path: String| {
        let (f, nzb) = (&f, nzb.clone());
        async move {
            let depth = [(header::HeaderName::from_static("depth"), "1")];
            let body = if method == "PUT" { nzb } else { Vec::new() };
            f.dav_as(&f.bob, method, &path, &depth, body).await
        }
    };
    let root = bytes(as_bob("PROPFIND", "/dav/".into()).await).await;
    let root = String::from_utf8(root).expect("UTF-8");
    assert!(root.contains("/dav/library/"), "{root}");
    assert!(
        !root.contains("content/") && !root.contains("nzbs"),
        "{root}"
    );
    for (method, path) in [
        ("PROPFIND", "/dav/content/".to_string()),
        ("PROPFIND", "/dav/nzbs/".to_string()),
        ("GET", video.clone()),
        ("HEAD", video.clone()),
        ("GET", "/dav/nzbs/tv/Show.S01E01.nzb".to_string()),
    ] {
        let answer = as_bob(method, path.clone()).await;
        assert_eq!(answer.status(), StatusCode::NOT_FOUND, "{method} {path}");
    }
    let refused = as_bob("PUT", "/dav/nzbs/tv/b.nzb".into()).await.status();
    assert!(refused.is_client_error(), "{refused}");
    assert_eq!(f.jobs.all().await.len(), 1);

    let wrong = |answer: Response| {
        assert_eq!(answer.status(), StatusCode::UNAUTHORIZED);
        assert!(header(&answer, header::WWW_AUTHENTICATE).starts_with("Basic"));
    };
    for (method, path) in [
        ("PROPFIND", "/dav/content/"),
        ("GET", video.as_str()),
        ("PUT", "/dav/nzbs/tv/b.nzb"),
    ] {
        wrong(f.dav_as("nothing", method, path, &[], nzb.clone()).await);
        let bare = http::Request::builder().method(method).uri(path);
        wrong(f.send(bare.body(Body::empty()).expect("request")).await);
    }
    f.webdav.set(false);
    let off = f.dav("GET", &video, &[], "").await;
    assert_eq!(off.status(), StatusCode::NOT_FOUND);
}

/// kownip can have the same release twice. Each has a folder, and the paths do
/// not change places.
#[tokio::test]
async fn two_jobs_of_one_name_have_two_folders() {
    let (posted, nzb) = post(VIDEO, &mkv(ARTICLE));
    let f = Fixture::new(Mode::OnDemand, posted.articles.clone()).await;
    add(&f, "Same", &nzb).await;
    let downloader = f.downloaders.all().await.remove(0);
    let second = downloader
        .engine()
        .add(&nzb, "Same", "tv", true, moss_download::Verify::default())
        .expect("add");
    f.settled(&second).await;
    let folder_of_second = format!("/dav/content/tv/Same%20%28{}%29/", &second[..8]);
    assert_eq!(
        listed(&f, "/dav/content/tv/").await,
        [
            folder("/dav/content/tv/"),
            folder("/dav/content/tv/Same/"),
            folder(&folder_of_second)
        ]
    );
    assert_eq!(listed(&f, &folder_of_second).await.len(), 2);
}
