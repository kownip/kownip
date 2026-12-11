//! Writes the PGS (.sup) subtitle fixture for the media corpus.
//!
//! ffmpeg decodes PGS but cannot encode it, so the fixture is written here. It
//! is a fixed set of three captions: a white box with a black border at
//! (760, 900) on a 1920x1080 canvas, shown at 2.5-5.0 s, 9.0-11.0 s and
//! 13.0-14.5 s. Each caption is an epoch-start display set followed by a clear
//! display set, which is how a PGS stream ends a caption on screen. The output
//! is deterministic (no timestamps or random data), so its checksum is stable.
//!
//! ```bash
//! cargo run --example pgsgen -- out.sup
//! ```

const CLOCK_90K: f64 = 90000.0;

const CANVAS_W: u16 = 1920;
const CANVAS_H: u16 = 1080;
const BOX_X: u16 = 760;
const BOX_Y: u16 = 900;
const BOX_W: usize = 400;
const BOX_H: usize = 80;
const BORDER_PX: usize = 4;

// Palette indices. Entry 0 is fully transparent so the video shows through
// everywhere outside the box.
const COL_TRANSPARENT: u8 = 0;
const COL_WHITE: u8 = 1;
const COL_BLACK: u8 = 2;

const SEG_PCS: u8 = 0x16;
const SEG_WDS: u8 = 0x17;
const SEG_PDS: u8 = 0x14;
const SEG_ODS: u8 = 0x15;
const SEG_END: u8 = 0x80;

const PCS_NORMAL: u8 = 0x00;
const PCS_EPOCH_START: u8 = 0x80;

/// Shown intervals in seconds.
const CAPTIONS: [(f64, f64); 3] = [(2.5, 5.0), (9.0, 11.0), (13.0, 14.5)];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 1 {
        eprintln!("pgsgen: usage: pgsgen <out.sup>");
        std::process::exit(1);
    }
    if let Err(error) = std::fs::write(&args[0], build()) {
        eprintln!("pgsgen: write {}: {error}", args[0]);
        std::process::exit(1);
    }
}

/// The whole .sup stream: for every caption, the show display set and then the
/// clear display set.
fn build() -> Vec<u8> {
    let rle = encode_rle(&box_pixels(), BOX_W, BOX_H);
    let mut out = Vec::new();
    let mut num = 0u16;
    for (start, end) in CAPTIONS {
        append_show(&mut out, to_pts(start), num, &rle);
        num += 1;
        append_clear(&mut out, to_pts(end), num);
        num += 1;
    }
    out
}

fn to_pts(sec: f64) -> u32 {
    (sec * CLOCK_90K).round() as u32
}

/// Palette indices of the box, row-major. The border is black and the interior
/// white; every pixel is opaque.
fn box_pixels() -> Vec<u8> {
    let mut pix = vec![0u8; BOX_W * BOX_H];
    for y in 0..BOX_H {
        for x in 0..BOX_W {
            let border = !(BORDER_PX..BOX_W - BORDER_PX).contains(&x)
                || !(BORDER_PX..BOX_H - BORDER_PX).contains(&y);
            pix[y * BOX_W + x] = if border { COL_BLACK } else { COL_WHITE };
        }
    }
    pix
}

/// An epoch-start display set that shows the box.
fn append_show(out: &mut Vec<u8>, pts: u32, num: u16, rle: &[u8]) {
    append_segment(out, pts, SEG_PCS, &pcs(num, PCS_EPOCH_START, true));
    append_segment(out, pts, SEG_WDS, &wds());
    append_segment(out, pts, SEG_PDS, &pds());
    append_segment(out, pts, SEG_ODS, &ods(rle));
    append_segment(out, pts, SEG_END, &[]);
}

/// A display set with no objects, which removes the box.
fn append_clear(out: &mut Vec<u8>, pts: u32, num: u16) {
    append_segment(out, pts, SEG_PCS, &pcs(num, PCS_NORMAL, false));
    append_segment(out, pts, SEG_WDS, &wds());
    append_segment(out, pts, SEG_END, &[]);
}

