//! What TVDB v4 sends. Every field is optional on the wire and many arrive as
//! `null`, so nothing here is required.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer};

use crate::metadata::tmdb::{null_i64, null_string};

/// A string that TVDB sends as a string or a number, or not at all.
pub(super) fn loose_string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Option::<serde_json::Value>::deserialize(d)? {
        Some(serde_json::Value::String(s)) => s,
        Some(serde_json::Value::Number(n)) => n.to_string(),
        _ => String::new(),
    })
}

/// A list that may be `null`.
fn null_vec<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(d)?.unwrap_or_default())
}

/// A string map whose values may be `null`.
fn null_map<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
    let map = Option::<BTreeMap<String, Option<String>>>::deserialize(d)?.unwrap_or_default();
    Ok(map
        .into_iter()
        .filter_map(|(k, v)| v.filter(|v| !v.is_empty()).map(|v| (k, v)))
        .collect())
}

/// `{ "data": ... }`.
#[derive(Deserialize)]
pub(super) struct Envelope<T> {
    #[serde(default)]
    pub data: Option<T>,
}

/// One `/search` hit, for a movie or a series.
#[derive(Deserialize, Default)]
pub(super) struct Hit {
    #[serde(default, deserialize_with = "loose_string")]
    pub tvdb_id: String,
    #[serde(default, deserialize_with = "null_string")]
    pub name: String,
    #[serde(default, deserialize_with = "null_string")]
    pub overview: String,
    #[serde(default, deserialize_with = "loose_string")]
    pub year: String,
    #[serde(default, deserialize_with = "null_string")]
    pub first_air_time: String,
    #[serde(default, deserialize_with = "null_string")]
    pub primary_language: String,
    #[serde(default, deserialize_with = "null_string")]
    pub image_url: String,
    /// Titles by language.
    #[serde(default, deserialize_with = "null_map")]
    pub translations: BTreeMap<String, String>,
    /// Overviews by language.
    #[serde(default, deserialize_with = "null_map")]
    pub overviews: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "null_vec")]
    pub aliases: Vec<String>,
}

#[derive(Deserialize, Default)]
pub(super) struct Named {
    #[serde(default, deserialize_with = "null_string")]
    pub name: String,
}

/// An alternative name. TVDB sends `{language, name}`, or a bare string where
/// it has no language.
#[derive(Default)]
pub(super) struct Alias {
    pub language: String,
    pub name: String,
}

impl<'de> Deserialize<'de> for Alias {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Name(String),
            Full {
                #[serde(default, deserialize_with = "null_string")]
                language: String,
                #[serde(default, deserialize_with = "null_string")]
                name: String,
            },
        }
        Ok(match Wire::deserialize(d)? {
            Wire::Name(name) => Alias {
                language: String::new(),
                name,
            },
            Wire::Full { language, name } => Alias { language, name },
        })
    }
}

#[derive(Deserialize, Default)]
pub(super) struct NameTranslation {
    #[serde(default, deserialize_with = "null_string")]
    pub name: String,
    #[serde(default, deserialize_with = "null_string")]
    pub language: String,
}

#[derive(Deserialize, Default)]
pub(super) struct OverviewTranslation {
    #[serde(default, deserialize_with = "null_string")]
    pub overview: String,
    #[serde(default, deserialize_with = "null_string")]
    pub language: String,
}

#[derive(Deserialize, Default)]
pub(super) struct Translations {
    #[serde(default, rename = "nameTranslations", deserialize_with = "null_vec")]
    pub names: Vec<NameTranslation>,
    #[serde(
        default,
        rename = "overviewTranslations",
        deserialize_with = "null_vec"
    )]
    pub overviews: Vec<OverviewTranslation>,
    #[serde(default, deserialize_with = "null_vec")]
    pub aliases: Vec<Alias>,
}

#[derive(Deserialize, Default)]
pub(super) struct Artwork {
    #[serde(default, deserialize_with = "null_string")]
    pub image: String,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default, rename = "type", deserialize_with = "null_i64")]
    pub kind: i64,
    #[serde(default)]
    pub score: Option<f64>,
    #[serde(default, deserialize_with = "null_i64")]
    pub width: i64,
    #[serde(default, deserialize_with = "null_i64")]
    pub height: i64,
}

