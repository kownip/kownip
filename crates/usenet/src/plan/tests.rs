use std::collections::HashSet;
use std::io::SeekFrom;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use md5::{Digest as _, Md5};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use super::*;
use crate::nzb::{self, Nzb};
use crate::testkit::{post, Article, LoopbackServer};
use crate::yenc::crc32;

const ARTICLE: usize = 4 * 1024;

fn mkv(len: usize, seed: u8) -> Vec<u8> {
    let mut data: Vec<u8> = (0..len)
        .map(|i| seed.wrapping_add(((i * 13 + i / 251) % 241) as u8))
        .collect();
    data[..4].copy_from_slice(&[0x1A, 0x45, 0xDF, 0xA3]);
    data
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/src/archive/testdata/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .expect("fixture exists")
}

fn client(servers: &[&LoopbackServer]) -> Arc<Client> {
    let providers = servers
        .iter()
        .zip(0u32..)
        .map(|(server, priority)| crate::nntp::Provider {
            key: format!("p{priority}"),
            host: "127.0.0.1".to_owned(),
            port: server.addr().port(),
            tls: false,
            user: String::new(),
            secret: crate::nntp::Secret::default(),
            max_connections: 8,
            min_connections: 0,
            priority,
            backup: false,
        });
    let options = crate::nntp::ClientOptions {
        pipeline_depth: 4,
        timeout: Duration::from_secs(5),
        idle_timeout: Duration::from_secs(5),
    };
    Arc::new(
        Client::new(providers, options, Arc::new(crate::nntp::NoMetrics)).expect("valid providers"),
    )
}

fn make_nzb(files: &[(&str, i64, &[Article])]) -> Nzb {
    Nzb {
        meta: Vec::new(),
        files: files
            .iter()
            .map(|(subject, date, articles)| nzb::File {
                subject: (*subject).to_owned(),
                date: Some(*date),
                segments: articles
                    .iter()
                    .enumerate()
                    .map(|(idx, a)| nzb::Segment {
                        id: a.message_id.clone(),
                        bytes: a.wire.len() as u32,
                        number: i64::try_from(idx + 1).unwrap(),
                        alternates: Vec::new(),
                    })
                    .collect(),
                gap: false,
            })
            .collect(),
    }
}

async fn read_source(client: &Arc<Client>, source: &Source) -> Vec<u8> {
    let mut reader = source
        .open(
            Arc::clone(client),
            ReaderOpts::download(),
            Budget::new(32 << 20),
        )
        .unwrap();
    let mut out = Vec::new();
    reader.read_to_end(&mut out).await.unwrap();
    assert_eq!(out.len() as u64, source.len());
    out
}

fn vint(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let b = u8::try_from(v & 0x7f).unwrap();
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

struct RarChunk<'a> {
    name: &'a str,
    total: u64,
    data: &'a [u8],
    split_before: bool,
    split_after: bool,
    stored: bool,
}

