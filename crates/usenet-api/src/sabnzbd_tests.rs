//! The SABnzbd API as Sonarr and Radarr use it: the sequence of their
//! connection test, an add and its polls, each mode, the key, the switch, and
//! what must not be reached through it. `Fixture::sab` sends what
//! `SabnzbdProxy` of Sonarr sends.

use std::collections::HashMap;

use axum::body::Body;
use http::{header, Request, StatusCode};
use serde_json::{json, Value as Json};

use moss_acquisition::clients::model::Mode;
use moss_download::usenet_testkit::{mkv, ARTICLE};
use moss_download::ActiveJobs;

use crate::testing::{bytes, form_file, json, locked, post, sab_uri, web, Fixture, Log, Page};

const FILE: &str = "Show.S01E01.mkv";

/// `value` as text, with the path it is at in the message of a failure.
fn text<'j>(value: &'j Json, path: &str) -> &'j str {
    let found = value.pointer(path).and_then(Json::as_str);
    found.unwrap_or_else(|| panic!("no text at {path} in {value}"))
}

/// The slots of the queue or the history in `answer`.
fn slots<'j>(answer: &'j Json, of: &str) -> &'j Vec<Json> {
    let slots = answer[of]["slots"].as_array();
    slots.unwrap_or_else(|| panic!("no slots in {answer}"))
}

/// The id in the answer to an add that worked.
fn added(answer: &Json) -> String {
    assert_eq!(answer["status"], json!(true), "{answer}");
    let ids = answer["nzo_ids"].as_array().expect("ids");
    assert_eq!(ids.len(), 1, "{answer}");
    ids[0].as_str().expect("id").to_string()
}

#[tokio::test]
async fn sonarr_tests_the_connection_adds_a_file_and_polls_it_to_its_end() {
    let data = mkv(5 * ARTICLE);
    let (file, nzb) = post(FILE, &data);
    let f = Fixture::new(Mode::Download, file.articles.clone()).await;

    // The connection test: the version, then the configuration, whose
    // `complete_dir` is a full path so the full status is not asked for.
    assert_eq!(
        f.sab(&[("mode", "version")]).await,
        json!({"version": "4.5.1"})
    );
    let config = f.sab(&[("mode", "get_config")]).await;
    let complete = text(&config, "/config/misc/complete_dir").to_string();
    assert!(complete.starts_with('/'), "{complete}");
    assert_eq!(complete, f.folder.path().display().to_string());
    let categories = config["config"]["categories"].as_array().expect("list");
    let dirs: Vec<(&str, &str)> = categories
        .iter()
        .map(|c| (text(c, "/name"), text(c, "/dir")))
        .collect();
    assert_eq!(dirs, [("*", "default"), ("tv", "tv"), ("movies", "movies")]);
    // What Sonarr refuses or warns about: sorting, a check first, and a history
    // that forgets.
    let misc = &config["config"]["misc"];
    for name in [
        "enable_tv_sorting",
        "enable_movie_sorting",
        "enable_date_sorting",
        "pre_check",
    ] {
        assert_eq!(misc[name], json!(false), "{name}");
    }
    assert_eq!(misc["history_retention"], json!(""));
    assert_eq!(misc["history_retention_option"], json!("all"));
    assert_eq!(config["config"]["sorters"], json!([]));

    // The provider holds the third article, so the job is on its way.
    let (arrived, release) = f.server.hold_article(&file.articles[2].message_id);
    let answer = f
        .add_file(
            "Show.S01E01.nzb",
            &nzb,
            &[("cat", "tv"), ("priority", "-100")],
        )
        .await;
    let id = added(&answer);
    arrived.await.expect("the article is asked for");

    let poll = [("start", "0"), ("limit", "0"), ("category", "tv")];
    let queue = f.sab(&[&[("mode", "queue")], &poll[..]].concat()).await;
    assert_eq!(queue["queue"]["paused"], json!(false));
    let slot = &slots(&queue, "queue")[..];
    assert_eq!(slot.len(), 1, "{queue}");
    assert_eq!(text(&slot[0], "/nzo_id"), id);
    assert_eq!(text(&slot[0], "/status"), "Downloading");
    assert_eq!(text(&slot[0], "/filename"), "Show.S01E01");
    assert_eq!(text(&slot[0], "/cat"), "tv");
    assert_eq!(text(&slot[0], "/priority"), "Normal");
    let size = format!("{:.2}", data.len() as f64 / 1048576.0);
    assert_eq!(text(&slot[0], "/mb"), size);
    for number in ["/mbleft", "/percentage"] {
        let shown = text(&slot[0], number);
        assert!(shown.parse::<f64>().is_ok(), "{number} is {shown}");
    }
    assert_eq!(text(&slot[0], "/timeleft").split(':').count(), 3);
    let history = [
        ("mode", "history"),
        ("start", "0"),
        ("limit", "60"),
        ("category", "tv"),
    ];
    assert!(slots(&f.sab(&history).await, "history").is_empty());

    release.send(()).expect("the article is held");
    f.settled(&id).await;

    let queue = f.sab(&[&[("mode", "queue")], &poll[..]].concat()).await;
    assert!(slots(&queue, "queue").is_empty(), "{queue}");
    let answer = f.sab(&history).await;
    let slot = &slots(&answer, "history")[..];
    assert_eq!(slot.len(), 1, "{answer}");
    assert_eq!(text(&slot[0], "/nzo_id"), id);
    assert_eq!(text(&slot[0], "/status"), "Completed");
    assert_eq!(text(&slot[0], "/name"), "Show.S01E01");
    assert_eq!(text(&slot[0], "/nzb_name"), "Show.S01E01.nzb");
    assert_eq!(text(&slot[0], "/category"), "tv");
    assert_eq!(text(&slot[0], "/fail_message"), "");
    assert_eq!(slot[0]["bytes"], json!(data.len()));
    assert!(slot[0]["completed"].as_u64() > Some(1_700_000_000));
    // Sonarr imports from here.
    let storage = text(&slot[0], "/storage");
    assert_eq!(storage, format!("{complete}/tv/Show.S01E01"));
    let on_disk = std::path::Path::new(storage).join(FILE);
    assert_eq!(std::fs::read(&on_disk).expect("the file"), data);

    // After the import Sonarr deletes the files itself, then the entry.
    let gone = f
        .sab(&[
            ("mode", "history"),
            ("name", "delete"),
            ("del_files", "1"),
            ("value", &id),
            ("archive", "1"),
        ])
        .await;
    assert_eq!(gone, json!({"status": true}));
    assert!(slots(&f.sab(&history).await, "history").is_empty());
    assert!(
        on_disk.exists(),
        "a completed job keeps its files, as in SABnzbd"
    );
}