/// One PGS segment header ("PG", PTS, DTS, type, size) followed by its payload.
/// DTS is zero: decoders ignore it for PGS.
fn append_segment(out: &mut Vec<u8>, pts: u32, typ: u8, payload: &[u8]) {
    out.extend_from_slice(b"PG");
    out.extend_from_slice(&pts.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.push(typ);
    out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    out.extend_from_slice(payload);
}

/// The presentation composition segment. A display set with an object carries
/// one composition object at the box position, shown from palette 0.
fn pcs(num: u16, state: u8, with_object: bool) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&CANVAS_W.to_be_bytes());
    b.extend_from_slice(&CANVAS_H.to_be_bytes());
    b.push(0x10); // frame rate code (23.976); decoders ignore it
    b.extend_from_slice(&num.to_be_bytes());
    b.extend_from_slice(&[state, 0x00, 0x00]); // palette update flag, palette id
    if !with_object {
        b.push(0x00);
        return b;
    }
    b.push(0x01);
    b.extend_from_slice(&0u16.to_be_bytes()); // object id
    b.push(0x00); // window id
    b.push(0x00); // not cropped, not forced
    b.extend_from_slice(&BOX_X.to_be_bytes());
    b.extend_from_slice(&BOX_Y.to_be_bytes());
    b
}

/// The window definition segment: one window that covers the box.
fn wds() -> Vec<u8> {
    let mut b = vec![0x01, 0x00];
    b.extend_from_slice(&BOX_X.to_be_bytes());
    b.extend_from_slice(&BOX_Y.to_be_bytes());
    b.extend_from_slice(&(BOX_W as u16).to_be_bytes());
    b.extend_from_slice(&(BOX_H as u16).to_be_bytes());
    b
}

/// The palette definition segment. Luma uses limited range (white 235, black
/// 16); chroma is neutral (128). Alpha 0 makes entry 0 transparent.
fn pds() -> Vec<u8> {
    vec![
        0x00,
        0x00, // palette id, palette version
        COL_TRANSPARENT,
        16,
        128,
        128,
        0,
        COL_WHITE,
        235,
        128,
        128,
        255,
        COL_BLACK,
        16,
        128,
        128,
        255,
    ]
}

/// The object definition segment: the whole box as one first-and-last fragment.
/// The data length counts the width and height fields too.
fn ods(rle: &[u8]) -> Vec<u8> {
    let n = rle.len() + 4;
    let mut b = vec![
        0x00,
        0x00,
        0x00,
        0xC0,
        (n >> 16) as u8,
        (n >> 8) as u8,
        n as u8,
    ];
    b.extend_from_slice(&(BOX_W as u16).to_be_bytes());
    b.extend_from_slice(&(BOX_H as u16).to_be_bytes());
    b.extend_from_slice(rle);
    b
}

/// Run-length encodes the palette indices row by row, using the PGS object
/// encoding: single non-zero pixels, colour runs, and zero (transparent) runs,
/// each closed by an end-of-line marker.
fn encode_rle(pix: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for y in 0..h {
        let row = &pix[y * w..(y + 1) * w];
        let mut x = 0;
        while x < row.len() {
            let c = row[x];
            let mut n = 1;
            while x + n < row.len() && row[x + n] == c && n < 16383 {
                n += 1;
            }
            append_run(&mut out, c, n);
            x += n;
        }
        out.extend_from_slice(&[0x00, 0x00]);
    }
    out
}

/// n pixels of colour c. Lengths are 1 to 16383.
fn append_run(out: &mut Vec<u8>, c: u8, n: usize) {
    if c == COL_TRANSPARENT {
        if n <= 63 {
            out.extend_from_slice(&[0x00, n as u8]);
        } else {
            out.extend_from_slice(&[0x00, 0x40 | (n >> 8) as u8, n as u8]);
        }
        return;
    }
    match n {
        1 => out.push(c),
        2 => out.extend_from_slice(&[c, c]),
        3..=63 => out.extend_from_slice(&[0x00, 0x80 | n as u8, c]),
        _ => out.extend_from_slice(&[0x00, 0xC0 | (n >> 8) as u8, n as u8, c]),
    }
}
