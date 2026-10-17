// Language resolution: the reference's language table as the serving path
// sees it.
//
// Port of the mp4 mdhd language handling (mp4_parser_parse_mdhd_atom,
// reference/nginx-vod-module/vod/mp4/mp4_parser.c:531-541) combined with the
// table it resolves through (lang_parse_iso639_3_code +
// lang_get_rfc_5646_name + lang_get_native_name,
// reference/nginx-vod-module/vod/language_code.c:106,135,141):
//
//	tags->language = lang_parse_iso639_3_code(language);
//	if (tags->language != 0)
//	{
//		tags->lang_str = rfc5646(tags->language);   // iso639_1, else iso639_3
//		if (tags->label.len == 0)
//			tags->label = native_name(tags->language);
//	}
//
// Two load-bearing details (both measured against the reference's MPD for
// avc_aac.mp4 and avc_aac_2audio.mp4):
//   - "und" never resolves: UND is row 0 of languages_x.h and the hash-init
//     loop starts at i=1, so lang_parse("und") returns 0 and lang_str/label
//     stay EMPTY (the MPD then uses the no-lang AdaptationSet header).
//   - real codes resolve to the SHORT rfc5646 form plus the native label
//     ("eng" -> "en"/"English", "deu"/"ger" -> "de"/"Deutsch").
//
// The demuxers (internal/mp4 unpackISO6392, internal/mkv) keep the raw
// 3-letter code — the table port is deferred there — so the engine applies
// this resolution in ServeTracks, the single funnel every request's tracks
// pass through. Labels that already exist (MKV track names, JSON mappings)
// are preserved, exactly like the C's `if (label.len == 0)` guard.
//
// Regenerating lang_table.go: parse LANG(<id>, <639-1>, <639-2b>, <639-3>,
// <name>, <native>) rows from reference/nginx-vod-module/vod/languages_x.h,
// skipping row 0, and index every non-NULL 639-3/639-2b code to
// (639-1 or 639-3, native). The C build fails on a hash collision, so the
// generator must assert the map has no conflicting duplicate key.
package httpx

import "strings"

// resolveLanguage ports the mp4_parser.c:531-541 language block for one raw
// 3-letter code as kept by the demuxers. It returns the (langStr, label) the
// reference would have stored: empty strings for unresolvable codes
// ("und" included), the rfc5646 short name plus the native label otherwise.
// A pre-existing label is kept (the C only fills an empty one); pass "" when
// the track has none.
func resolveLanguage(raw, label string) (langStr, outLabel string) {
	entry, ok := langTable[strings.ToLower(raw)]
	if !ok {
		return "", label
	}
	if label == "" {
		label = entry[1]
	}
	return entry[0], label
}
