//! Picks the frame that makes the best poster out of a file's candidates.
//!
//! Pure: the same candidates give the same answer, so a poster does not
//! change when a file is scanned again. Every candidate is a small RGB frame
//! with square pixels ([`super::sample`] scales it so).
//!
//! 1. Black bars (letterbox or pillarbox) are found once for the file, from
//!    the rows and columns that stay dark in almost every candidate, and all
//!    measures use only the picture inside them.
//! 2. A frame is rejected when it is black or blown out, flat, mostly black
//!    with little colour (a title or credits card), or much blurrier than the
//!    file's other frames ([`Reject`]).
//! 3. The others are ranked against each other, not against fixed values:
//!    a dark film still gets its best dark frame. The score is a weighted sum
//!    of each frame's rank in sharpness, exposure (brightness entropy) and
//!    colourfulness.
//! 4. The winner gets a 2:3 crop centred on its detail. When too little of
//!    the detail fits in the crop, the poster shows the whole frame on a
//!    blurred copy of itself instead ([`Fit::Fill`]).

/// Brightness below which a pixel counts as dark.
const DARK: f32 = 24.0;
/// A row or column is a black bar when it is darker than this in at least
/// [`BAR_SHARE`] of the candidates.
const BAR_LUMA: f32 = 20.0;
const BAR_SHARE: f32 = 0.9;
/// No bar takes more than this share of the frame's side.
const BAR_MAX: f32 = 0.35;

/// Mean brightness below which a frame is black, and above which it is
/// blown out (a flash or a white card).
const BLACK_MEAN: f32 = 22.0;
const BLOWN_MEAN: f32 = 230.0;
/// Brightness spread (standard deviation) below which a frame is flat.
const FLAT_STD: f32 = 14.0;
/// A card (white or grey text on black): more than [`CARD_DARK`] dark
/// pixels, colourfulness below [`CARD_COLOUR`], and almost nothing between
/// dark and [`TEXT_LUMA`] ([`CARD_MID`]). The last rule keeps a dark,
/// muted film scene, which is mostly low mid-tones, from passing as a card.
const CARD_DARK: f32 = 0.6;
const CARD_COLOUR: f32 = 12.0;
const CARD_MID: f32 = 0.08;
const TEXT_LUMA: f32 = 200.0;
/// A frame whose sharpness is below this share of the median sharpness of
/// the file's other usable frames is blurry.
const BLUR_SHARE: f32 = 0.35;

/// The weights of the ranks in the score.
const W_SHARP: f32 = 0.45;
const W_EXPOSURE: f32 = 0.30;
const W_COLOUR: f32 = 0.25;

/// A crop keeps less than this share of the frame's detail: fill instead.
const MIN_COVERAGE: f32 = 0.45;
/// A crop that keeps at least this share of the frame's long side is always
/// used.
const KEEP_ALWAYS: f32 = 0.75;

/// The poster's width over its height.
pub const POSTER_ASPECT: f32 = 2.0 / 3.0;

/// One candidate frame: `rgb` holds `width * height` RGB24 pixels.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub at_ms: i64,
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
}

/// A rectangle in candidate pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

/// Why a frame cannot be the poster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reject {
    Black,
    Blown,
    Flat,
    Card,
    Blurry,
}

impl Reject {
    pub fn label(self) -> &'static str {
        match self {
            Reject::Black => "black",
            Reject::Blown => "blown out",
            Reject::Flat => "flat",
            Reject::Card => "text card",
            Reject::Blurry => "blurry",
        }
    }
}

/// What was measured on one candidate, inside the picture area.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Measures {
    /// Mean brightness, 0 to 255.
    pub mean: f32,
    /// Brightness standard deviation.
    pub std: f32,
    /// Share of dark pixels.
    pub dark: f32,
    /// Share of pixels between dark and [`TEXT_LUMA`].
    pub mid: f32,
    /// Entropy of the 32-bin brightness histogram, 0 to 5 bits.
    pub entropy: f32,
    /// Variance of the brightness Laplacian.
    pub sharpness: f32,
    /// Hasler and Süsstrunk's colourfulness.
    pub colour: f32,
}

/// One candidate's result.
#[derive(Clone, Debug, PartialEq)]
pub struct Scored {
    pub at_ms: i64,
    pub measures: Measures,
    pub reject: Option<Reject>,
    /// The score, 0 to 1, of a frame that was not rejected.
    pub score: Option<f32>,
}

