//! The query of a request, read as Jellyfin reads it: names in any case,
//! lists split on commas or `|`.

use axum::extract::FromRequestParts;
use http::request::Parts;
use std::convert::Infallible;

/// The query parameters of a request.
#[derive(Debug, Clone, Default)]
pub struct Query(Vec<(String, String)>);

impl Query {
    /// The parameters of `query`.
    pub fn parse(query: &str) -> Query {
        Query(
            url::form_urlencoded::parse(query.as_bytes())
                .map(|(k, v)| (k.to_ascii_lowercase(), v.into_owned()))
                .collect(),
        )
    }

    /// The first non-empty value of `name`.
    pub fn get(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        self.0
            .iter()
            .find(|(k, v)| *k == name && !v.trim().is_empty())
            .map(|(_, v)| v.trim())
    }

    /// The values of the list `name`, from every time it is given.
    pub fn list(&self, name: &str) -> Vec<String> {
        let name = name.to_ascii_lowercase();
        self.0
            .iter()
            .filter(|(k, _)| *k == name)
            .flat_map(|(_, v)| v.split([',', '|']))
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .collect()
    }

    /// Whether the list `name` holds `value`, in any case.
    pub fn has(&self, name: &str, value: &str) -> bool {
        self.list(name)
            .iter()
            .any(|v| v.eq_ignore_ascii_case(value))
    }

    /// `name` as a whole number; `None` when absent or not a number.
    pub fn int(&self, name: &str) -> Option<i64> {
        self.get(name).and_then(|v| v.parse().ok())
    }

    /// `name` as `true` or `false`; `None` when absent or neither.
    pub fn bool(&self, name: &str) -> Option<bool> {
        match self.get(name)?.to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Query {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Query, Infallible> {
        Ok(Query::parse(parts.uri.query().unwrap_or_default()))
    }
}

/// The detail fields a list asks for (`Fields=Overview,Genres`).
#[derive(Debug, Clone, Default)]
pub struct Fields {
    all: bool,
    names: Vec<String>,
}

impl Fields {
    /// Every field: what a detail answers.
    pub fn all() -> Fields {
        Fields {
            all: true,
            names: Vec::new(),
        }
    }

    /// The fields `query` asks for.
    pub fn of(query: &Query) -> Fields {
        Fields {
            all: false,
            names: query
                .list("Fields")
                .into_iter()
                .map(|f| f.to_ascii_lowercase())
                .collect(),
        }
    }

    /// Whether the field `name` is asked for.
    pub fn has(&self, name: &str) -> bool {
        self.all || self.names.iter().any(|n| n.eq_ignore_ascii_case(name))
    }

    /// Whether a field asks for more than a list row holds, so each item
    /// must be read whole.
    pub fn need_detail(&self) -> bool {
        ["ProviderIds", "People", "MediaSources", "MediaStreams"]
            .iter()
            .any(|f| self.has(f))
    }
}
