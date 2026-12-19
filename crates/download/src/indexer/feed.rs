//! Reading Newznab and Torznab answers: the caps document and the RSS result
//! feed. Attributes are matched by local name (`attr`), so any namespace
//! prefix works.

use roxmltree::{Document, Node, ParsingOptions};
use thiserror::Error;

use super::{Caps, Category, IndexerRelease, SearchMode};
use moss_platform::languagecode;
use moss_platform::timestamp::Timestamp;

/// An answer that could not be read.
#[derive(Debug, Clone, Error, PartialEq)]
pub enum ParseError {
    /// The text is not XML.
    #[error("indexer: the answer is not XML: {0}")]
    Xml(String),
    /// The indexer answered with an error document (`<error code=...>`).
    /// Codes 100 to 102 are account problems (wrong key, suspended).
    #[error("indexer: error {code}: {description}")]
    Indexer {
        /// The Newznab error code.
        code: u32,
        /// The indexer's text.
        description: String,
    },
    /// The XML is not the document asked for.
    #[error("indexer: unexpected answer: {0}")]
    Unexpected(String),
}

impl ParseError {
    /// Whether the indexer refused the API key or the account: Newznab
    /// errors 100 (wrong credentials), 101 (account suspended) and 102 (no
    /// permission). Other codes in the 100s are not about the key (NZBgeek
    /// answers 109 "Invalid User Agent"), so their text is shown as is.
    pub fn is_auth(&self) -> bool {
        matches!(self, ParseError::Indexer { code, .. } if (100..=102).contains(code))
    }

    /// Whether the indexer says a request or download limit is used up
    /// (Newznab errors 500 and 501).
    pub fn is_limit(&self) -> bool {
        matches!(
            self,
            ParseError::Indexer {
                code: 500 | 501,
                ..
            }
        )
    }
}

fn parse(text: &str) -> Result<Document<'_>, ParseError> {
    let options = ParsingOptions {
        allow_dtd: true,
        ..ParsingOptions::default()
    };
    let doc =
        Document::parse_with_options(text, options).map_err(|e| ParseError::Xml(e.to_string()))?;
    let root = doc.root_element();
    if root.tag_name().name() == "error" {
        return Err(ParseError::Indexer {
            code: root
                .attribute("code")
                .and_then(|c| c.trim().parse().ok())
                .unwrap_or(0),
            description: root.attribute("description").unwrap_or("").to_string(),
        });
    }
    Ok(doc)
}

fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children()
        .find(|c| c.is_element() && c.tag_name().name() == name)
}

fn children<'a, 'i: 'a>(
    node: Node<'a, 'i>,
    name: &'a str,
) -> impl Iterator<Item = Node<'a, 'i>> + 'a {
    node.children()
        .filter(move |c| c.is_element() && c.tag_name().name() == name)
}

