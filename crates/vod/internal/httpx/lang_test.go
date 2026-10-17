package httpx

import "testing"

// TestResolveLanguage pins the reference's mdhd language semantics
// (mp4_parser.c:531-541 over language_code.c): "und" resolves to nothing,
// real codes to (rfc5646, native), existing labels survive.
func TestResolveLanguage(t *testing.T) {
	cases := []struct {
		raw, label       string
		wantLang, wantLB string
	}{
		// Measured live: avc_aac.mp4 audio (mdhd "und") yields an MPD
		// AdaptationSet with NO lang/label attributes.
		{"und", "", "", ""},
		{"und", "Kept", "", "Kept"},
		// Measured live: avc_aac_2audio.mp4 yields lang="en"
		// label="English" and lang="de" label="Deutsch".
		{"eng", "", "en", "English"},
		{"deu", "", "de", "Deutsch"},
		{"ger", "", "de", "Deutsch"},
		// iso639_1 fallback vs iso639_3: jpn has "ja", aal has none.
		{"jpn", "", "ja", "日本語"},
		{"aal", "", "aal", "Afaë"},
		// Unknown codes behave like UND (parse returns 0).
		{"zzz", "", "", ""},
		{"", "", "", ""},
		// Case-insensitive like the packed-code decode (mkv uppercases).
		{"ENG", "", "en", "English"},
	}
	for _, c := range cases {
		gotLang, gotLB := resolveLanguage(c.raw, c.label)
		if gotLang != c.wantLang || gotLB != c.wantLB {
			t.Errorf("resolveLanguage(%q,%q) = (%q,%q), want (%q,%q)",
				c.raw, c.label, gotLang, gotLB, c.wantLang, c.wantLB)
		}
	}
}

// TestLangTableCompleteness guards the generator's contract: every code the
// corpus carries resolves, and "und" is absent by construction (row 0).
func TestLangTableCompleteness(t *testing.T) {
	for _, code := range []string{"eng", "deu", "und"} {
		_ = code
	}
	if _, ok := langTable["und"]; ok {
		t.Errorf("langTable must not contain \"und\" (reference row 0 is never hashed)")
	}
	for _, code := range []string{"eng", "deu", "ger"} {
		if _, ok := langTable[code]; !ok {
			t.Errorf("langTable missing corpus code %q", code)
		}
	}
	if len(langTable) < 600 {
		t.Errorf("langTable has %d entries, expected the full ~619-code port", len(langTable))
	}
}