/// How the poster is made from the winning frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fit {
    /// Cut this 2:3 rectangle out of the frame.
    Crop(Rect),
    /// Show the whole picture area on a blurred copy of the frame.
    Fill,
}

/// The pick for one file.
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    /// The picture area inside any black bars.
    pub area: Rect,
    /// One entry per candidate, in the order given.
    pub scored: Vec<Scored>,
    /// The index of the winning candidate, if any frame is usable.
    pub winner: Option<usize>,
    /// The poster fit of the winner.
    pub fit: Option<Fit>,
    /// The winner's best 2:3 window, also when the fit is a fill.
    pub crop: Option<Rect>,
    /// Share of the winner's detail inside its crop, 0 to 1.
    pub coverage: f32,
    /// True when every frame was rejected and the winner is the sharpest
    /// frame that is not black or blown out.
    pub fallback: bool,
}

/// Picks the poster frame out of `cands`. Every candidate must have the
/// same size.
pub fn pick(cands: &[Candidate]) -> Pick {
    let (Some(first), true) = (
        cands.first(),
        cands
            .iter()
            .all(|c| c.width > 2 && c.height > 2 && c.rgb.len() == c.width * c.height * 3),
    ) else {
        return Pick {
            area: Rect::default(),
            scored: Vec::new(),
            winner: None,
            fit: None,
            crop: None,
            coverage: 0.0,
            fallback: false,
        };
    };
    let lumas: Vec<Vec<f32>> = cands.iter().map(luma).collect();
    let area = picture_area(&lumas, first.width, first.height);
    let mut scored: Vec<Scored> = cands
        .iter()
        .zip(&lumas)
        .map(|(c, y)| {
            let measures = measure(c, y, area);
            Scored {
                at_ms: c.at_ms,
                reject: reject_alone(&measures),
                measures,
                score: None,
            }
        })
        .collect();

    // Blur is relative: compare with the file's other frames that passed.
    let mut sharp: Vec<f32> = scored
        .iter()
        .filter(|s| s.reject.is_none())
        .map(|s| s.measures.sharpness)
        .collect();
    if let Some(median) = median(&mut sharp) {
        for s in &mut scored {
            if s.reject.is_none() && s.measures.sharpness < BLUR_SHARE * median {
                s.reject = Some(Reject::Blurry);
            }
        }
    }

    let usable: Vec<usize> = (0..scored.len())
        .filter(|&i| scored[i].reject.is_none())
        .collect();
    let rank_of = |key: fn(&Measures) -> f32| ranks(&usable, &scored, key);
    let (r_sharp, r_exp, r_col) = (
        rank_of(|m| m.sharpness),
        rank_of(|m| m.entropy),
        rank_of(|m| m.colour),
    );
    for (k, &i) in usable.iter().enumerate() {
        scored[i].score = Some(W_SHARP * r_sharp[k] + W_EXPOSURE * r_exp[k] + W_COLOUR * r_col[k]);
    }

    // The highest score wins; on a tie the earlier frame.
    let mut winner = usable.iter().copied().reduce(|best, i| {
        if scored[i].score > scored[best].score {
            i
        } else {
            best
        }
    });
    let mut fallback = false;
    if winner.is_none() {
        winner = (0..scored.len())
            .filter(|&i| !matches!(scored[i].reject, Some(Reject::Black | Reject::Blown)))
            .reduce(|best, i| {
                if scored[i].measures.sharpness > scored[best].measures.sharpness {
                    i
                } else {
                    best
                }
            });
        fallback = winner.is_some();
    }
    let (fit, crop, coverage) = match winner {
        Some(i) => {
            let (fit, crop, coverage) = fit(&lumas[i], first.width, area);
            (Some(fit), Some(crop), coverage)
        }
        None => (None, None, 0.0),
    };
    Pick {
        area,
        scored,
        winner,
        fit,
        crop,
        coverage,
        fallback,
    }
}

/// The candidate times for a file of `duration_ms`: `n` frames spread evenly
/// between 8% and 80% of the runtime, outside the spans in `skip` (detected
/// intros and credits, as `(start_ms, end_ms)`). A time inside a span moves
/// to the span's end, and is dropped when that is past the window.
pub fn candidate_times(duration_ms: i64, n: usize, skip: &[(i64, i64)]) -> Vec<i64> {
    if duration_ms <= 0 || n == 0 {
        return Vec::new();
    }
    let (from, to) = (duration_ms * 8 / 100, duration_ms * 80 / 100);
    let span = (to - from) as f64;
    let mut out: Vec<i64> = (0..n)
        .filter_map(|k| {
            let mut t = from + (span * (k as f64 + 0.5) / n as f64) as i64;
            while let Some(&(_, end)) = skip.iter().find(|(s, e)| *s <= t && t < *e) {
                t = end;
            }
            (t < to).then_some(t)
        })
        .collect();
    out.dedup();
    out
}

