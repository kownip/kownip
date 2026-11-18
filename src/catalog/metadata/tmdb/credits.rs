//! Provider credits: cast, guest stars and crew, and one episode's credits.
//! Port of `internal/catalog/metadata/tmdb/credits.go`.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::catalog::metadata::{Error, Result};
use crate::catalog::Credit;

use super::Client;

#[derive(Debug, Default, Deserialize)]
pub(crate) struct CreditPerson {
    #[serde(default)]
    id: i64,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    credit_id: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    name: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    original_name: String,
    #[serde(default)]
    gender: i64,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    known_for_department: String,
    #[serde(default)]
    popularity: f64,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    profile_path: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    character: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    department: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    job: String,
    #[serde(default)]
    order: Option<i64>,
    #[serde(default)]
    roles: Vec<Role>,
    #[serde(default)]
    jobs: Vec<JobEntry>,
}

#[derive(Debug, Default, Deserialize)]
struct Role {
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    credit_id: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    character: String,
    #[serde(default)]
    episode_count: i64,
}

#[derive(Debug, Default, Deserialize)]
struct JobEntry {
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    credit_id: String,
    #[serde(default)]
    #[serde(deserialize_with = "crate::catalog::metadata::tmdb::null_string")]
    job: String,
    #[serde(default)]
    episode_count: i64,
}

/// The credits half of a details response.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct CreditResponse {
    #[serde(default)]
    cast: Option<Vec<CreditPerson>>,
    #[serde(default)]
    guest_stars: Option<Vec<CreditPerson>>,
    #[serde(default)]
    crew: Option<Vec<CreditPerson>>,
}

impl CreditResponse {
    /// The provider's credits, or `None` when the response did not carry the
    /// block at all.
    pub(crate) fn credits(&self) -> Option<Vec<Credit>> {
        let cast = self.cast.as_ref()?;
        let crew = self.crew.as_ref()?;
        let mut out: Vec<Credit> = Vec::new();
        let guest_stars: &[CreditPerson] = self.guest_stars.as_deref().unwrap_or(&[]);
        let groups: [(&str, &[CreditPerson]); 3] =
            [("cast", cast), ("cast", guest_stars), ("crew", crew)];
        for (kind, people) in groups {
            for person in people {
                if person.id <= 0 {
                    continue;
                }
                let base = Credit {
                    provider: "tmdb".to_string(),
                    provider_id: person.id.to_string(),
                    credit_id: person.credit_id.clone(),
                    name: person.name.clone(),
                    original_name: person.original_name.clone(),
                    gender: person.gender,
                    known_for_department: person.known_for_department.clone(),
                    popularity: person.popularity,
                    profile_path: person.profile_path.clone(),
                    kind: kind.to_string(),
                    character: person.character.clone(),
                    department: person.department.clone(),
                    job: person.job.clone(),
                    order: person.order,
                    episode_count: 0,
                };
                if !person.roles.is_empty() {
                    for role in &person.roles {
                        let mut credit = base.clone();
                        credit.credit_id = role.credit_id.clone();
                        credit.character = role.character.clone();
                        credit.episode_count = role.episode_count;
                        out.push(credit);
                    }
                    continue;
                }
                if !person.jobs.is_empty() {
                    for job in &person.jobs {
                        let mut credit = base.clone();
                        credit.credit_id = job.credit_id.clone();
                        credit.job = job.job.clone();
                        credit.episode_count = job.episode_count;
                        out.push(credit);
                    }
                    continue;
                }
                out.push(base);
            }
        }
        Some(out)
    }
}

impl Client {
    /// Fetches the complete credits of a single episode.
    pub async fn episode_credits(
        &self,
        series_id: &str,
        season: i64,
        episode: i64,
    ) -> Result<Vec<Credit>> {
        let parsed = series_id.parse::<u64>().ok().filter(|id| *id != 0);
        if parsed.is_none() || season < 0 || episode < 0 {
            return Err(Error::Message(
                "tmdb: invalid episode coordinates".to_string(),
            ));
        }
        let path = format!("/tv/{series_id}/season/{season}/episode/{episode}/credits");
        let mut values = BTreeMap::new();
        values.insert("language".to_string(), self.language().to_string());
        let body = self.get(&path, values).await?;
        let response: CreditResponse = serde_json::from_slice(&body)
            .map_err(|e| Error::Message(format!("tmdb: decode episode credits: {e}")))?;
        response
            .credits()
            .ok_or_else(|| Error::Message("tmdb: incomplete episode credits response".to_string()))
    }
}