/// Sonarr and Radarr know SABnzbd's own message word for word: they warn and leave the
/// download in their queue. For any other they blocklist the release and take another.
#[tokio::test]
async fn a_full_disk_has_the_message_of_sabnzbd() {
    let packed = crate::testing::compressed(&[(FILE, &mkv(ARTICLE))]);
    for (name, data) in [(FILE, mkv(ARTICLE)), ("Show.S01E01.7z", packed)] {
        let (file, nzb) = post(name, &data);
        let f = Fixture::new(Mode::Download, file.articles.clone()).await;
        // Nothing can be written: a file is where the folder of the category goes.
        let (arrived, go_on) = f.server.hold_article(&file.articles[0].message_id);
        let id = added(&f.add_file("a.nzb", &nzb, &[("cat", "tv")]).await);
        arrived.await.expect("the article is asked for");
        std::fs::write(f.folder.path().join("tv"), b"").expect("a file");
        go_on.send(()).expect("the article is held");
        let job = f.settled(&id).await;
        let item = job.downloader.engine().items("tv").remove(0);
        assert!(item.retryable, "kownip does not blocklist it: {item:?}");
        let history = f.sab(&[("mode", "history")]).await;
        let slot = &slots(&history, "history")[0];
        assert_eq!(text(slot, "/status"), "Failed");
        assert_eq!(
            text(slot, "/fail_message"),
            "Unpacking failed, write error or disk is full?"
        );
    }
}

/// An app imports from a folder on disk, and an on-demand client writes none.
#[tokio::test]
async fn an_on_demand_client_takes_nothing_and_shows_nothing() {
    let (file, nzb) = post(FILE, &mkv(ARTICLE));
    let f = Fixture::new(Mode::OnDemand, file.articles.clone()).await;
    let port = web(HashMap::from([("/a.nzb", (vec![], nzb.clone()))])).await;
    let link = format!("http://indexer.example:{port}/a.nzb");
    for (category, why) in [
        (
            "tv",
            "kownip has no enabled built-in Usenet client in download mode, and one that \
             streams on demand writes no files to import",
        ),
        (
            "kownip",
            "the download client \"Usenet\" streams on demand and writes no files to import; \
             use one in download mode",
        ),
    ] {
        let by_file = f.add_file("a.nzb", &nzb, &[("cat", category)]).await;
        let by_link = [
            ("mode", "addurl"),
            ("name", link.as_str()),
            ("cat", category),
        ];
        for answer in [by_file, f.sab(&by_link).await] {
            assert_eq!(answer["status"], json!(false), "{category}");
            assert_eq!(text(&answer, "/error"), why);
        }
    }

    // One put in the share is streamed, and no app of this API can import it.
    let put = f.dav("PUT", "/dav/nzbs/tv/a.nzb", &[], nzb).await;
    assert_eq!(put.status(), StatusCode::CREATED);
    let id = f.jobs.all().await[0].id().to_string();
    f.settled(&id).await;
    assert!(slots(&f.sab(&[("mode", "history")]).await, "history").is_empty());
}