/// One cast or crew entry.
#[derive(Deserialize, Default)]
pub(super) struct Character {
    #[serde(default, deserialize_with = "loose_string")]
    pub id: String,
    /// The character's name, for an actor.
    #[serde(default, deserialize_with = "null_string")]
    pub name: String,
    #[serde(default, rename = "peopleId", deserialize_with = "null_i64")]
    pub people_id: i64,
    #[serde(default)]
    pub sort: Option<i64>,
    /// `Actor`, `Director`, `Writer`, `Producer`, `Creator`, `Guest Star`...
    #[serde(default, rename = "peopleType", deserialize_with = "null_string")]
    pub people_type: String,
    #[serde(default, rename = "personName", deserialize_with = "null_string")]
    pub person_name: String,
    #[serde(default, rename = "personImgURL", deserialize_with = "null_string")]
    pub person_image: String,
}

#[derive(Deserialize, Default)]
pub(super) struct RemoteId {
    #[serde(default, deserialize_with = "loose_string")]
    pub id: String,
    #[serde(default, rename = "sourceName", deserialize_with = "null_string")]
    pub source: String,
}

#[derive(Deserialize, Default)]
pub(super) struct ContentRating {
    #[serde(default, deserialize_with = "null_string")]
    pub name: String,
    #[serde(default, deserialize_with = "null_string")]
    pub country: String,
}

#[derive(Deserialize, Default)]
pub(super) struct SeasonType {
    #[serde(default, rename = "type", deserialize_with = "null_string")]
    pub kind: String,
}

#[derive(Deserialize, Default)]
pub(super) struct SeasonRef {
    #[serde(default, deserialize_with = "null_i64")]
    pub number: i64,
    #[serde(default, rename = "type")]
    pub kind: Option<SeasonType>,
    #[serde(default, deserialize_with = "null_string")]
    pub image: String,
}

#[derive(Deserialize, Default)]
pub(super) struct Release {
    #[serde(default, deserialize_with = "null_string")]
    pub date: String,
}

/// `/movies/{id}/extended` and `/series/{id}/extended`. The two share most
/// fields; what one lacks stays empty.
#[derive(Deserialize, Default)]
pub(super) struct Extended {
    #[serde(default, deserialize_with = "loose_string")]
    pub id: String,
    #[serde(default, deserialize_with = "null_string")]
    pub name: String,
    #[serde(default, deserialize_with = "null_string")]
    pub overview: String,
    #[serde(default, deserialize_with = "loose_string")]
    pub year: String,
    #[serde(default, rename = "originalLanguage", deserialize_with = "null_string")]
    pub original_language: String,
    #[serde(default, rename = "firstAired", deserialize_with = "null_string")]
    pub first_aired: String,
    #[serde(default)]
    pub status: Option<Named>,
    /// Movie: minutes.
    #[serde(default, deserialize_with = "null_i64")]
    pub runtime: i64,
    #[serde(default, deserialize_with = "null_vec")]
    pub aliases: Vec<Alias>,
    #[serde(default, deserialize_with = "null_vec")]
    pub genres: Vec<Named>,
    #[serde(default, deserialize_with = "null_vec")]
    pub artworks: Vec<Artwork>,
    /// `None` when TVDB sent no cast block at all.
    #[serde(default)]
    pub characters: Option<Vec<Character>>,
    /// A list of companies for a series, an object of lists for a movie.
    #[serde(default)]
    pub companies: serde_json::Value,
    #[serde(default, rename = "originalNetwork")]
    pub original_network: Option<Named>,
    #[serde(default, deserialize_with = "null_vec")]
    pub seasons: Vec<SeasonRef>,
    #[serde(default, rename = "remoteIds", deserialize_with = "null_vec")]
    pub remote_ids: Vec<RemoteId>,
    #[serde(default, rename = "contentRatings", deserialize_with = "null_vec")]
    pub content_ratings: Vec<ContentRating>,
    #[serde(default)]
    pub translations: Translations,
    #[serde(default, deserialize_with = "null_vec")]
    pub production_countries: Vec<Named>,
    #[serde(default, deserialize_with = "null_vec")]
    pub spoken_languages: Vec<String>,
    #[serde(default)]
    pub first_release: Option<Release>,
    #[serde(default, deserialize_with = "null_vec")]
    pub releases: Vec<Release>,
    /// Series tags.
    #[serde(default, deserialize_with = "null_vec")]
    pub tags: Vec<Tag>,
    /// Movie tags.
    #[serde(default, rename = "tagOptions", deserialize_with = "null_vec")]
    pub tag_options: Vec<Tag>,
}

#[derive(Deserialize, Default)]
pub(super) struct Tag {
    #[serde(default, deserialize_with = "null_string")]
    pub name: String,
}
