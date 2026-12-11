//! Stored members read byte-exact from volumes posted to a fake server.

use std::io::SeekFrom;
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncSeekExt};

use super::fixture;
use crate::archive::crypt::Crypt;
use crate::archive::{rar, sevenzip, Member, MemberReader, Part};
use crate::layout::Layout;
use crate::reader::{Budget, ReaderOpts};
use crate::testkit::{self, post, LoopbackServer};
use crate::yenc::crc32;

const ARTICLE_SIZE: usize = 4 * 1024;

/// Posts each volume to one server; returns the server and each volume's layout.
async fn posted(volumes: &[Vec<u8>]) -> (LoopbackServer, Vec<Arc<Layout>>) {
    let mut articles = Vec::new();
    let mut layouts = Vec::new();
    for (i, volume) in volumes.iter().enumerate() {
        let posted = post(&format!("vol{i}"), &format!("vol{i}"), volume, ARTICLE_SIZE);
        layouts.push(testkit::layout(&posted, volume.len(), ARTICLE_SIZE));
        articles.extend(posted);
    }
    (LoopbackServer::start(articles).await.unwrap(), layouts)
}

fn reader(server: &LoopbackServer, layouts: &[Arc<Layout>], member: &Member) -> MemberReader {
    MemberReader::new(
        testkit::client(&[server], 4),
        layouts,
        member,
        ReaderOpts::playback(),
        Budget::new(64 << 20),
    )
    .unwrap()
}

/// The whole member, then reads after seeks across part edges.
async fn assert_reads(reader: &mut MemberReader, expected: &[u8]) {
    assert_eq!(reader.len(), expected.len() as u64);
    let mut all = Vec::new();
    reader.read_to_end(&mut all).await.unwrap();
    assert!(all == expected, "whole member");
    let len = expected.len();
    for (at, n) in [
        (len - 100, 100),
        (7, 5000),
        (len / 2 - 3, 9),
        (0, 1),
        (len / 3, 4100),
    ] {
        reader.seek(SeekFrom::Start(at as u64)).await.unwrap();
        let mut buf = vec![0; n];
        reader.read_exact(&mut buf).await.unwrap();
        assert!(buf == expected[at..at + n], "read at {at}");
    }
}

fn slice(volume: &[u8], range: &std::ops::Range<u64>) -> Vec<u8> {
    volume[usize::try_from(range.start).unwrap()..usize::try_from(range.end).unwrap()].to_vec()
}

fn rar_entry(volume: &[u8], password: &str) -> rar::Entry {
    let mut scanner = rar::Scanner::new();
    let mut entries = Vec::new();
    loop {
        match scanner.next(0, volume).unwrap() {
            rar::Step::Need { offset, .. } if offset >= volume.len() as u64 => break,
            rar::Step::Need { offset, len } => panic!("whole volume given: {offset}+{len}"),
            rar::Step::Entry(entry) => entries.push(entry),
            rar::Step::Key(kdf) => {
                let derived = kdf.derive(password).unwrap();
                scanner.add_key(kdf, derived);
            }
            rar::Step::End { .. } => break,
        }
    }
    let [entry] = entries.try_into().expect("one entry per volume");
    assert!(entry.stored, "{entry:?}");
    entry
}

fn sevenzip_entries(archive: &[u8], password: &str) -> Vec<sevenzip::Entry> {
    let mut reader = sevenzip::Reader::new();
    loop {
        match reader.next(0, archive).unwrap() {
            sevenzip::Step::Need { offset, len } => panic!("whole archive given: {offset}+{len}"),
            sevenzip::Step::Key(kdf) => {
                let derived = kdf.derive(password).unwrap();
                reader.add_key(kdf, derived);
            }
            sevenzip::Step::Done(entries) => return entries,
        }
    }
}

fn read_volumes(names: impl IntoIterator<Item = String>) -> Vec<Vec<u8>> {
    names.into_iter().map(|name| fixture(&name)).collect()
}

#[tokio::test]
async fn a_stored_7z_member_across_split_volumes_reads_byte_exact() {
    let volumes = read_volumes((1..=3).map(|i| format!("stored.7z.00{i}")));
    let archive = volumes.concat();
    let lens: Vec<u64> = volumes.iter().map(|v| v.len() as u64).collect();
    let (server, layouts) = posted(&volumes).await;
    let mut spanned = 0;
    for entry in sevenzip_entries(&archive, "") {
        let range = entry.data.clone().expect("stored");
        let expected = slice(&archive, &range);
        assert_eq!(entry.crc32, Some(crc32(0, &expected)), "{}", entry.name);
        let member = Member {
            parts: Member::span(range, &lens),
            crypt: None,
        };
        if member.parts.len() > 1 {
            spanned += 1;
            assert_reads(&mut reader(&server, &layouts, &member), &expected).await;
        } else {
            let mut all = Vec::new();
            reader(&server, &layouts, &member)
                .read_to_end(&mut all)
                .await
                .unwrap();
            assert!(all == expected, "{}", entry.name);
        }
    }
    assert!(spanned > 0, "a member crosses a volume edge");
}

#[tokio::test]
async fn encrypted_members_decrypt_as_one_chain_across_volumes() {
    let plain: Vec<u8> = (0..9001u32)
        .map(|i| ((i * 7 + i / 251) & 0xff) as u8)
        .collect();

    let volumes = read_volumes((1..=3).map(|i| format!("aes-5v.part{i}.rar")));
    let entries: Vec<rar::Entry> = volumes.iter().map(|v| rar_entry(v, "test")).collect();
    let encryption = entries[0].crypt.clone().expect("AES");
    let derived = encryption.kdf.derive("test").unwrap();
    let member = Member {
        parts: entries
            .iter()
            .enumerate()
            .map(|(volume, entry)| Part {
                volume,
                data: entry.data.clone(),
            })
            .collect(),
        crypt: Some(Crypt {
            iv: encryption.iv(&derived),
            key: derived.key,
            size: entries[2].size.expect("size"),
        }),
    };
    let (server, layouts) = posted(&volumes).await;
    assert_reads(&mut reader(&server, &layouts, &member), &plain).await;

    let volumes = read_volumes((1..=3).map(|i| format!("aes-7v.7z.00{i}")));
    let archive = volumes.concat();
    let lens: Vec<u64> = volumes.iter().map(|v| v.len() as u64).collect();
    let [entry] = sevenzip_entries(&archive, "test")
        .try_into()
        .expect("one entry");
    let encryption = entry.crypt.clone().expect("AES");
    let derived = encryption.kdf.derive("test").unwrap();
    let member = Member {
        parts: Member::span(entry.data.clone().expect("stored"), &lens),
        crypt: Some(Crypt {
            iv: encryption.iv(&derived),
            key: derived.key,
            size: entry.size,
        }),
    };
    let (server, layouts) = posted(&volumes).await;
    assert_reads(&mut reader(&server, &layouts, &member), &plain).await;
}