#[tokio::test]
async fn the_status_modes_say_the_folder_the_version_and_the_pause() {
    let f = Fixture::new(Mode::Download, Vec::new()).await;
    for mode in ["status", "fullstatus"] {
        let status = f.sab(&[("mode", mode), ("skip_dashboard", "1")]).await;
        assert_eq!(text(&status, "/status/version"), "4.5.1");
        assert_eq!(status["status"]["paused"], json!(false));
        assert_eq!(
            text(&status, "/status/completedir"),
            f.folder.path().display().to_string()
        );
        for number in ["/status/diskspace1", "/status/kbpersec"] {
            let shown = text(&status, number);
            assert!(shown.parse::<f64>().is_ok(), "{number} is {shown}");
        }
    }
}

#[tokio::test]
async fn the_categories_are_the_set_ones_without_those_of_kownip() {
    let f = Fixture::new(Mode::Download, Vec::new()).await;
    let categories = || f.sab(&[("mode", "get_cats")]);
    assert_eq!(
        categories().await,
        json!({"categories": ["*", "tv", "movies"]})
    );
    // "kownip" is the category of the built-in client: its own downloads.
    f.jobs.set_categories("anime, kownip");
    assert_eq!(categories().await, json!({"categories": ["*", "anime"]}));
}

#[tokio::test]
async fn an_unknown_category_is_refused_and_none_is_the_default_one() {
    let (file, nzb) = post(FILE, &mkv(ARTICLE));
    let f = Fixture::new(Mode::Download, file.articles.clone()).await;
    for category in ["sonarr", "kownip"] {
        let answer = f.add_file("a.nzb", &nzb, &[("cat", category)]).await;
        assert_eq!(answer["status"], json!(false), "{category}");
        assert_eq!(
            text(&answer, "/error"),
            "kownip has no such download category"
        );
    }
    for (name, category) in [
        ("a", None),
        ("b", Some("*")),
        ("c", Some("Default")),
        ("d", Some("TV")),
    ] {
        let category: Vec<(&str, &str)> = category.iter().map(|c| ("cat", *c)).collect();
        let id = added(&f.add_file(name, &nzb, &category).await);
        f.settled(&id).await;
    }
    let answer = f.sab(&[("mode", "history")]).await;
    let mut named: Vec<(&str, &str)> = slots(&answer, "history")
        .iter()
        .map(|s| (text(s, "/name"), text(s, "/category")))
        .collect();
    named.sort_unstable();
    assert_eq!(named, [("a", "*"), ("b", "*"), ("c", "*"), ("d", "tv")]);
}

#[tokio::test]
async fn addfile_names_the_job_and_numbers_a_second_one() {
    let (file, nzb) = post(FILE, &mkv(ARTICLE));
    let f = Fixture::new(Mode::Download, file.articles.clone()).await;
    let mut names = Vec::new();
    for params in [
        &[("cat", "tv")][..],
        &[("cat", "tv")],
        &[("cat", "tv"), ("nzbname", "Another name")],
    ] {
        let id = added(&f.add_file("Show.S01E01.nzb", &nzb, params).await);
        let job = f.settled(&id).await;
        names.push(job.entry.job.name.clone());
        assert!(
            job.entry.folder.join(FILE).exists(),
            "{}",
            job.entry.job.name
        );
    }
    assert_eq!(names, ["Show.S01E01", "Show.S01E01 (2)", "Another name"]);
}

#[tokio::test]
async fn addfile_refuses_what_is_no_nzb_and_a_request_without_a_file() {
    let f = Fixture::new(Mode::Download, Vec::new()).await;
    let answer = f.add_file("a.nzb", b"<html>", &[("cat", "tv")]).await;
    assert_eq!(answer["status"], json!(false));
    assert!(!text(&answer, "/error").is_empty());

    let uri = sab_uri(&[("mode", "addfile"), ("apikey", &f.admin)]);
    let bare = Request::post(&uri).body(Body::empty()).expect("request");
    assert_eq!(
        text(&json(f.send(bare).await).await, "/error"),
        "expects one parameter"
    );
    let broken = Request::post(&uri)
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=xyz")
        .body(Body::from("--xyz\r\nno end"));
    assert_eq!(
        text(
            &json(f.send(broken.expect("request")).await).await,
            "/error"
        ),
        "the form could not be read"
    );
    assert!(f.jobs.all().await.is_empty());
}

