package catalog

import (
	"cmp"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"slices"
	"strconv"
	"strings"
)

// Title lists across libraries (KOW request 24). A list is one sort, a flat AND
// of filters and a page of movies and series the caller may see.
//
// Each (kind, library) pair is one query that walks an index on the sort key
// and stops at the limit; the pairs are merged in Go. A library the caller may
// not see gets no query, so access is decided before the limit, in SQL. The
// per-library queries keep every plan on a library prefix, and an admin's list
// with no library filter is one query per kind over the global index.

// ErrBadCursor is a cursor that does not decode, or names another sort.
var ErrBadCursor = errors.New("catalog: bad cursor")

// TitleSort is the order of a title list. Every sort ends in the id, so the
// order is total and a cursor position is unambiguous.
type TitleSort string

const (
	SortAddedDesc   TitleSort = "added_desc"   // newest first
	SortReleaseDesc TitleSort = "release_desc" // newest release first; no date sorts last
	SortRatingDesc  TitleSort = "rating_desc"  // best first; no rating sorts last
	SortTitle       TitleSort = "title"        // sort title, A to Z
)

// ParseTitleSort returns the sort named s.
func ParseTitleSort(s string) (TitleSort, bool) {
	switch TitleSort(s) {
	case SortAddedDesc, SortReleaseDesc, SortRatingDesc, SortTitle:
		return TitleSort(s), true
	}
	return "", false
}

func (s TitleSort) desc() bool { return s != SortTitle }

// TitleFilter is a flat AND of the title filters. The zero value filters
// nothing. Genre and tag are exact matches; year is the release year.
type TitleFilter struct {
	Kind         string   // "", TitleMovie or TitleSeries
	LibraryIDs   []string // nil = every library in the scope
	Tag          string
	Genre        string
	Year         int
	CollectionID string // a movie's collection; series never match
}

// TitleScope is the libraries the caller may see. All means every library.
type TitleScope struct {
	All       bool
	Libraries []string
}

// TitleQuery is one page of a title list.
type TitleQuery struct {
	Scope  TitleScope
	Filter TitleFilter
	Sort   TitleSort
	Search string // title search; needs exactly one library in the query
	After  *TitleCursor
	Limit  int // rows returned at most
}

// TitleCursor is a position in the order of one sort: the key of the last row
// as text, and its id.
type TitleCursor struct {
	Sort TitleSort
	Key  string
	ID   string
}

// Valid reports whether the cursor's key reads back as its sort's key type.
func (c TitleCursor) Valid() error {
	if _, ok := ParseTitleSort(string(c.Sort)); !ok {
		return ErrBadCursor
	}
	if _, err := parseTitleKey(c.Sort, c.Key); err != nil {
		return ErrBadCursor
	}
	return nil
}

// TitleListing is a movie or a series with its sort key. Kind says which of
// Movie and Series is set.
type TitleListing struct {
	Kind   string
	Movie  MovieListing
	Series SeriesListing
	Key    string // the sort key as text, for the cursor
	val    any    // the sort key, typed: int64, float64 or string
}

// ID is the listed title's id.
func (t TitleListing) ID() string {
	if t.Kind == TitleSeries {
		return t.Series.ID
	}
	return t.Movie.ID
}

// titleBranch is one query: a kind over one library, or over every library
// when library is "".
type titleBranch struct{ kind, library string }

// ListTitles returns up to q.Limit titles in q's order. A caller who wants to
// know whether another page exists asks for one more row than it shows.
func (s *Store) ListTitles(ctx context.Context, q TitleQuery) ([]TitleListing, error) {
	if q.Limit <= 0 {
		return nil, nil
	}
	if q.Search != "" && q.Scope.All && len(q.Filter.LibraryIDs) == 0 {
		return nil, fmt.Errorf("catalog: list titles: search needs one library")
	}
	var out []TitleListing
	for _, b := range titleBranches(q) {
		rows, err := s.titleBranchRows(ctx, q, b)
		if err != nil {
			return nil, err
		}
		out = append(out, rows...)
	}
	slices.SortFunc(out, func(a, b TitleListing) int { return titleCompare(q.Sort, a, b) })
	if len(out) > q.Limit {
		out = out[:q.Limit]
	}
	return out, nil
}

// titleBranches lists the queries a page needs. Only the libraries the scope
// allows and the filter names are queried.
func titleBranches(q TitleQuery) []titleBranch {
	var kinds []string
	switch q.Filter.Kind {
	case TitleMovie, TitleSeries:
		kinds = []string{q.Filter.Kind}
	default:
		kinds = []string{TitleMovie, TitleSeries}
	}
	if q.Filter.CollectionID != "" {
		kinds = slices.DeleteFunc(kinds, func(k string) bool { return k == TitleSeries })
	}
	var libs []string
	switch {
	case len(q.Filter.LibraryIDs) > 0:
		for _, id := range q.Filter.LibraryIDs {
			if q.Scope.All || slices.Contains(q.Scope.Libraries, id) {
				libs = append(libs, id)
			}
		}
	case q.Scope.All:
		libs = []string{""}
	default:
		libs = q.Scope.Libraries
	}
	var out []titleBranch
	seen := map[string]bool{}
	for _, lib := range libs {
		if seen[lib] {
			continue
		}
		seen[lib] = true
		for _, kind := range kinds {
			out = append(out, titleBranch{kind: kind, library: lib})
		}
	}
	return out
}

