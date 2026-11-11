// Package languagecode normalizes track languages consistently for discovery and playback.
package languagecode

import (
	"strings"

	"golang.org/x/text/language"
)

// Normalize folds ISO language aliases and ignores regional or script suffixes.
// Empty and undetermined languages are not useful for track selection.
func Normalize(code string) string {
	code = strings.ToLower(strings.TrimSpace(strings.ReplaceAll(code, "_", "-")))
	if code == "" || code == "und" || code == "zxx" || strings.HasPrefix(code, "und-") || strings.HasPrefix(code, "zxx-") {
		return ""
	}
	tag, err := language.Parse(code)
	if err == nil {
		base, _ := tag.Base()
		code = base.String()
	} else if i := strings.IndexByte(code, '-'); i > 0 {
		code = code[:i]
	}
	if code == "und" || code == "zxx" {
		return ""
	}
	return code
}
