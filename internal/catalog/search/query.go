package search

import (
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"strconv"
	"strings"
	"unicode"

	"github.com/kownip/moss/internal/catalog"
)

// Kinds searchable through Search.
const (
	KindMovie   = catalog.OwnerMovie
	KindSeries  = catalog.OwnerSeries
	KindEpisode = catalog.OwnerEpisode
	KindLibrary = catalog.IndexLibrary
)

// AllKinds lists the kinds Search returns when the caller names none.
var AllKinds = []string{KindMovie, KindSeries, KindEpisode, KindLibrary}

// Match tiers, best first.
const (
	TierExact       = 0 // the whole title equals the query
	TierTitlePrefix = 1 // the title starts with the query
	TierWordPrefix  = 2 // every query word starts a word of the title
	TierOther       = 3 // matched in another field
)

// Scope is the part of the catalog the caller may see. It is the one access
// predicate of a search, applied in SQL before LIMIT so pages and cursors
// never count hidden rows. New access scopes extend it with a predicate.
type Scope struct {
	All       bool     // every library
	Libraries []string // the visible libraries when All is false
}

// Query is one page request.
type Query struct {
	Text      string
	Kinds     []string // nil = AllKinds; unknown kinds match nothing
	LibraryID string   // "" = every library in Scope
	Scope     Scope
	After     *Cursor
	Limit     int
}

// Cursor is a position in the ranked order. Every field is part of the order,
// the last two make it total.
type Cursor struct {
	Group     int     `json:"g"`
	Tier      int     `json:"t"`
	Discovery int     `json:"d"`
	KindRank  int     `json:"w"`
	YearMiss  int     `json:"y"`
	Rank      float64 `json:"r"`
	SortTitle string  `json:"s"`
	Kind      string  `json:"k"`
	RefID     string  `json:"i"`
}

// Segment is a piece of a snippet; Match marks the words that matched.
type Segment struct {
	Text  string `json:"text"`
	Match bool   `json:"match"`
}

// Hit is one search result.
type Hit struct {
	Kind        string
	ID          string
	Title       string
	LibraryID   string
	LibraryName string
	ParentID    string // the series of an episode
	ParentTitle string
	Year        int
	Season      int
	Episode     int
	Tier        int
	Matched     string    // the field the query matched, see the Field constants
	Snippet     []Segment // for matches outside the title; nil otherwise
	Poster      bool      // a poster (or an episode thumb) exists
	ParentArt   bool      // an episode without a thumb whose series has a poster

	// Discovery hits are titles_metadata rows no visible library holds: ID is
	// the metadata row's id, LibraryID is empty, PosterURL is the provider's.
	Discovery  bool
	Provider   string
	ProviderID string
	PosterURL  string

	cursor Cursor
}

// Page is one page of hits; Next is nil on the last page.
type Page struct {
	Hits []Hit
	Next *Cursor
}

func knownKind(k string) bool {
	for _, a := range AllKinds {
		if a == k {
			return true
		}
	}
	return false
}

// ftsMatch is the FTS5 MATCH expression for the tokens: each one a quoted
// prefix term, all required, limited to the given columns.
func ftsMatch(tokens []string, columns string) string {
	terms := make([]string, len(tokens))
	for i, t := range tokens {
		terms[i] = `"` + strings.ReplaceAll(t, `"`, `""`) + `"*`
	}
	return "{" + columns + "} : (" + strings.Join(terms, " AND ") + ")"
}

// tsQuery is the Postgres to_tsquery text for the tokens: each one a prefix
// term limited to the given weights. Tokens hold only letters and digits, so
// they cannot carry tsquery operators.
func tsQuery(tokens []string, weights string) string {
	terms := make([]string, len(tokens))
	for i, t := range tokens {
		terms[i] = "'" + strings.ReplaceAll(t, "'", "''") + "':*" + weights
	}
	return strings.Join(terms, " & ")
}