/// Brightness (BT.601) of every pixel.
fn luma(c: &Candidate) -> Vec<f32> {
    c.rgb
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| 0.299 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.114 * f32::from(p[2]))
        .collect()
}

/// The area inside the rows and columns that are dark in almost every frame.
fn picture_area(lumas: &[Vec<f32>], w: usize, h: usize) -> Rect {
    let dark_share = |mean_of: &dyn Fn(&[f32]) -> f32| -> f32 {
        let n = lumas.iter().filter(|y| mean_of(y) < BAR_LUMA).count();
        n as f32 / lumas.len().max(1) as f32
    };
    let row_bar = |r: usize| {
        dark_share(&|y: &[f32]| y[r * w..(r + 1) * w].iter().sum::<f32>() / w as f32) >= BAR_SHARE
    };
    let col_bar = |c: usize| {
        dark_share(&|y: &[f32]| (0..h).map(|r| y[r * w + c]).sum::<f32>() / h as f32) >= BAR_SHARE
    };
    let (max_r, max_c) = ((h as f32 * BAR_MAX) as usize, (w as f32 * BAR_MAX) as usize);
    let top = (0..max_r).take_while(|&r| row_bar(r)).count();
    let bottom = (0..max_r).take_while(|&r| row_bar(h - 1 - r)).count();
    let left = (0..max_c).take_while(|&c| col_bar(c)).count();
    let right = (0..max_c).take_while(|&c| col_bar(w - 1 - c)).count();
    Rect {
        x: left,
        y: top,
        w: w - left - right,
        h: h - top - bottom,
    }
}

/// The measures of one frame inside `area`.
fn measure(c: &Candidate, y: &[f32], area: Rect) -> Measures {
    let w = c.width;
    let px = || {
        (area.y..area.y + area.h)
            .flat_map(move |r| (area.x..area.x + area.w).map(move |x| r * w + x))
    };
    let n = (area.w * area.h).max(1) as f32;
    let mean = px().map(|i| y[i]).sum::<f32>() / n;
    let std = (px().map(|i| (y[i] - mean).powi(2)).sum::<f32>() / n).sqrt();
    let dark = px().filter(|&i| y[i] < DARK).count() as f32 / n;
    let mid = px().filter(|&i| (DARK..TEXT_LUMA).contains(&y[i])).count() as f32 / n;

    let mut hist = [0u32; 32];
    for i in px() {
        hist[(y[i] as usize / 8).min(31)] += 1;
    }
    let entropy = hist
        .iter()
        .filter(|&&k| k > 0)
        .map(|&k| {
            let p = k as f32 / n;
            -p * p.log2()
        })
        .sum();

    let lap = laplacian(y, w, area);
    let lm = lap.iter().sum::<f32>() / lap.len().max(1) as f32;
    let sharpness = lap.iter().map(|v| (v - lm).powi(2)).sum::<f32>() / lap.len().max(1) as f32;

    // Hasler and Süsstrunk (2003): spread and mean of two opponent channels.
    let (mut rg, mut yb) = (
        Vec::with_capacity(n as usize),
        Vec::with_capacity(n as usize),
    );
    for i in px() {
        let (r, g, b) = (
            f32::from(c.rgb[3 * i]),
            f32::from(c.rgb[3 * i + 1]),
            f32::from(c.rgb[3 * i + 2]),
        );
        rg.push(r - g);
        yb.push(0.5 * (r + g) - b);
    }
    let (rg_m, rg_s) = mean_std(&rg);
    let (yb_m, yb_s) = mean_std(&yb);
    let colour = (rg_s.powi(2) + yb_s.powi(2)).sqrt() + 0.3 * (rg_m.powi(2) + yb_m.powi(2)).sqrt();

    Measures {
        mean,
        std,
        dark,
        mid,
        entropy,
        sharpness,
        colour,
    }
}

