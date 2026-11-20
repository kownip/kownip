//! The rolling text log `moss.log`: one line per event, rotated by size.
//!
//! Not `tracing-appender`: it rotates by time, and the size bound would need
//! custom code anyway.

use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write as _};
use std::path::{Path, PathBuf};

use super::{level_name, LogRow, TEXT_FILE};
use crate::timestamp::Timestamp;

/// The open text log.
pub(super) struct TextFile {
    dir: PathBuf,
    out: BufWriter<File>,
    size: u64,
    max_bytes: u64,
    count: usize,
}

impl TextFile {
    /// Opens (or creates) `<dir>/moss.log` for appending.
    pub(super) fn open(dir: &Path, max_bytes: u64, count: usize) -> io::Result<TextFile> {
        std::fs::create_dir_all(dir)?;
        let (out, size) = open_current(dir)?;
        Ok(TextFile {
            dir: dir.to_path_buf(),
            out,
            size,
            max_bytes: max_bytes.max(1),
            count: count.max(1),
        })
    }

    /// Writes one line (a newline is added). Rotates first when the line
    /// would take the file over its size.
    pub(super) fn write_line(&mut self, line: &str) -> io::Result<()> {
        let len = line.len() as u64 + 1;
        if self.size > 0 && self.size + len > self.max_bytes {
            self.rotate()?;
        }
        self.out.write_all(line.as_bytes())?;
        self.out.write_all(b"\n")?;
        self.size += len;
        Ok(())
    }

    /// Writes the buffer to the file.
    pub(super) fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }

    /// `moss.log` becomes `moss.log.1`, `.1` becomes `.2`, and so on; the
    /// oldest is deleted.
    fn rotate(&mut self) -> io::Result<()> {
        self.out.flush()?;
        let path = |n: usize| file_path(&self.dir, n);
        if self.count == 1 {
            let _ = std::fs::remove_file(path(0));
        } else {
            let _ = std::fs::remove_file(path(self.count - 1));
            for n in (0..self.count - 1).rev() {
                let from = path(n);
                if from.exists() {
                    std::fs::rename(&from, path(n + 1))?;
                }
            }
        }
        let (out, size) = open_current(&self.dir)?;
        self.out = out;
        self.size = size;
        Ok(())
    }
}

fn open_current(dir: &Path) -> io::Result<(BufWriter<File>, u64)> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(TEXT_FILE))?;
    let size = file.metadata()?.len();
    Ok((BufWriter::new(file), size))
}

/// `moss.log` for 0, `moss.log.<n>` after.
fn file_path(dir: &Path, n: usize) -> PathBuf {
    if n == 0 {
        dir.join(TEXT_FILE)
    } else {
        dir.join(format!("{TEXT_FILE}.{n}"))
    }
}

/// One log file, for the admin file list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFile {
    /// The file name.
    pub name: String,
    /// Its size in bytes.
    pub size: u64,
    /// When it last changed.
    pub modified: Timestamp,
}

/// The text log files in `dir`, newest first: `moss.log`, then `moss.log.1`
/// and on. Only names the rotation makes are listed.
pub fn list_files(dir: &Path) -> Vec<LogFile> {
    let mut out = Vec::new();
    for n in 0..64 {
        let path = file_path(dir, n);
        let Ok(meta) = std::fs::metadata(&path) else {
            if n == 0 {
                continue;
            }
            break;
        };
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| Timestamp(d.as_millis() as i64))
            .unwrap_or_default();
        out.push(LogFile {
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            size: meta.len(),
            modified,
        });
    }
    out
}

/// One text line: time, level, request id, target, message, then the ids
/// and fields as `key=value`. The row must be scrubbed already.
pub(super) fn format_line(row: &LogRow) -> String {
    let mut line = String::with_capacity(96 + row.message.len());
    line.push_str(&Timestamp(row.at).rfc3339_millis());
    let _ = write!(
        line,
        " {:<5} [{}] {}: ",
        level_name(row.level),
        row.request_id.as_deref().unwrap_or("-"),
        row.target
    );
    escape_into(&mut line, &row.message);
    let ids = [
        ("client_request_id", &row.client_request_id),
        ("user_id", &row.user_id),
        ("job", &row.job_id),
        ("task", &row.task_id),
    ];
    for (key, value) in ids {
        if let Some(value) = value {
            let _ = write!(line, " {key}=");
            escape_into(&mut line, value);
        }
    }
    for (key, value) in &row.fields {
        let _ = write!(line, " {key}=");
        escape_into(&mut line, value);
    }
    line
}

/// Appends `text` with newlines, carriage returns and other control
/// characters escaped, so one event stays one line and a crafted name cannot
/// forge a line.
pub(super) fn escape_into(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{{{:x}}}", c as u32);
            }
            c => out.push(c),
        }
    }
}
