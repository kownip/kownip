//! The admin site's search box: `GET /api/v1/admin/search`. Port of
//! `internal/admin/adminsearch`.
//!
//! It is a separate endpoint from the in-app search and only administrators may
//! call it. It finds admin settings and pages (by name and label, then
//! description, with typos tolerated), files by raw path, users, roles and
//! jobs.

use std::sync::Arc;

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;

use crate::platform::api::{self, Failure, Query};
use crate::platform::registry;
use crate::timestamp::Timestamp;

/// The page size a request without `limit` gets.
pub const DEFAULT_LIMIT: i64 = 8;
/// The largest accepted `limit`.
pub const MAX_LIMIT: i64 = 50;
/// The longest accepted `q`, in runes.
pub const MAX_QUERY_LEN: usize = 200;

/// The kinds the admin search returns, in response order.
pub const KINDS: [&str; 6] = ["page", "setting", "user", "role", "file", "job"];

/// A boxed sendable future a source answers with.
pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// The files source: a query and a limit to matching files.
pub type FilesSource =
    Arc<dyn for<'a> Fn(&'a str, i64) -> BoxFuture<'a, Result<Vec<File>, String>> + Send + Sync>;

/// The users source: every user.
pub type UsersSource = Arc<dyn Fn() -> BoxFuture<'static, Result<Vec<User>, String>> + Send + Sync>;

/// The roles source: every role.
pub type RolesSource = Arc<dyn Fn() -> BoxFuture<'static, Result<Vec<Role>, String>> + Send + Sync>;

/// The jobs source: the jobs the scheduler knows.
pub type JobsSource = Arc<dyn Fn() -> Vec<Job> + Send + Sync>;

/// The library-name source: names a library id, for a job row.
pub type LibraryNameSource = Arc<dyn for<'a> Fn(&'a str) -> BoxFuture<'a, String> + Send + Sync>;

/// A file the search found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct File {
    /// The video-file id.
    pub id: String,
    /// The library it belongs to.
    pub library_id: String,
    /// The library's name.
    pub library_name: String,
    /// The path relative to the library root.
    pub path: String,
    /// The owner kind.
    pub owner_kind: String,
    /// The owner id.
    pub owner_id: String,
    /// Whether the file is gone from disk.
    pub removed: bool,
}

/// A user the search found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct User {
    /// The user id.
    pub id: String,
    /// The sign-in name.
    pub username: String,
    /// The name shown in the UI.
    pub display_name: String,
    /// Whether the user is an administrator.
    pub is_admin: bool,
    /// Whether the account is disabled.
    pub disabled: bool,
}

/// A role the search found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Role {
    /// The role id.
    pub id: String,
    /// Its name.
    pub name: String,
}

/// A job the search found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Job {
    /// The job id.
    pub id: String,
    /// Its kind.
    pub kind: String,
    /// Its dedup key.
    pub key: String,
    /// Its state.
    pub state: String,
    /// When it was created.
    pub created_at: Timestamp,
}

/// The data the admin search reads. The app composition wires it, as
/// `internal/app` did.
#[derive(Default)]
pub struct Sources {
    /// `admin.settings.*`.
    pub settings: Vec<registry::Entry>,
    /// `admin.pages.*`.
    pub pages: Vec<registry::Entry>,
    /// Files by raw path.
    pub files: Option<FilesSource>,
    /// Every user.
    pub users: Option<UsersSource>,
    /// Every role.
    pub roles: Option<RolesSource>,
    /// The jobs the scheduler knows.
    pub jobs: Option<JobsSource>,
    /// Names a library id, so a job reads "Scan · Films".
    pub library_name: Option<LibraryNameSource>,
}

impl std::fmt::Debug for Sources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("adminsearch::Sources")
            .field("settings", &self.settings.len())
            .field("pages", &self.pages.len())
            .finish_non_exhaustive()
    }
}

/// Serves the admin search.
#[derive(Debug, Default)]
pub struct Handler {
    src: Sources,
}

#[derive(Debug, Serialize)]
struct Segment {
    text: String,
    r#match: bool,
}

#[derive(Debug, Default, Serialize)]
struct Hit {
    kind: String,
    id: String,
    title: String,
    subtitle: String,
    matched: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    page: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    snippet: Option<Vec<Segment>>,
}

impl Handler {
    /// A handler over `src`.
    pub fn new(src: Sources) -> Handler {
        Handler { src }
    }

    /// Registers the endpoint, gated admin by the server.
    pub fn routes(self: &Arc<Self>, mux: &mut api::Mux) {
        let handler = Arc::clone(self);
        crate::server::add(
            mux,
            "GET /api/v1/admin/search",
            crate::server::Level::Admin,
            move |request| {
                let handler = Arc::clone(&handler);
                async move { api::finish(handler.search(request).await) }
            },
        );
    }