/// The 4-neighbour Laplacian of the brightness at every inner pixel of
/// `area`, row by row.
fn laplacian(y: &[f32], w: usize, area: Rect) -> Vec<f32> {
    let mut out = Vec::with_capacity(area.w * area.h);
    for r in area.y + 1..(area.y + area.h).saturating_sub(1) {
        for x in area.x + 1..(area.x + area.w).saturating_sub(1) {
            let i = r * w + x;
            out.push(y[i - w] + y[i + w] + y[i - 1] + y[i + 1] - 4.0 * y[i]);
        }
    }
    out
}

fn mean_std(v: &[f32]) -> (f32, f32) {
    let n = v.len().max(1) as f32;
    let m = v.iter().sum::<f32>() / n;
    (
        m,
        (v.iter().map(|x| (x - m).powi(2)).sum::<f32>() / n).sqrt(),
    )
}

fn median(v: &mut [f32]) -> Option<f32> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f32::total_cmp);
    Some(v[v.len() / 2])
}

/// The reasons that need no other frame.
fn reject_alone(m: &Measures) -> Option<Reject> {
    if m.mean < BLACK_MEAN {
        Some(Reject::Black)
    } else if m.mean > BLOWN_MEAN {
        Some(Reject::Blown)
    } else if m.std < FLAT_STD {
        Some(Reject::Flat)
    } else if m.dark > CARD_DARK && m.colour < CARD_COLOUR && m.mid < CARD_MID {
        Some(Reject::Card)
    } else {
        None
    }
}

/// The rank, 0 to 1, of each of `usable` by `key` (1 is the best). Equal
/// values share the lower rank.
fn ranks(usable: &[usize], scored: &[Scored], key: fn(&Measures) -> f32) -> Vec<f32> {
    let vals: Vec<f32> = usable.iter().map(|&i| key(&scored[i].measures)).collect();
    if vals.len() < 2 {
        return vec![1.0; vals.len()];
    }
    let below = |v: f32| vals.iter().filter(|&&o| o < v).count();
    vals.iter()
        .map(|&v| below(v) as f32 / (vals.len() - 1) as f32)
        .collect()
}

/// The fit for the frame with brightness `y`, its 2:3 window with the most
/// detail, and the share of the detail that window holds. Detail is the
/// absolute Laplacian.
fn fit(y: &[f32], w: usize, area: Rect) -> (Fit, Rect, f32) {
    let aspect = area.w as f32 / area.h.max(1) as f32;
    // A frame narrower than a poster is cut along its height instead.
    let wide = aspect > POSTER_ASPECT;
    let (len, keep) = if wide {
        (
            area.w,
            ((area.h as f32 * POSTER_ASPECT).round() as usize).clamp(1, area.w),
        )
    } else {
        (
            area.h,
            ((area.w as f32 / POSTER_ASPECT).round() as usize).clamp(1, area.h),
        )
    };
    // Detail per column (wide) or per row (narrow).
    let mut line = vec![0f32; len];
    for r in area.y + 1..(area.y + area.h).saturating_sub(1) {
        for x in area.x + 1..(area.x + area.w).saturating_sub(1) {
            let i = r * w + x;
            let d = (y[i - w] + y[i + w] + y[i - 1] + y[i + 1] - 4.0 * y[i]).abs();
            line[if wide { x - area.x } else { r - area.y }] += d;
        }
    }
    let total: f32 = line.iter().sum();
    // The window of `keep` lines with the most detail; on a tie the one
    // nearest the centre.
    let mut sum: f32 = line[..keep].iter().sum();
    let centre = (len - keep) / 2;
    let (mut best, mut best_sum) = (0usize, sum);
    for start in 1..=len - keep {
        sum += line[start + keep - 1] - line[start - 1];
        let nearer = start.abs_diff(centre) < best.abs_diff(centre);
        if sum > best_sum + 1e-3 || ((sum - best_sum).abs() <= 1e-3 && nearer) {
            (best, best_sum) = (start, sum);
        }
    }
    let coverage = if total > 0.0 { best_sum / total } else { 1.0 };
    let rect = if wide {
        Rect {
            x: area.x + best,
            y: area.y,
            w: keep,
            h: area.h,
        }
    } else {
        Rect {
            x: area.x,
            y: area.y + best,
            w: area.w,
            h: keep,
        }
    };
    // A frame close to a poster's shape loses little to the crop.
    let fits = keep as f32 / len as f32 >= KEEP_ALWAYS || coverage >= MIN_COVERAGE;
    (
        if fits { Fit::Crop(rect) } else { Fit::Fill },
        rect,
        coverage,
    )
}
