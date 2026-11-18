use super::*;

pub fn tracks_spec(tracks: &[Option<&Track>], multi_seq: bool) -> String {
    let mut result = String::new();
    let mut last_seq = None;
    let mut token = "";
    for t in tracks.iter().flatten() {
        if token.is_empty() {
            token = &t.transcode_token;
        }
        if multi_seq && last_seq != Some(t.sequence_index) {
            last_seq = Some(t.sequence_index);
            if !t.sequence_id.is_empty() && t.sequence_id.len() < 10 {
                result.push_str("-s");
                result.push_str(&t.sequence_id);
            } else {
                result.push_str(&format!("-f{}", t.sequence_index.wrapping_add(1)));
            }
        }
        let typ = match t.media_type {
            MediaType::Video => 'v',
            MediaType::Audio => 'a',
            MediaType::Subtitle if t.embedded_subtitle => 't',
            _ => continue,
        };
        result.push('-');
        result.push(typ);
        result.push_str(&t.index.wrapping_add(1).to_string());
    }
    if !token.is_empty() {
        result.push('-');
        result.push_str(token);
    }
    result
}
pub fn segment_name(base: &str, prefix: &str, index: u32, suffix: &str) -> String {
    format!("{base}{prefix}-{}{suffix}", index.wrapping_add(1))
}
pub fn clip_spec(index: u32) -> String {
    format!("-c{index}")
}
pub fn index_url(
    prefix: &str,
    tracks: &[Option<&Track>],
    multi_seq: bool,
    base: &str,
    set_uri: &str,
) -> String {
    let mut out = base.to_owned();
    if !base.is_empty() && !base.ends_with('/') {
        let main = tracks.iter().flatten().next().copied();
        let sub = main
            .filter(|t| t.media_type == MediaType::Video)
            .and_then(|_| {
                tracks
                    .iter()
                    .flatten()
                    .find(|t| t.media_type == MediaType::Audio)
                    .copied()
            });
        if let Some(main) =
            main.filter(|t| !t.file_uri.is_empty() && sub.is_none_or(|s| s.file_uri == t.file_uri))
        {
            out.push_str(&main.file_uri);
        } else {
            out.push_str(set_uri);
        }
        out.push('/');
    }
    out.push_str(prefix);
    out.push_str(&tracks_spec(tracks, multi_seq));
    out.push_str(".m3u8");
    out
}