#[tokio::test]
async fn the_parameters_of_a_form_count_as_those_of_the_query() {
    let (file, nzb) = post(FILE, &mkv(ARTICLE));
    let f = Fixture::new(Mode::Download, file.articles.clone()).await;
    let field = |name: &str, value: &str| {
        format!("--xyz\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
    };
    // The key and the mode are before the file, the category after it.
    let mut body = (field("mode", "addfile") + &field("apikey", &f.admin)).into_bytes();
    let file = form_file("nzbfile", "Show.S01E01.nzb", &nzb);
    body.extend_from_slice(&file[..file.len() - b"--xyz--\r\n".len()]);
    body.extend_from_slice(field("cat", "tv").as_bytes());
    body.extend_from_slice(b"--xyz--\r\n");
    let request = Request::post(crate::sabnzbd::PATH)
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=xyz")
        .body(Body::from(body));
    let id = added(&json(f.send(request.expect("request")).await).await);
    assert_eq!(f.settled(&id).await.entry.job.category, "tv");

    let body = format!("mode=queue&apikey={}", f.admin);
    let request = Request::post(crate::sabnzbd::PATH)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(body));
    let queue = json(f.send(request.expect("request")).await).await;
    assert!(slots(&queue, "queue").is_empty());
}

#[tokio::test]
async fn addurl_fetches_the_nzb_and_names_the_job() {
    let (file, nzb) = post(FILE, &mkv(ARTICLE));
    let f = Fixture::new(Mode::Download, file.articles.clone()).await;
    let named = vec![(
        "content-disposition",
        "attachment; filename=\"Show.S01E01.nzb\"".to_string(),
    )];
    let port = web(HashMap::from([
        ("/get", (named, nzb.clone())),
        ("/files/Show.S01E02.nzb", (Vec::new(), nzb.clone())),
        ("/page", (Vec::new(), b"<html>sign in</html>".to_vec())),
    ]))
    .await;
    let add = |path: &str, more: &[(&'static str, &'static str)]| {
        let url = format!("http://indexer.test:{port}{path}");
        let more = more.to_vec();
        let f = &f;
        async move {
            let mut params = vec![("mode", "addurl"), ("name", url.as_str()), ("cat", "tv")];
            params.extend(more);
            f.sab(&params).await
        }
    };
    for (path, more, name) in [
        ("/get?apikey=k", &[][..], "Show.S01E01"),
        ("/files/Show.S01E02.nzb", &[], "Show.S01E02"),
        ("/get", &[("nzbname", "Chosen")], "Chosen"),
    ] {
        let id = added(&add(path, more).await);
        assert_eq!(f.settled(&id).await.entry.job.name, name);
    }
    for path in ["/page", "/missing"] {
        let answer = add(path, &[]).await;
        assert_eq!(answer["status"], json!(false), "{path}");
        assert!(
            !text(&answer, "/error").contains("indexer.test"),
            "{answer}"
        );
    }
    assert_eq!(f.jobs.all().await.len(), 3);
}

#[tokio::test]
async fn addurl_never_reaches_the_local_network() {
    let (_, nzb) = post(FILE, &mkv(ARTICLE));
    let f = Fixture::new(Mode::Download, Vec::new()).await;
    let port = web(HashMap::from([("/nzb", (Vec::new(), nzb))])).await;
    let local = format!("http://127.0.0.1:{port}/nzb");
    let moved = web(HashMap::from([(
        "/moved",
        (
            vec![("status", "302".to_string()), ("location", local.clone())],
            Vec::new(),
        ),
    )]))
    .await;
    for url in [
        local,
        format!("http://indexer.test:{moved}/moved"),
        "http://169.254.169.254/latest".to_string(),
        "http://[::1]/".to_string(),
    ] {
        let answer = f.sab(&[("mode", "addurl"), ("name", &url)]).await;
        assert_eq!(answer["status"], json!(false), "{url}");
        let error = text(&answer, "/error");
        assert!(error.contains("local network address"), "{url}: {error}");
    }
    for url in ["", "file:///etc/passwd", "magnet:?xt=urn:btih:0"] {
        let answer = f.sab(&[("mode", "addurl"), ("name", url)]).await;
        assert_eq!(answer["status"], json!(false), "{url}");
    }
    assert!(f.jobs.all().await.is_empty());
}