// titleSortKey is the expression a sort orders a kind by. Each one has an
// index in migration 0010 with the same expression.
func (s *Store) titleSortKey(sort TitleSort, kind string) string {
	switch sort {
	case SortAddedDesc:
		return "added_at"
	case SortRatingDesc:
		return "COALESCE(rating, -1)"
	case SortTitle:
		return s.sortCol()
	}
	if kind == TitleSeries {
		return "COALESCE(first_air_date, '')"
	}
	return "COALESCE(release_date, '')"
}

// titleScanner appends the two flags and the sort key to a listing's columns.
type titleScanner struct {
	row      scanner
	playable *bool
	poster   *bool
	key      *any
}

func (t titleScanner) Scan(dest ...any) error {
	return t.row.Scan(append(dest, t.playable, t.poster, t.key)...)
}

// titleBranchRows runs one query of a page.
func (s *Store) titleBranchRows(ctx context.Context, q TitleQuery, b titleBranch) ([]TitleListing, error) {
	query, args, err := s.titleBranchSQL(q, b)
	if err != nil {
		return nil, err
	}
	rows, err := s.conn.QueryContext(ctx, s.q(query), args...)
	if err != nil {
		return nil, fmt.Errorf("catalog: list titles: %w", err)
	}
	defer rows.Close()
	var out []TitleListing
	for rows.Next() {
		var (
			l                TitleListing
			playable, poster bool
			raw              any
		)
		sc := titleScanner{row: rows, playable: &playable, poster: &poster, key: &raw}
		if b.kind == TitleMovie {
			m, err := scanMovie(sc)
			if err != nil {
				return nil, fmt.Errorf("catalog: list titles: %w", err)
			}
			l.Movie = MovieListing{Movie: m, Playable: playable, HasPoster: poster}
		} else {
			ser, err := scanSeries(sc)
			if err != nil {
				return nil, fmt.Errorf("catalog: list titles: %w", err)
			}
			l.Series = SeriesListing{Series: ser, Playable: playable, HasPoster: poster}
		}
		l.Kind = b.kind
		l.val = normalizeTitleKey(q.Sort, raw)
		l.Key = titleKeyText(l.val)
		out = append(out, l)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("catalog: list titles: %w", err)
	}
	return out, nil
}

// titleBranchSQL is the query of one branch: the kind's listing columns, the
// sort key, the live-file rule, the filters, the cursor and the limit. Every
// part of the WHERE clause is a predicate an index can answer.
func (s *Store) titleBranchSQL(q TitleQuery, b titleBranch) (string, []any, error) {
	key := s.titleSortKey(q.Sort, b.kind)
	var query string
	var args []any
	ownerKind := b.kind
	ownerTable := "movies"
	if b.kind == TitleSeries {
		ownerTable = "series"
	}
	switch b.kind {
	case TitleMovie:
		query = "SELECT " + movieSelectCols + `,
			EXISTS (SELECT 1 FROM video_files f
				WHERE f.owner_kind = ? AND f.owner_id = movies.id AND f.removed_at IS NULL AND f.probed_at IS NOT NULL),
			EXISTS (SELECT 1 FROM images i
				WHERE i.owner_kind = ? AND i.owner_id = movies.id AND i.kind = ?),
			` + key + `
			FROM movies
			WHERE EXISTS (SELECT 1 FROM video_files f
				WHERE f.owner_kind = ? AND f.owner_id = movies.id AND f.removed_at IS NULL)`
		args = []any{OwnerMovie, OwnerMovie, ImagePoster, OwnerMovie}
		ownerKind = OwnerMovie
	case TitleSeries:
		query = "SELECT " + seriesSelectCols + `,
			EXISTS (SELECT 1 FROM episodes e
				JOIN video_files f ON f.owner_id = e.id
				WHERE e.series_id = series.id AND f.owner_kind = ?
				  AND f.removed_at IS NULL AND f.probed_at IS NOT NULL),
			EXISTS (SELECT 1 FROM images i
				WHERE i.owner_kind = ? AND i.owner_id = series.id AND i.kind = ?),
			` + key + `
			FROM series
			WHERE EXISTS (SELECT 1 FROM episodes e
				JOIN video_files f ON f.owner_id = e.id
				WHERE e.series_id = series.id AND f.owner_kind = ? AND f.removed_at IS NULL)`
		args = []any{OwnerEpisode, OwnerSeries, ImagePoster, OwnerEpisode}
		ownerKind = OwnerSeries
	default:
		return "", nil, fmt.Errorf("catalog: list titles: unknown kind %q", b.kind)
	}

	add := func(clause string, a ...any) {
		query += " AND " + clause
		args = append(args, a...)
	}
	if b.library != "" {
		add("library_id = ?", b.library)
	}
	if q.Filter.Year != 0 {
		add("year = ?", q.Filter.Year)
	}
	if b.kind == TitleMovie && q.Filter.CollectionID != "" {
		add("collection_id = ?", q.Filter.CollectionID)
	}
	if q.Filter.Genre != "" {
		// genres is a JSON array; the quoted name matches one element.
		raw, _ := json.Marshal(q.Filter.Genre) // a string cannot fail to marshal
		add(`genres LIKE ? ESCAPE '\'`, "%"+escapeLike(string(raw))+"%")
	}
	if q.Filter.Tag != "" {
		// EXISTS, not IN: the planner then walks the sort index and checks the
		// tag per row, instead of sorting every tagged title.
		add("EXISTS (SELECT 1 FROM title_tags t WHERE t.title_kind = ? AND t.title_id = "+ownerTable+".id AND t.tag = ?)",
			b.kind, q.Filter.Tag)
	}
	if q.Search != "" {
		clause, a := s.titleSearch(ownerKind, b.library, q.Search)
		add(clause, a...)
	}
	if q.After != nil {
		if q.After.Sort != q.Sort {
			return "", nil, ErrBadCursor
		}
		val, err := parseTitleKey(q.Sort, q.After.Key)
		if err != nil {
			return "", nil, ErrBadCursor
		}
		op := ">"
		if q.Sort.desc() {
			op = "<"
		}
		add(fmt.Sprintf("(%s %s ? OR (%s = ? AND id %s ?))", key, op, key, op), val, val, q.After.ID)
	}
	dir := ""
	if q.Sort.desc() {
		dir = " DESC"
	}
	query += " ORDER BY " + key + dir + ", id" + dir + " LIMIT ?"
	args = append(args, q.Limit)
	return query, args, nil
}

