//! Bounded, probe-only Matroska metadata. Attachment payloads are never read.
use super::*;
use crate::media::ByteString;
use std::collections::HashMap;

const SECTION_LIMIT: i64 = 16 << 20;
const MAX_STRING: usize = 64 << 10;
const MAX_ELEMENTS: usize = 100_000;
const MAX_DEPTH: usize = 8;
#[derive(Debug, Default, Clone)]
pub struct Extra {
    pub title: ByteString,
    pub muxing_app: ByteString,
    pub writing_app: ByteString,
    pub date_utc_nanos: Option<i64>,
    pub tags: Vec<Tag>,
    pub chapters: Vec<Chapter>,
    pub attachments: Vec<Attachment>,
}
#[derive(Debug, Default, Clone)]
pub struct Tag {
    pub target_type: ByteString,
    pub target_type_value: i64,
    pub track_number: i64,
    pub items: Vec<SimpleTag>,
}
#[derive(Debug, Default, Clone)]
pub struct SimpleTag {
    pub name: ByteString,
    pub value: ByteString,
    pub language: ByteString,
    pub default: bool,
    pub children: Vec<SimpleTag>,
}
#[derive(Debug, Default, Clone)]
pub struct Chapter {
    pub edition: usize,
    pub uid: u64,
    pub start_ms: u64,
    pub end_ms: u64,
    pub title: ByteString,
    pub language: ByteString,
    pub hidden: bool,
    pub children: Vec<Chapter>,
}
#[derive(Debug, Default, Clone)]
pub struct Attachment {
    pub index: usize,
    pub name: ByteString,
    pub mime_type: ByteString,
    pub description: ByteString,
    pub size_bytes: i64,
    pub offset: i64,
}
#[derive(Clone, Copy)]
struct Header {
    id: u32,
    off: i64,
    size: i64,
    end: i64,
    unknown: bool,
}
impl Header {
    fn fits(self, end: i64) -> bool {
        self.unknown || self.end <= end
    }
}
struct ExtraReader<F> {
    read_at: F,
    size: i64,
    scope: i64,
    visits: usize,
}
impl<F: FnMut(i64, &mut [u8]) -> bool> ExtraReader<F> {
    fn read(&mut self, off: i64, n: i64) -> Option<Vec<u8>> {
        if off < 0 || n < 0 || off.checked_add(n)? > self.size {
            return None;
        }
        let mut b = vec![0; usize::try_from(n).ok()?];
        if !(self.read_at)(off, &mut b) {
            return None;
        }
        Some(b)
    }
    fn header(&mut self, off: i64, limit: i64, exact: bool) -> Option<Header> {
        self.visits += 1;
        if self.visits > MAX_ELEMENTS || off < 0 || off >= limit {
            return None;
        }
        let b = if exact {
            let first = self.read(off, 1)?;
            let id_len = first[0].leading_zeros() as i64 + 1;
            if id_len > 4 {
                return None;
            }
            let mid = self.read(off + 1, id_len)?;
            let size_len = mid[(id_len - 1) as usize].leading_zeros() as i64 + 1;
            if size_len > 8 {
                return None;
            }
            let tail = self.read(off + 1 + id_len, size_len - 1)?;
            [first, mid, tail].concat()
        } else {
            self.read(off, 12.min(limit - off))?
        };
        let h = crate::ebml::read_element_header(&b).ok()?;
        let start = off.checked_add(h.len as i64)?;
        let size = h.size as i64;
        Some(Header {
            id: h.id,
            off: start,
            size,
            end: if h.unknown { limit } else { start + size },
            unknown: h.unknown,
        })
    }
    fn children(
        &mut self,
        start: i64,
        end: i64,
        want: &[u32],
        stop_cluster: bool,
    ) -> HashMap<u32, Header> {
        let mut out = HashMap::new();
        let mut off = start;
        while off < end && out.len() < want.len() {
            let Some(h) = self.header(off, end, false) else {
                break;
            };
            if !h.fits(end) {
                break;
            }
            if want.contains(&h.id) {
                out.insert(h.id, h);
            }
            if (stop_cluster && h.id == ID_CLUSTER) || h.unknown {
                break;
            }
            off = h.end;
        }
        out
    }
    fn payload(&mut self, h: Header) -> Option<(Vec<u8>, bool)> {
        if h.unknown || h.end > self.scope {
            return None;
        }
        Some((
            self.read(h.off, h.size.min(SECTION_LIMIT))?,
            h.size > SECTION_LIMIT,
        ))
    }
    fn text(&mut self, h: Header) -> Option<ByteString> {
        if h.unknown {
            return None;
        }
        Some(trim(&self.read(h.off, h.size.min(MAX_STRING as i64))?))
    }
    fn attachments(&mut self, h: Header) -> Option<Vec<Attachment>> {
        if h.unknown || h.end > self.scope {
            return None;
        }
        let mut out = Vec::new();
        let mut off = h.off;
        let window = h.end.min(h.off + SECTION_LIMIT);
        while off < window && out.len() < 1000 {
            let ch = self.header(off, h.end, true)?;
            if !ch.fits(h.end) {
                return None;
            }
            if ch.id == ID_ATTACHED_FILE {
                let mut a = Attachment::default();
                let mut found = false;
                let mut p = ch.off;
                while p < ch.end {
                    let c = self.header(p, ch.end, true)?;
                    if !c.fits(ch.end) {
                        return None;
                    }
                    match c.id {
                        ID_FILE_NAME => a.name = self.text(c)?,
                        ID_FILE_MEDIA_TYPE => a.mime_type = self.text(c)?,
                        ID_FILE_DESCRIPTION => a.description = self.text(c)?,
                        ID_FILE_DATA => {
                            if c.unknown {
                                return None;
                            }
                            a.offset = c.off;
                            a.size_bytes = c.size;
                            found = true;
                        }
                        _ => {}
                    }
                    p = c.end;
                }
                if found {
                    a.index = out.len();
                    out.push(a);
                }
            }
            off = ch.end;
        }
        Some(out)
    }
}
fn trim(b: &[u8]) -> ByteString {
    let mut end = b.len();
    while end > 0 && b[end - 1] == 0 {
        end -= 1;
    }
    if end > MAX_STRING {
        end = MAX_STRING;
        while end > 0 && b[end] & 0xc0 == 0x80 {
            end -= 1;
        }
    }
    b[..end].to_vec().into()
}
// Parsing a truncated section keeps complete elements before the cut.
fn each<'a>(
    b: &'a [u8],
    truncated: bool,
    mut f: impl FnMut(u32, &'a [u8]) -> Option<()>,
) -> Option<()> {
    let mut off = 0;
    while off < b.len() {
        let h = match crate::ebml::read_element_header(&b[off..]) {
            Ok(v) => v,
            Err(_) if truncated => break,
            Err(_) => return None,
        };
        let start = off.checked_add(h.len)?;
        let end = if h.unknown {
            b.len()
        } else {
            start.checked_add(usize::try_from(h.size).ok()?)?
        };
        if end > b.len() {
            if truncated {
                break;
            }
            return None;
        }
        if f(h.id, &b[start..end]).is_none() {
            if truncated {
                break;
            }
            return None;
        }
        off = end;
    }
    Some(())
}
fn num(b: &[u8]) -> Option<u64> {
    if b.len() > 8 {
        return None;
    }
    Some(b.iter().fold(0u64, |v, &c| v << 8 | c as u64))
}
fn parse_simple(b: &[u8], depth: usize, count: &mut usize) -> Option<SimpleTag> {
    let mut s = SimpleTag {
        default: true,
        ..Default::default()
    };
    *count += 1;
    each(b, false, |id, v| {
        match id {
            ID_TAG_NAME => s.name = trim(v),
            ID_TAG_STRING => s.value = trim(v),
            ID_TAG_LANGUAGE => s.language = trim(v),
            ID_TAG_DEFAULT => s.default = num(v)? != 0,
            ID_SIMPLE_TAG if depth < MAX_DEPTH && *count < 10000 => {
                s.children.push(parse_simple(v, depth + 1, count)?)
            }
            _ => {}
        }
        Some(())
    })?;
    Some(s)
}
fn parse_tags(b: &[u8], truncated: bool, tracks: &HashMap<u64, i64>) -> Option<Vec<Tag>> {
    let mut out = Vec::new();
    let mut count = 0;
    each(b, truncated, |id, v| {
        if id != ID_TAG {
            return Some(());
        }
        let mut t = Tag {
            target_type_value: 50,
            ..Default::default()
        };
        let mut uid = None;
        each(v, false, |id, v| {
            match id {
                ID_TARGETS => each(v, false, |id, v| {
                    match id {
                        ID_TARGET_VALUE => t.target_type_value = num(v)? as i64,
                        ID_TARGET_TYPE => t.target_type = trim(v),
                        ID_TAG_TRACK_UID => uid = Some(num(v)?),
                        _ => {}
                    }
                    Some(())
                })?,
                ID_SIMPLE_TAG if count < 10000 => t.items.push(parse_simple(v, 1, &mut count)?),
                _ => {}
            }
            Some(())
        })?;
        if let Some(uid) = uid {
            let Some(n) = tracks.get(&uid) else {
                return Some(());
            };
            t.track_number = *n;
        }
        if !t.items.is_empty() {
            out.push(t);
        }
        Some(())
    })?;
    Some(out)
}
fn parse_chapter(b: &[u8], edition: usize, depth: usize, count: &mut usize) -> Option<Chapter> {
    *count += 1;
    let mut c = Chapter {
        edition,
        ..Default::default()
    };
    let mut displayed = false;
    each(b, false, |id, v| {
        match id {
            ID_CHAPTER_UID => c.uid = num(v)?,
            ID_CHAPTER_START => c.start_ms = num(v)? / 1_000_000,
            ID_CHAPTER_END => c.end_ms = num(v)? / 1_000_000,
            ID_CHAPTER_HIDDEN => c.hidden = num(v)? != 0,
            ID_CHAPTER_DISPLAY if !displayed => {
                displayed = true;
                each(v, false, |id, v| {
                    match id {
                        ID_CHAP_STRING => c.title = trim(v),
                        ID_CHAP_LANGUAGE => c.language = trim(v),
                        _ => {}
                    }
                    Some(())
                })?;
            }
            ID_CHAPTER_ATOM if depth < MAX_DEPTH && *count < 10000 => c
                .children
                .push(parse_chapter(v, edition, depth + 1, count)?),
            _ => {}
        }
        Some(())
    })?;
    Some(c)
}
fn parse_chapters(b: &[u8], truncated: bool) -> Option<Vec<Chapter>> {
    let mut out = Vec::new();
    let mut count = 0;
    let mut edition = 0;
    each(b, truncated, |id, v| {
        if id == ID_EDITION_ENTRY {
            edition += 1;
            each(v, false, |id, v| {
                if id == ID_CHAPTER_ATOM && count < 10000 {
                    out.push(parse_chapter(v, edition, 1, &mut count)?);
                }
                Some(())
            })?;
        }
        Some(())
    })?;
    Some(out)
}
/// Reads probe-only data using offset reads. The callback returns true only if
/// it filled the complete buffer; it is never asked for attachment data.
pub fn read_extra<F: FnMut(i64, &mut [u8]) -> bool>(size: i64, read_at: F) -> Extra {
    let mut out = Extra::default();
    let mut x = ExtraReader {
        read_at,
        size,
        scope: 0,
        visits: 0,
    };
    let Some(eb) = x.header(0, size, false) else {
        return out;
    };
    if eb.id != IDEBML || !eb.fits(size) {
        return out;
    }
    let Some(seg) = x.header(eb.end, size, false) else {
        return out;
    };
    if seg.id != ID_SEGMENT {
        return out;
    }
    let end = if seg.unknown || seg.end > size {
        size
    } else {
        seg.end
    };
    x.scope = end;
    let top = x.children(seg.off, end, &[ID_SEEK_HEAD, ID_INFO, ID_TRACKS], true);
    if let Some(&h) = top.get(&ID_INFO) {
        if let Some((b, truncated)) = x.payload(h) {
            let mut title = ByteString::default();
            let mut mux = ByteString::default();
            let mut writing = ByteString::default();
            let mut date = None;
            if each(&b, truncated, |id, v| {
                match id {
                    ID_TITLE => title = trim(v),
                    ID_MUXING_APP => mux = trim(v),
                    ID_WRITING_APP => writing = trim(v),
                    ID_DATE_UTC if !v.is_empty() && v.len() <= 8 => {
                        let n = num(v)?;
                        date = Some(((n << (64 - v.len() * 8)) as i64) >> (64 - v.len() * 8));
                    }
                    _ => {}
                }
                Some(())
            })
            .is_some()
            {
                out.title = title;
                out.muxing_app = mux;
                out.writing_app = writing;
                out.date_utc_nanos = date;
            }
        }
    }
    let mut tracks = HashMap::new();
    if let Some(&h) = top.get(&ID_TRACKS) {
        if let Some((b, truncated)) = x.payload(h) {
            if each(&b, truncated, |id, v| {
                if id == ID_TRACK_ENTRY {
                    let mut n = 0;
                    let mut uid = 0;
                    each(v, false, |id, v| {
                        match id {
                            ID_TRACK_NUMBER => n = num(v)?,
                            ID_TRACK_UID => uid = num(v)?,
                            _ => {}
                        }
                        Some(())
                    })?;
                    if n != 0 && uid != 0 {
                        tracks.insert(uid, n as i64);
                    }
                }
                Some(())
            })
            .is_none()
            {
                tracks.clear();
            }
        }
    }
    let wanted = [ID_TAGS, ID_CHAPTERS, ID_ATTACHMENTS];
    let mut found = HashMap::new();
    let mut cues_at = None;
    if let Some(&h) = top.get(&ID_SEEK_HEAD) {
        if let Some((b, truncated)) = x.payload(h) {
            let mut entries = HashMap::new();
            if each(&b, truncated, |id, v| {
                if id == ID_SEEK_ENTRY {
                    let mut seek_id = 0;
                    let mut pos = 0;
                    each(v, false, |id, v| {
                        match id {
                            ID_SEEK_ID => seek_id = num(v)?,
                            ID_SEEK_POSITION => pos = num(v)?,
                            _ => {}
                        }
                        Some(())
                    })?;
                    let Some(at) = seg.off.checked_add_unsigned(pos) else {
                        return Some(());
                    };
                    if seek_id == ID_CUES as u64 {
                        cues_at = Some(at);
                    } else if seek_id <= u32::MAX as u64 && wanted.contains(&(seek_id as u32)) {
                        entries.insert(seek_id as u32, at);
                    }
                }
                Some(())
            })
            .is_some()
            {
                for (id, pos) in entries {
                    if let Some(h) = x.header(pos, end, false) {
                        if h.id == id {
                            found.insert(id, h);
                        }
                    }
                }
            }
        }
    }
    // Search for what the SeekHead does not list, but never walk the Clusters:
    // on a large remote file each top-level header there costs a seek (and a
    // read-ahead window). Search the head up to the first Cluster, then the
    // tail from the end of the Cues (from the SeekHead) up to the next Cluster.
    // A section between two Clusters is legal but rare; it is not found.
    let missing = |found: &HashMap<u32, Header>| -> Vec<u32> {
        wanted
            .into_iter()
            .filter(|id| !found.contains_key(id))
            .collect()
    };
    let want = missing(&found);
    if !want.is_empty() {
        found.extend(x.children(seg.off, end, &want, true));
    }
    let want = missing(&found);
    if let (false, Some(pos)) = (want.is_empty(), cues_at) {
        if let Some(cues) = x.header(pos, end, false) {
            if cues.id == ID_CUES && !cues.unknown && cues.fits(end) {
                found.extend(x.children(cues.end, end, &want, true));
            }
        }
    }
    if let Some(&h) = found.get(&ID_TAGS) {
        if let Some((b, truncated)) = x.payload(h) {
            out.tags = parse_tags(&b, truncated, &tracks).unwrap_or_default();
        }
    }
    if let Some(&h) = found.get(&ID_CHAPTERS) {
        if let Some((b, truncated)) = x.payload(h) {
            out.chapters = parse_chapters(&b, truncated).unwrap_or_default();
        }
    }
    if let Some(&h) = found.get(&ID_ATTACHMENTS) {
        out.attachments = x.attachments(h).unwrap_or_default();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn el(id: u32, payload: &[u8]) -> Vec<u8> {
        let bytes = id.to_be_bytes();
        let i = bytes.iter().position(|&b| b != 0).unwrap_or(3);
        let mut out = bytes[i..].to_vec();
        let mut w = 1;
        while w < 8 && payload.len() as u64 >= (1u64 << (7 * w)) - 1 {
            w += 1;
        }
        let size = payload.len() as u64 | 1u64 << (7 * w);
        for j in (0..w).rev() {
            out.push((size >> (8 * j)) as u8);
        }
        out.extend(payload);
        out
    }
    fn u(id: u32, n: u64) -> Vec<u8> {
        let b = n.to_be_bytes();
        el(id, &b[b.iter().position(|&v| v != 0).unwrap_or(7)..])
    }
    fn cat(parts: &[Vec<u8>]) -> Vec<u8> {
        parts.concat()
    }
    fn file(parts: &[Vec<u8>]) -> Vec<u8> {
        cat(&[
            el(IDEBML, &el(0x4282, b"matroska")),
            el(ID_SEGMENT, &cat(parts)),
        ])
    }
    fn read(b: &[u8]) -> Extra {
        read_extra(b.len() as i64, |off, dst| {
            dst.copy_from_slice(&b[off as usize..off as usize + dst.len()]);
            true
        })
    }
    fn simple(name: &[u8], value: &[u8], child: &[u8]) -> Vec<u8> {
        el(
            ID_SIMPLE_TAG,
            &cat(&[
                el(ID_TAG_NAME, name),
                el(ID_TAG_STRING, value),
                child.to_vec(),
            ]),
        )
    }
    fn tags(item: &[u8]) -> Vec<u8> {
        el(ID_TAGS, &el(ID_TAG, item))
    }
    #[test]
    fn info_tags_chapters_and_unknown_track() {
        let info = el(
            ID_INFO,
            &cat(&[
                el(ID_TITLE, b"Feature title"),
                el(ID_MUXING_APP, b"mux"),
                el(ID_WRITING_APP, b"write"),
                el(ID_DATE_UTC, &86_400_000_000_000i64.to_be_bytes()),
            ]),
        );
        let track = el(
            ID_TRACKS,
            &el(
                ID_TRACK_ENTRY,
                &cat(&[u(ID_TRACK_NUMBER, 2), u(ID_TRACK_UID, 0x2222)]),
            ),
        );
        let target = el(ID_TARGETS, &u(ID_TAG_TRACK_UID, 0x2222));
        let tag = el(
            ID_TAG,
            &cat(&[
                target,
                simple(b"COMMENT", b"per-stream", &simple(b"CHILD", b"c", &[])),
            ]),
        );
        let orphan = el(
            ID_TAG,
            &cat(&[
                el(ID_TARGETS, &u(ID_TAG_TRACK_UID, 0x9999)),
                simple(b"lost", b"v", &[]),
            ]),
        );
        let ch = el(
            ID_CHAPTERS,
            &el(
                ID_EDITION_ENTRY,
                &el(
                    ID_CHAPTER_ATOM,
                    &cat(&[
                        u(ID_CHAPTER_UID, 1),
                        u(ID_CHAPTER_END, 5_000_000_000),
                        el(ID_CHAPTER_DISPLAY, &el(ID_CHAP_STRING, b"Intro")),
                        el(ID_CHAPTER_DISPLAY, &el(ID_CHAP_STRING, b"ignored")),
                    ]),
                ),
            ),
        );
        let x = read(&file(&[
            info,
            track,
            el(ID_TAGS, &cat(&[tag, orphan])),
            ch,
            el(ID_CLUSTER, &[]),
        ]));
        assert_eq!(x.title, "Feature title");
        assert_eq!(x.muxing_app, "mux");
        assert_eq!(x.writing_app, "write");
        assert_eq!(x.date_utc_nanos, Some(86_400_000_000_000));
        assert_eq!(x.tags.len(), 1);
        assert_eq!(x.tags[0].track_number, 2);
        assert_eq!(x.tags[0].target_type_value, 50);
        assert!(x.tags[0].items[0].default);
        assert_eq!(x.tags[0].items[0].children[0].name, "CHILD");
        assert_eq!(x.chapters.len(), 1);
        assert_eq!(x.chapters[0].end_ms, 5000);
        assert_eq!(x.chapters[0].title, "Intro");
    }
    // TestExtraFullFile's field-level nested tag, chapter and attachment checks.
    #[test]
    fn rich_fields() {
        let info = el(
            ID_INFO,
            &cat(&[
                el(ID_TITLE, b"Feature title"),
                el(ID_MUXING_APP, b"mux"),
                el(ID_WRITING_APP, b"write"),
            ]),
        );
        let tracks = el(
            ID_TRACKS,
            &el(
                ID_TRACK_ENTRY,
                &cat(&[u(ID_TRACK_NUMBER, 2), u(ID_TRACK_UID, 0x2222)]),
            ),
        );
        let global = el(
            ID_TAG,
            &cat(&[el(ID_TARGETS, &[]), simple(b"ARTIST", b"vod corpus", &[])]),
        );
        let audio = el(
            ID_TAG,
            &cat(&[
                el(ID_TARGETS, &u(ID_TAG_TRACK_UID, 0x2222)),
                simple(
                    b"COMMENT",
                    b"per-stream",
                    &simple(b"PARENT", b"p", &simple(b"CHILD", b"c", &[])),
                ),
            ]),
        );
        let tags = el(ID_TAGS, &cat(&[global, audio]));
        let child = el(
            ID_CHAPTER_ATOM,
            &cat(&[
                u(ID_CHAPTER_UID, 2),
                u(ID_CHAPTER_START, 1_000_000_000),
                u(ID_CHAPTER_END, 2_000_000_000),
                el(ID_CHAPTER_DISPLAY, &el(ID_CHAP_STRING, b"Sub")),
            ]),
        );
        let first = el(
            ID_CHAPTER_ATOM,
            &cat(&[
                u(ID_CHAPTER_UID, 1),
                u(ID_CHAPTER_START, 0),
                u(ID_CHAPTER_END, 5_000_000_000),
                el(
                    ID_CHAPTER_DISPLAY,
                    &cat(&[el(ID_CHAP_STRING, b"Intro"), el(ID_CHAP_LANGUAGE, b"eng")]),
                ),
                el(
                    ID_CHAPTER_DISPLAY,
                    &el(ID_CHAP_STRING, b"ignored second display"),
                ),
                child,
            ]),
        );
        let hidden = el(
            ID_CHAPTER_ATOM,
            &cat(&[
                u(ID_CHAPTER_UID, 3),
                u(ID_CHAPTER_START, 6_000_000_000),
                u(ID_CHAPTER_END, 7_000_000_000),
                u(ID_CHAPTER_HIDDEN, 1),
                el(ID_CHAPTER_DISPLAY, &el(ID_CHAP_STRING, b"Other")),
            ]),
        );
        let chapters = el(
            ID_CHAPTERS,
            &cat(&[el(ID_EDITION_ENTRY, &first), el(ID_EDITION_ENTRY, &hidden)]),
        );
        let a = el(
            ID_ATTACHED_FILE,
            &cat(&[
                el(ID_FILE_NAME, b"cover.jpg"),
                el(ID_FILE_MEDIA_TYPE, b"image/jpeg"),
                el(ID_FILE_DATA, &vec![0; 225]),
                el(ID_FILE_DESCRIPTION, b"front"),
            ]),
        );
        let b = el(
            ID_ATTACHED_FILE,
            &cat(&[
                el(ID_FILE_NAME, b"tiny.ttf"),
                el(ID_FILE_MEDIA_TYPE, b"font/ttf"),
                el(ID_FILE_DATA, &vec![0; 1024]),
            ]),
        );
        let x = read(&file(&[
            info,
            tracks,
            chapters,
            tags,
            el(ID_ATTACHMENTS, &cat(&[a, b])),
            el(ID_CLUSTER, &[]),
        ]));
        assert_eq!(
            (x.title, x.muxing_app, x.writing_app),
            (
                b"Feature title".to_vec().into(),
                b"mux".to_vec().into(),
                b"write".to_vec().into()
            )
        );
        assert!(x.date_utc_nanos.is_none());
        assert_eq!(x.tags.len(), 2);
        let g = &x.tags[0];
        assert_eq!(
            (g.track_number, g.target_type_value, g.items.len()),
            (0, 50, 1)
        );
        assert_eq!(g.items[0].name, "ARTIST");
        assert_eq!(g.items[0].value, "vod corpus");
        assert!(g.items[0].default);
        let a = &x.tags[1];
        assert_eq!(
            (a.track_number, a.target_type_value, a.items.len()),
            (2, 50, 1)
        );
        let item = &a.items[0];
        assert_eq!(item.name, "COMMENT");
        assert_eq!(item.value, "per-stream");
        assert_eq!(item.children.len(), 1);
        let p = &item.children[0];
        assert_eq!(p.name, "PARENT");
        assert_eq!(p.children.len(), 1);
        assert_eq!(p.children[0].name, "CHILD");
        assert_eq!(p.children[0].value, "c");
        assert_eq!(x.chapters.len(), 2);
        let c = &x.chapters[0];
        assert_eq!((c.edition, c.uid, c.start_ms, c.end_ms), (1, 1, 0, 5000));
        assert_eq!(c.title, "Intro");
        assert_eq!(c.language, "eng");
        assert!(!c.hidden);
        assert_eq!(c.children.len(), 1);
        assert_eq!(c.children[0].title, "Sub");
        assert_eq!(
            (
                c.children[0].edition,
                c.children[0].start_ms,
                c.children[0].end_ms
            ),
            (1, 1000, 2000)
        );
        let c = &x.chapters[1];
        assert_eq!((c.edition, c.start_ms), (2, 6000));
        assert_eq!(c.title, "Other");
        assert!(c.hidden);
        assert_eq!(x.attachments.len(), 2);
        let a = &x.attachments[0];
        assert_eq!(a.index, 0);
        assert_eq!(a.name, "cover.jpg");
        assert_eq!(a.mime_type, "image/jpeg");
        assert_eq!(a.description, "front");
        assert_eq!(a.size_bytes, 225);
        let b = &x.attachments[1];
        assert_eq!(b.index, 1);
        assert_eq!(b.name, "tiny.ttf");
        assert_eq!(b.mime_type, "font/ttf");
        assert_eq!(b.size_bytes, 1024);
    }
    // FuzzMKVExtra seed invariants; generated fuzz cases need a fuzz harness.
    #[test]
    fn extra_fuzz_seed_invariants() {
        let section = tags(&simple(
            b"COMMENT",
            b"per-stream",
            &simple(b"PARENT", b"p", &simple(b"CHILD", b"c", &[])),
        ));
        let chapter = el(
            ID_CHAPTERS,
            &el(
                ID_EDITION_ENTRY,
                &el(ID_CHAPTER_ATOM, &u(ID_CHAPTER_UID, 1)),
            ),
        );
        let attachments = el(
            ID_ATTACHMENTS,
            &el(
                ID_ATTACHED_FILE,
                &cat(&[el(ID_FILE_NAME, b"cover.jpg"), el(ID_FILE_DATA, &[1, 2, 3])]),
            ),
        );
        let full = file(&[
            el(ID_INFO, &el(ID_TITLE, b"Feature title")),
            el(ID_SEEK_HEAD, &[]),
            chapter.clone(),
            section.clone(),
            attachments.clone(),
        ]);
        let no_seek = file(&[chapter, section, attachments]);
        fn depth(items: &[SimpleTag], level: usize) {
            assert!(level <= MAX_DEPTH);
            for item in items {
                depth(&item.children, level + 1);
            }
        }
        for input in [&full[..], &no_seek[..], &full[..full.len() / 2]] {
            let x = read(input);
            assert!(x.attachments.len() <= 1000 && x.chapters.len() <= 10000);
            for (i, a) in x.attachments.iter().enumerate() {
                assert_eq!(i, a.index);
                assert!(
                    a.offset >= 0
                        && a.size_bytes >= 0
                        && a.offset + a.size_bytes <= input.len() as i64
                );
            }
            for tag in &x.tags {
                depth(&tag.items, 1);
            }
        }
    }
    #[test]
    fn caps_and_truncated_section() {
        let item = simple(b"N", b"v", &[]);
        let mut items = Vec::new();
        for _ in 0..10001 {
            items.extend(&item);
        }
        let x = read(&file(&[tags(&items)]));
        assert_eq!(x.tags[0].items.len(), 10000);
        let mut inner = simple(b"L10", b"v", &[]);
        for _ in 1..10 {
            inner = simple(b"L", b"v", &inner);
        }
        let x = read(&file(&[tags(&inner)]));
        let mut depth = 0;
        let mut cur = &x.tags[0].items;
        while !cur.is_empty() {
            depth += 1;
            cur = &cur[0].children;
        }
        assert_eq!(depth, 8);
        let long = vec![b'a'; 100000];
        let x = read(&file(&[tags(&simple(b"LONG", &long, &[]))]));
        assert_eq!(x.tags[0].items[0].value.0.len(), MAX_STRING);
        let mut many = Vec::new();
        for n in 1..=10001 {
            many.extend(el(ID_CHAPTER_ATOM, &u(ID_CHAPTER_UID, n)));
        }
        let x = read(&file(&[el(ID_CHAPTERS, &el(ID_EDITION_ENTRY, &many))]));
        assert_eq!(x.chapters.len(), 10000);
        let mut data = el(ID_TAG, &simple(b"BEFORE", b"1", &[]));
        data.extend(el(0xec, &vec![0; 17 << 20]));
        data.extend(el(ID_TAG, &simple(b"AFTER", b"2", &[])));
        let x = read(&file(&[el(ID_TAGS, &data)]));
        assert_eq!(x.tags.len(), 1);
        assert_eq!(x.tags[0].items[0].name, "BEFORE");
    }
    #[test]
    fn seeks_fallback_unknown_segment_and_damage() {
        let title = el(ID_INFO, &el(ID_TITLE, b"Feature title"));
        let tag_section = tags(&simple(b"NAME", b"value", &[]));
        let make_seek = |pos: u32| {
            el(
                ID_SEEK_HEAD,
                &el(
                    ID_SEEK_ENTRY,
                    &cat(&[
                        u(ID_SEEK_ID, ID_TAGS as u64),
                        el(ID_SEEK_POSITION, &pos.to_be_bytes()),
                    ]),
                ),
            )
        };
        let head = make_seek(0);
        let position = head.len() + title.len() + el(ID_CLUSTER, &[]).len();
        let children = |head| {
            cat(&[
                head,
                title.clone(),
                el(ID_CLUSTER, &[]),
                tag_section.clone(),
            ])
        };
        let x = read(&file(&[children(make_seek(position as u32))]));
        assert_eq!(x.title, "Feature title");
        assert_eq!(x.tags[0].items[0].name, "NAME");
        // Without a usable SeekHead entry the search stops at the first
        // Cluster: Tags before it are found, Tags after it are not.
        for h in [make_seek(0), el(ID_SEEK_HEAD, &[]), vec![]] {
            let x = read(&file(&[cat(&[
                h.clone(),
                title.clone(),
                tag_section.clone(),
                el(ID_CLUSTER, &[]),
            ])]));
            assert_eq!(x.title, "Feature title");
            assert_eq!(x.tags[0].items[0].name, "NAME");
            let x = read(&file(&[children(h)]));
            assert_eq!(x.title, "Feature title");
            assert!(x.tags.is_empty());
        }
        let mut unknown = el(IDEBML, &el(0x4282, b"matroska"));
        unknown.extend(ID_SEGMENT.to_be_bytes());
        unknown.extend([1, 255, 255, 255, 255, 255, 255, 255]);
        unknown.extend(children(make_seek(position as u32)));
        assert_eq!(read(&unknown).tags[0].items[0].value, "value");
        for invalid in [
            &[][..],
            &b"not an ebml file at all"[..],
            &el(0x66, b"mp4-ish")[..],
        ] {
            let x = read(invalid);
            assert!(
                x.tags.is_empty()
                    && x.chapters.is_empty()
                    && x.attachments.is_empty()
                    && x.title.is_empty()
            );
        }
        let garbage = file(&[
            title.clone(),
            el(ID_TAGS, &[0, 0, 0, 0]),
            el(
                ID_CHAPTERS,
                &el(
                    ID_EDITION_ENTRY,
                    &el(ID_CHAPTER_ATOM, &u(ID_CHAPTER_UID, 1)),
                ),
            ),
        ]);
        let x = read(&garbage);
        assert_eq!(x.title, "Feature title");
        assert!(x.tags.is_empty());
        assert_eq!(x.chapters.len(), 1);
        let mut truncated = file(&[
            title,
            el(
                ID_CHAPTERS,
                &el(
                    ID_EDITION_ENTRY,
                    &el(ID_CHAPTER_ATOM, &u(ID_CHAPTER_UID, 1)),
                ),
            ),
        ]);
        truncated.truncate(truncated.len() - 2);
        let x = read(&truncated);
        assert_eq!(x.title, "Feature title");
        assert!(x.chapters.is_empty());
    }
    // A large remote file: the SeekHead lists the Cues but no Tags, Chapters
    // or Attachments. The search must not read a header inside the Clusters
    // (each is a seek); it finds Chapters before the first Cluster and Tags
    // after the Cues.
    #[test]
    fn missing_sections_search_skips_clusters() {
        let seek = |id: u32, pos: u32| {
            el(
                ID_SEEK_ENTRY,
                &cat(&[
                    u(ID_SEEK_ID, id as u64),
                    el(ID_SEEK_POSITION, &pos.to_be_bytes()),
                ]),
            )
        };
        let info = el(ID_INFO, &el(ID_TITLE, b"Feature title"));
        let chapters = el(
            ID_CHAPTERS,
            &el(
                ID_EDITION_ENTRY,
                &el(
                    ID_CHAPTER_ATOM,
                    &cat(&[
                        u(ID_CHAPTER_UID, 1),
                        el(ID_CHAPTER_DISPLAY, &el(ID_CHAP_STRING, b"Intro")),
                    ]),
                ),
            ),
        );
        let mut clusters = Vec::new();
        for _ in 0..2000 {
            clusters.extend(el(ID_CLUSTER, &[0; 64]));
        }
        let cues = el(ID_CUES, &[0; 32]);
        let tag_section = tags(&simple(b"LATE", b"after cues", &[]));
        let head_len = el(ID_SEEK_HEAD, &seek(ID_CUES, 0)).len();
        let cues_pos = head_len + info.len() + chapters.len() + clusters.len();
        for (listed, tags_found) in [(true, true), (false, false)] {
            let head = if listed {
                el(ID_SEEK_HEAD, &seek(ID_CUES, cues_pos as u32))
            } else {
                el(ID_SEEK_HEAD, &seek(ID_INFO, head_len as u32))
            };
            let data = file(&[cat(&[
                head,
                info.clone(),
                chapters.clone(),
                clusters.clone(),
                cues.clone(),
                tag_section.clone(),
            ])]);
            let first_cluster = data
                .windows(4)
                .position(|w| w == ID_CLUSTER.to_be_bytes())
                .unwrap();
            let cues_off = first_cluster + clusters.len();
            let mut reads = Vec::new();
            let x = read_extra(data.len() as i64, |off, dst| {
                reads.push((off as usize, dst.len()));
                dst.copy_from_slice(&data[off as usize..off as usize + dst.len()]);
                true
            });
            assert_eq!(x.title, "Feature title");
            assert_eq!(x.chapters.len(), 1);
            assert_eq!(x.chapters[0].title, "Intro");
            assert_eq!(x.tags.len(), usize::from(tags_found));
            if tags_found {
                assert_eq!(x.tags[0].items[0].value, "after cues");
            }
            for &(off, _) in &reads {
                assert!(
                    off <= first_cluster || off >= cues_off,
                    "read at {off} inside the Clusters [{first_cluster},{cues_off})"
                );
            }
            assert!(reads.len() < 32, "{} reads", reads.len());
        }
    }
    #[test]
    fn element_visit_cap() {
        let mut children = el(ID_INFO, &el(ID_TITLE, b"Feature title"));
        for _ in 0..100001 {
            children.extend(el(0xec, &[]));
        }
        children.extend(tags(&simple(b"LATE", b"x", &[])));
        let x = read(&file(&[children]));
        assert_eq!(x.title, "Feature title");
        assert!(x.tags.is_empty());
    }
    #[test]
    fn attachments_skip_payload_and_cap() {
        let payload = vec![0xab; 8 << 20];
        let attachment = el(
            ID_ATTACHED_FILE,
            &cat(&[
                el(ID_FILE_NAME, b"big.bin"),
                el(ID_FILE_MEDIA_TYPE, b"application/octet-stream"),
                el(ID_FILE_DATA, &payload),
            ]),
        );
        let data = file(&[el(ID_ATTACHMENTS, &attachment)]);
        let data_off = data.windows(16).position(|w| w == &payload[..16]).unwrap();
        let mut spans = Vec::new();
        let mut total = 0;
        let x = read_extra(data.len() as i64, |off, dst| {
            spans.push((off as usize, off as usize + dst.len()));
            total += dst.len();
            dst.copy_from_slice(&data[off as usize..off as usize + dst.len()]);
            true
        });
        assert_eq!(x.attachments.len(), 1);
        assert_eq!(x.attachments[0].size_bytes, payload.len() as i64);
        assert_eq!(x.attachments[0].offset, data_off as i64);
        assert!(total < 4096);
        assert!(spans
            .iter()
            .all(|&(a, b)| b <= data_off || a >= data_off + payload.len()));
        let tiny = el(ID_ATTACHED_FILE, &el(ID_FILE_DATA, &[]));
        let mut files = Vec::new();
        for _ in 0..1001 {
            files.extend(&tiny);
        }
        assert_eq!(
            read(&file(&[el(ID_ATTACHMENTS, &files)])).attachments.len(),
            1000
        );
    }
}