// TitleMatch implements catalog.Indexer: a subquery of the ids of the
// library's titles of ownerKind whose title matches search by token prefix.
// A search with no letters or digits matches nothing.
func (x *Index) TitleMatch(ownerKind, libraryID, search string) (string, []any) {
	tokens := words(fold(search)) // SxxEyy is plain text here
	if len(tokens) == 0 {
		return "SELECT ref_id FROM search_docs WHERE 1 = 0", nil
	}
	if x.pg {
		return `SELECT ref_id FROM search_docs
			WHERE tsv_title @@ to_tsquery('simple', ?) AND kind = ? AND library_id = ?`,
			[]any{tsQuery(tokens, ""), ownerKind, libraryID}
	}
	return `SELECT d.ref_id FROM search_title_fts JOIN search_docs d ON d.doc_id = search_title_fts.rowid
		WHERE search_title_fts MATCH ? AND d.kind = ? AND d.library_id = ?`,
		[]any{ftsMatch(tokens, "title"), ownerKind, libraryID}
}

// Search returns one page of hits for q. The order is: titles before
// libraries; then the match tier; then movies and series before episodes;
// then titles whose year is a 4-digit year in the query; then a score (the
// shorter title within the exact and title-prefix tiers, the engine's
// relevance within the others); then sort title, kind and id.
//
// The query runs as phases that follow that order, each a slice of it with
// its own cheap source, and stops once the page is full. The title-prefix
// tiers come from a B-tree range on the folded title, the word-prefix tier
// from a full-text index of titles alone, and only the last tier from the
// full-text index of every field, so a two-letter prefix that occurs in most
// overviews costs nothing until a client pages past the title matches.
func (x *Index) Search(ctx context.Context, q Query) (Page, error) {
	p := parseQuery(q.Text)
	if p.empty() || q.Limit <= 0 {
		return Page{}, nil
	}
	// A caller who can see no library still sees discovery hits, which claim
	// nothing about the server (decision Q1a).
	noLibraries := !q.Scope.All && len(q.Scope.Libraries) == 0
	kinds := AllKinds
	if q.Kinds != nil {
		kinds = nil
		for _, k := range q.Kinds {
			if knownKind(k) {
				kinds = append(kinds, k)
			}
		}
	}
	if p.HasSxE {
		// A season and episode number can only name an episode.
		kinds = intersect(kinds, []string{KindEpisode})
	}
	if len(kinds) == 0 {
		return Page{}, nil
	}

	var hits []Hit
	started := q.After == nil
	// A library filter names owned titles only.
	for _, ph := range phases(p, kinds, q.LibraryID == "") {
		if noLibraries && ph.discovery == 0 {
			continue
		}
		var after *Cursor
		if !started {
			if !ph.holds(*q.After) {
				continue
			}
			started, after = true, q.After
		}
		got, err := x.runPhase(ctx, q, p, ph, after, q.Limit+1-len(hits))
		if err != nil {
			return Page{}, err
		}
		hits = append(hits, got...)
		if len(hits) > q.Limit {
			break
		}
	}

	var page Page
	if len(hits) > q.Limit {
		hits = hits[:q.Limit]
		next := hits[len(hits)-1].cursor
		page.Next = &next
	}
	if err := x.markArt(ctx, hits); err != nil {
		return Page{}, err
	}
	page.Hits = hits
	return page, nil
}

// Phase sources.
const (
	sourcePrefix = iota // tiers 0-1, B-tree range on the folded title
	sourceWords         // tier 2, the title full-text index
	sourceOther         // tier 3, the full-text index of every field
	sourceSxE           // tier 3, an SxxEyy query with no words
)

// phase is one slice of the ranked order: a group, a source (which fixes the
// tiers) and a kind rank.
type phase struct {
	group, kindRank int
	discovery       int // 1 for titles_metadata rows no visible library holds
	source          int
	kinds           []string
}

// holds reports whether c lies inside the phase.
func (ph phase) holds(c Cursor) bool {
	if c.Group != ph.group || c.KindRank != ph.kindRank || c.Discovery != ph.discovery {
		return false
	}
	switch ph.source {
	case sourcePrefix:
		return c.Tier <= TierTitlePrefix
	case sourceWords:
		return c.Tier == TierWordPrefix
	default:
		return c.Tier == TierOther
	}
}

