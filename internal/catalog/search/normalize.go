package search

import (
	"regexp"
	"strconv"
	"strings"
	"unicode"

	"golang.org/x/text/unicode/norm"
)

// Text is folded in Go, both when it is indexed and when it is queried, so
// SQLite and Postgres see the same tokens and need no unaccent or collation
// support of their own. Folding lowercases, strips diacritics (NFD, then drop
// the combining marks), deletes apostrophes so "Ocean's" is one word, and
// turns every other non-letter, non-digit rune into a separator.

// fold returns s lowercased, without diacritics, with apostrophes removed and
// every run of other separators collapsed into one space.
func fold(s string) string {
	var b strings.Builder
	b.Grow(len(s))
	space := true // drop leading separators
	for _, r := range norm.NFD.String(s) {
		switch {
		case unicode.Is(unicode.Mn, r):
			continue
		case isApostrophe(r):
			continue
		case unicode.IsLetter(r) || unicode.IsDigit(r):
			b.WriteRune(unicode.ToLower(r))
			space = false
		default:
			if !space {
				b.WriteByte(' ')
				space = true
			}
		}
	}
	return strings.TrimRight(b.String(), " ")
}

func isApostrophe(r rune) bool {
	return r == '\'' || r == '’' || r == 'ʼ' || r == '`'
}

// words splits folded text into its words.
func words(folded string) []string { return strings.Fields(folded) }

// joinedWords folds each whitespace-separated word of s on its own and drops
// the separators inside it, so "Spider-Man" gives "spiderman" and "WALL·E"
// gives "walle". Words that had no inner separator are left out, since fold
// already yields them.
func joinedWords(s string) []string {
	var out []string
	for _, w := range strings.Fields(s) {
		f := fold(w)
		if !strings.Contains(f, " ") {
			continue
		}
		out = append(out, strings.ReplaceAll(f, " ", ""))
	}
	return out
}

// compact is folded text without any separator: "spider man" -> "spiderman".
func compact(folded string) string { return strings.ReplaceAll(folded, " ", "") }

// titleText is what a title contributes to the full-text index: its folded
// words plus the separator-free variant of each hyphenated or dotted word.
func titleText(title string) string {
	f := fold(title)
	if j := joinedWords(title); len(j) > 0 {
		return f + " " + strings.Join(j, " ")
	}
	return f
}

// parsedQuery is a user query reduced to what the engines need. Raw input
// never reaches MATCH or to_tsquery: only Tokens do, and they hold nothing
// but letters and digits.
type parsedQuery struct {
	Folded  string   // the whole query folded, SxxEyy removed
	Compact string   // Folded without separators
	Tokens  []string // words of Folded, each matched as a prefix
	Year    int      // a 4-digit token between 1880 and 2100, as a ranking hint; 0 = none
	Season  int      // from SxxEyy; 0 = none
	Episode int      // from SxxEyy; 0 = none
	HasSxE  bool
}

var sxeRe = regexp.MustCompile(`(?i)\bs(\d{1,2})\s?e(\d{1,4})\b`)

func parseQuery(raw string) parsedQuery {
	var p parsedQuery
	if m := sxeRe.FindStringSubmatchIndex(raw); m != nil {
		p.Season, _ = strconv.Atoi(raw[m[2]:m[3]])
		p.Episode, _ = strconv.Atoi(raw[m[4]:m[5]])
		p.HasSxE = true
		raw = raw[:m[0]] + " " + raw[m[1]:]
	}
	p.Folded = fold(raw)
	p.Compact = compact(p.Folded)
	p.Tokens = words(p.Folded)
	for _, t := range p.Tokens {
		if len(t) != 4 {
			continue
		}
		if y, err := strconv.Atoi(t); err == nil && y >= 1880 && y <= 2100 {
			p.Year = y
			break
		}
	}
	return p
}

// empty reports whether the query has nothing to match on.
func (p parsedQuery) empty() bool { return len(p.Tokens) == 0 && !p.HasSxE }

// escapeLike quotes the LIKE metacharacters so they match literally. Folded
// text has no % or _, but the escape keeps the pattern safe regardless.
func escapeLike(s string) string {
	r := strings.NewReplacer(`\`, `\\`, `%`, `\%`, `_`, `\_`)
	return r.Replace(s)
}