    async fn search(&self, request: Request) -> Result<Response, Failure> {
        let values = Query::parse(request.uri().query().unwrap_or_default())?;
        let q = values.get("q").unwrap_or_default().trim().to_string();
        if q.is_empty() {
            return Err(
                api::Invalid::new("q", api::Expected::String, api::Got::Missing)
                    .error(api::ErrorCode::InvalidQuery, "q is required")
                    .into(),
            );
        }
        if q.chars().count() > MAX_QUERY_LEN {
            return Err(
                api::Invalid::new("q", api::Expected::String, api::Got::TooLong)
                    .max(MAX_QUERY_LEN)
                    .error(
                        api::ErrorCode::InvalidQuery,
                        format!("q must be at most {MAX_QUERY_LEN} characters"),
                    )
                    .into(),
            );
        }
        let mut limit = DEFAULT_LIMIT;
        if let Some(raw) = values.get("limit") {
            if !raw.is_empty() {
                match raw.parse::<i64>() {
                    Ok(n) if (1..=MAX_LIMIT).contains(&n) => limit = n,
                    _ => {
                        return Err(api::Invalid::new(
                            "limit",
                            api::Expected::Integer,
                            api::Got::of_integer(raw),
                        )
                        .range(1, MAX_LIMIT)
                        .error(
                            api::ErrorCode::InvalidLimit,
                            format!("limit must be between 1 and {MAX_LIMIT}"),
                        )
                        .into())
                    }
                }
            }
        }
        let mut want: std::collections::HashSet<String> = std::collections::HashSet::new();
        if values.has("kind") {
            for value in values.all("kind") {
                for k in value.split(',') {
                    want.insert(k.trim().to_string());
                }
            }
        } else {
            for kind in KINDS {
                want.insert(kind.to_string());
            }
        }

        let mut items: Vec<Hit> = Vec::new();
        let add = |items: &mut Vec<Hit>, mut hits: Vec<Hit>| {
            if hits.len() as i64 > limit {
                hits.truncate(limit as usize);
            }
            items.extend(hits);
        };
        if want.contains("page") {
            add(&mut items, registry_hits(&self.src.pages, &q));
        }
        if want.contains("setting") {
            add(&mut items, registry_hits(&self.src.settings, &q));
        }
        let terms: Vec<String> = q
            .to_lowercase()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        let contains = |s: &str| {
            let s = s.to_lowercase();
            terms.iter().all(|t| s.contains(t.as_str()))
        };
        if want.contains("user") {
            if let Some(users) = &self.src.users {
                let list = users().await.map_err(internal)?;
                let mut hits = Vec::new();
                for u in list {
                    if !contains(&format!("{} {}", u.username, u.display_name)) {
                        continue;
                    }
                    let mut sub: Vec<String> = Vec::new();
                    if !u.display_name.is_empty() && u.display_name != u.username {
                        sub.push(u.display_name.clone());
                    }
                    if u.is_admin {
                        sub.push("Administrator".to_string());
                    }
                    if u.disabled {
                        sub.push("Disabled".to_string());
                    }
                    sub.push("User".to_string());
                    hits.push(Hit {
                        kind: "user".to_string(),
                        id: u.id,
                        title: u.username,
                        subtitle: sub.join(" · "),
                        matched: "name".to_string(),
                        ..Hit::default()
                    });
                }
                add(&mut items, hits);
            }
        }
        if want.contains("role") {
            if let Some(roles) = &self.src.roles {
                let list = roles().await.map_err(internal)?;
                let mut hits = Vec::new();
                for ro in list {
                    if contains(&ro.name) {
                        hits.push(Hit {
                            kind: "role".to_string(),
                            id: ro.id,
                            title: ro.name,
                            subtitle: "Role".to_string(),
                            matched: "name".to_string(),
                            ..Hit::default()
                        });
                    }
                }
                add(&mut items, hits);
            }
        }
        if want.contains("file") {
            if let Some(files) = &self.src.files {
                let list = files(&q, limit).await.map_err(internal)?;
                let mut hits = Vec::new();
                for f in list {
                    let mut sub = format!("{} · {}", f.library_name, path_dir(&f.path));
                    if f.removed {
                        sub.push_str(" · Removed");
                    }
                    hits.push(Hit {
                        kind: "file".to_string(),
                        id: f.id,
                        title: path_base(&f.path),
                        subtitle: sub,
                        matched: "path".to_string(),
                        ..Hit::default()
                    });
                }
                add(&mut items, hits);
            }
        }
        if want.contains("job") {
            if let Some(jobs) = &self.src.jobs {
                let mut list = jobs();
                // Stable, newest first, as Go's sort.SliceStable.
                list.sort_by_key(|j| std::cmp::Reverse(j.created_at.0));
                let mut hits = Vec::new();
                for j in list {
                    let mut name = j.key.clone();
                    if let Some(library_name) = &self.src.library_name {
                        let n = library_name(&j.key).await;
                        if !n.is_empty() {
                            name = n;
                        }
                    }
                    if !contains(&format!("{} {} {}", j.kind, name, j.state)) {
                        continue;
                    }
                    hits.push(Hit {
                        kind: "job".to_string(),
                        id: j.id,
                        title: format!("{} · {}", title_case(&j.kind), name),
                        subtitle: format!("Job · {}", j.state),
                        matched: "name".to_string(),
                        ..Hit::default()
                    });
                }
                add(&mut items, hits);
            }
        }

        #[derive(Serialize)]
        struct Body {
            items: Vec<Hit>,
        }
        Ok(api::write_json(StatusCode::OK, &Body { items }))
    }
}