fn text_of(node: Node<'_, '_>) -> Option<String> {
    let text = node.text()?.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn child_text(node: Node<'_, '_>, name: &str) -> Option<String> {
    child(node, name).and_then(text_of)
}

/// Reads a `t=caps` answer.
pub fn parse_caps(text: &str) -> Result<Caps, ParseError> {
    let doc = parse(text)?;
    let root = doc.root_element();
    if root.tag_name().name() != "caps" {
        return Err(ParseError::Unexpected(format!(
            "<{}> where <caps> was expected",
            root.tag_name().name()
        )));
    }
    let mut caps = Caps {
        server_title: child(root, "server")
            .and_then(|s| s.attribute("title"))
            .map(str::to_string),
        ..Caps::default()
    };
    if let Some(limits) = child(root, "limits") {
        caps.limit_max = limits.attribute("max").and_then(|v| v.trim().parse().ok());
        caps.limit_default = limits
            .attribute("default")
            .and_then(|v| v.trim().parse().ok());
    }
    if let Some(searching) = child(root, "searching") {
        let mode = |name: &str| {
            child(searching, name)
                .map(|m| SearchMode {
                    available: m
                        .attribute("available")
                        .is_some_and(|a| a.trim().eq_ignore_ascii_case("yes")),
                    params: m
                        .attribute("supportedParams")
                        .unwrap_or("q")
                        .split(',')
                        .map(|p| p.trim().to_ascii_lowercase())
                        .filter(|p| !p.is_empty())
                        .collect(),
                })
                .unwrap_or_default()
        };
        caps.search = mode("search");
        caps.tv_search = mode("tv-search");
        caps.movie_search = mode("movie-search");
    }
    if let Some(categories) = child(root, "categories") {
        caps.categories = children(categories, "category")
            .filter_map(|c| category(c, "subcat"))
            .collect();
    }
    Ok(caps)
}

fn category(node: Node<'_, '_>, sub: &str) -> Option<Category> {
    Some(Category {
        id: node.attribute("id")?.trim().parse().ok()?,
        name: node.attribute("name").unwrap_or("").to_string(),
        subcategories: children(node, sub)
            .filter_map(|c| category(c, sub))
            .collect(),
    })
}

/// Reads a result feed (`t=search`, `t=tvsearch`, `t=movie` or the RSS
/// list). An item with no title, or with no way to fetch it (no link, no
/// enclosure, no magnet link), is skipped.
pub fn parse_results(text: &str) -> Result<Vec<IndexerRelease>, ParseError> {
    let doc = parse(text)?;
    let root = doc.root_element();
    if root.tag_name().name() != "rss" {
        return Err(ParseError::Unexpected(format!(
            "<{}> where <rss> was expected",
            root.tag_name().name()
        )));
    }
    let Some(channel) = child(root, "channel") else {
        return Err(ParseError::Unexpected("<rss> has no <channel>".into()));
    };
    Ok(children(channel, "item").filter_map(item).collect())
}

/// The result count a search answer says the indexer holds:
/// `<newznab:response offset=".." total=".."/>` in the channel (Prowlarr and
/// Jackett write it for torznab too). `None` when it is not there or does
/// not read.
pub fn parse_total(text: &str) -> Option<u32> {
    let doc = parse(text).ok()?;
    let channel = child(doc.root_element(), "channel")?;
    child(channel, "response")?
        .attribute("total")?
        .trim()
        .parse()
        .ok()
}

fn item(node: Node<'_, '_>) -> Option<IndexerRelease> {
    // A title can end in `{{password}}`: it is shown and stored in many places, and
    // the NZB or its file name has the password too.
    let (title, _) = crate::engine_usenet::split_name(&child_text(node, "title")?);
    let mut release = IndexerRelease {
        title,
        info_url: child_text(node, "comments").and_then(|c| super::page_url(&c)),
        published: child_text(node, "pubDate").and_then(|d| Timestamp::parse_rfc2822(&d)),
        size: child_text(node, "size").and_then(|s| s.parse().ok()),
        ..IndexerRelease::default()
    };
    let link = child_text(node, "link");
    let enclosure = child(node, "enclosure");
    if let Some(enclosure) = enclosure {
        release.download_url = enclosure
            .attribute("url")
            .map(str::trim)
            .filter(|u| !u.is_empty())
            .map(str::to_string);
        if release.size.is_none() {
            release.size = enclosure
                .attribute("length")
                .and_then(|l| l.trim().parse().ok())
                .filter(|&l| l > 0);
        }
    }
    if release.download_url.is_none() {
        release.download_url = link.clone();
    }
    for c in children(node, "category") {
        if let Some(id) = text_of(c).and_then(|t| t.parse().ok()) {
            push_category(&mut release.categories, id);
        }
    }
    for language in children(node, "language").filter_map(text_of) {
        push_languages(&mut release.languages, &language);
    }
    let mut leechers = None;
    let mut freeleech_tag = false;
    for attr in children(node, "attr") {
        let (Some(name), Some(value)) = (attr.attribute("name"), attr.attribute("value")) else {
            continue;
        };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "size" => release.size = value.parse().ok().or(release.size),
            "grabs" => release.grabs = value.parse().ok(),
            "seeders" => release.seeders = value.parse().ok(),
            "peers" => release.peers = value.parse().ok(),
            "leechers" => leechers = value.parse::<u32>().ok(),
            "infohash" => release.info_hash = Some(value.to_ascii_lowercase()),
            "magneturl" if !value.is_empty() => release.magnet_url = Some(value.to_string()),
            "category" => {
                if let Ok(id) = value.parse() {
                    push_category(&mut release.categories, id);
                }
            }
            "language" => push_languages(&mut release.languages, value),
            "imdb" | "imdbid" => release.imdb_id = imdb(value),
            "tmdbid" | "tmdb" => release.tmdb_id = value.parse().ok().filter(|&v| v > 0),
            "tvdbid" | "tvdb" => release.tvdb_id = value.parse().ok().filter(|&v| v > 0),
            "downloadvolumefactor" => release.download_volume_factor = value.parse().ok(),
            "uploadvolumefactor" => release.upload_volume_factor = value.parse().ok(),
            "tag" => match value.to_ascii_lowercase().as_str() {
                "freeleech" => freeleech_tag = true,
                tag @ ("internal" | "scene" | "nuked") => push_flag(&mut release.flags, tag),
                _ => {}
            },
            _ => {}
        }
    }
    if release.peers.is_none() {
        if let (Some(s), Some(l)) = (release.seeders, leechers) {
            release.peers = Some(s.saturating_add(l));
        }
    }
    if release.info_hash.is_none() {
        release.info_hash = release
            .magnet_url
            .as_deref()
            .and_then(crate::info_hash_of_magnet);
    }
    // Flags from the volume factors, as Sonarr names them.
    const FACTORS: [(f64, &str); 4] = [
        (0.0, "freeleech"),
        (0.25, "freeleech75"),
        (0.5, "halfleech"),
        (0.75, "freeleech25"),
    ];
    let by_factor = release
        .download_volume_factor
        .and_then(|f| FACTORS.iter().find(|(v, _)| *v == f))
        .map(|(_, flag)| *flag);
    if let Some(flag) = by_factor.or(freeleech_tag.then_some("freeleech")) {
        push_flag(&mut release.flags, flag);
    }
    if release.upload_volume_factor == Some(2.0) {
        push_flag(&mut release.flags, "doubleupload");
    }
    release.guid = child_text(node, "guid")
        .or_else(|| link.clone())
        .or_else(|| release.download_url.clone())
        .or_else(|| release.magnet_url.clone())?;
    if release.download_url.is_none() && release.magnet_url.is_none() {
        return None;
    }
    Some(release)
}

fn push_category(list: &mut Vec<u32>, id: u32) {
    if !list.contains(&id) {
        list.push(id);
    }
}

/// Adds the languages of a comma-separated list of names or codes.
fn push_languages(list: &mut Vec<String>, value: &str) {
    for name in value.split(',').filter_map(languagecode::name_of) {
        if !list.iter().any(|l| l == name) {
            list.push(name.to_string());
        }
    }
}

fn push_flag(flags: &mut Vec<String>, flag: &str) {
    if !flags.iter().any(|f| f == flag) {
        flags.push(flag.to_string());
    }
}

/// `tt0133093` from `tt0133093`, `0133093` or `133093`; `None` for zero or
/// junk.
fn imdb(value: &str) -> Option<String> {
    let digits = value
        .strip_prefix("tt")
        .or_else(|| value.strip_prefix("TT"))
        .unwrap_or(value);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u64 = digits.parse().ok()?;
    (n > 0).then(|| format!("tt{n:07}"))
}