// titleCompare orders two listings: by key in the sort's direction, then by id
// in the same direction. It is negative when a comes first.
func titleCompare(sort TitleSort, a, b TitleListing) int {
	var c int
	switch x := a.val.(type) {
	case int64:
		c = cmp.Compare(x, b.val.(int64))
	case float64:
		c = cmp.Compare(x, b.val.(float64))
	case string:
		c = strings.Compare(x, b.val.(string))
	}
	if c == 0 {
		c = strings.Compare(a.ID(), b.ID())
	}
	if sort.desc() {
		c = -c
	}
	return c
}

// normalizeTitleKey converts a scanned key to the type its sort uses. SQLite
// returns a COALESCE of an integer and a real as either.
func normalizeTitleKey(sort TitleSort, raw any) any {
	switch sort {
	case SortAddedDesc:
		if v, ok := raw.(int64); ok {
			return v
		}
		return int64(0)
	case SortRatingDesc:
		switch v := raw.(type) {
		case float64:
			return v
		case int64:
			return float64(v)
		}
		return float64(-1)
	}
	if b, ok := raw.([]byte); ok {
		return string(b)
	}
	s, _ := raw.(string)
	return s
}

// titleKeyText is a key as the cursor carries it. Floats use the shortest form
// that reads back as the same value.
func titleKeyText(v any) string {
	switch x := v.(type) {
	case int64:
		return strconv.FormatInt(x, 10)
	case float64:
		return strconv.FormatFloat(x, 'g', -1, 64)
	}
	return v.(string)
}

// parseTitleKey is titleKeyText's inverse, typed for a query parameter.
func parseTitleKey(sort TitleSort, text string) (any, error) {
	switch sort {
	case SortAddedDesc:
		return strconv.ParseInt(text, 10, 64)
	case SortRatingDesc:
		return strconv.ParseFloat(text, 64)
	}
	return text, nil
}

// BackfillRatings sets rating on movies and series written before migration
// 0010 from their ratings list. It returns how many rows it set; rows with no
// usable rating stay NULL and are checked again next start.
func (s *Store) BackfillRatings(ctx context.Context) (int, error) {
	n := 0
	for _, table := range []string{"movies", "series"} {
		rows, err := s.conn.QueryContext(ctx, s.q("SELECT id, ratings FROM "+table+
			" WHERE rating IS NULL AND ratings IS NOT NULL"))
		if err != nil {
			return n, fmt.Errorf("catalog: backfill ratings: %w", err)
		}
		type pending struct {
			id  string
			raw string
		}
		var todo []pending
		for rows.Next() {
			var p pending
			if err := rows.Scan(&p.id, &p.raw); err != nil {
				rows.Close()
				return n, fmt.Errorf("catalog: backfill ratings: %w", err)
			}
			todo = append(todo, p)
		}
		rows.Close()
		if err := rows.Err(); err != nil {
			return n, fmt.Errorf("catalog: backfill ratings: %w", err)
		}
		for _, p := range todo {
			score := ratingScore(json.RawMessage(p.raw))
			if score == nil {
				continue
			}
			if _, err := s.conn.ExecContext(ctx, s.q("UPDATE "+table+" SET rating = ? WHERE id = ?"), score, p.id); err != nil {
				return n, fmt.Errorf("catalog: backfill ratings: %w", err)
			}
			n++
		}
	}
	return n, nil
}
