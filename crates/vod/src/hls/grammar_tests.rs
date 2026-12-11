fn basename(s: &str) -> &str {
    s.rsplit('/').next().unwrap()
}
fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}
fn nonzero_digits(s: &str) -> bool {
    digits(s) && !s.starts_with('0')
}
fn spec(s: &str, clip: bool) -> bool {
    let mut parts = s.split('-');
    if parts.next() != Some("") {
        return s.is_empty();
    }
    let mut phase = 0;
    for token in parts {
        let (prefix, val) = token.split_at(token.len().min(1));
        match prefix {
            "c" if clip && phase == 0 && nonzero_digits(val) => phase = 1,
            "s" if phase <= 1
                && !val.is_empty()
                && val
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'.') =>
            {
                phase = 2
            }
            "f" if phase <= 1 && nonzero_digits(val) => phase = 2,
            "v" if phase <= 3 && digits(val) => phase = 3,
            "a" if phase <= 4 && digits(val) => phase = 4,
            _ => return false,
        }
    }
    true
}
fn playlist_name(s: &str) -> bool {
    let s = basename(s);
    let Some(s) = s.strip_suffix(".m3u8") else {
        return false;
    };
    for prefix in ["master", "index", "iframes"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return spec(rest, false);
        }
    }
    false
}
fn index_grammar(text: &str) {
    let (mut seq, mut version, mut has_map, mut first) = (None, None, false, None);
    for line in text.lines() {
        if let Some(n) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            seq = Some(n.parse::<u32>().unwrap());
        } else if let Some(n) = line.strip_prefix("#EXT-X-VERSION:") {
            version = Some(n.parse::<u32>().unwrap());
        } else if let Some(uri) = line
            .strip_prefix("#EXT-X-MAP:URI=\"")
            .and_then(|s| s.strip_suffix('"'))
        {
            has_map = true;
            let n = basename(uri)
                .strip_prefix("init")
                .and_then(|s| s.strip_suffix(".mp4"))
                .unwrap();
            assert!(spec(n, true));
        } else if !line.is_empty() && !line.starts_with('#') {
            let name = basename(line);
            let (name, ext) = name.rsplit_once('.').unwrap();
            assert!(["ts", "m4s", "vtt"].contains(&ext));
            let name = name.strip_prefix("seg-").unwrap();
            let count = name.bytes().take_while(|b| b.is_ascii_digit()).count();
            let (number, rest) = name.split_at(count);
            assert!(digits(number));
            let number: u32 = number.parse().unwrap();
            assert!(number >= 1);
            assert!(spec(rest, false));
            if first.is_none() {
                first = Some(number);
            }
            if ext == "m4s" {
                assert!(has_map);
            }
        }
    }
    if first.is_some() {
        assert_eq!(first, seq);
    }
    if has_map {
        assert_eq!(version, Some(6));
    }
    for tag in [
        "EXT-X-DISCONTINUITY-SEQUENCE",
        "PROGRAM-DATE-TIME",
        "INDEPENDENT-SEGMENTS",
    ] {
        assert!(!text.contains(tag));
    }
}
fn master_grammar(text: &str) {
    for line in text.lines() {
        if line.starts_with("#EXT-X-STREAM-INF:") {
            for s in ["PROGRAM-ID=1", "BANDWIDTH=", "CODECS=\""] {
                assert!(line.contains(s));
            }
            if let Some(rest) = line.split("RESOLUTION=").nth(1) {
                let v = rest.split(',').next().unwrap();
                let (w, h) = v.split_once('x').unwrap();
                assert!(digits(w) && digits(h));
            }
            if let Some(rest) = line.split("FRAME-RATE=").nth(1) {
                let v = rest.split(',').next().unwrap();
                let (a, b) = v.split_once('.').unwrap();
                assert!(digits(a) && digits(b) && b.len() == 3);
            }
        } else if line.starts_with("#EXT-X-I-FRAME-STREAM-INF:") {
            let uri = line
                .split("URI=\"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap();
            assert!(playlist_name(uri) && basename(uri).starts_with("iframes-"));
        } else if !line.is_empty() && !line.starts_with('#') {
            assert!(playlist_name(line));
        }
    }
}