#[tokio::test]
async fn the_queue_and_the_history_take_pages_and_filters() {
    let (file, nzb) = post(FILE, &mkv(ARTICLE));
    let (_, missing) = post("Gone.mkv", &mkv(ARTICLE));
    let f = Fixture::new(Mode::Download, file.articles.clone()).await;
    for (name, category, nzb) in [
        ("one", "tv", &nzb),
        ("two", "movies", &nzb),
        ("three", "tv", &missing),
    ] {
        let id = added(&f.add_file(name, nzb, &[("cat", category)]).await);
        f.settled(&id).await;
    }
    let names = |params: &'static [(&'static str, &'static str)]| {
        let f = &f;
        async move {
            let answer = f.sab(&[&[("mode", "history")], params].concat()).await;
            let names = slots(&answer, "history").iter();
            let names = names.map(|s| text(s, "/name").to_string());
            (
                names.collect::<Vec<_>>(),
                answer["history"]["noofslots"].clone(),
            )
        }
    };
    // The newest first.
    assert_eq!(
        names(&[]).await,
        (vec!["three".into(), "two".into(), "one".into()], json!(3))
    );
    assert_eq!(
        names(&[("start", "1"), ("limit", "1")]).await,
        (vec!["two".into()], json!(3))
    );
    assert_eq!(names(&[("cat", "tv")]).await.0, ["three", "one"]);
    assert_eq!(names(&[("search", "TW")]).await.0, ["two"]);
    assert_eq!(names(&[("failed_only", "1")]).await.0, ["three"]);
    assert_eq!(
        names(&[("status", "Completed"), ("category", "tv")])
            .await
            .0,
        ["one"]
    );
    assert_eq!(names(&[("archive", "1")]).await.0, [] as [String; 0]);
}

#[tokio::test]
async fn a_failed_job_says_why_and_a_delete_takes_its_files() {
    let (_, nzb) = post(FILE, &mkv(4 * ARTICLE));
    let f = Fixture::new(Mode::Download, Vec::new()).await;
    let id = added(&f.add_file("Show.nzb", &nzb, &[("cat", "tv")]).await);
    let job = f.settled(&id).await;
    let answer = f.sab(&[("mode", "history")]).await;
    let slot = &slots(&answer, "history")[0];
    assert_eq!(text(slot, "/status"), "Failed");
    assert!(!text(slot, "/fail_message").is_empty());
    assert_eq!(text(slot, "/storage"), "");

    std::fs::create_dir_all(&job.entry.folder).expect("folder");
    std::fs::write(job.entry.folder.join("part"), b"left").expect("a part");
    let gone = f
        .sab(&[
            ("mode", "history"),
            ("name", "delete"),
            ("del_files", "1"),
            ("value", "failed"),
        ])
        .await;
    assert_eq!(gone, json!({"status": true}));
    assert!(!job.entry.folder.exists());
    assert!(f.jobs.all().await.is_empty());
}

#[tokio::test]
async fn a_delete_from_the_queue_stops_the_download() {
    let (file, nzb) = post(FILE, &mkv(5 * ARTICLE));
    let f = Fixture::new(Mode::Download, file.articles.clone()).await;
    let (arrived, _release) = f.server.hold_article(&file.articles[2].message_id);
    let id = added(&f.add_file("Show.nzb", &nzb, &[("cat", "tv")]).await);
    arrived.await.expect("the article is asked for");
    // The history does not have it, so nothing is deleted there.
    let delete = |mode: &'static str, value: String| {
        let f = &f;
        async move {
            f.sab(&[
                ("mode", mode),
                ("name", "delete"),
                ("del_files", "1"),
                ("value", &value),
            ])
            .await
        }
    };
    delete("history", id.clone()).await;
    assert_eq!(f.jobs.all().await.len(), 1);
    assert_eq!(
        delete("queue", "someone-elses".into()).await,
        json!({"status": false, "nzo_ids": []})
    );
    assert_eq!(
        delete("queue", id.clone()).await,
        json!({"status": true, "nzo_ids": [id]})
    );
    assert!(f.jobs.all().await.is_empty());
    assert!(!f.folder.path().join("tv/Show").exists());
}

#[tokio::test]
async fn kownips_own_downloads_are_neither_shown_nor_deleted() {
    let (file, nzb) = post(FILE, &mkv(ARTICLE));
    let f = Fixture::new(Mode::Download, file.articles.clone()).await;
    // One that a grab names, also when its category is another app's now, and
    // one in kownip's own category.
    let id = added(&f.add_file("grabbed", &nzb, &[("cat", "tv")]).await);
    f.settled(&id).await;
    f.db.db()
        .query(
            "INSERT INTO grabs (id, client_name, client_item_id, protocol, release_title, guid, \
             target, state, created_at, updated_at) \
             VALUES ('g1', 'Usenet', ?, 'usenet', 'R', 'g', '{}', 'imported', 0, 0)",
        )
        .bind(id.as_str())
        .execute(f.db.db())
        .await
        .expect("grab");
    let downloader = f.downloaders.all().await.remove(0);
    let own = downloader
        .engine()
        .add(
            &nzb,
            "own",
            "kownip",
            true,
            moss_download::Verify::default(),
        )
        .expect("add");
    f.settled(&own).await;

    for mode in ["queue", "history"] {
        assert!(slots(&f.sab(&[("mode", mode)]).await, mode).is_empty());
        for value in ["all", id.as_str(), own.as_str()] {
            f.sab(&[
                ("mode", mode),
                ("name", "delete"),
                ("value", value),
                ("del_files", "1"),
            ])
            .await;
        }
    }
    assert_eq!(f.jobs.all().await.len(), 2);
}