// phases lists the phases of a query in ranked order.
func phases(p parsedQuery, kinds []string, discovery bool) []phase {
	type group struct {
		group, kindRank, discovery int
		kinds                      []string
	}
	all := []group{
		{0, 0, 0, []string{KindMovie, KindSeries}},
		{0, 1, 0, []string{KindEpisode}},
		{0, 0, 1, []string{KindMovie, KindSeries}},
		{1, 0, 0, []string{KindLibrary}},
	}
	if !discovery || p.HasSxE {
		all = append(all[:2], all[3])
	}
	var groups []group
	for _, g := range all {
		if g.kinds = intersect(g.kinds, kinds); len(g.kinds) > 0 {
			groups = append(groups, g)
		}
	}
	sources := []int{sourcePrefix, sourceWords, sourceOther}
	if len(p.Tokens) == 0 {
		sources = []int{sourceSxE}
	}
	var out []phase
	for _, grp := range []int{0, 1} {
		for _, src := range sources {
			for _, g := range groups {
				if g.group == grp {
					out = append(out, phase{group: g.group, kindRank: g.kindRank, discovery: g.discovery, source: src, kinds: g.kinds})
				}
			}
		}
	}
	return out
}

func intersect(a, b []string) []string {
	var out []string
	for _, k := range a {
		if containsKind(b, k) {
			out = append(out, k)
		}
	}
	return out
}

// prefixEnd returns the smallest string greater than every string that
// starts with s, in byte (and so code point) order: s with its last rune
// incremented. ok is false when there is none.
func prefixEnd(s string) (string, bool) {
	r := []rune(s)
	if len(r) == 0 || r[len(r)-1] >= unicode.MaxRune {
		return "", false
	}
	r[len(r)-1]++
	if r[len(r)-1] >= 0xD800 && r[len(r)-1] <= 0xDFFF {
		r[len(r)-1] = 0xE000
	}
	return string(r), true
}

