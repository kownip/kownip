//! Attribution for the server's `vod: request` log lines.
//!
//! A test that starts a server on a loopback port shares that port with the
//! machine: a local tool probing the new port (`GET /`, see [`crate::prober`])
//! makes the server write a request line of its own, so a bare count of request
//! lines (`== 1`, `== 0`) is a property of the *machine*, not of the test's
//! requests.
//!
//! Every line the server writes names the request it describes -- `method`, the
//! item `id`, the artifact `kind` -- and a route the parser rejects carries the
//! path in its error. [`RequestLog`] parses those lines and answers with the rows
//! belonging to a request the test made: a foreign `GET /` has an empty `id` and
//! `kind`, and its error names `/`, not the test's path, so it cannot match. A
//! count is then taken over the test's own rows only, which is at least as
//! strict as a total: a line for the test's request still fails it.

/// One parsed `vod: request` line: the request it describes, its outcome, and
/// the attributes a Go comparison reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestRow {
    /// `method` (GET, HEAD, ...).
    pub method: String,
    /// The item id, empty for a route the parser rejected.
    pub id: String,
    /// The artifact kind (`master`, `segment`, ...), empty for a rejected route.
    pub kind: String,
    /// The slog level (`DEBUG`, `INFO`, `WARN`, `ERROR`).
    pub level: String,
    /// The status that went out (0 when the line carries none).
    pub status: u16,
    /// The byte count the line reports (-1 when it carries none).
    pub bytes: i64,
    /// The error the line carries, unquoted (`err=`).
    pub err: Option<String>,
}

impl RequestRow {
    /// Whether this row describes the request `method` made for `id` as `kind`.
    ///
    /// This is the attribution a test's count is taken over. A foreign probe's
    /// `GET /` reports an empty `id` and `kind`, so it never matches a request
    /// with a real item.
    pub fn is_for(&self, method: &str, id: &str, kind: &str) -> bool {
        self.method == method && self.id == id && self.kind == kind
    }

    /// Whether this row is the parser's refusal of `method` for `path`: the route
    /// never became an item, so the only identity it carries is the path in the
    /// error (`no location for "/nope"`).
    pub fn is_route_error_for(&self, method: &str, path: &str) -> bool {
        let quoted = format!("\"{path}\"");
        self.method == method
            && self
                .err
                .as_deref()
                .is_some_and(|error| error.contains(&quoted))
    }

    /// What the cross-implementation comparison reads: log level, status, byte
    /// count and whether the line carries an error. The error *text* and the
    /// duration are deliberately not compared (Go reports its own write-error
    /// wording; the duration differs by machine).
    pub fn outcome(&self) -> (&str, u16, i64, bool) {
        (
            self.level.as_str(),
            self.status,
            self.bytes,
            self.err.is_some(),
        )
    }
}

/// The `vod: request` lines a server wrote, in the order it wrote them.
#[derive(Clone, Debug, Default)]
pub struct RequestLog {
    rows: Vec<RequestRow>,
}

impl RequestLog {
    /// Parse every complete `vod: request` line in `stderr`.
    ///
    /// A line still being written when the pipe was read is not a row yet, so a
    /// trailing fragment without its newline is dropped.
    pub fn parse(stderr: &str) -> RequestLog {
        let mut rows = Vec::new();
        for line in stderr.split_inclusive('\n') {
            if !line.ends_with('\n') {
                break;
            }
            let attrs = attributes(line);
            let msg = attrs
                .iter()
                .find(|(name, _)| name == "msg")
                .map(|(_, value)| value.as_str());
            if msg != Some("vod: request") {
                continue;
            }
            let get = |name: &str| {
                attrs
                    .iter()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value.as_str())
            };
            rows.push(RequestRow {
                method: get("method").unwrap_or_default().to_string(),
                id: get("id").unwrap_or_default().to_string(),
                kind: get("kind").unwrap_or_default().to_string(),
                level: get("level").unwrap_or_default().to_string(),
                status: get("status")
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(0),
                bytes: get("bytes")
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(-1),
                err: get("err").map(str::to_string),
            });
        }
        RequestLog { rows }
    }

    /// Every row, whoever made the request. Diagnostics only.
    pub fn rows(&self) -> &[RequestRow] {
        &self.rows
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The rows for a request the test made for `id` as `kind`.
    pub fn for_request(&self, method: &str, id: &str, kind: &str) -> Vec<&RequestRow> {
        self.rows
            .iter()
            .filter(|row| row.is_for(method, id, kind))
            .collect()
    }

    /// The rows for a request the parser rejected: identified by the path in the
    /// error, because no item id exists for it.
    pub fn for_route_error(&self, method: &str, path: &str) -> Vec<&RequestRow> {
        self.rows
            .iter()
            .filter(|row| row.is_route_error_for(method, path))
            .collect()
    }

    /// The rows that are not the test's own, for a failure message: they name the
    /// traffic a strict count refused to attribute.
    pub fn refused(&self, keep: impl Fn(&RequestRow) -> bool) -> Vec<&RequestRow> {
        self.rows.iter().filter(|row| !keep(row)).collect()
    }
}

