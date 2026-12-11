use super::lang_table::LANG_TABLE;

pub fn resolve_language<'a>(raw: &str, label: &'a str) -> (&'static str, &'a str) {
    let key = raw.to_lowercase();
    if let Ok(i) = LANG_TABLE.binary_search_by(|entry| entry.0.cmp(key.as_str())) {
        let (_, lang, native) = LANG_TABLE[i];
        (lang, if label.is_empty() { native } else { label })
    } else {
        ("", label)
    }
}