#[tokio::test]
async fn without_a_downloader_an_add_says_so() {
    let (_, nzb) = post(FILE, &mkv(ARTICLE));
    let f = Fixture::new(Mode::Download, Vec::new()).await;
    let client = f.clients.get_client("c-usenet").await.expect("client");
    let mut off = client.settings.clone();
    off.enabled = false;
    // Deleted, with one left that is off and one that is for a tag only.
    f.clients.delete_client("c-usenet").await.expect("delete");
    f.client("c-off", &off).await;
    let mut tagged = client.settings.clone();
    (tagged.name, tagged.tags) = ("Tagged".into(), vec!["4k".into()]);
    f.client("c-tagged", &tagged).await;
    let answer = f.add_file("a.nzb", &nzb, &[]).await;
    assert_eq!(
        text(&answer, "/error"),
        "kownip has no enabled built-in Usenet client in download mode, and one that \
         streams on demand writes no files to import"
    );
}

#[tokio::test]
async fn a_download_goes_to_the_first_client_in_download_mode() {
    let (file, nzb) = post(FILE, &mkv(ARTICLE));
    let f = Fixture::new(Mode::Download, file.articles.clone()).await;
    for (id, mode, priority) in [
        ("c-stream", Mode::OnDemand, 0),
        ("c-first", Mode::Download, 1),
    ] {
        let mut client = f.settings(id, mode);
        client.priority = priority;
        f.client(id, &client).await;
    }
    let id = added(&f.add_file("a.nzb", &nzb, &[]).await);
    let job = f.settled(&id).await;
    assert_eq!(job.downloader.id(), "c-first");
    assert!(!job.entry.on_demand);
}

#[tokio::test]
async fn other_modes_and_actions_are_not_implemented() {
    let f = Fixture::new(Mode::Download, Vec::new()).await;
    for params in [
        &[][..],
        &[("mode", "shutdown")],
        &[("mode", "retry"), ("value", "x")],
        &[("mode", "queue"), ("name", "purge")],
        &[("mode", "status"), ("name", "delete_all_orphan")],
        &[("mode", "history"), ("name", "mark_as_completed")],
    ] {
        let answer = f.sab(params).await;
        assert_eq!(answer["status"], json!(false));
        assert_eq!(text(&answer, "/error"), "not implemented", "{params:?}");
    }
    for mode in ["queue", "history"] {
        let answer = f.sab(&[("mode", mode), ("name", "delete")]).await;
        assert_eq!(text(&answer, "/error"), "expects one parameter");
    }
}

/// Every mode but the version needs the key of an administrator. The texts are
/// the ones Sonarr looks for to say that the key is wrong, and it reads them
/// from a 200 only.
#[tokio::test]
async fn only_an_administrators_key_is_taken() {
    let f = Fixture::new(Mode::Download, Vec::new()).await;
    let error = |params: &'static str, secret: String| {
        let f = &f;
        async move {
            let answer = f.sab_with(&[("mode", "queue"), (params, &secret)]).await;
            answer["error"].as_str().map(str::to_string)
        }
    };
    assert_eq!(
        error("x", String::new()).await.as_deref(),
        Some("API Key Required")
    );
    assert_eq!(
        error("apikey", String::new()).await.as_deref(),
        Some("API Key Required")
    );
    assert_eq!(
        error("apikey", "nothing".into()).await.as_deref(),
        Some("API Key Incorrect")
    );
    assert_eq!(
        error("apikey", f.bob.clone()).await.as_deref(),
        Some("API Key Incorrect: the key's user is not an administrator")
    );
    assert_eq!(error("apikey", f.admin.clone()).await, None);
    assert_eq!(error("ma_password", f.admin.clone()).await, None);
    assert_eq!(
        f.sab_with(&[("mode", "version")]).await,
        json!({"version": "4.5.1"})
    );

    f.db.db()
        .query("UPDATE access_keys SET revoked_at = 1 WHERE user_id = 'u-admin'")
        .execute(f.db.db())
        .await
        .expect("revoke");
    assert_eq!(
        error("apikey", f.admin.clone()).await.as_deref(),
        Some("API Key Incorrect")
    );
}

