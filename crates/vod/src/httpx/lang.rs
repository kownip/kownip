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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolve_languages() {
        for (raw, label, want) in [
            ("und", "", ("", "")),
            ("und", "Kept", ("", "Kept")),
            ("eng", "", ("en", "English")),
            ("deu", "", ("de", "Deutsch")),
            ("ger", "", ("de", "Deutsch")),
            ("jpn", "", ("ja", "日本語")),
            ("aal", "", ("aal", "Afaë")),
            ("zzz", "", ("", "")),
            ("", "", ("", "")),
            ("ENG", "", ("en", "English")),
        ] {
            assert_eq!(resolve_language(raw, label), want);
        }
    }
    #[test]
    fn language_table_is_complete_and_sorted() {
        assert!(LANG_TABLE.len() >= 600);
        assert!(LANG_TABLE.windows(2).all(|w| w[0].0 < w[1].0));
        for code in ["eng", "deu", "ger"] {
            assert!(LANG_TABLE.binary_search_by_key(&code, |x| x.0).is_ok());
        }
        assert!(LANG_TABLE.binary_search_by_key(&"und", |x| x.0).is_err());
    }
}
