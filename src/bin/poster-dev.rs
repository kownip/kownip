//! Dev tool for posters taken from the video (`moss_metadata::frameposter`):
//! runs the sampler and the picker on video files and writes an HTML contact
//! sheet per run, with every candidate, its measures, why it was rejected or
//! its score, and the poster the winner gives. Used to tune the picker on real
//! media. Not part of the product.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use moss_metadata::frameposter::{self, sample::Plan, Fit, Pick};
use moss_metadata::segments::detect::extract::Decode;
use tokio_util::sync::CancellationToken;

const USAGE: &str = "usage:
  poster-dev --out DIR PATH... [--candidates N] [--jobs N] [--limit N]
             [--ffmpeg PATH] [--ffprobe PATH] [--hwaccel NAME [--hwaccel-device DEV]]

PATH is a video file or a folder (searched for video files). Writes
DIR/index.html and the candidate frames under DIR.";

struct Args {
    out: PathBuf,
    paths: Vec<PathBuf>,
    candidates: usize,
    jobs: usize,
    limit: Option<usize>,
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
    decode: Decode,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let (mut out, mut paths) = (None, Vec::new());
    let (mut candidates, mut jobs, mut limit) = (40, 2, None);
    let (mut ffmpeg, mut ffprobe) = (PathBuf::from("ffmpeg"), PathBuf::from("ffprobe"));
    let mut decode = Decode::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if !a.starts_with("--") {
            paths.push(PathBuf::from(a));
            continue;
        }
        let v = it.next().ok_or_else(|| format!("{a} needs a value"))?;
        let num = || {
            v.parse::<usize>()
                .map_err(|_| format!("{a}: not a number: {v}"))
        };
        match a.as_str() {
            "--out" => out = Some(PathBuf::from(v)),
            "--candidates" => candidates = num()?.max(1),
            "--jobs" => jobs = num()?.max(1),
            "--limit" => limit = Some(num()?),
            "--ffmpeg" => ffmpeg = v.into(),
            "--ffprobe" => ffprobe = v.into(),
            "--hwaccel" => decode.hwaccel = Some(v.clone()),
            "--hwaccel-device" => decode.device = Some(v.clone()),
            _ => return Err(format!("unknown flag {a}\n\n{USAGE}")),
        }
    }
    let out = out.ok_or(USAGE)?;
    if paths.is_empty() {
        return Err(USAGE.into());
    }
    Ok(Args {
        out,
        paths,
        candidates,
        jobs,
        limit,
        ffmpeg,
        ffprobe,
        decode,
    })
}

/// Every video file at or under `paths`, sorted.
fn video_files(paths: &[PathBuf]) -> Vec<PathBuf> {
    fn walk(p: &Path, out: &mut Vec<PathBuf>) {
        if p.is_dir() {
            let Ok(rd) = std::fs::read_dir(p) else {
                return;
            };
            for e in rd.flatten() {
                walk(&e.path(), out);
            }
        } else if moss_catalog::parse::is_video_file(&p.to_string_lossy()) {
            out.push(p.to_path_buf());
        }
    }
    let mut out = Vec::new();
    for p in paths {
        walk(p, &mut out);
    }
    out.sort();
    out.dedup();
    out
}

/// The duration of the file.
fn probe(ffprobe: &Path, path: &Path) -> Result<i64, String> {
    let out = std::process::Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .map_err(|e| format!("ffprobe: {e}"))?;
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<f64>()
        .map(|s| (s * 1000.0).round() as i64)
        .map_err(|_| "no duration".to_string())
}

struct Report {
    path: PathBuf,
    /// The folder under `--out` that holds this file's frames.
    dir: String,
    duration_ms: i64,
    /// The candidate frames' size.
    size: (usize, usize),
    pick: Option<Pick>,
    /// Whether `<dir>/poster.jpg` was written.
    rendered: bool,
    /// For each scored candidate, the index of its frame file.
    frame_of: Vec<usize>,
    secs: f64,
    error: Option<String>,
}