/// A request with a wrong key is refused before its NZB is read.
#[tokio::test]
async fn the_nzb_of_a_request_without_a_key_is_not_read() {
    let f = Fixture::new(Mode::Download, Vec::new()).await;
    let head = form_file("name", "a.nzb", b"<nzb>");
    let head = head[..head.len() - b"\r\n--xyz--\r\n".len()].to_vec();
    let read = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = std::sync::Arc::clone(&read);
    let parts = [0, 1].into_iter().map(move |part| match part {
        0 => Ok::<_, std::io::Error>(head.clone()),
        _ => {
            seen.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(vec![b' '; 64 << 10])
        }
    });
    let body = Body::from_stream(futures_util::stream::iter(parts));
    let request = Request::post(sab_uri(&[("mode", "addfile"), ("apikey", "wrong")]))
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=xyz")
        .body(body);
    let answer = json(f.send(request.expect("request")).await).await;
    assert_eq!(text(&answer, "/error"), "API Key Incorrect");
    assert!(!read.load(std::sync::atomic::Ordering::SeqCst));
}

#[tokio::test]
async fn off_the_path_is_a_404_like_any_other() {
    let f = Fixture::new(Mode::Download, Vec::new()).await;
    let get = || Request::get(sab_uri(&[("mode", "version")])).body(Body::empty());
    let put = Request::put(crate::sabnzbd::PATH).body(Body::empty());
    assert_eq!(
        f.send(put.expect("request")).await.status(),
        StatusCode::METHOD_NOT_ALLOWED
    );
    f.sabnzbd.set(false);
    let off = f.send(get().expect("request")).await;
    assert_eq!(off.status(), StatusCode::NOT_FOUND);
    let text = bytes(off).await;
    assert!(!String::from_utf8_lossy(&text)
        .to_lowercase()
        .contains("sab"));
    f.sabnzbd.set(true);
    assert_eq!(
        f.send(get().expect("request")).await.status(),
        StatusCode::OK
    );
}

