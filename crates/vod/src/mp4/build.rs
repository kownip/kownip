//! Test helper: a small MP4 file from its sample tables.
fn atom(name: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = (payload.len() as u32 + 8).to_be_bytes();
    [&size, &name[..], payload].concat()
}
fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// One track: H.264 video, or AC-3 audio. The tables have the fields of their
/// boxes after the version and flags, and the count of their entries.
#[derive(Clone)]
pub(crate) struct Track {
    pub video: bool,
    pub timescale: u32,
    /// The mdhd duration.
    pub duration: u32,
    /// Count and duration.
    pub stts: Vec<[u32; 2]>,
    /// Count and offset.
    pub ctts: Vec<[u32; 2]>,
    /// First chunk and samples per chunk.
    pub stsc: Vec<[u32; 2]>,
    /// The size of every sample, and the count of samples.
    pub uniform: Option<(u32, u32)>,
    pub sizes: Vec<u32>,
    pub chunks: Vec<u64>,
    pub stss: Option<Vec<u32>>,
    /// Duration and media time.
    pub elst: Vec<(u64, i64)>,
}
impl Track {
    /// `count` samples of one byte and `dur` ticks, in one chunk at the start of
    /// the mdat.
    pub fn new(video: bool, timescale: u32, count: u32, dur: u32) -> Self {
        Track {
            video,
            timescale,
            duration: 1000,
            stts: vec![[count, dur]],
            ctts: vec![],
            stsc: vec![[1, count]],
            uniform: Some((1, count)),
            sizes: vec![],
            chunks: vec![MDAT as u64 + 8],
            stss: None,
            elst: vec![],
        }
    }
    fn atom(&self, id: u32) -> Vec<u8> {
        let table = |name: &[u8; 4], rows: Vec<Vec<u32>>| {
            let mut body = words(&[0, rows.len() as u32]);
            body.extend(words(&rows.concat()));
            atom(name, &body)
        };
        let pairs = |rows: &[[u32; 2]]| rows.iter().map(|r| r.to_vec()).collect();
        let mut entry = vec![0; if self.video { 78 } else { 28 }];
        let entry = if self.video {
            entry[7] = 1;
            entry.extend(atom(b"avcC", &[1, 0x42, 0, 0x1e, 0xff, 0xe0, 0]));
            atom(b"avc1", &entry)
        } else {
            entry[7] = 1;
            entry[24..26].copy_from_slice(&48000u16.to_be_bytes());
            atom(b"ac-3", &entry)
        };
        let mut stbl = atom(b"stsd", &[words(&[0, 1]), entry].concat());
        stbl.extend(table(b"stts", pairs(&self.stts)));
        if !self.ctts.is_empty() {
            stbl.extend(table(b"ctts", pairs(&self.ctts)));
        }
        let stsc = self.stsc.iter().map(|[c, n]| vec![*c, *n, 1]).collect();
        stbl.extend(table(b"stsc", stsc));
        stbl.extend(match self.uniform {
            Some((size, count)) => atom(b"stsz", &words(&[0, size, count])),
            None => {
                let head = words(&[0, 0, self.sizes.len() as u32]);
                atom(b"stsz", &[head, words(&self.sizes)].concat())
            }
        });
        let chunks = self.chunks.iter();
        let chunks = chunks.map(|c| vec![(c >> 32) as u32, *c as u32]);
        stbl.extend(table(b"co64", chunks.collect()));
        if let Some(stss) = &self.stss {
            stbl.extend(table(b"stss", stss.iter().map(|k| vec![*k]).collect()));
        }
        let mut hdlr = vec![0; 24];
        hdlr[8..12].copy_from_slice(if self.video { b"vide" } else { b"soun" });
        let mdhd = words(&[0, 0, 0, self.timescale, self.duration, 0]);
        let mdia = [
            atom(b"mdhd", &mdhd),
            atom(b"hdlr", &hdlr),
            atom(b"minf", &atom(b"stbl", &stbl)),
        ];
        let mut tkhd = vec![0; 84];
        tkhd[12..16].copy_from_slice(&id.to_be_bytes());
        let mut trak = atom(b"tkhd", &tkhd);
        if !self.elst.is_empty() {
            let mut elst = words(&[1 << 24, self.elst.len() as u32]);
            for (duration, time) in &self.elst {
                elst.extend(duration.to_be_bytes());
                elst.extend(time.to_be_bytes());
                elst.extend(words(&[1 << 16]));
            }
            trak.extend(atom(b"edts", &atom(b"elst", &elst)));
        }
        trak.extend(atom(b"mdia", &mdia.concat()));
        atom(b"trak", &trak)
    }
}

/// Where the mdat box starts: after the ftyp box.
const MDAT: usize = 16;

/// A file with `mdat` before the moov of `tracks`.
pub(crate) fn file(tracks: &[Track], mdat: &[u8]) -> Vec<u8> {
    let mut mvhd = vec![0; 100];
    mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
    let mut moov = atom(b"mvhd", &mvhd);
    for (i, t) in tracks.iter().enumerate() {
        moov.extend(t.atom(i as u32 + 1));
    }
    let ftyp = atom(b"ftyp", b"isom\0\0\0\0");
    assert_eq!(ftyp.len(), MDAT);
    [ftyp, atom(b"mdat", mdat), atom(b"moov", &moov)].concat()
}