async fn one(a: Arc<Args>, k: usize, path: PathBuf) -> Report {
    let dir = format!("f{k:03}");
    let started = Instant::now();
    let mut r = Report {
        path: path.clone(),
        dir: dir.clone(),
        duration_ms: 0,
        size: (0, 0),
        pick: None,
        rendered: false,
        frame_of: Vec::new(),
        secs: 0.0,
        error: None,
    };
    let duration_ms = match probe(&a.ffprobe, &path) {
        Ok(d) => d,
        Err(e) => {
            r.error = Some(e);
            return r;
        }
    };
    r.duration_ms = duration_ms;
    let view = a.out.join(&dir);
    if let Err(e) = std::fs::create_dir_all(&view) {
        r.error = Some(e.to_string());
        return r;
    }
    let times = frameposter::candidate_times(duration_ms, a.candidates, &[]);
    let got = frameposter::sample(
        &a.ffmpeg,
        &path,
        &times,
        &a.decode,
        Some(&view),
        &CancellationToken::new(),
    )
    .await;
    let cands = match got {
        Ok(c) => c,
        Err(e) => {
            r.error = Some(e.to_string());
            return r;
        }
    };
    r.frame_of = cands
        .iter()
        .map(|c| times.iter().position(|t| *t == c.at_ms).unwrap_or(0))
        .collect();
    r.size = cands.first().map_or((0, 0), |c| (c.width, c.height));
    let p = frameposter::pick(&cands);
    if let (Some(win), Some(fit)) = (p.winner, p.fit) {
        let (poster, backdrop) = (view.join("poster.jpg"), view.join("backdrop.jpg"));
        let plan = Plan {
            at_ms: cands[win].at_ms,
            width: r.size.0,
            height: r.size.1,
            area: p.area,
            fit,
            poster: &poster,
            backdrop: &backdrop,
        };
        match frameposter::render(
            &a.ffmpeg,
            &path,
            &plan,
            &a.decode,
            &CancellationToken::new(),
        )
        .await
        {
            Ok(()) => r.rendered = true,
            Err(e) => r.error = Some(format!("render: {e}")),
        }
    }
    r.pick = Some(p);
    r.secs = started.elapsed().as_secs_f64();
    r
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn clock(ms: i64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

fn pct(v: usize, of: usize) -> f64 {
    v as f64 * 100.0 / of.max(1) as f64
}

/// The poster preview of the winner: the crop as a background window, or
/// the whole picture area over a blurred copy.
fn poster_html(src: &str, p: &Pick, fit: Option<Fit>, w: usize, h: usize) -> String {
    let a = p.area;
    match fit {
        Some(Fit::Crop(r)) => {
            let size = format!("{:.3}% {:.3}%", pct(w, r.w), pct(h, r.h));
            let pos = |off: usize, len: usize, full: usize| {
                if full == len {
                    0.0
                } else {
                    pct(off, full - len)
                }
            };
            format!(
                "<div class=poster style=\"background-image:url('{src}');background-size:{size};\
                 background-position:{:.3}% {:.3}%\"></div>",
                pos(r.x, r.w, w),
                pos(r.y, r.h, h)
            )
        }
        Some(Fit::Fill) => format!(
            "<div class=\"poster fill\"><div class=blur style=\"background-image:url('{src}')\"></div>\
             <div class=inner style=\"background-image:url('{src}');background-size:{:.3}% auto;\
             aspect-ratio:{}/{};background-position:{:.3}% {:.3}%\"></div></div>",
            pct(w, a.w),
            a.w,
            a.h,
            if w == a.w { 0.0 } else { pct(a.x, w - a.w) },
            if h == a.h { 0.0 } else { pct(a.y, h - a.h) },
        ),
        None => "<div class=\"poster none\">no frame</div>".into(),
    }
}

fn box_html(class: &str, r: frameposter::Rect, w: usize, h: usize) -> String {
    format!(
        "<div class={class} style=\"left:{:.2}%;top:{:.2}%;width:{:.2}%;height:{:.2}%\"></div>",
        pct(r.x, w),
        pct(r.y, h),
        pct(r.w, w),
        pct(r.h, h)
    )
}

fn html(reports: &[Report]) -> String {
    let mut s = String::from(
        "<!doctype html><meta charset=utf-8><meta name=viewport content=\"width=device-width,initial-scale=1\">\
<title>Frame posters</title><style>
:root{color-scheme:dark}body{margin:0;padding:16px 24px;background:#111;color:#ddd;font:13px/1.4 system-ui,sans-serif}
h1{font-size:20px}section{border-top:1px solid #333;padding:18px 0}h2{font-size:15px;margin:0 0 4px;word-break:break-all}
.meta{color:#888;margin-bottom:10px}.top{display:flex;gap:16px;align-items:flex-start;flex-wrap:wrap;margin-bottom:12px}
.poster{width:180px;aspect-ratio:2/3;border-radius:8px;background:#222 no-repeat;position:relative;overflow:hidden;flex:none}
.fill .blur{position:absolute;inset:-20px;background-size:cover;background-position:center;filter:blur(18px) brightness(.6)}
.fill .inner{position:absolute;left:0;right:0;top:50%;transform:translateY(-50%);background-repeat:no-repeat}
.poster{object-fit:cover}.none{display:grid;place-items:center;color:#777}
.frame{position:relative;width:min(560px,100%)}.frame img{width:100%;display:block;border-radius:6px}
.area,.crop{position:absolute;box-sizing:border-box}.area{border:1px dashed #6af}.crop{border:2px solid #fc3;box-shadow:0 0 0 9999px rgba(0,0,0,.45)}
.why{color:#aaa;max-width:340px}.why b{color:#eee}
.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(150px,1fr));gap:8px}
.c{background:#1b1b1b;border-radius:6px;overflow:hidden;border:2px solid transparent}.c img{width:100%;display:block}
.c.win{border-color:#fc3}.c.rej img{opacity:.35}.c div{padding:3px 6px;font-size:11px;display:flex;justify-content:space-between}
.rej .tag{color:#f77}.alt{opacity:.6;text-align:center;color:#999;font-size:11px}.alt .poster{width:120px}
.crop.unused{border-style:dashed;box-shadow:none}.tag{color:#8d8}.err{color:#f77}
</style><h1>Frame posters</h1>",
    );
    let _ = write!(
        s,
        "<p class=meta>{} files. Yellow: the poster crop. Dashed blue: the picture area inside black bars. \
         Hover a frame for its measures.</p>",
        reports.len()
    );
    for r in reports {
        let _ = write!(s, "<section><h2>{}</h2>", esc(&r.path.to_string_lossy()));
        let _ = write!(
            s,
            "<div class=meta>{} · done in {:.1} s</div>",
            clock(r.duration_ms),
            r.secs
        );
        if let Some(e) = &r.error {
            let _ = write!(s, "<p class=err>{}</p></section>", esc(e));
            continue;
        }
        let Some(p) = &r.pick else { continue };
        let (w, h) = r.size;
        s.push_str("<div class=top>");
        match p.winner {
            Some(win) => {
                let src = format!("{}/{}.jpg", r.dir, r.frame_of[win]);
                if r.rendered {
                    let _ = write!(s, "<img class=poster src=\"{}/poster.jpg\">", r.dir);
                } else {
                    s.push_str(&poster_html(&src, p, p.fit, w, h));
                }
                // A fill also shows the crop it turned down, to compare.
                if let (Some(Fit::Fill), Some(c)) = (p.fit, p.crop) {
                    s.push_str("<div class=alt>");
                    s.push_str(&poster_html(&src, p, Some(Fit::Crop(c)), w, h));
                    s.push_str("<span>crop not used</span></div>");
                }
                let _ = write!(s, "<div class=frame><img src=\"{src}\">");
                s.push_str(&box_html("area", p.area, w, h));
                if let Some(c) = p.crop {
                    let class = if matches!(p.fit, Some(Fit::Crop(_))) {
                        "crop"
                    } else {
                        "crop unused"
                    };
                    s.push_str(&box_html(class, c, w, h));
                }
                let sc = &p.scored[win];
                let _ = write!(
                    s,
                    "</div><div class=why><b>Winner at {}</b>{}<br>fit: {}, detail in crop {:.0}%<br>{}</div>",
                    clock(sc.at_ms),
                    if p.fallback {
                        " (fallback: every frame was rejected)"
                    } else {
                        ""
                    },
                    match p.fit {
                        Some(Fit::Crop(_)) => "crop",
                        Some(Fit::Fill) => "blurred fill",
                        None => "none",
                    },
                    p.coverage * 100.0,
                    measures(sc)
                );
            }
            None => s.push_str(&poster_html("", p, None, w, h)),
        }
        s.push_str("</div><div class=grid>");
        for (i, sc) in p.scored.iter().enumerate() {
            let class = match (Some(i) == p.winner, sc.reject.is_some()) {
                (true, _) => "c win",
                (false, true) => "c rej",
                _ => "c",
            };
            let tag = match (sc.reject, sc.score) {
                (Some(rj), _) => rj.label().to_string(),
                (None, Some(v)) => format!("{v:.2}"),
                _ => String::new(),
            };
            let _ = write!(
                s,
                "<div class=\"{class}\" title=\"{}\"><img loading=lazy src=\"{}/{}.jpg\"><div><span>{}</span><span class=tag>{tag}</span></div></div>",
                esc(&measures(sc)),
                r.dir,
                r.frame_of[i],
                clock(sc.at_ms)
            );
        }
        s.push_str("</div></section>");
    }
    s
}

fn measures(sc: &frameposter::Scored) -> String {
    let m = &sc.measures;
    format!(
        "mean {:.0} · std {:.0} · dark {:.0}% · mid {:.0}% · entropy {:.2} · sharpness {:.0} · colour {:.1}",
        m.mean,
        m.std,
        m.dark * 100.0,
        m.mid * 100.0,
        m.entropy,
        m.sharpness,
        m.colour
    )
}

async fn run(args: Vec<String>) -> Result<(), String> {
    let a = Arc::new(parse(&args)?);
    std::fs::create_dir_all(&a.out).map_err(|e| format!("{}: {e}", a.out.display()))?;
    let mut files = video_files(&a.paths);
    if let Some(n) = a.limit {
        files.truncate(n);
    }
    eprintln!("poster-dev: {} files", files.len());
    let gate = Arc::new(tokio::sync::Semaphore::new(a.jobs));
    let mut set = tokio::task::JoinSet::new();
    for (k, path) in files.into_iter().enumerate() {
        let (a, gate) = (a.clone(), gate.clone());
        set.spawn(async move {
            let _permit = gate.acquire_owned().await;
            let r = one(a, k, path).await;
            eprintln!(
                "poster-dev: {} ({:.1} s){}",
                r.path.display(),
                r.secs,
                r.error
                    .as_deref()
                    .map(|e| format!(": {e}"))
                    .unwrap_or_default()
            );
            (k, r)
        });
    }
    let mut reports: Vec<(usize, Report)> = Vec::new();
    while let Some(got) = set.join_next().await {
        reports.push(got.map_err(|e| e.to_string())?);
    }
    reports.sort_by_key(|(k, _)| *k);
    let reports: Vec<Report> = reports.into_iter().map(|(_, r)| r).collect();
    let index = a.out.join("index.html");
    std::fs::write(&index, html(&reports)).map_err(|e| format!("{}: {e}", index.display()))?;
    println!("{}", index.display());
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("poster-dev: {e}");
            ExitCode::FAILURE
        }
    }
}