func (x *Index) runPhase(ctx context.Context, q Query, p parsedQuery, ph phase, after *Cursor, limit int) ([]Hit, error) {
	var (
		args []any
		sel  strings.Builder
	)
	collate := ""
	if x.pg {
		collate = ` COLLATE "C"`
	}

	// Tier.
	if len(p.Tokens) == 0 {
		sel.WriteString(strconv.Itoa(TierOther) + " AS tier")
	} else {
		sel.WriteString(`CASE
			WHEN d.norm_title = ? OR d.compact_title = ? THEN 0
			WHEN d.norm_title LIKE ? ESCAPE '\' OR d.compact_title LIKE ? ESCAPE '\' THEN 1
			WHEN `)
		args = append(args, p.Folded, p.Compact, escapeLike(p.Folded)+"%", escapeLike(p.Compact)+"%")
		for i, t := range p.Tokens {
			if i > 0 {
				sel.WriteString(" AND ")
			}
			sel.WriteString(`d.title_words LIKE ? ESCAPE '\'`)
			args = append(args, "% "+escapeLike(t)+"%")
		}
		sel.WriteString(" THEN 2 ELSE 3 END AS tier")
	}
	fmt.Fprintf(&sel, ", %d AS grp, %d AS disc, %d AS kind_rank", ph.group, ph.discovery, ph.kindRank)
	if p.Year > 0 {
		sel.WriteString(", CASE WHEN d.year = ? THEN 0 ELSE 1 END AS year_miss")
		args = append(args, p.Year)
	} else {
		sel.WriteString(", 0 AS year_miss")
	}

	// Source and score.
	var (
		from  = "search_docs d"
		where []string
		tiers string // condition on h.tier
	)
	switch ph.source {
	case sourcePrefix:
		sel.WriteString(", CAST(LENGTH(d.norm_title) AS DOUBLE PRECISION) AS rank")
		var ranges []string
		for _, pre := range []struct{ col, val string }{{"d.norm_title", p.Folded}, {"d.compact_title", p.Compact}} {
			if end, ok := prefixEnd(pre.val); ok {
				ranges = append(ranges, "("+pre.col+collate+" >= ? AND "+pre.col+collate+" < ?)")
				args = append(args, pre.val, end)
			} else {
				ranges = append(ranges, pre.col+` LIKE ? ESCAPE '\'`)
				args = append(args, escapeLike(pre.val)+"%")
			}
		}
		where = append(where, "("+strings.Join(ranges, " OR ")+")")
		tiers = "h.tier <= 1"
	case sourceWords:
		if x.pg {
			tsq := tsQuery(p.Tokens, "")
			sel.WriteString(`, (-ts_rank(d.tsv_title, to_tsquery('simple', ?)))::float8 AS rank`)
			where = append(where, "d.tsv_title @@ to_tsquery('simple', ?)")
			args = append(args, tsq, tsq)
		} else {
			sel.WriteString(", bm25(search_title_fts) AS rank")
			from = "search_title_fts JOIN search_docs d ON d.doc_id = search_title_fts.rowid"
			where = append(where, "search_title_fts MATCH ?")
			args = append(args, ftsMatch(p.Tokens, "title"))
		}
		tiers = "h.tier = 2"
	case sourceOther:
		columns, weights := "title alt_titles body extra", "ABC"
		if p.HasSxE {
			columns, weights = columns+" parent", ""
		}
		if x.pg {
			tsq := tsQuery(p.Tokens, weights)
			sel.WriteString(`, (-ts_rank('{0.1, 0.2, 0.4, 1.0}', d.tsv, to_tsquery('simple', ?)))::float8 AS rank`)
			where = append(where, "d.tsv @@ to_tsquery('simple', ?)")
			args = append(args, tsq, tsq)
		} else {
			sel.WriteString(", bm25(search_fts, 10.0, 4.0, 1.0, 2.0, 1.0) AS rank")
			from = "search_fts JOIN search_docs d ON d.doc_id = search_fts.rowid"
			where = append(where, "search_fts MATCH ?")
			args = append(args, ftsMatch(p.Tokens, columns))
		}
		tiers = "h.tier = 3"
	case sourceSxE:
		sel.WriteString(", CAST(0 AS DOUBLE PRECISION) AS rank")
		tiers = "h.tier = 3"
	}

	// Filters.
	where = append(where, "d.searchable = 1")
	where = append(where, "d.kind IN ("+placeholders(len(ph.kinds))+")")
	args = append(args, anyArgs(ph.kinds)...)
	where = append(where, fmt.Sprintf("d.discovery = %d", ph.discovery))
	if ph.discovery == 1 {
		// A row a visible library holds is shown once, as that library's hit;
		// a row held only by hidden libraries stays a plain discovery hit.
		linked := "l.metadata_id = d.ref_id AND l.kind = d.kind AND l.discovery = 0 AND l.searchable = 1"
		switch {
		case q.Scope.All:
			where = append(where, "NOT EXISTS (SELECT 1 FROM search_docs l WHERE "+linked+")")
		case len(q.Scope.Libraries) > 0:
			linked += " AND l.library_id IN (" + placeholders(len(q.Scope.Libraries)) + ")"
			args = append(args, anyArgs(q.Scope.Libraries)...)
			where = append(where, "NOT EXISTS (SELECT 1 FROM search_docs l WHERE "+linked+")")
		}
	} else if !q.Scope.All {
		where = append(where, "d.library_id IN ("+placeholders(len(q.Scope.Libraries))+")")
		args = append(args, anyArgs(q.Scope.Libraries)...)
	}
	if q.LibraryID != "" {
		where = append(where, "d.library_id = ?")
		args = append(args, q.LibraryID)
	}
	if p.HasSxE {
		where = append(where, "d.season_number = ? AND d.episode_number = ?")
		args = append(args, p.Season, p.Episode)
	}

	inner := `SELECT d.kind, d.ref_id, d.library_id, d.parent_id, d.parent_title, d.title, d.sort_title,
		d.year, d.season_number, d.episode_number, d.fields, d.provider, d.provider_id, d.poster_url, ` + sel.String() + `
		FROM ` + from + ` WHERE ` + strings.Join(where, " AND ")

	order := "h.grp, h.tier, h.disc, h.kind_rank, h.year_miss, h.rank, h.sort_title" + collate +
		", h.kind" + collate + ", h.ref_id" + collate
	query := `SELECT h.kind, h.ref_id, h.library_id, l.name, h.parent_id, h.parent_title, h.title,
		h.sort_title, h.year, h.season_number, h.episode_number, h.fields, h.provider, h.provider_id, h.poster_url,
		h.grp, h.tier, h.disc, h.kind_rank, h.year_miss, h.rank
		FROM (` + inner + `) h LEFT JOIN libraries l ON l.id = h.library_id
		WHERE ` + tiers
	if c := after; c != nil {
		query += " AND (" + order + ") > (?, ?, ?, ?, ?, ?, ?, ?, ?)"
		args = append(args, c.Group, c.Tier, c.Discovery, c.KindRank, c.YearMiss, c.Rank, c.SortTitle, c.Kind, c.RefID)
	}
	query += " ORDER BY " + order + " LIMIT ?"
	args = append(args, limit)

	rows, err := x.db.QueryContext(ctx, x.q(query), args...)
	if err != nil {
		return nil, fmt.Errorf("search: query: %w", err)
	}
	defer rows.Close()
	var hits []Hit
	for rows.Next() {
		var (
			h                       Hit
			libName, parent, pTitle sql.NullString
			provider, pid, poster   sql.NullString
			year, season, episode   sql.NullInt64
			fields                  string
		)
		c := &h.cursor
		if err := rows.Scan(&h.Kind, &h.ID, &h.LibraryID, &libName, &parent, &pTitle, &h.Title,
			&c.SortTitle, &year, &season, &episode, &fields, &provider, &pid, &poster,
			&c.Group, &c.Tier, &c.Discovery, &c.KindRank, &c.YearMiss, &c.Rank); err != nil {
			return nil, fmt.Errorf("search: query: %w", err)
		}
		c.Kind, c.RefID = h.Kind, h.ID
		h.LibraryName, h.ParentID, h.ParentTitle = libName.String, parent.String, pTitle.String
		h.Year, h.Season, h.Episode = int(year.Int64), int(season.Int64), int(episode.Int64)
		h.Tier = c.Tier
		h.Discovery = c.Discovery == 1
		h.Provider, h.ProviderID, h.PosterURL = provider.String, pid.String, poster.String
		var fs []field
		_ = json.Unmarshal([]byte(fields), &fs) // written by write(); a bad row only loses its snippet
		h.Matched, h.Snippet = explain(h.Tier, fs, p)
		hits = append(hits, h)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("search: query: %w", err)
	}
	return hits, nil
}

