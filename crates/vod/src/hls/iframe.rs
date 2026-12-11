use super::*;
#[derive(Clone, Debug, Default)]
pub struct IframeEntry {
    pub segment_index: u32,
    pub duration_ms: u32,
    pub offset: u64,
    pub size: u64,
}
pub struct IframeParams<'a> {
    pub conf: &'a Config,
    pub target_duration: u32,
    pub tracks: &'a [Option<&'a Track>],
    pub multi_seq: bool,
    pub entries: &'a [IframeEntry],
}
pub fn build_iframe_playlist(p: &IframeParams<'_>) -> Vec<u8> {
    let mut out=format!("#EXTM3U\n#EXT-X-TARGETDURATION:{}\n#EXT-X-VERSION:4\n#EXT-X-MEDIA-SEQUENCE:1\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-I-FRAMES-ONLY\n",p.target_duration);
    let suffix = format!("{}.ts\n", tracks_spec(p.tracks, p.multi_seq));
    for e in p.entries {
        out.push_str(&format!(
            "#EXTINF:{},\n#EXT-X-BYTERANGE:{}@{}\n",
            format_double(e.duration_ms, 1000),
            e.size,
            e.offset
        ));
        out.push_str(&segment_name(
            "",
            &p.conf.segment_prefix,
            e.segment_index,
            &suffix,
        ));
    }
    out.push_str("#EXT-X-ENDLIST\n");
    out.into_bytes()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn playlist_and_empty() {
        let conf = Config::default();
        let v = Track {
            media_type: MediaType::Video,
            ..Default::default()
        };
        let a = Track {
            media_type: MediaType::Audio,
            ..Default::default()
        };
        let entries = [
            IframeEntry {
                segment_index: 0,
                duration_ms: 1000,
                offset: 376,
                size: 16920,
            },
            IframeEntry {
                segment_index: 1,
                duration_ms: 1021,
                offset: 376,
                size: 19928,
            },
        ];
        let tracks = [Some(&v), Some(&a)];
        let p = IframeParams {
            conf: &conf,
            target_duration: 4,
            tracks: &tracks,
            multi_seq: false,
            entries: &entries,
        };
        assert_eq!(build_iframe_playlist(&p),b"#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-VERSION:4\n#EXT-X-MEDIA-SEQUENCE:1\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-I-FRAMES-ONLY\n#EXTINF:1.000,\n#EXT-X-BYTERANGE:16920@376\nseg-1-v1-a1.ts\n#EXTINF:1.021,\n#EXT-X-BYTERANGE:19928@376\nseg-2-v1-a1.ts\n#EXT-X-ENDLIST\n");
        let p = IframeParams {
            conf: &conf,
            target_duration: 4,
            tracks: &[],
            multi_seq: false,
            entries: &[],
        };
        assert_eq!(build_iframe_playlist(&p),b"#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-VERSION:4\n#EXT-X-MEDIA-SEQUENCE:1\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-I-FRAMES-ONLY\n#EXT-X-ENDLIST\n");
    }
}
