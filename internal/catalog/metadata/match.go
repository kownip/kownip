package metadata

import (
	"sort"
	"strings"
	"unicode"
)

// foldDiacritics maps common accented Latin letters to ASCII. The stdlib has
// no normaliser, so this covers what movie titles use.
var foldDiacritics = strings.NewReplacer(
	"à", "a", "á", "a", "â", "a", "ã", "a", "ä", "a", "å", "a", "ā", "a", "ă", "a", "ą", "a",
	"ç", "c", "ć", "c", "č", "c",
	"ď", "d", "đ", "d",
	"è", "e", "é", "e", "ê", "e", "ë", "e", "ē", "e", "ė", "e", "ę", "e", "ě", "e",
	"ì", "i", "í", "i", "î", "i", "ï", "i", "ī", "i", "ı", "i",
	"ł", "l", "ľ", "l",
	"ñ", "n", "ń", "n", "ň", "n",
	"ò", "o", "ó", "o", "ô", "o", "õ", "o", "ö", "o", "ø", "o", "ō", "o", "ő", "o",
	"ř", "r",
	"ś", "s", "š", "s", "ş", "s", "ș", "s",
	"ť", "t", "ț", "t",
	"ù", "u", "ú", "u", "û", "u", "ü", "u", "ū", "u", "ů", "u", "ű", "u",
	"ý", "y", "ÿ", "y",
	"ź", "z", "ż", "z", "ž", "z",
	"ß", "ss", "æ", "ae", "œ", "oe",
)

// normalizeTitle makes titles comparable: case, accents, punctuation and
// "&" vs "and" must not make two spellings of one title differ.
func normalizeTitle(s string) string {
	s = foldDiacritics.Replace(strings.ToLower(s))
	s = strings.ReplaceAll(s, "&", " and ")
	var b strings.Builder
	for _, r := range s {
		switch {
		case unicode.IsLetter(r) || unicode.IsDigit(r):
			b.WriteRune(r)
		case r == '\'' || r == '’':
			// "Ocean's" must equal "Oceans", not "Ocean s".
		default:
			b.WriteByte(' ')
		}
	}
	return strings.Join(strings.Fields(b.String()), " ")
}

func yearsAgree(a, b int) bool {
	if a == 0 || b == 0 {
		return true
	}
	d := a - b
	return d >= -1 && d <= 1
}

// chooseCandidate picks the acceptable candidate for q, or false. Acceptable
// means equal normalised titles and agreeing years. Among those: exact year,
// then popularity, then the provider's order. It never falls back to the
// first result, because a wrong match is worse than none.
func chooseCandidate(q Query, cands []Candidate) (Candidate, bool) {
	want := normalizeTitle(q.Title)
	if want == "" {
		return Candidate{}, false
	}
	var ok []Candidate
	for _, c := range cands {
		if c.ExternalID != "" && normalizeTitle(c.Title) == want && yearsAgree(q.Year, c.Year) {
			ok = append(ok, c)
		}
	}
	if len(ok) == 0 {
		return Candidate{}, false
	}
	exact := func(c Candidate) bool { return q.Year != 0 && c.Year == q.Year }
	sort.SliceStable(ok, func(i, j int) bool {
		if ei, ej := exact(ok[i]), exact(ok[j]); ei != ej {
			return ei
		}
		return ok[i].Popularity > ok[j].Popularity
	})
	return ok[0], true
}

// sortTitle lowercases title and drops a leading article. Private copy of
// scan.SortTitle, which features may not import.
func sortTitle(title string) string {
	t := strings.ToLower(strings.TrimSpace(title))
	for _, article := range []string{"the ", "a ", "an "} {
		if rest, ok := strings.CutPrefix(t, article); ok && rest != "" {
			return rest
		}
	}
	return t
}