func containsKind(kinds []string, k string) bool {
	for _, x := range kinds {
		if x == k {
			return true
		}
	}
	return false
}

// markArt sets Poster and ParentArt from the images table, for one page.
func (x *Index) markArt(ctx context.Context, hits []Hit) error {
	var owners []string
	for _, h := range hits {
		owners = append(owners, h.ID)
		if h.ParentID != "" {
			owners = append(owners, h.ParentID)
		}
	}
	if len(owners) == 0 {
		return nil
	}
	rows, err := x.db.QueryContext(ctx, x.q(`SELECT owner_kind, owner_id, kind FROM images
		WHERE owner_id IN (`+placeholders(len(owners))+`) AND kind IN (?, ?)`),
		append(anyArgs(owners), catalog.ImagePoster, catalog.ImageThumb)...)
	if err != nil {
		return fmt.Errorf("search: images: %w", err)
	}
	defer rows.Close()
	type art struct{ ownerKind, ownerID, kind string }
	have := map[art]bool{}
	for rows.Next() {
		var a art
		if err := rows.Scan(&a.ownerKind, &a.ownerID, &a.kind); err != nil {
			return fmt.Errorf("search: images: %w", err)
		}
		have[a] = true
	}
	if err := rows.Err(); err != nil {
		return fmt.Errorf("search: images: %w", err)
	}
	for i := range hits {
		h := &hits[i]
		switch h.Kind {
		case KindMovie, KindSeries:
			h.Poster = have[art{h.Kind, h.ID, catalog.ImagePoster}]
		case KindEpisode:
			h.Poster = have[art{h.Kind, h.ID, catalog.ImageThumb}]
			h.ParentArt = !h.Poster && have[art{KindSeries, h.ParentID, catalog.ImagePoster}]
		}
	}
	return nil
}