/// Split a slog text line into its `key=value` pairs, honouring the quoting slog
/// applies to a value that is empty or contains a space, `=`, a quote or a
/// control character.
fn attributes(line: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for token in tokens(line) {
        if let Some((name, value)) = token.split_once('=') {
            out.push((name.to_string(), unquote(value)));
        }
    }
    out
}

/// Whitespace-separated tokens, where quoted runs (Go's `%q` quoting) may
/// contain spaces.
fn tokens(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut escaped = false;
    for ch in line.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' if quoted => {
                current.push(ch);
                escaped = true;
            }
            '"' => {
                quoted = !quoted;
                current.push(ch);
            }
            ' ' | '\t' | '\r' | '\n' if !quoted => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// A quoted slog value, unescaped; an unquoted one is its own text.
fn unquote(value: &str) -> String {
    let Some(inner) = value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    else {
        return value.to_string();
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => break,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::RequestLog;

    /// The two lines the CLI tests have to tell apart: the test's own request,
    /// and the `GET /` a local tool probes a new port with.
    const OWN: &str = "time=2026-11-16T10:00:00.000Z level=DEBUG msg=\"vod: request\" \
                       method=GET id=avc_aac.mp4 kind=master status=200 bytes=1234 \
                       duration=1.2ms\n";
    const PROBE: &str = "time=2026-11-16T10:00:00.001Z level=INFO msg=\"vod: request\" \
                         method=GET id=\"\" kind=\"\" status=404 bytes=25 duration=12us \
                         err=\"no location for \\\"/\\\"\"\n";
    const ROUTE_ERROR: &str = "time=2026-11-16T10:00:00.002Z level=INFO msg=\"vod: request\" \
                               method=GET id=\"\" kind=\"\" status=400 bytes=0 duration=9us \
                               err=\"no location for \\\"/nope\\\"\"\n";

    #[test]
    fn a_foreign_probe_is_not_the_tests_request() {
        let log = RequestLog::parse(&format!("{PROBE}{OWN}"));
        assert_eq!(log.len(), 2);
        assert_eq!(log.for_request("GET", "avc_aac.mp4", "master").len(), 1);
        assert_eq!(
            log.for_request("GET", "", "").len(),
            1,
            "the probe is a row"
        );
        assert_eq!(log.for_request("HEAD", "avc_aac.mp4", "master").len(), 0);
    }

    #[test]
    fn a_route_error_is_identified_by_its_path() {
        let log = RequestLog::parse(&format!("{PROBE}{ROUTE_ERROR}"));
        let rows = log.for_route_error("GET", "/nope");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, 400);
        assert_eq!(rows[0].err.as_deref(), Some("no location for \"/nope\""));
        assert_eq!(
            log.for_route_error("GET", "/").len(),
            1,
            "the probe's `/` is not the test's `/nope`"
        );
    }

    #[test]
    fn the_row_carries_the_fields_the_go_comparison_reads() {
        let log = RequestLog::parse(OWN);
        let row = &log.rows()[0];
        assert_eq!(row.outcome(), ("DEBUG", 200, 1234, false));
        assert_eq!(
            (row.method.as_str(), row.id.as_str()),
            ("GET", "avc_aac.mp4")
        );
        assert_eq!(row.kind, "master");
    }

    #[test]
    fn a_line_still_being_written_is_not_a_row() {
        let partial = OWN.trim_end_matches('\n');
        assert!(RequestLog::parse(partial).is_empty());
        assert!(RequestLog::parse(&format!("{OWN}{partial}")).len() == 1);
    }

    #[test]
    fn other_messages_are_not_request_rows() {
        let log = RequestLog::parse(
            "time=2026-11-16T10:00:00.000Z level=INFO msg=\"vod: listening\" addr=127.0.0.1:9\n",
        );
        assert!(log.is_empty());
    }
}