/// Keys and links arrive in the query. At the most detailed level, with no
/// scrubber, no line this server writes has them.
#[tokio::test]
async fn no_key_and_no_link_is_logged() {
    let (file, nzb) = post(FILE, &mkv(ARTICLE));
    let f = Fixture::new(Mode::Download, file.articles.clone()).await;
    let port = web(HashMap::from([("/get", (Vec::new(), nzb.clone()))])).await;
    let log = Log::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(log.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let guard = moss_platform::testlog::capture(subscriber);

    let id = added(&f.add_file("a.nzb", &nzb, &[("cat", "tv")]).await);
    f.settled(&id).await;
    for path in ["get", "missing"] {
        let url = format!("http://indexer.test:{port}/{path}?apikey=link-secret");
        f.sab(&[("mode", "addurl"), ("name", &url)]).await;
    }
    f.sab(&[("mode", "nothing")]).await;
    f.sab_with(&[("mode", "queue"), ("apikey", &f.bob)]).await;
    f.sab_with(&[("mode", "queue"), ("apikey", "wrong-secret")])
        .await;
    f.dav("PROPFIND", "/dav/content/", &[], Body::empty()).await;
    drop(guard);

    let text = log.text();
    assert!(text.contains("sabnzbd api: refused a key"), "{text}");
    for secret in [
        f.admin.as_str(),
        f.bob.as_str(),
        "wrong-secret",
        "link-secret",
    ] {
        let line = text.lines().find(|line| line.contains(secret));
        assert_eq!(line, None);
    }
}

/// Each way an app can give the password of a post. The engine gets it, and no answer
/// and no log line has it.
#[tokio::test]
async fn the_password_of_a_post_opens_it_and_is_never_shown() {
    let (archive, movie) = locked();
    let (file, nzb) = post("a.7z", &archive);
    let f = Fixture::new(Mode::Download, file.articles.clone()).await;
    let given = |name: &str| -> Page {
        let value = format!("attachment; filename=\"{name}\"");
        (vec![("content-disposition", value)], nzb.clone())
    };
    let port = web(HashMap::from([
        ("/plain", given("Show.nzb")),
        ("/named", given("Show{{secret}}.nzb")),
        ("/Show%7B%7Bsecret%7D%7D.nzb", (Vec::new(), nzb.clone())),
    ]))
    .await;
    let log = Log::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(log.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let guard = moss_platform::testlog::capture(subscriber);

    let mut ids = Vec::new();
    for (name, params) in [
        ("Show{{secret}}.nzb", &[][..]),
        ("Show.nzb", &[("password", "secret")]),
        ("a.nzb", &[("nzbname", "Show{{secret}}")]),
        // A wrong one does not hide the right one.
        ("Show{{secret}}.nzb", &[("password", "mistaken")]),
    ] {
        let params = [&[("cat", "tv")], params].concat();
        ids.push(added(&f.add_file(name, &nzb, &params).await));
    }
    for (path, params) in [
        ("plain", &[("password", "secret")][..]),
        ("named", &[]),
        ("Show%7B%7Bsecret%7D%7D.nzb", &[]),
    ] {
        let url = format!("http://indexer.test:{port}/{path}");
        let add = [("mode", "addurl"), ("name", url.as_str()), ("cat", "tv")];
        ids.push(added(&f.sab(&[&add, params].concat()).await));
    }
    let mut shown = f.sab(&[("mode", "queue")]).await.to_string();
    for id in &ids {
        let job = f.settled(id).await;
        assert!(job.is_complete(), "{:?}", job.entry.job.message);
        assert!(job.entry.job.name.starts_with("Show"));
        let written = std::fs::read(job.entry.folder.join("Movie.mkv"));
        assert!(written.expect("the file") == movie);
    }
    let depth = [(header::HeaderName::from_static("depth"), "1")];
    for path in ["/dav/nzbs/tv/", "/dav/content/tv/"] {
        let listed = bytes(f.dav("PROPFIND", path, &depth, "").await).await;
        shown += &String::from_utf8(listed).expect("UTF-8");
    }
    shown += &f.sab(&[("mode", "history")]).await.to_string();
    drop(guard);
    shown += &log.text();
    for secret in ["secret", "mistaken"] {
        let line = shown.lines().find(|line| line.contains(secret));
        assert_eq!(line, None);
    }
}

#[tokio::test]
async fn a_job_that_waits_for_its_turn_is_queued() {
    let posts = ["One", "Two"].map(|name| post(&format!("{name}.mkv"), &mkv(3 * ARTICLE)));
    let articles = posts.iter().flat_map(|(file, _)| file.articles.clone());
    let f = Fixture::new(Mode::Download, articles.collect()).await;
    let mut one = f.settings("First", Mode::Download);
    (one.priority, one.active_jobs) = (0, Some(ActiveJobs::One));
    f.client("c-first", &one).await;
    let (arrived, release) = f.server.hold_article(&posts[0].0.articles[1].message_id);
    let mut ids = Vec::new();
    for (file, nzb) in &posts {
        ids.push(added(&f.add_file(&file.name, nzb, &[("cat", "tv")]).await));
    }
    arrived.await.expect("the article is asked for");
    let queue = f.sab(&[("mode", "queue")]).await;
    let mut states: Vec<(&str, &str)> = slots(&queue, "queue")
        .iter()
        .map(|slot| (text(slot, "/filename"), text(slot, "/status")))
        .collect();
    states.sort_unstable();
    assert_eq!(states, [("One.mkv", "Downloading"), ("Two.mkv", "Queued")]);
    release.send(()).expect("the article is held");
    for id in &ids {
        assert!(f.settled(id).await.is_complete());
    }
}

/// How many of the chunks of a multipart body (each 16 KiB of `fill`, after `head`)
/// a POST to `uri` reads, and its error.
async fn chunks_read(f: &Fixture, uri: String, head: &str) -> (usize, String) {
    let read = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = std::sync::Arc::clone(&read);
    let head = head.as_bytes().to_vec();
    let chunks = (0..1000).map(move |i| {
        seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let chunk = if i == 0 {
            head.clone()
        } else {
            vec![b'a'; 16 << 10]
        };
        Ok::<_, std::io::Error>(chunk)
    });
    let request = Request::post(uri)
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=xyz")
        .body(Body::from_stream(futures_util::stream::iter(chunks)));
    let answer = json(f.send(request.expect("request")).await).await;
    let error = text(&answer, "/error").to_string();
    (read.load(std::sync::atomic::Ordering::SeqCst), error)
}

#[tokio::test]
async fn a_request_without_a_good_key_makes_kownip_read_little_or_nothing() {
    let f = Fixture::new(Mode::Download, Vec::new()).await;
    // A part whose header does not end.
    let head = "--xyz\r\nContent-Disposition: form-data; name=\"";
    let wrong = sab_uri(&[("mode", "addfile"), ("apikey", "wrong")]);
    assert_eq!(
        chunks_read(&f, wrong, head).await,
        (0, "API Key Incorrect".to_string())
    );
    let (read, error) = chunks_read(&f, sab_uri(&[("mode", "addfile")]), head).await;
    assert_eq!(error, "the form could not be read");
    assert!(read <= 6, "{read} chunks were read");
}