// --- why it matched ----------------------------------------------------------

// explain names the field a hit matched in and, outside the title, a snippet
// of it with the matching words marked.
func explain(tier int, fs []field, p parsedQuery) (string, []Segment) {
	if tier < TierOther {
		return FieldTitle, nil
	}
	if len(p.Tokens) == 0 {
		// An SxxEyy-only query matched on numbers, not text.
		return FieldTitle, nil
	}
	for _, f := range fs {
		if f.Name == FieldSeries && !p.HasSxE {
			continue
		}
		if !fieldMatches(f, p.Tokens) {
			continue
		}
		if f.Name == FieldTitle {
			return FieldTitle, nil
		}
		return f.Name, snippet(f.Text, p.Tokens)
	}
	return FieldTitle, nil
}

func fieldMatches(f field, tokens []string) bool {
	ws := words(titleText(f.Text))
	for _, t := range tokens {
		for _, w := range ws {
			if strings.HasPrefix(w, t) {
				return true
			}
		}
	}
	return false
}

// snippetWords is how many words of context a snippet keeps around its first
// matching word: before, and in total.
const (
	snippetBefore = 6
	snippetWords  = 24
)

// snippet cuts a window of text around the first matching word and marks
// every word that starts with a token.
func snippet(text string, tokens []string) []Segment {
	type piece struct {
		text  string
		word  bool
		match bool
	}
	// Split into alternating words and separators, keeping the original text.
	var pieces []piece
	var cur strings.Builder
	inWord := false
	flush := func() {
		if cur.Len() == 0 {
			return
		}
		s := cur.String()
		pc := piece{text: s, word: inWord}
		if inWord {
			folded := compact(fold(s))
			for _, t := range tokens {
				if strings.HasPrefix(folded, t) {
					pc.match = true
					break
				}
			}
		}
		pieces = append(pieces, pc)
		cur.Reset()
	}
	for _, r := range text {
		w := unicode.IsLetter(r) || unicode.IsDigit(r) || isApostrophe(r) || unicode.Is(unicode.Mn, r)
		if w != inWord {
			flush()
			inWord = w
		}
		cur.WriteRune(r)
	}
	flush()

	// Window, counted in words.
	var wordIdx []int
	first := -1
	for i, pc := range pieces {
		if pc.word {
			if pc.match && first < 0 {
				first = len(wordIdx)
			}
			wordIdx = append(wordIdx, i)
		}
	}
	if len(wordIdx) == 0 {
		return []Segment{{Text: text}}
	}
	if first < 0 {
		first = 0
	}
	startWord := max(0, first-snippetBefore)
	endWord := min(len(wordIdx), startWord+snippetWords)
	from, to := wordIdx[startWord], wordIdx[endWord-1]+1
	if startWord == 0 {
		from = 0
	}
	if endWord == len(wordIdx) {
		to = len(pieces)
	}

	var out []Segment
	push := func(s string, match bool) {
		if s == "" {
			return
		}
		if n := len(out); n > 0 && out[n-1].Match == match {
			out[n-1].Text += s
			return
		}
		out = append(out, Segment{Text: s, Match: match})
	}
	if from > 0 {
		push("…", false)
	}
	for _, pc := range pieces[from:to] {
		push(pc.text, pc.match)
	}
	if to < len(pieces) {
		push("…", false)
	}
	return out
}
