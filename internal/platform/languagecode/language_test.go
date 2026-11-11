package languagecode

import "testing"

func TestNormalize(t *testing.T) {
	for input, want := range map[string]string{"eng": "en", "EN-us": "en", "jpn": "ja", "fre": "fr", "fra": "fr", "deu": "de", "nld": "nl", "und": "", "": ""} {
		if got := Normalize(input); got != want {
			t.Errorf("Normalize(%q) = %q, want %q", input, got, want)
		}
	}
}