fn registry_hits(entries: &[registry::Entry], q: &str) -> Vec<Hit> {
    let mut out = Vec::new();
    for m in registry::search(entries, q) {
        let mut sub = "Settings".to_string();
        if m.entry.kind == "page" {
            sub = "Page".to_string();
        }
        if !m.entry.page.is_empty() && m.entry.kind == "setting" {
            sub.push_str(" · ");
            sub.push_str(&title_case(&m.entry.page));
        }
        out.push(Hit {
            kind: m.entry.kind.clone(),
            id: m.entry.name.clone(),
            title: m.entry.label.clone(),
            subtitle: sub,
            matched: m.matched.to_string(),
            page: m.entry.page.clone(),
            snippet: (m.matched == registry::FIELD_DESCRIPTION).then(|| {
                vec![Segment {
                    text: m.entry.description.clone(),
                    r#match: false,
                }]
            }),
        });
    }
    out
}

/// Uppercases the first byte, as Go's `strings.ToUpper(m.Page[:1])` does.
fn title_case(s: &str) -> String {
    match s.get(0..1) {
        Some(first) => format!("{}{}", first.to_uppercase(), &s[1..]),
        None => s.to_uppercase(),
    }
}

/// Go's `path.Dir` for slash paths: the directory part, `.` when there is none.
pub fn path_dir(path: &str) -> String {
    match path.rfind('/') {
        None => ".".to_string(),
        Some(i) => {
            let dir = &path[..i];
            if dir.is_empty() {
                "/".to_string()
            } else {
                clean(dir)
            }
        }
    }
}

/// Go's `path.Base` for slash paths.
pub fn path_base(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".to_string();
    }
    match trimmed.rfind('/') {
        None => trimmed.to_string(),
        Some(i) => trimmed[i + 1..].to_string(),
    }
}

/// Go's `path.Clean`, lexically.
fn clean(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let rooted = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else if !rooted {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("/");
    if rooted {
        format!("/{joined}")
    } else if joined.is_empty() {
        ".".to_string()
    } else {
        joined
    }
}

/// The admin pages registry (`admin.pages.*`). The admin site owns the pages;
/// the entries only name them so the search can find them.
pub fn pages() -> Vec<registry::Entry> {
    let entry = |name: &str, label: &str, page: &str, description: &str| registry::Entry {
        kind: "page".to_string(),
        name: name.to_string(),
        label: label.to_string(),
        description: description.to_string(),
        page: page.to_string(),
    };
    vec![
        entry(
            "admin.pages.dashboard",
            "Dashboard",
            "dashboard",
            "Server health, resources, active streams and recent activity.",
        ),
        entry(
            "admin.pages.libraries",
            "Libraries",
            "libraries",
            "Add, scan and refresh media libraries.",
        ),
        entry(
            "admin.pages.jobs",
            "Jobs",
            "jobs",
            "Scans, metadata refreshes and search reindexes, with their logs.",
        ),
        entry(
            "admin.pages.activity",
            "Activity",
            "activity",
            "Recent server events.",
        ),
        entry(
            "admin.pages.streams",
            "Streams",
            "streams",
            "Who is watching what, and transcoding.",
        ),
        entry(
            "admin.pages.users",
            "Users",
            "users",
            "Accounts, passwords, administrators and disabled users.",
        ),
        entry(
            "admin.pages.roles",
            "Roles",
            "roles",
            "Roles and the libraries they grant.",
        ),
        entry(
            "admin.pages.settings",
            "Settings",
            "settings",
            "Server configuration.",
        ),
    ]
}

fn internal(error: String) -> Failure {
    Failure::internal(std::io::Error::other(error))
}

#[cfg(test)]
mod tests;
