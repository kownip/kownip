// Package registry matches a search query against small in-memory lists of
// named entries (settings and pages), for the in-app and admin searches
// (search decision Q2). Names and labels match by word prefix or with a typo;
// descriptions match the same way but rank lower. Values are never searched.
package registry

import (
	"sort"
	"strings"
	"unicode"

	"golang.org/x/text/unicode/norm"
)

// Entry is one searchable item.
type Entry struct {
	Kind        string // "setting" or "page"
	Name        string // dotted key, for example admin.settings.search.online_per_minute
	Label       string
	Description string
	Page        string // the page the entry lives on
}

// Field names a Match reports.
const (
	FieldLabel       = "label"
	FieldName        = "name"
	FieldDescription = "description"
)

// Match is one entry the query matched. Lower Score is better.
type Match struct {
	Entry
	Score   int
	Matched string // FieldLabel, FieldName or FieldDescription
	Typo    bool   // matched only with a typo
}

// Search returns the entries every query word matches, best first: label or
// name before description, exact prefixes before typos, then by label.
func Search(entries []Entry, query string) []Match {
	tokens := words(query)
	if len(tokens) == 0 {
		return nil
	}
	var out []Match
	for _, e := range entries {
		label := append(words(e.Label), words(strings.ReplaceAll(e.Name, "_", " "))...)
		if ok, typo := allMatch(tokens, label); ok {
			out = append(out, Match{Entry: e, Score: score(0, typo), Matched: matchedTitle(tokens, e), Typo: typo})
			continue
		}
		if ok, typo := allMatch(tokens, append(label, words(e.Description)...)); ok {
			out = append(out, Match{Entry: e, Score: score(2, typo), Matched: FieldDescription, Typo: typo})
		}
	}
	sort.SliceStable(out, func(i, j int) bool {
		if out[i].Score != out[j].Score {
			return out[i].Score < out[j].Score
		}
		if out[i].Label != out[j].Label {
			return out[i].Label < out[j].Label
		}
		return out[i].Name < out[j].Name
	})
	return out
}

func score(base int, typo bool) int {
	if typo {
		return base + 1
	}
	return base
}

func matchedTitle(tokens []string, e Entry) string {
	if ok, _ := allMatch(tokens, words(e.Label)); ok {
		return FieldLabel
	}
	return FieldName
}

// allMatch reports whether every token matches some word, and whether any
// needed a typo.
func allMatch(tokens, ws []string) (ok, typo bool) {
	for _, t := range tokens {
		exact, fuzzy := false, false
		for _, w := range ws {
			if strings.HasPrefix(w, t) {
				exact = true
				break
			}
			if !fuzzy && typoMatch(t, w) {
				fuzzy = true
			}
		}
		if !exact && !fuzzy {
			return false, false
		}
		if !exact {
			typo = true
		}
	}
	return true, typo
}

// typoMatch reports whether t is within the allowed edit distance of w or of
// w's prefix of t's length: none below 4 runes, 1 up to 7, 2 from 8. Words of
// fewer than 5 runes never take a typo, so "usres" finds "users" but not
// "uses".
func typoMatch(t, w string) bool {
	tr, wr := []rune(t), []rune(w)
	if len(wr) < 5 {
		return false
	}
	allowed := 0
	switch {
	case len(tr) >= 8:
		allowed = 2
	case len(tr) >= 4:
		allowed = 1
	}
	if allowed == 0 {
		return false
	}
	if distance(tr, wr) <= allowed {
		return true
	}
	if len(wr) > len(tr) {
		return distance(tr, wr[:len(tr)]) <= allowed
	}
	return false
}

// distance is the optimal string alignment distance (Levenshtein plus
// adjacent transpositions).
func distance(a, b []rune) int {
	d := make([][]int, len(a)+1)
	for i := range d {
		d[i] = make([]int, len(b)+1)
		d[i][0] = i
	}
	for j := range d[0] {
		d[0][j] = j
	}
	for i := 1; i <= len(a); i++ {
		for j := 1; j <= len(b); j++ {
			cost := 1
			if a[i-1] == b[j-1] {
				cost = 0
			}
			d[i][j] = min(d[i-1][j]+1, d[i][j-1]+1, d[i-1][j-1]+cost)
			if i > 1 && j > 1 && a[i-1] == b[j-2] && a[i-2] == b[j-1] {
				d[i][j] = min(d[i][j], d[i-2][j-2]+1)
			}
		}
	}
	return d[len(a)][len(b)]
}

// words folds s (case, accents) and splits it on everything that is not a
// letter or digit.
func words(s string) []string {
	var b strings.Builder
	for _, r := range norm.NFD.String(s) {
		switch {
		case unicode.Is(unicode.Mn, r), r == '\'':
		case unicode.IsLetter(r) || unicode.IsDigit(r):
			b.WriteRune(unicode.ToLower(r))
		default:
			b.WriteByte(' ')
		}
	}
	return strings.Fields(b.String())
}