fn rar5_volume(number: u32, last: bool, chunks: &[RarChunk<'_>]) -> Vec<u8> {
    rar5_volume_with(number, last, chunks, None)
}

/// `extra` is the extra area of each file header: its records, each with its size.
fn rar5_volume_with(
    number: u32,
    last: bool,
    chunks: &[RarChunk<'_>],
    extra: Option<&[u8]>,
) -> Vec<u8> {
    fn block(fields: &[u8]) -> Vec<u8> {
        let mut header = Vec::new();
        vint(fields.len() as u64, &mut header);
        header.extend_from_slice(fields);
        let mut out = crc32(0, &header).to_le_bytes().to_vec();
        out.extend(header);
        out
    }
    let mut out = b"Rar!\x1a\x07\x01\x00".to_vec();
    let mut main = Vec::new();
    vint(1, &mut main);
    vint(0, &mut main);
    if number == 0 {
        vint(0x1, &mut main);
    } else {
        vint(0x3, &mut main);
        vint(u64::from(number), &mut main);
    }
    out.extend(block(&main));
    for c in chunks {
        let mut f = Vec::new();
        vint(2, &mut f);
        vint(
            0x2 | u64::from(extra.is_some())
                | u64::from(c.split_before) << 3
                | u64::from(c.split_after) << 4,
            &mut f,
        );
        if let Some(extra) = extra {
            vint(extra.len() as u64, &mut f);
        }
        vint(c.data.len() as u64, &mut f);
        vint(0, &mut f); // file flags
        vint(c.total, &mut f);
        vint(0, &mut f); // attributes
        vint(if c.stored { 0 } else { 3 << 7 }, &mut f); // compression
        vint(0, &mut f); // host OS
        vint(c.name.len() as u64, &mut f);
        f.extend_from_slice(c.name.as_bytes());
        f.extend_from_slice(extra.unwrap_or_default());
        out.extend(block(&f));
        out.extend_from_slice(c.data);
    }
    let mut end = Vec::new();
    vint(5, &mut end);
    vint(0, &mut end);
    vint(u64::from(!last), &mut end);
    out.extend(block(&end));
    out
}

fn rar5_set(name: &str, data: &[u8], vols: usize, stored: bool) -> Vec<Vec<u8>> {
    let parts: Vec<&[u8]> = data.chunks(data.len().div_ceil(vols)).collect();
    let n = parts.len();
    (0..n)
        .map(|i| {
            let chunk = RarChunk {
                name,
                total: data.len() as u64,
                data: parts[i],
                split_before: i > 0,
                split_after: i + 1 < n,
                stored,
            };
            rar5_volume(u32::try_from(i).unwrap(), i + 1 == n, &[chunk])
        })
        .collect()
}

fn rar4_volume(number: u16, multi: bool, last: bool, chunks: &[RarChunk<'_>]) -> Vec<u8> {
    fn block(kind: u8, flags: u16, body: &[u8]) -> Vec<u8> {
        let total = u16::try_from(7 + body.len()).unwrap();
        let mut rest = Vec::with_capacity(total as usize - 2);
        rest.push(kind);
        rest.extend_from_slice(&flags.to_le_bytes());
        rest.extend_from_slice(&total.to_le_bytes());
        rest.extend_from_slice(body);
        let crc = (crc32(0, &rest) & 0xffff) as u16;
        let mut out = Vec::with_capacity(total as usize);
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&rest);
        out
    }
    let mut out = b"Rar!\x1a\x07\x00".to_vec();
    let main_flags = if multi {
        if number == 0 {
            0x0001 | 0x0100
        } else {
            0x0001
        }
    } else {
        0
    };
    out.extend(block(0x73, main_flags, &[0; 6]));
    for c in chunks {
        let mut f = Vec::new();
        f.extend_from_slice(&u32::try_from(c.data.len()).unwrap().to_le_bytes());
        f.extend_from_slice(&u32::try_from(c.total).unwrap().to_le_bytes());
        f.push(0); // host OS
        f.extend_from_slice(&crc32(0, c.data).to_le_bytes());
        f.extend_from_slice(&0u32.to_le_bytes()); // mtime
        f.push(29); // version
        f.push(if c.stored { 0x30 } else { 0x33 }); // method
        f.extend_from_slice(&u16::try_from(c.name.len()).unwrap().to_le_bytes());
        f.extend_from_slice(&0u32.to_le_bytes()); // attributes
        f.extend_from_slice(c.name.as_bytes());
        let flags = 0x8000u16
            | if c.split_before { 0x0001 } else { 0 }
            | if c.split_after { 0x0002 } else { 0 };
        out.extend(block(0x74, flags, &f));
        out.extend_from_slice(c.data);
    }
    let mut end_body = Vec::new();
    let mut end_flags = if !last { 0x0001 } else { 0 };
    if multi {
        end_flags |= 0x0008;
        end_body.extend_from_slice(&number.to_le_bytes());
    }
    out.extend(block(0x7b, end_flags, &end_body));
    out
}

fn rar4_set(name: &str, data: &[u8], vols: usize, stored: bool) -> Vec<Vec<u8>> {
    let parts: Vec<&[u8]> = data.chunks(data.len().div_ceil(vols)).collect();
    let n = parts.len();
    (0..n)
        .map(|i| {
            let chunk = RarChunk {
                name,
                total: data.len() as u64,
                data: parts[i],
                split_before: i > 0,
                split_after: i + 1 < n,
                stored,
            };
            rar4_volume(u16::try_from(i).unwrap(), n > 1, i + 1 == n, &[chunk])
        })
        .collect()
}

fn sevenzip(files: &[(&str, &[u8])]) -> Vec<u8> {
    fn num(out: &mut Vec<u8>, v: usize) {
        let extra = (0..7).find(|&i| v < 1 << (7 * (i + 1))).unwrap();
        out.push((0xFF00u16 >> extra).to_le_bytes()[0] | v.to_le_bytes()[extra]);
        out.extend_from_slice(&v.to_le_bytes()[..extra]);
    }
    let packed: Vec<u8> = files.iter().flat_map(|(_, d)| d.iter().copied()).collect();
    let mut h = vec![0x01, 0x04, 0x06, 0x00, 0x01, 0x09];
    num(&mut h, packed.len());
    h.extend([0x00, 0x07, 0x0B, 0x01, 0x00, 0x01, 0x01, 0x00, 0x0C]);
    num(&mut h, packed.len());
    h.extend([0x00, 0x08, 0x0D]);
    num(&mut h, files.len());
    h.push(0x09);
    for (_, data) in &files[..files.len() - 1] {
        num(&mut h, data.len());
    }
    h.extend([0x00, 0x00, 0x05]);
    num(&mut h, files.len());
    let names: Vec<u8> = files
        .iter()
        .flat_map(|(n, _)| n.encode_utf16().chain([0]).flat_map(u16::to_le_bytes))
        .collect();
    h.push(0x11);
    num(&mut h, names.len() + 1);
    h.push(0x00);
    h.extend(names);
    h.extend([0x00, 0x00]);

    let mut start = (packed.len() as u64).to_le_bytes().to_vec();
    start.extend((h.len() as u64).to_le_bytes());
    start.extend(crc32(0, &h).to_le_bytes());
    let mut out = b"7z\xBC\xAF\x27\x1C\x00\x04".to_vec();
    out.extend(crc32(0, &start).to_le_bytes());
    out.extend(start);
    out.extend(packed);
    out.extend(h);
    out
}

fn par2_packet(set_id: [u8; 16], kind: &[u8; 16], body: &[u8]) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(64 + body.len());
    pkt.extend_from_slice(b"PAR2\0PKT");
    pkt.extend_from_slice(&((64 + body.len()) as u64).to_le_bytes());
    pkt.extend_from_slice(&[0u8; 16]);
    pkt.extend_from_slice(&set_id);
    pkt.extend_from_slice(kind);
    pkt.extend_from_slice(body);
    let md5: [u8; 16] = Md5::digest(&pkt[32..]).into();
    pkt[16..32].copy_from_slice(&md5);
    pkt
}

fn par2_index_for(name: &str, data: &[u8], announced_length: u64) -> Vec<u8> {
    let set_id = [0x42u8; 16];
    let hash_full: [u8; 16] = Md5::digest(data).into();
    let hash_16k: [u8; 16] = Md5::digest(&data[..data.len().min(16 << 10)]).into();
    let mut fid_input = Vec::new();
    fid_input.extend_from_slice(&hash_16k);
    fid_input.extend_from_slice(&announced_length.to_le_bytes());
    fid_input.extend_from_slice(name.as_bytes());
    let file_id: [u8; 16] = Md5::digest(&fid_input).into();

    let mut main_body = Vec::new();
    main_body.extend_from_slice(&4096u64.to_le_bytes());
    main_body.extend_from_slice(&1u32.to_le_bytes());
    main_body.extend_from_slice(&file_id);

    let mut desc_body = Vec::new();
    desc_body.extend_from_slice(&file_id);
    desc_body.extend_from_slice(&hash_full);
    desc_body.extend_from_slice(&hash_16k);
    desc_body.extend_from_slice(&announced_length.to_le_bytes());
    desc_body.extend_from_slice(name.as_bytes());
    while desc_body.len() % 4 != 0 {
        desc_body.push(0);
    }

    let mut out = par2_packet(set_id, b"PAR 2.0\0Main\0\0\0\0", &main_body);
    out.extend(par2_packet(set_id, b"PAR 2.0\0FileDesc", &desc_body));
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plain_video_plans_and_uses_repost_alternates() {
    let data = mkv(20_000, 1);
    let primary = post("p", "Movie.2024.mkv", &data, ARTICLE);
    let repost = post("alt", "Movie.2024.mkv", &data, ARTICLE);

    // Server lacks segment 2's primary id, but holds its repost alternate!
    let mut served = primary.clone();
    served[2] = repost[2].clone();
    let server = LoopbackServer::start(served).await.unwrap();
    let client = client(&[&server]);

    let mut nzb = make_nzb(&[("\"Movie.2024.mkv\" yEnc", 1_700_000_000, &primary)]);
    nzb.files[0].segments[2]
        .alternates
        .push(repost[2].message_id.clone());

    let progress = Progress::new();
    let plan = plan(&client, &nzb, "Movie.2024", &Rules::full(), &progress)
        .await
        .unwrap();
    assert_eq!(plan.files.len(), 1);
    assert_eq!(plan.files[0].path, "Movie.2024.mkv");
    assert_eq!(plan.files[0].source.len(), data.len() as u64);

    // Layout kept the alternate message-id.
    let segs: Vec<_> = plan.files[0].source.segments().collect();
    assert_eq!(segs.len(), 5);
    assert_eq!(segs[2].alternates, vec![repost[2].message_id.clone()]);

    // Reading via Source fails over seamlessly to the alternate.
    assert_eq!(read_source(&client, &plan.files[0].source).await, data);
    assert_eq!(progress.snapshot().step, Step::Saving);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_step_is_told_as_it_begins_and_timed_for_the_log() {
    let articles = post("steps", "Movie.2024.mkv", &mkv(20_000, 1), ARTICLE);
    let server = LoopbackServer::start(articles.clone()).await.unwrap();
    let (asked, answer) = server.hold_article(&articles[0].message_id);
    let client = client(&[&server]);
    let nzb = make_nzb(&[("\"Movie.2024.mkv\" yEnc", 1_700_000_000, &articles)]);

    let progress = Arc::new(Progress::new());
    let mut steps = progress.steps();
    let planning = tokio::spawn({
        let progress = Arc::clone(&progress);
        async move { plan(&client, &nzb, "Movie.2024", &Rules::full(), &progress).await }
    });
    // The change wakes a listener while the step still runs: its article is held.
    asked.await.unwrap();
    steps.changed().await.unwrap();
    let so_far: Vec<Step> = steps.borrow_and_update().iter().map(|(s, _)| *s).collect();
    assert_eq!(so_far, [Step::Starting, Step::Headers]);
    let _ = answer.send(());
    planning.await.unwrap().unwrap();

    // A listener that did not look in between still has every step, in order.
    let entered = steps.borrow_and_update().clone();
    let order: Vec<Step> = entered.iter().map(|(s, _)| *s).collect();
    assert_eq!(
        order,
        [
            Step::Starting,
            Step::Headers,
            Step::Par2,
            Step::Layouts,
            Step::Archives,
            Step::Checking,
            Step::Verifying,
            Step::Saving,
        ]
    );
    assert!(entered.is_sorted_by_key(|(_, at)| *at));

    // The log line gives each step the time until the next one began.
    let end = entered[7].1 + Duration::from_millis(7);
    let line = progress.step_times(end);
    let parts: Vec<&str> = line.split(", ").collect();
    assert_eq!(parts.len(), 8, "{line}");
    let headers = entered[2].1.duration_since(entered[1].1).as_millis();
    assert_eq!(parts[1], format!("Reading file headers {headers}ms"));
    assert_eq!(parts[7], "Saving 7ms");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn obfuscated_naming_scoring_and_release_fallback() {
    // 1. Obfuscated subject + obfuscated yEnc name -> falls back to release name.
    let data1 = mkv(8_000, 2);
    let a1 = post(
        "obf",
        "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4.mkv",
        &data1,
        ARTICLE,
    );
    let mut nzb1 = make_nzb(&[(
        "\"a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4.mkv\" yEnc",
        1_700_000_000,
        &a1,
    )]);
    let srt = b"1\n00:00:00,000 --> 00:00:01,000\nhi\n";
    let a_srt = post(
        "srt",
        "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4.en.srt",
        srt,
        ARTICLE,
    );
    nzb1.files.push(nzb::File {
        subject: "\"a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4.en.srt\" yEnc".into(),
        date: Some(1_700_000_000),
        segments: vec![nzb::Segment {
            id: a_srt[0].message_id.clone(),
            bytes: a_srt[0].wire.len() as u32,
            number: 1,
            alternates: Vec::new(),
        }],
        gap: false,
    });

    // 2. Obfuscated subject (untyped) + readable video in yEnc header -> yEnc wins.
    let data2 = mkv(8_000, 3);
    let a2 = post("yenc", "Great.Show.S01E02.mkv", &data2, ARTICLE);
    let nzb2 = make_nzb(&[("random upload 998877", 1_700_000_000, &a2)]);

    let mut all = a1;
    all.extend(a_srt);
    all.extend(a2);
    let server = LoopbackServer::start(all).await.unwrap();
    let client = client(&[&server]);

    let plan1 = plan(
        &client,
        &nzb1,
        "The.Release.2024",
        &Rules::full(),
        &Progress::new(),
    )
    .await
    .unwrap();
    let paths1: Vec<_> = plan1.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths1, ["The.Release.2024.mkv", "The.Release.2024.en.srt"]);

    let plan2 = plan(
        &client,
        &nzb2,
        "Ignored.Release",
        &Rules::full(),
        &Progress::new(),
    )
    .await
    .unwrap();
    assert_eq!(plan2.files[0].path, "Great.Show.S01E02.mkv");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn par2_recovers_filename_and_enforces_95_to_100_size_guard() {
    let data = mkv(20_000, 4);
    let file_arts = post("d", "deadbeef01234567deadbeef01234567.bin", &data, ARTICLE);

    // Case 1: exact 100% size -> PAR2 recovers "Recovered.Film.2024.mkv".
    let par_exact = par2_index_for("Recovered.Film.2024.mkv", &data, data.len() as u64);
    let p_exact = post("pe", "index.par2", &par_exact, ARTICLE);

    // Case 2: 95% size -> accepted.
    let len_95 = (data.len() as u64) * 95 / 100;
    let par_95 = par2_index_for("Recovered.95.mkv", &data, len_95);
    let p_95 = post("p95", "index.par2", &par_95, ARTICLE);

    // Case 3: 94% size -> rejected (< 95%).
    let len_94 = (data.len() as u64) * 94 / 100;
    let par_94 = par2_index_for("Should.Reject.94.mkv", &data, len_94);
    let p_94 = post("p94", "index.par2", &par_94, ARTICLE);

    // Case 4: 101% size -> rejected (> 100%).
    let len_101 = data.len() as u64 + 1;
    let par_101 = par2_index_for("Should.Reject.101.mkv", &data, len_101);
    let p_101 = post("p101", "index.par2", &par_101, ARTICLE);

    let mut articles = file_arts.clone();
    articles.extend(p_exact.clone());
    articles.extend(p_95.clone());
    articles.extend(p_94.clone());
    articles.extend(p_101.clone());
    let server = LoopbackServer::start(articles).await.unwrap();
    let client = client(&[&server]);

    for (par_arts, expected) in [
        (&p_exact, "Recovered.Film.2024.mkv"),
        (&p_95, "Recovered.95.mkv"),
    ] {
        let nzb = make_nzb(&[
            (
                "\"deadbeef01234567deadbeef01234567.bin\" yEnc",
                1_700_000_000,
                &file_arts,
            ),
            ("\"index.par2\" yEnc", 1_700_000_000, par_arts),
        ]);
        let res = plan(&client, &nzb, "Fallback", &Rules::full(), &Progress::new())
            .await
            .unwrap();
        assert_eq!(res.files[0].path, expected);
    }

    for (par_arts, label) in [(&p_94, "below 95%"), (&p_101, "above 100%")] {
        let nzb = make_nzb(&[
            (
                "\"deadbeef01234567deadbeef01234567.bin\" yEnc",
                1_700_000_000,
                &file_arts,
            ),
            ("\"index.par2\" yEnc", 1_700_000_000, par_arts),
        ]);
        // Without a PAR2 match, the file stays `.bin` (non-playable) and is refused.
        let err = plan(&client, &nzb, "Fallback", &Rules::full(), &Progress::new())
            .await
            .unwrap_err();
        assert!(matches!(err, PlanError::Refused(_)), "{label}: {err:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn split_files_combine_and_read_byte_exact() {
    let data = mkv(30_000, 5);
    let parts: Vec<&[u8]> = data.chunks(11_000).collect();
    let mut articles = Vec::new();
    let mut nzb_inputs = Vec::new();
    let mut posted_parts = Vec::new();
    for (i, chunk) in parts.iter().enumerate() {
        let name = format!("Split.Film.mkv.{:03}", i + 1);
        let arts = post(&format!("sp{i}"), &name, chunk, ARTICLE);
        articles.extend(arts.clone());
        posted_parts.push((name, arts));
    }
    for (name, arts) in &posted_parts {
        nzb_inputs.push((name.as_str(), 1_700_000_000, arts.as_slice()));
    }
    let nzb = make_nzb(&nzb_inputs);
    let server = LoopbackServer::start(articles).await.unwrap();
    let client = client(&[&server]);

    let res = plan(
        &client,
        &nzb,
        "Split.Film",
        &Rules::full(),
        &Progress::new(),
    )
    .await
    .unwrap();
    assert_eq!(res.files.len(), 1);
    assert_eq!(res.files[0].path, "Split.Film.mkv");
    assert!(matches!(res.files[0].source, Source::Plain { .. }));
    assert_eq!(read_source(&client, &res.files[0].source).await, data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stored_rar4_and_rar5_single_and_multivolume_read_byte_exact() {
    let video = mkv(45_000, 6);
    let rar4_single = rar4_set("Single4.mkv", &video, 1, true);
    let rar4_multi = rar4_set("Multi4.mkv", &video, 3, true);
    let rar5_single = rar5_set("Single5.mkv", &video, 1, true);
    let rar5_multi = rar5_set("Multi5.mkv", &video, 3, true);

    let cases = [
        (
            "r4s",
            vec![("s4.rar", rar4_single[0].clone())],
            "Single4.mkv",
        ),
        (
            "r4m",
            vec![
                ("m4.rar", rar4_multi[0].clone()),
                ("m4.r00", rar4_multi[1].clone()),
                ("m4.r01", rar4_multi[2].clone()),
            ],
            "Multi4.mkv",
        ),
        (
            "r5s",
            vec![("s5.rar", rar5_single[0].clone())],
            "Single5.mkv",
        ),
        (
            "r5m",
            vec![
                ("m5.part01.rar", rar5_multi[0].clone()),
                ("m5.part02.rar", rar5_multi[1].clone()),
                ("m5.part03.rar", rar5_multi[2].clone()),
            ],
            "Multi5.mkv",
        ),
    ];

    for (prefix, vols, expected_name) in cases {
        let mut articles = Vec::new();
        let mut posted = Vec::new();
        for (i, (name, bytes)) in vols.iter().enumerate() {
            let arts = post(&format!("{prefix}{i}"), name, bytes, ARTICLE);
            articles.extend(arts.clone());
            posted.push((*name, arts));
        }
        let nzb_inputs: Vec<_> = posted
            .iter()
            .map(|(n, a)| (*n, 1_700_000_000, a.as_slice()))
            .collect();
        let nzb = make_nzb(&nzb_inputs);
        let server = LoopbackServer::start(articles).await.unwrap();
        let client = client(&[&server]);

        let res = plan(&client, &nzb, "Rel", &Rules::full(), &Progress::new())
            .await
            .unwrap();
        assert_eq!(res.files.len(), 1, "{prefix}");
        assert_eq!(res.files[0].path, expected_name, "{prefix}");
        assert!(matches!(res.files[0].source, Source::Member { .. }));
        assert_eq!(read_source(&client, &res.files[0].source).await, video);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stored_7z_and_split_7z_read_byte_exact() {
    let video = mkv(36_000, 7);
    let archive = sevenzip(&[("Inside.7z.Film.mkv", &video)]);
    let split_parts: Vec<&[u8]> = archive.chunks(13_000).collect();

    // Single 7z
    let arts_single = post("sz1", "film.7z", &archive, ARTICLE);
    let nzb_single = make_nzb(&[("film.7z", 1_700_000_000, &arts_single)]);
    let srv_single = LoopbackServer::start(arts_single).await.unwrap();
    let cli_single = client(&[&srv_single]);
    let res_single = plan(
        &cli_single,
        &nzb_single,
        "Rel",
        &Rules::full(),
        &Progress::new(),
    )
    .await
    .unwrap();
    assert_eq!(res_single.files[0].path, "Inside.7z.Film.mkv");
    assert_eq!(
        read_source(&cli_single, &res_single.files[0].source).await,
        video
    );

    // Split 7z (.7z.001, .7z.002, .7z.003)
    let mut articles = Vec::new();
    let mut posted = Vec::new();
    for (i, part) in split_parts.iter().enumerate() {
        let name = format!("film.7z.{:03}", i + 1);
        let arts = post(&format!("szp{i}"), &name, part, ARTICLE);
        articles.extend(arts.clone());
        posted.push((name, arts));
    }
    let nzb_inputs: Vec<_> = posted
        .iter()
        .map(|(n, a)| (n.as_str(), 1_700_000_000, a.as_slice()))
        .collect();
    let nzb_split = make_nzb(&nzb_inputs);
    let srv_split = LoopbackServer::start(articles).await.unwrap();
    let cli_split = client(&[&srv_split]);
    let res_split = plan(
        &cli_split,
        &nzb_split,
        "Rel",
        &Rules::full(),
        &Progress::new(),
    )
    .await
    .unwrap();
    assert_eq!(res_split.files[0].path, "Inside.7z.Film.mkv");
    assert_eq!(
        read_source(&cli_split, &res_split.files[0].source).await,
        video
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refusals_return_clear_reasons() {
    // 1. Compressed RAR5
    let comp_rar5 = rar5_set("Comp.mkv", &mkv(8_000, 1), 1, false);
    // 2. Compressed 7z (fixture)
    let comp_7z = fixture("7Zip.LZMA.7z");
    // 3. Encrypted RAR5 (headers & files-only)
    let enc_rar5_hdr = fixture("Rar5.encrypted_filesAndHeader.rar");
    let enc_rar5_data = fixture("Rar5.encrypted_filesOnly.rar");
    // 4. Encrypted 7z (headers & data)
    let enc_7z_hdr = fixture("headers-encrypted.7z");
    let enc_7z_data = fixture("7Zip.Copy.Aes.7z");
    // 5. Nested NZB only
    let inner_nzb = b"<nzb><file subject=\"a.mkv\"><segments><segment bytes=\"1\" number=\"1\">a@b</segment></segments></file></nzb>";
    // 6. Nothing playable (only blocked/sidecar + sample dir)
    let nfo = b"release info";
    let sample_vid = mkv(8_000, 2);
    let archived_sample = sevenzip(&[("Sample/sample.mkv", &sample_vid), ("readme.txt", b"hi")]);

    let cases: [(&str, &str, &[u8], &str); 9] = [
        ("crar", "comp.rar", &comp_rar5[0], "compressed RAR"),
        ("c7z", "comp.7z", &comp_7z, "compressed 7z"),
        ("er5h", "enc1.rar", &enc_rar5_hdr, "encrypted"),
        ("er5d", "enc2.rar", &enc_rar5_data, "encrypted"),
        ("e7zh", "enc3.7z", &enc_7z_hdr, "encrypted"),
        ("e7zd", "enc4.7z", &enc_7z_data, "encrypted"),
        ("nzb", "nested.nzb", inner_nzb, "NZB"),
        ("nfo", "info.nfo", nfo, "No playable"),
        ("samp", "only_sample.7z", &archived_sample, "No playable"),
    ];

    for (prefix, name, bytes, needle) in cases {
        let arts = post(prefix, name, bytes, ARTICLE);
        let nzb = make_nzb(&[(name, 1_700_000_000, &arts)]);
        let server = LoopbackServer::start(arts).await.unwrap();
        let client = client(&[&server]);
        let err = plan(&client, &nzb, "Rel", &Rules::full(), &Progress::new())
            .await
            .unwrap_err();
        match err {
            PlanError::Refused(msg) => assert!(
                msg.to_string().contains(needle),
                "{prefix}: expected {needle:?} in {msg:?}"
            ),
            other => panic!("{prefix}: expected Refused, got {other:?}"),
        }
    }

    // 7. Missing articles (430): missing first article & missing middle article
    let data = mkv(16_000, 9);
    let arts = post("miss", "Missing.mkv", &data, ARTICLE);
    let nzb = make_nzb(&[("Missing.mkv", 1_700_000_000, &arts)]);

    // Missing segment 0
    let srv_head = LoopbackServer::start(arts[1..].to_vec()).await.unwrap();
    let cli_head = client(&[&srv_head]);
    let err_head = plan(&cli_head, &nzb, "Rel", &Rules::full(), &Progress::new())
        .await
        .unwrap_err();
    assert!(
        matches!(err_head, PlanError::Refused(m) if m.to_string().contains("Missing articles"))
    );

    // Missing segment 2 (detected by full STAT)
    let mut mid_served = arts.clone();
    mid_served.remove(2);
    let srv_mid = LoopbackServer::start(mid_served).await.unwrap();
    let cli_mid = client(&[&srv_mid]);
    let err_mid = plan(&cli_mid, &nzb, "Rel", &Rules::full(), &Progress::new())
        .await
        .unwrap_err();
    assert!(matches!(err_mid, PlanError::Refused(m) if m.to_string().contains("Missing articles")));
}

/// `data` padded with zeros to whole blocks and encrypted, CBC chained from `iv`.
fn encrypt(key: &crate::archive::crypt::Key, iv: [u8; 16], data: &[u8]) -> Vec<u8> {
    use crate::archive::crypt::Key;
    use aes::cipher::{Array, BlockCipherEncrypt, KeyInit};
    let mut out = data.to_vec();
    out.resize(data.len().next_multiple_of(16), 0);
    let mut prev = iv;
    for block in out.as_chunks_mut::<16>().0 {
        for (b, p) in block.iter_mut().zip(prev) {
            *b ^= p;
        }
        let mut b = Array(*block);
        match key {
            Key::Aes128(k) => aes::Aes128::new(&Array(*k)).encrypt_block(&mut b),
            Key::Aes256(k) => aes::Aes256::new(&Array(*k)).encrypt_block(&mut b),
        }
        block.copy_from_slice(&b);
        prev = b.into();
    }
    out
}

/// A stored, encrypted member in `vols` RAR5 volumes, without a password check value,
/// so only the content tells a wrong password.
fn rar5_encrypted(name: &str, data: &[u8], vols: usize, password: &str) -> Vec<Vec<u8>> {
    let (salt, iv, lg2) = ([7u8; 16], [9u8; 16], 4u8);
    let kdf = crate::archive::crypt::Kdf::Rar5 {
        salt,
        lg2,
        check: None,
    };
    let sealed = encrypt(&kdf.derive(password).unwrap().key, iv, data);
    let mut record = vec![1, 0, 0, lg2]; // type, version, flags, cost
    record.extend(salt);
    record.extend(iv);
    record.insert(0, u8::try_from(record.len()).unwrap());
    let parts: Vec<&[u8]> = sealed.chunks(sealed.len().div_ceil(vols)).collect();
    let n = parts.len();
    (0..n)
        .map(|i| {
            let chunk = RarChunk {
                name,
                total: data.len() as u64,
                data: parts[i],
                split_before: i > 0,
                split_after: i + 1 < n,
                stored: true,
            };
            rar5_volume_with(
                u32::try_from(i).unwrap(),
                i + 1 == n,
                &[chunk],
                Some(&record),
            )
        })
        .collect()
}

/// Plans one post of `files`, the NZB with the `meta` passwords and the job with the
/// `named` ones.
async fn plan_encrypted(
    files: &[(String, Vec<u8>)],
    meta: &[&str],
    named: &[&str],
) -> (Arc<Client>, LoopbackServer, Result<ImportPlan, PlanError>) {
    let posted: Vec<Vec<Article>> = files
        .iter()
        .enumerate()
        .map(|(i, (name, data))| post(&format!("enc{i}"), name, data, ARTICLE))
        .collect();
    let listed: Vec<(&str, i64, &[Article])> = files
        .iter()
        .zip(&posted)
        .map(|((name, _), articles)| (name.as_str(), 1_700_000_000, articles.as_slice()))
        .collect();
    let mut nzb = make_nzb(&listed);
    for password in meta {
        nzb.meta
            .push(("password".to_owned(), (*password).to_owned()));
    }
    let mut rules = Rules::full();
    for password in named {
        rules.passwords.push(password);
    }
    let server = LoopbackServer::start(posted.into_iter().flatten())
        .await
        .unwrap();
    let client = client(&[&server]);
    let planned = plan(&client, &nzb, "Rel", &rules, &Progress::new()).await;
    (client, server, planned)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn encrypted_archives_read_byte_exact_with_the_password_of_the_nzb_or_the_name() {
    let movie = mkv(9_001, 7);
    let one = |name: &str, data: Vec<u8>| vec![(name.to_owned(), data)];
    let volumes = |sets: Vec<Vec<u8>>| -> Vec<(String, Vec<u8>)> {
        sets.into_iter()
            .enumerate()
            .map(|(i, data)| (format!("movie.part{}.rar", i + 1), data))
            .collect()
    };
    let posts = [
        (
            "rar5",
            volumes(rar5_encrypted("Movie.mkv", &movie, 3, "secret")),
        ),
        // Made by 7-Zip 24.09: `7zz a -mx0 -psecret -mhe=off|on enc.7z Movie.mkv`.
        ("7z", one("movie.7z", fixture("movie-encrypted.7z"))),
        (
            "7z, headers too",
            one("movie.7z", fixture("movie-encrypted-headers.7z")),
        ),
    ];
    for (what, files) in &posts {
        for (meta, named) in [
            (&["secret"][..], &[][..]),
            (&[], &["secret"]),
            // A wrong one first: the right one is still found.
            (&["wrong"], &["secret"]),
        ] {
            let (client, _server, planned) = plan_encrypted(files, meta, named).await;
            let planned = planned.unwrap_or_else(|e| panic!("{what} {meta:?}: {e}"));
            assert_eq!(planned.files.len(), 1, "{what}");
            let source = &planned.files[0].source;
            assert!(read_source(&client, source).await == movie, "{what}");
            assert_eq!(
                planned.passwords.reveal().collect::<Vec<_>>(),
                ["secret"],
                "{what}"
            );
            // The plan is what a job and a marker keep: no password in it.
            let json = source.to_json().unwrap();
            assert!(!json.contains("secret"), "{what}");
            let kept = Source::from_compact(&source.to_compact()).unwrap();
            assert!(read_source(&client, &kept).await == movie, "{what}");
        }
        for (meta, named) in [(&[][..], &[][..]), (&["wrong"], &["mistaken"])] {
            let (_, _server, planned) = plan_encrypted(files, meta, named).await;
            let refused = planned.unwrap_err();
            assert_eq!(refused.cause(), Some(Cause::Password), "{what}: {refused}");
            assert!(
                !["wrong", "mistaken"]
                    .iter()
                    .any(|p| refused.to_string().contains(p)),
                "the refusal names no password: {refused}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_in_an_encrypted_archive_is_refused_as_one_to_unpack() {
    let inner = rar5_set("Movie.mkv", &mkv(6_000, 3), 1, true).remove(0);
    let files = [(
        "outer.rar".to_owned(),
        rar5_encrypted("inner.rar", &inner, 1, "secret").remove(0),
    )];
    let (_, _server, planned) = plan_encrypted(&files, &["secret"], &[]).await;
    assert_eq!(planned.unwrap_err().cause(), Some(Cause::Compressed));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transient_provider_failure_returns_unavailable() {
    let data = mkv(12_000, 3);
    let arts = post("unav", "Movie.mkv", &data, ARTICLE);
    let nzb = make_nzb(&[("Movie.mkv", 1_700_000_000, &arts)]);
    let server = LoopbackServer::start(arts).await.unwrap();
    server.refuse().await;
    let client = client(&[&server]);

    let err = plan(&client, &nzb, "Movie", &Rules::full(), &Progress::new())
        .await
        .unwrap_err();
    assert!(
        matches!(err, PlanError::Unavailable(_)),
        "expected Unavailable, got {err:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_vs_sample_stat_command_counts_and_alternates() {
    // 200 segments of 1 KB = 200 KB.
    let seg_size = 1024;
    let data = mkv(200 * seg_size, 4);
    let arts = post("st", "Sampled.mkv", &data, seg_size);
    let alt = post("stalt", "Sampled.mkv", &data, seg_size);

    // Segment 1 (in the 5% sample) is missing at primary, served via alternate;
    // segment 50 (outside the 5% sample) is missing everywhere.
    let mut served = arts.clone();
    served[1] = alt[1].clone();
    served.remove(50);

    let mut nzb = make_nzb(&[("Sampled.mkv", 1_700_000_000, &arts)]);
    nzb.files[0].segments[1]
        .alternates
        .push(alt[1].message_id.clone());

    let srv_sample = LoopbackServer::start(served.clone()).await.unwrap();
    let cli_sample = client(&[&srv_sample]);
    let res = plan(
        &cli_sample,
        &nzb,
        "Sampled",
        &Rules::sample(),
        &Progress::new(),
    )
    .await
    .unwrap();
    assert_eq!(res.files[0].path, "Sampled.mkv");
    // 5% of 200 = 10 primary STATs + 1 alternate STAT for segment 1 = 11.
    assert_eq!(srv_sample.stat_commands(), 11);

    // Full STAT checks all segments and fails on missing segment 50.
    let srv_full = LoopbackServer::start(served).await.unwrap();
    let cli_full = client(&[&srv_full]);
    let err = plan(&cli_full, &nzb, "Sampled", &Rules::full(), &Progress::new())
        .await
        .unwrap_err();
    assert!(matches!(err, PlanError::Refused(m) if m.to_string().contains("Missing articles")));
    assert!(srv_full.stat_commands() > 11);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn source_serde_segments_and_blocking_reader_work() {
    let video = mkv(24_000, 8);
    let rar = rar5_set("Packed.mkv", &video, 2, true);
    let a0 = post("s0", "p.part01.rar", &rar[0], ARTICLE);
    let a1 = post("s1", "p.part02.rar", &rar[1], ARTICLE);
    let mut all = a0.clone();
    all.extend(a1.clone());
    let server = LoopbackServer::start(all).await.unwrap();
    let cli = client(&[&server]);

    let nzb = make_nzb(&[
        ("p.part01.rar", 1_700_000_000, &a0),
        ("p.part02.rar", 1_700_000_000, &a1),
    ]);
    let plan = plan(&cli, &nzb, "Packed", &Rules::full(), &Progress::new())
        .await
        .unwrap();
    let source = &plan.files[0].source;

    // JSON roundtrip keeps `kind` tag and enforces Layout version check.
    let json = source.to_json().unwrap();
    let parsed_val: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed_val["kind"], "member");
    let decoded = Source::from_json(&json).unwrap();
    assert_eq!(&decoded, source);
    assert_eq!(decoded.len(), video.len() as u64);

    let bad_version = json.replace("\"version\":1", "\"version\":99");
    assert!(Source::from_json(&bad_version).is_err());

    // Segment iteration yields unique segments with message-ids.
    let ids: Vec<_> = source.segments().map(|s| s.message_id.as_str()).collect();
    let unique: HashSet<_> = ids.iter().copied().collect();
    assert_eq!(ids.len(), unique.len());
    assert!(!ids.is_empty());

    // Async seek + read and BlockingReader both read byte-exact.
    let mut reader = decoded
        .open(
            Arc::clone(&cli),
            ReaderOpts::playback(),
            Budget::new(16 << 20),
        )
        .unwrap();
    reader.seek(SeekFrom::Start(12_000)).await.unwrap();
    let mut slice = vec![0u8; 4_000];
    reader.read_exact(&mut slice).await.unwrap();
    assert_eq!(slice, video[12_000..16_000]);

    let handle = tokio::runtime::Handle::current();
    let cli_clone = Arc::clone(&cli);
    let source_clone = decoded.clone();
    let blocked = tokio::task::spawn_blocking(move || {
        let mut br = source_clone
            .open(cli_clone, ReaderOpts::playback(), Budget::new(16 << 20))
            .unwrap()
            .into_blocking(handle);
        let cancel = tokio_util::sync::CancellationToken::new();
        let mut buf = vec![0u8; 5_000];
        let n = br.read_at(1000, &mut buf, &cancel).unwrap();
        assert_eq!(n, 5_000);
        buf
    })
    .await
    .unwrap();
    assert_eq!(blocked, video[1000..6000]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn import_plan_records_release_and_progress_steps() {
    let video = mkv(12_000, 1);
    let par_bytes = par2_index_for("Release.2024.mkv", &video, video.len() as u64);
    let vol_bytes = vec![7u8; 10_000];
    let v_arts = post("rv", "Release.2024.mkv", &video, ARTICLE);
    let p_arts = post("rp", "Release.2024.par2", &par_bytes, ARTICLE);
    let q_arts = post("rq", "Release.2024.vol00+01.PAR2", &vol_bytes, ARTICLE);

    let mut all = v_arts.clone();
    all.extend(p_arts.clone());
    all.extend(q_arts.clone());
    let server = LoopbackServer::start(all).await.unwrap();
    let cli = client(&[&server]);

    let nzb = make_nzb(&[
        ("Release.2024.mkv", 1_700_000_100, &v_arts),
        ("Release.2024.par2", 1_700_000_000, &p_arts),
        ("Release.2024.vol00+01.PAR2", 1_700_000_050, &q_arts),
    ]);

    let progress = Arc::new(Progress::new());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_bg = Arc::clone(&seen);
    let prog_bg = Arc::clone(&progress);
    let watcher = tokio::spawn(async move {
        loop {
            let step = prog_bg.snapshot().step;
            {
                let mut guard = seen_bg.lock().unwrap();
                if guard.last() != Some(&step) {
                    guard.push(step);
                }
            }
            if step == Step::Saving {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    });

    let res = plan(&cli, &nzb, "Release.2024", &Rules::full(), &progress)
        .await
        .unwrap();
    watcher.abort();
    let _ = watcher.await;

    assert_eq!(res.release.posted_at, Some(1_700_000_000_000));
    assert_eq!(res.release.par2.len(), 2);
    assert_eq!(res.release.par2[0].name, "Release.2024.par2");
    assert_eq!(res.release.par2[0].size, Some(par_bytes.len() as u64));
    assert_eq!(res.release.par2[1].name, "Release.2024.vol00+01.PAR2");
    assert_eq!(res.release.par2[1].size, Some(10_000));
    assert_eq!(
        res.release.par2[1]
            .segments
            .iter()
            .map(|s| s.size)
            .collect::<Vec<_>>(),
        vec![Some(4096), Some(4096), Some(10_000 - 8192)]
    );
    assert_eq!(res.release.files.len(), 1);
    assert_eq!(res.release.files[0].name, "Release.2024.mkv");
    assert!(res.release.files[0]
        .segments
        .iter()
        .all(|s| s.size.is_none()));
    assert_eq!(progress.snapshot().step, Step::Saving);
    assert!(progress.answered() > 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sample_filtering_and_obfuscated_rar_and_nested_archives_work() {
    // 1. Sample filtering: small sample dropped, main video kept; sample-named main kept when alone.
    let main_vid = mkv(40_000, 1);
    let small_sample = mkv(4_000, 2);
    let a_main = post("mv", "Main.Film.mkv", &main_vid, ARTICLE);
    let a_samp = post("sv", "Main.Film-sample.mkv", &small_sample, ARTICLE);
    let mut all = a_main.clone();
    all.extend(a_samp.clone());
    let server = LoopbackServer::start(all).await.unwrap();
    let cli = client(&[&server]);

    let nzb = make_nzb(&[
        ("Main.Film.mkv", 1_700_000_000, &a_main),
        ("Main.Film-sample.mkv", 1_700_000_000, &a_samp),
    ]);
    let res = plan(&cli, &nzb, "Main.Film", &Rules::full(), &Progress::new())
        .await
        .unwrap();
    assert_eq!(res.files.len(), 1);
    assert_eq!(res.files[0].path, "Main.Film.mkv");

    // 2. Obfuscated out-of-order RAR5 volumes (no `.rar` extension) + nested RAR5 inside 7z.
    let inner_vid = mkv(28_000, 3);
    let rar_vols = rar5_set("Deep.Film.mkv", &inner_vid, 2, true);
    let outer_7z = sevenzip(&[
        ("sub/x.part02.rar", &rar_vols[1]),
        ("sub/x.part01.rar", &rar_vols[0]),
    ]);
    let a_7z = post("nest", "outer.7z", &outer_7z, ARTICLE);
    let srv_nest = LoopbackServer::start(a_7z.clone()).await.unwrap();
    let cli_nest = client(&[&srv_nest]);
    let nzb_nest = make_nzb(&[("outer.7z", 1_700_000_000, &a_7z)]);
    let res_nest = plan(
        &cli_nest,
        &nzb_nest,
        "Nested",
        &Rules::full(),
        &Progress::new(),
    )
    .await
    .unwrap();
    assert_eq!(res_nest.files.len(), 1);
    assert_eq!(res_nest.files[0].path, "sub/Deep.Film.mkv");
    assert_eq!(
        read_source(&cli_nest, &res_nest.files[0].source).await,
        inner_vid
    );

    // 3. Obfuscated RAR5 volumes with no extension, listed out of order.
    let obf_vols = rar5_set("Obf.Rar.mkv", &inner_vid, 3, true);
    let a0 = post("ob0", "xyz1", &obf_vols[2], ARTICLE);
    let a1 = post("ob1", "xyz2", &obf_vols[0], ARTICLE);
    let a2 = post("ob2", "xyz3", &obf_vols[1], ARTICLE);
    let mut obf_all = a0.clone();
    obf_all.extend(a1.clone());
    obf_all.extend(a2.clone());
    let srv_obf = LoopbackServer::start(obf_all).await.unwrap();
    let cli_obf = client(&[&srv_obf]);
    let nzb_obf = make_nzb(&[
        ("xyz1", 1_700_000_000, &a0),
        ("xyz2", 1_700_000_000, &a1),
        ("xyz3", 1_700_000_000, &a2),
    ]);
    let res_obf = plan(
        &cli_obf,
        &nzb_obf,
        "ObfRar",
        &Rules::full(),
        &Progress::new(),
    )
    .await
    .unwrap();
    assert_eq!(res_obf.files[0].path, "Obf.Rar.mkv");
    assert_eq!(
        read_source(&cli_obf, &res_obf.files[0].source).await,
        inner_vid
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plain_source_serde_compressed_rar4_and_split_gap_refusal() {
    // Plain Source serde roundtrip & version guard.
    let vid = mkv(10_000, 5);
    let arts = post("ps", "Plain.mkv", &vid, ARTICLE);
    let server = LoopbackServer::start(arts.clone()).await.unwrap();
    let cli = client(&[&server]);
    let nzb = make_nzb(&[("Plain.mkv", 1_700_000_000, &arts)]);
    let res = plan(&cli, &nzb, "Plain", &Rules::full(), &Progress::new())
        .await
        .unwrap();
    let json = res.files[0].source.to_json().unwrap();
    let val: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(val["kind"], "plain");
    assert_eq!(Source::from_json(&json).unwrap(), res.files[0].source);
    assert!(Source::from_json(&json.replace("\"version\":1", "\"version\":2")).is_err());

    // Compressed RAR4 refused cleanly.
    let comp4 = rar4_set("Comp4.mkv", &vid, 1, false);
    let c4_arts = post("c4", "comp4.rar", &comp4[0], ARTICLE);
    let srv4 = LoopbackServer::start(c4_arts.clone()).await.unwrap();
    let cli4 = client(&[&srv4]);
    let err4 = plan(
        &cli4,
        &make_nzb(&[("comp4.rar", 1_700_000_000, &c4_arts)]),
        "Comp4",
        &Rules::full(),
        &Progress::new(),
    )
    .await
    .unwrap_err();
    assert!(matches!(err4, PlanError::Refused(m) if m.to_string().contains("compressed RAR")));

    // Split video with missing part (.001 + .003) refused cleanly.
    let p1 = post("sg1", "Split.mkv.001", &vid[..5000], ARTICLE);
    let p3 = post("sg3", "Split.mkv.003", &vid[5000..], ARTICLE);
    let mut sg_all = p1.clone();
    sg_all.extend(p3.clone());
    let srv_sg = LoopbackServer::start(sg_all).await.unwrap();
    let cli_sg = client(&[&srv_sg]);
    let err_sg = plan(
        &cli_sg,
        &make_nzb(&[
            ("Split.mkv.001", 1_700_000_000, &p1),
            ("Split.mkv.003", 1_700_000_000, &p3),
        ]),
        "Split",
        &Rules::full(),
        &Progress::new(),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err_sg, PlanError::Refused(m) if m.to_string().contains("split file parts are missing"))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn member_source_reader_forwards_cache_and_report() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let vid = mkv(12_000, 7);
    let rar = rar5_set("Mem.mkv", &vid, 1, true);
    let arts = post("mc", "mem.rar", &rar[0], ARTICLE);
    let server = LoopbackServer::start(arts.clone()).await.unwrap();
    let cli = client(&[&server]);
    let res = plan(
        &cli,
        &make_nzb(&[("mem.rar", 1_700_000_000, &arts)]),
        "Mem",
        &Rules::full(),
        &Progress::new(),
    )
    .await
    .unwrap();
    let source = &res.files[0].source;
    assert!(matches!(source, Source::Member { .. }));

    // Cache forwarding: second reader hits the shared cache without extra NNTP requests.
    let cache = Arc::new(Cache::new(4 * 1024 * 1024));
    let budget = Budget::new(4 * 1024 * 1024);
    let base_bodies = server.body_commands();
    let mut r1 = source
        .open(Arc::clone(&cli), ReaderOpts::playback(), budget.clone())
        .unwrap()
        .with_cache(Arc::clone(&cache));
    let mut buf1 = Vec::new();
    r1.read_to_end(&mut buf1).await.unwrap();
    assert_eq!(buf1, vid);
    let after_first = server.body_commands();
    assert!(after_first > base_bodies);

    let mut r2 = source
        .open(Arc::clone(&cli), ReaderOpts::playback(), budget.clone())
        .unwrap()
        .with_cache(Arc::clone(&cache));
    let mut buf2 = Vec::new();
    r2.read_to_end(&mut buf2).await.unwrap();
    assert_eq!(buf2, vid);
    assert_eq!(server.body_commands(), after_first);

    // Report forwarding: missing segment triggers report on playback MemberReader.
    let empty_server = LoopbackServer::start(Vec::new()).await.unwrap();
    let empty_cli = client(&[&empty_server]);
    let misses = Arc::new(AtomicUsize::new(0));
    let misses_cb = Arc::clone(&misses);
    let mut r3 = source
        .open(empty_cli, ReaderOpts::playback(), budget)
        .unwrap()
        .with_report(Arc::new(move |_, _| {
            misses_cb.fetch_add(1, Ordering::SeqCst);
        }));
    let mut buf3 = vec![0u8; 64];
    r3.read_exact(&mut buf3).await.unwrap();
    assert!(misses.load(Ordering::SeqCst) > 0);
}
