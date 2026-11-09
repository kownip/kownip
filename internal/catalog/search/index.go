// Package search is the in-app search over the catalog: an index kept in step
// with every catalog write, and the GET /api/v1/search endpoint that queries
// it. The decisions behind it are in the kownip docs folder, docs/search.md.
//
// The index is one table of entries (search_docs) with a full-text structure
// beside it: an FTS5 table on SQLite, a weighted tsvector column on Postgres.
// Text is folded in Go before it reaches either, so both drivers match the
// same tokens. The index is derived data: the package owns its schema, and
// rebuilds it from the catalog when the schema version changes.
package search

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"strconv"
	"strings"
	"sync"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/db"
)

// schemaVersion names the shape of the index tables and of what goes into
// them. Bump it whenever either changes: the next start drops the index and
// rebuilds it from the catalog.
const schemaVersion = "2"

// chunk bounds the ids in one IN (...) list.
const chunk = 500

// Index is the search index. It implements catalog.Indexer.
type Index struct {
	db *sql.DB
	pg bool

	aliasMu        sync.RWMutex
	aliasLanguages []string
	aliasCountries []string
}

// Default alias filter: the metadata language of the TMDB client (en-US).
var (
	defaultAliasLanguages = []string{"en"}
	defaultAliasCountries = []string{"US"}
)

// SetAliasFilter sets which aliases are indexed: translations in languages
// (besides each title's original language) and alternative titles of
// countries. It applies to entries written from now on; reindex to apply it
// everywhere. Empty lists restore the defaults.
func (x *Index) SetAliasFilter(languages, countries []string) {
	x.aliasMu.Lock()
	defer x.aliasMu.Unlock()
	x.aliasLanguages, x.aliasCountries = languages, countries
}

// AliasFilter returns the lists SetAliasFilter last set.
func (x *Index) AliasFilter() (languages, countries []string) {
	x.aliasMu.RLock()
	defer x.aliasMu.RUnlock()
	return x.aliasLanguages, x.aliasCountries
}

func (x *Index) aliasFilter() (langs, countries map[string]bool) {
	x.aliasMu.RLock()
	defer x.aliasMu.RUnlock()
	l, c := x.aliasLanguages, x.aliasCountries
	if len(l) == 0 {
		l = defaultAliasLanguages
	}
	if len(c) == 0 {
		c = defaultAliasCountries
	}
	langs, countries = map[string]bool{}, map[string]bool{}
	for _, v := range l {
		langs[strings.ToLower(v)] = true
	}
	for _, v := range c {
		countries[strings.ToUpper(v)] = true
	}
	return langs, countries
}

var _ catalog.Indexer = (*Index)(nil)

func New(database *sql.DB) *Index {
	return &Index{db: database, pg: db.IsPostgres(database)}
}

func (x *Index) q(query string) string { return db.Rebind(x.db, query) }

type querier interface {
	QueryContext(ctx context.Context, query string, args ...any) (*sql.Rows, error)
	QueryRowContext(ctx context.Context, query string, args ...any) *sql.Row
	ExecContext(ctx context.Context, query string, args ...any) (sql.Result, error)
}

// --- schema ------------------------------------------------------------

const docColumns = `
	kind           TEXT NOT NULL,
	ref_id         TEXT NOT NULL,
	library_id     TEXT NOT NULL,
	parent_id      TEXT,
	parent_title   TEXT,
	title          TEXT NOT NULL,
	sort_title     TEXT NOT NULL,
	year           INTEGER,
	season_number  INTEGER,
	episode_number INTEGER,
	searchable     INTEGER NOT NULL,
	norm_title     TEXT NOT NULL,
	compact_title  TEXT NOT NULL,
	title_words    TEXT NOT NULL,
	fields         TEXT NOT NULL,
	metadata_id    TEXT,              -- the titles_metadata row a library item links to
	discovery      INTEGER NOT NULL,  -- 1 for a titles_metadata row (library_id '')
	provider       TEXT,
	provider_id    TEXT,
	poster_url     TEXT,              -- the provider's image, for discovery rows
	UNIQUE (kind, ref_id)`

func (x *Index) createStatements() []string {
	if x.pg {
		return []string{
			`CREATE TABLE search_docs (
				doc_id BIGSERIAL PRIMARY KEY,` + docColumns + `,
				fts_title  TEXT NOT NULL DEFAULT '',
				fts_alt    TEXT NOT NULL DEFAULT '',
				fts_body   TEXT NOT NULL DEFAULT '',
				fts_parent TEXT NOT NULL DEFAULT '',
				tsv_title tsvector GENERATED ALWAYS AS (to_tsvector('simple', fts_title)) STORED,
				tsv tsvector GENERATED ALWAYS AS (
					setweight(to_tsvector('simple', fts_title), 'A') ||
					setweight(to_tsvector('simple', fts_alt), 'B') ||
					setweight(to_tsvector('simple', fts_body), 'C') ||
					setweight(to_tsvector('simple', fts_parent), 'D')) STORED)`,
			`CREATE INDEX search_docs_tsv ON search_docs USING GIN (tsv)`,
			`CREATE INDEX search_docs_tsv_title ON search_docs USING GIN (tsv_title)`,
			`CREATE INDEX search_docs_library ON search_docs (library_id)`,
			`CREATE INDEX search_docs_metadata ON search_docs (metadata_id)`,
			`CREATE INDEX search_docs_sxe ON search_docs (season_number, episode_number)`,
			`CREATE INDEX search_docs_norm ON search_docs (kind, norm_title COLLATE "C")`,
			`CREATE INDEX search_docs_compact ON search_docs (kind, compact_title COLLATE "C")`,
		}
	}
	return []string{
		`CREATE TABLE search_docs (
			doc_id INTEGER PRIMARY KEY,` + docColumns + `)`,
		`CREATE INDEX search_docs_library ON search_docs (library_id)`,
		`CREATE INDEX search_docs_metadata ON search_docs (metadata_id)`,
		`CREATE INDEX search_docs_sxe ON search_docs (season_number, episode_number)`,
		`CREATE INDEX search_docs_norm ON search_docs (kind, norm_title)`,
		`CREATE INDEX search_docs_compact ON search_docs (kind, compact_title)`,
		// The rowid of a search_fts or search_title_fts row is the doc_id of
		// its entry. search_title_fts holds titles alone, so a title-only
		// match does not walk the doclists of every overview. Prefix indexes
		// keep 1-3 character type-ahead queries fast.
		`CREATE VIRTUAL TABLE search_fts USING fts5(
			title, alt_titles, body, extra, parent,
			tokenize = 'unicode61 remove_diacritics 2',
			prefix = '1 2 3')`,
		`CREATE VIRTUAL TABLE search_title_fts USING fts5(
			title,
			tokenize = 'unicode61 remove_diacritics 2',
			prefix = '1 2 3')`,
	}
}

// EnsureSchema creates the index tables if needed. When they are missing or
// were built by another schemaVersion it (re)creates them and rebuilds the
// index from the catalog, and reports rebuilt = true.
func (x *Index) EnsureSchema(ctx context.Context) (rebuilt bool, err error) {
	if _, err := x.db.ExecContext(ctx,
		`CREATE TABLE IF NOT EXISTS search_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)`); err != nil {
		return false, fmt.Errorf("search: create meta: %w", err)
	}
	var version string
	err = x.db.QueryRowContext(ctx, x.q("SELECT value FROM search_meta WHERE key = ?"), "schema_version").Scan(&version)
	if err != nil && !errors.Is(err, sql.ErrNoRows) {
		return false, fmt.Errorf("search: read schema version: %w", err)
	}
	if version == schemaVersion {
		return false, nil
	}

	tx, err := x.db.BeginTx(ctx, nil)
	if err != nil {
		return false, fmt.Errorf("search: create schema: %w", err)
	}
	defer tx.Rollback()
	drops := []string{"DROP TABLE IF EXISTS search_docs"}
	if !x.pg {
		drops = append([]string{"DROP TABLE IF EXISTS search_fts", "DROP TABLE IF EXISTS search_title_fts"}, drops...)
	}
	for _, stmt := range append(drops, x.createStatements()...) {
		if _, err := tx.ExecContext(ctx, stmt); err != nil {
			return false, fmt.Errorf("search: create schema: %w", err)
		}
	}
	if err := x.fill(ctx, tx, nil); err != nil {
		return false, err
	}
	if _, err := tx.ExecContext(ctx, x.q(`INSERT INTO search_meta (key, value) VALUES (?, ?)
		ON CONFLICT (key) DO UPDATE SET value = excluded.value`), "schema_version", schemaVersion); err != nil {
		return false, fmt.Errorf("search: write schema version: %w", err)
	}
	if err := tx.Commit(); err != nil {
		return false, fmt.Errorf("search: create schema: %w", err)
	}
	return true, nil
}

// --- documents -----------------------------------------------------------

// field is one named piece of a title's text, kept so a hit can say where it
// matched and show a snippet of it.
type field struct {
	Name string `json:"n"`
	Text string `json:"t"`
}

// doc is one index entry.
type doc struct {
	kind, refID, libraryID string
	parentID, parentTitle  string
	title, sortTitle       string
	year, season, episode  int
	searchable             bool
	fields                 []field

	metadataID           string // library items: their titles_metadata row
	discovery            bool   // a titles_metadata row rather than a library item
	provider, providerID string
	posterURL            string
	originalLanguage     string // picks which translated aliases are indexed

	// Full-text columns, folded.
	ftsTitle, ftsAlt, ftsBody, ftsExtra, ftsParent string
}

// Field names, in the order a hit's matched field is chosen.
const (
	FieldTitle         = "title"
	FieldOriginalTitle = "original_title"
	FieldAlias         = "alias"
	FieldSeries        = "series"
	FieldTagline       = "tagline"
	FieldOverview      = "overview"
	FieldGenres        = "genres"
	FieldKeywords      = "keywords"
	FieldCollection    = "collection"
	FieldCompanies     = "companies"
	FieldNetworks      = "networks"
	FieldYear          = "year"
)

func (d *doc) add(name, text string) {
	if strings.TrimSpace(text) != "" {
		d.fields = append(d.fields, field{Name: name, Text: text})
	}
}

// finish fills the full-text columns from the fields.
func (d *doc) finish() {
	var alt, body, extra []string
	for _, f := range d.fields {
		switch f.Name {
		case FieldTitle:
			d.ftsTitle = titleText(f.Text)
		case FieldOriginalTitle, FieldAlias:
			alt = append(alt, titleText(f.Text))
		case FieldSeries:
			d.ftsParent = titleText(f.Text)
		case FieldTagline, FieldOverview:
			body = append(body, fold(f.Text))
		default:
			extra = append(extra, fold(f.Text))
		}
	}
	d.ftsAlt = strings.Join(alt, " ")
	d.ftsBody = strings.Join(body, " ")
	d.ftsExtra = strings.Join(extra, " ")
}

func (d *doc) normTitle() string { return fold(d.title) }

func yearText(y int) string {
	if y == 0 {
		return ""
	}
	return strconv.Itoa(y)
}

func joinList(raw sql.NullString) string {
	if !raw.Valid || raw.String == "" {
		return ""
	}
	var l []string
	if err := json.Unmarshal([]byte(raw.String), &l); err != nil {
		return ""
	}
	return strings.Join(l, ", ")
}

func sortKey(sortTitle, title string) string {
	if k := fold(sortTitle); k != "" {
		return k
	}
	return fold(title)
}

// placeholders returns "?, ?, ..." for n values.
func placeholders(n int) string {
	return strings.TrimSuffix(strings.Repeat("?, ", n), ", ")
}

func anyArgs(ids []string) []any {
	out := make([]any, len(ids))
	for i, id := range ids {
		out[i] = id
	}
	return out
}

// load reads the docs of the given ids of kind. Ids with no row are absent
// from the result.
func (x *Index) load(ctx context.Context, q querier, kind string, ids []string) ([]doc, error) {
	var out []doc
	for start := 0; start < len(ids); start += chunk {
		part := ids[start:min(start+chunk, len(ids))]
		docs, err := x.loadChunk(ctx, q, kind, part)
		if err != nil {
			return nil, fmt.Errorf("search: load %s: %w", kind, err)
		}
		out = append(out, docs...)
	}
	return out, nil
}

func (x *Index) loadChunk(ctx context.Context, q querier, kind string, ids []string) ([]doc, error) {
	in := placeholders(len(ids))
	var (
		query string
		args  []any
	)
	switch kind {
	case catalog.IndexLibrary:
		query = `SELECT id, name FROM libraries WHERE id IN (` + in + `)`
		args = anyArgs(ids)
	case catalog.OwnerMovie:
		query = `SELECT m.id, m.library_id, m.title, m.sort_title, m.year, m.match_status,
			m.original_title, m.overview, m.tagline, m.genres, m.keywords, m.production_companies,
			m.collection_name, m.metadata_id, m.original_language,
			EXISTS (SELECT 1 FROM video_files f
				WHERE f.owner_kind = ? AND f.owner_id = m.id AND f.removed_at IS NULL)
			FROM movies m WHERE m.id IN (` + in + `)`
		args = append([]any{catalog.OwnerMovie}, anyArgs(ids)...)
	case catalog.OwnerSeries:
		query = `SELECT s.id, s.library_id, s.title, s.sort_title, s.year, s.match_status,
			s.original_title, s.overview, s.tagline, s.genres, s.keywords, s.production_companies,
			s.networks, s.metadata_id, s.original_language,
			EXISTS (SELECT 1 FROM episodes e WHERE e.series_id = s.id AND EXISTS (
				SELECT 1 FROM video_files f
				WHERE f.owner_kind = ? AND f.owner_id = e.id AND f.removed_at IS NULL))
			FROM series s WHERE s.id IN (` + in + `)`
		args = append([]any{catalog.OwnerEpisode}, anyArgs(ids)...)
	case catalog.OwnerEpisode:
		query = `SELECT e.id, s.library_id, e.series_id, s.title, e.title, e.number, n.number,
			e.overview, e.air_date, e.match_status,
			EXISTS (SELECT 1 FROM video_files f
				WHERE f.owner_kind = ? AND f.owner_id = e.id AND f.removed_at IS NULL)
			FROM episodes e
			JOIN series s ON s.id = e.series_id
			JOIN seasons n ON n.id = e.season_id
			WHERE e.id IN (` + in + `)`
		args = append([]any{catalog.OwnerEpisode}, anyArgs(ids)...)
	case catalog.IndexTitle:
		// Discovery entries: movie and series rows; seasons and episodes of
		// discovery series are not searchable.
		query = `SELECT id, kind, provider, provider_id, title, year, original_title, original_language,
			overview, tagline, genres, keywords, production_companies, collection_name, networks, poster_url
			FROM titles_metadata WHERE kind IN (?, ?) AND id IN (` + in + `)`
		args = append([]any{catalog.TitleMovie, catalog.TitleSeries}, anyArgs(ids)...)
	default:
		return nil, fmt.Errorf("unknown kind %q", kind)
	}
	rows, err := q.QueryContext(ctx, x.q(query), args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []doc
	for rows.Next() {
		d, err := scanDoc(kind, rows)
		if err != nil {
			return nil, err
		}
		out = append(out, d)
	}
	if err := rows.Err(); err != nil {
		return nil, err
	}
	rows.Close()
	if err := x.addAliases(ctx, q, out); err != nil {
		return nil, err
	}
	for i := range out {
		out[i].finish()
	}
	return out, nil
}

// addAliases adds the indexed aliases of each doc's titles_metadata row
// (decision Q19): translations in the configured languages or the title's
// original language, and alternative titles of the configured countries.
func (x *Index) addAliases(ctx context.Context, q querier, docs []doc) error {
	byTitle := map[string][]int{}
	for i, d := range docs {
		id := d.metadataID
		if d.discovery {
			id = d.refID
		}
		if id != "" {
			byTitle[id] = append(byTitle[id], i)
		}
	}
	if len(byTitle) == 0 {
		return nil
	}
	ids := make([]string, 0, len(byTitle))
	for id := range byTitle {
		ids = append(ids, id)
	}
	rows, err := q.QueryContext(ctx, x.q(`SELECT title_id, language, country, text FROM title_aliases
		WHERE title_id IN (`+placeholders(len(ids))+`) ORDER BY title_id, language, country, text`), anyArgs(ids)...)
	if err != nil {
		return err
	}
	defer rows.Close()
	langs, countries := x.aliasFilter()
	for rows.Next() {
		var id, lang, country, text string
		if err := rows.Scan(&id, &lang, &country, &text); err != nil {
			return err
		}
		for _, i := range byTitle[id] {
			d := &docs[i]
			keep := lang != "" && (langs[lang] || lang == d.originalLanguage) || country != "" && countries[country]
			if keep && !strings.EqualFold(text, d.title) {
				d.add(FieldAlias, text)
			}
		}
	}
	return rows.Err()
}

func scanDoc(kind string, rows *sql.Rows) (doc, error) {
	d := doc{kind: kind}
	switch kind {
	case catalog.IndexLibrary:
		if err := rows.Scan(&d.refID, &d.title); err != nil {
			return d, err
		}
		d.libraryID = d.refID
		d.sortTitle = fold(d.title)
		d.searchable = true
		d.add(FieldTitle, d.title)
	case catalog.OwnerMovie, catalog.OwnerSeries:
		var (
			year                              sql.NullInt64
			match                             string
			orig, overview, tagline           sql.NullString
			genres, keywords, companies, last sql.NullString
			metadataID, origLang              sql.NullString
			live                              bool
		)
		if err := rows.Scan(&d.refID, &d.libraryID, &d.title, &d.sortTitle, &year, &match,
			&orig, &overview, &tagline, &genres, &keywords, &companies, &last, &metadataID, &origLang, &live); err != nil {
			return d, err
		}
		d.metadataID, d.originalLanguage = metadataID.String, origLang.String
		d.year = int(year.Int64)
		d.sortTitle = sortKey(d.sortTitle, d.title)
		d.searchable = live && match != catalog.MatchUnmatched
		d.add(FieldTitle, d.title)
		if !strings.EqualFold(orig.String, d.title) {
			d.add(FieldOriginalTitle, orig.String)
		}
		d.add(FieldTagline, tagline.String)
		d.add(FieldOverview, overview.String)
		d.add(FieldGenres, joinList(genres))
		d.add(FieldKeywords, joinList(keywords))
		if kind == catalog.OwnerMovie {
			d.add(FieldCollection, last.String)
		}
		d.add(FieldCompanies, joinList(companies))
		if kind == catalog.OwnerSeries {
			d.add(FieldNetworks, joinList(last))
		}
		d.add(FieldYear, yearText(d.year))
	case catalog.OwnerEpisode:
		var (
			overview, air sql.NullString
			match         string
			live          bool
		)
		if err := rows.Scan(&d.refID, &d.libraryID, &d.parentID, &d.parentTitle, &d.title,
			&d.episode, &d.season, &overview, &air, &match, &live); err != nil {
			return d, err
		}
		if len(air.String) >= 4 {
			d.year, _ = strconv.Atoi(air.String[:4])
		}
		d.sortTitle = fold(d.title)
		d.searchable = live && match != catalog.MatchUnmatched
		d.add(FieldTitle, d.title)
		d.add(FieldSeries, d.parentTitle)
		d.add(FieldOverview, overview.String)
		d.add(FieldYear, yearText(d.year))
	case catalog.IndexTitle:
		var (
			year                                         sql.NullInt64
			orig, origLang, overview, tagline            sql.NullString
			genres, keywords, companies, coll, nets, img sql.NullString
		)
		if err := rows.Scan(&d.refID, &d.kind, &d.provider, &d.providerID, &d.title, &year, &orig, &origLang,
			&overview, &tagline, &genres, &keywords, &companies, &coll, &nets, &img); err != nil {
			return d, err
		}
		d.discovery, d.searchable = true, true
		d.year, d.originalLanguage, d.posterURL = int(year.Int64), origLang.String, img.String
		d.sortTitle = fold(d.title)
		d.add(FieldTitle, d.title)
		if !strings.EqualFold(orig.String, d.title) {
			d.add(FieldOriginalTitle, orig.String)
		}
		d.add(FieldTagline, tagline.String)
		d.add(FieldOverview, overview.String)
		d.add(FieldGenres, joinList(genres))
		d.add(FieldKeywords, joinList(keywords))
		d.add(FieldCollection, coll.String)
		d.add(FieldCompanies, joinList(companies))
		d.add(FieldNetworks, joinList(nets))
		d.add(FieldYear, yearText(d.year))
	}
	return d, nil
}

// writer writes entries within one transaction. A bulk writer prepares each
// statement once, and on an index it knows to be empty skips the deletes
// that make room for a rewritten entry; an inline writer runs the statements
// directly, since it writes a handful of entries.
type writer struct {
	x     *Index
	q     querier
	tx    *sql.Tx // non-nil for a bulk writer
	fresh bool
	stmts map[string]*sql.Stmt
}

func (x *Index) inlineWriter(q querier) *writer { return &writer{x: x, q: q} }

func (x *Index) bulkWriter(tx *sql.Tx, fresh bool) *writer {
	return &writer{x: x, q: tx, tx: tx, fresh: fresh, stmts: map[string]*sql.Stmt{}}
}

func (w *writer) stmt(ctx context.Context, query string) (*sql.Stmt, error) {
	if st, ok := w.stmts[query]; ok {
		return st, nil
	}
	st, err := w.tx.PrepareContext(ctx, query)
	if err != nil {
		return nil, err
	}
	w.stmts[query] = st
	return st, nil
}

func (w *writer) exec(ctx context.Context, query string, args ...any) error {
	query = w.x.q(query)
	if w.tx == nil {
		_, err := w.q.ExecContext(ctx, query, args...)
		return err
	}
	st, err := w.stmt(ctx, query)
	if err != nil {
		return err
	}
	_, err = st.ExecContext(ctx, args...)
	return err
}

func (w *writer) scanRow(ctx context.Context, dest any, query string, args ...any) error {
	query = w.x.q(query)
	if w.tx == nil {
		return w.q.QueryRowContext(ctx, query, args...).Scan(dest)
	}
	st, err := w.stmt(ctx, query)
	if err != nil {
		return err
	}
	return st.QueryRowContext(ctx, args...).Scan(dest)
}

func (w *writer) close() {
	for _, st := range w.stmts {
		st.Close()
	}
}

const upsertColumns = `kind, ref_id, library_id, parent_id, parent_title, title, sort_title, year,
	season_number, episode_number, searchable, norm_title, compact_title, title_words, fields,
	metadata_id, discovery, provider, provider_id, poster_url`

const upsertSet = `library_id = excluded.library_id, parent_id = excluded.parent_id,
	parent_title = excluded.parent_title, title = excluded.title,
	sort_title = excluded.sort_title, year = excluded.year,
	season_number = excluded.season_number, episode_number = excluded.episode_number,
	searchable = excluded.searchable, norm_title = excluded.norm_title,
	compact_title = excluded.compact_title, title_words = excluded.title_words,
	fields = excluded.fields, metadata_id = excluded.metadata_id, discovery = excluded.discovery,
	provider = excluded.provider, provider_id = excluded.provider_id, poster_url = excluded.poster_url`

// write inserts or replaces d's entry. On Postgres the full-text columns
// live in search_docs and go in the same statement; on SQLite they go to the
// FTS tables under the entry's doc_id.
func (w *writer) write(ctx context.Context, d doc) error {
	fields, _ := json.Marshal(d.fields) // strings only; cannot fail
	norm := d.normTitle()
	searchable := 0
	if d.searchable {
		searchable = 1
	}
	args := []any{d.kind, d.refID, d.libraryID, nullStr(d.parentID), nullStr(d.parentTitle), d.title, d.sortTitle,
		nullInt(d.year), nullInt(d.season), nullInt(d.episode), searchable,
		norm, compact(norm), " " + d.ftsTitle + " ", string(fields),
		nullStr(d.metadataID), boolInt(d.discovery), nullStr(d.provider), nullStr(d.providerID), nullStr(d.posterURL)}

	var docID int64
	if w.x.pg {
		args = append(args, d.ftsTitle, d.ftsAlt, strings.TrimSpace(d.ftsBody+" "+d.ftsExtra), d.ftsParent)
		err := w.scanRow(ctx, &docID, `INSERT INTO search_docs (`+upsertColumns+`,
			fts_title, fts_alt, fts_body, fts_parent)
			VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
			ON CONFLICT (kind, ref_id) DO UPDATE SET `+upsertSet+`,
				fts_title = excluded.fts_title, fts_alt = excluded.fts_alt,
				fts_body = excluded.fts_body, fts_parent = excluded.fts_parent
			RETURNING doc_id`, args...)
		if err != nil {
			return fmt.Errorf("search: write %s %s: %w", d.kind, d.refID, err)
		}
		return nil
	}

	err := w.scanRow(ctx, &docID, `INSERT INTO search_docs (`+upsertColumns+`)
		VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
		ON CONFLICT (kind, ref_id) DO UPDATE SET `+upsertSet+`
		RETURNING doc_id`, args...)
	if err == nil && !w.fresh {
		if err = w.exec(ctx, "DELETE FROM search_fts WHERE rowid = ?", docID); err == nil {
			err = w.exec(ctx, "DELETE FROM search_title_fts WHERE rowid = ?", docID)
		}
	}
	if err == nil {
		err = w.exec(ctx, `INSERT INTO search_fts (rowid, title, alt_titles, body, extra, parent)
			VALUES (?, ?, ?, ?, ?, ?)`, docID, d.ftsTitle, d.ftsAlt, d.ftsBody, d.ftsExtra, d.ftsParent)
	}
	if err == nil {
		err = w.exec(ctx, "INSERT INTO search_title_fts (rowid, title) VALUES (?, ?)", docID, d.ftsTitle)
	}
	if err != nil {
		return fmt.Errorf("search: write %s %s: %w", d.kind, d.refID, err)
	}
	return nil
}

func nullStr(s string) any {
	if s == "" {
		return nil
	}
	return s
}

func boolInt(b bool) int {
	if b {
		return 1
	}
	return 0
}

func nullInt(n int) any {
	if n == 0 {
		return nil
	}
	return n
}

// deleteWhere removes the entries that match where (a condition on
// search_docs) from the index.
func (x *Index) deleteWhere(ctx context.Context, q querier, where string, args ...any) error {
	if !x.pg {
		for _, table := range []string{"search_fts", "search_title_fts"} {
			if _, err := q.ExecContext(ctx, x.q(`DELETE FROM `+table+` WHERE rowid IN
				(SELECT doc_id FROM search_docs WHERE `+where+`)`), args...); err != nil {
				return fmt.Errorf("search: delete: %w", err)
			}
		}
	}
	if _, err := q.ExecContext(ctx, x.q("DELETE FROM search_docs WHERE "+where), args...); err != nil {
		return fmt.Errorf("search: delete: %w", err)
	}
	return nil
}

// sync writes docs and deletes the entries of the ids that have no doc.
func (x *Index) sync(ctx context.Context, q querier, kind string, ids []string, docs []doc) error {
	found := make(map[string]bool, len(docs))
	w := x.inlineWriter(q)
	for _, d := range docs {
		found[d.refID] = true
		if err := w.write(ctx, d); err != nil {
			return err
		}
	}
	for _, id := range ids {
		if found[id] {
			continue
		}
		if err := x.deleteWhere(ctx, q, "kind = ? AND ref_id = ?", kind, id); err != nil {
			return err
		}
	}
	return nil
}

// --- catalog.Indexer -------------------------------------------------------

// Reindex rewrites the entries of refs. A refreshed episode also refreshes
// its series, which is searchable only while one of its episodes has a live
// file.
func (x *Index) Reindex(ctx context.Context, tx *sql.Tx, refs ...catalog.IndexRef) error {
	ids := map[string][]string{}
	seen := map[[2]string]bool{}
	add := func(kind, id string) {
		k := [2]string{kind, id}
		if id == "" || seen[k] {
			return
		}
		seen[k] = true
		ids[kind] = append(ids[kind], id)
	}
	for _, r := range refs {
		add(r.Kind, r.ID)
		if r.Kind == catalog.OwnerSeries && r.Tree {
			eps, err := x.episodeIDs(ctx, tx, r.ID)
			if err != nil {
				return err
			}
			for _, id := range eps {
				add(catalog.OwnerEpisode, id)
			}
		}
	}
	if eps := ids[catalog.OwnerEpisode]; len(eps) > 0 {
		docs, err := x.load(ctx, tx, catalog.OwnerEpisode, eps)
		if err != nil {
			return err
		}
		if err := x.sync(ctx, tx, catalog.OwnerEpisode, eps, docs); err != nil {
			return err
		}
		for _, d := range docs {
			add(catalog.OwnerSeries, d.parentID)
		}
	}
	for _, kind := range []string{catalog.IndexLibrary, catalog.OwnerMovie, catalog.OwnerSeries} {
		if len(ids[kind]) == 0 {
			continue
		}
		docs, err := x.load(ctx, tx, kind, ids[kind])
		if err != nil {
			return err
		}
		if err := x.sync(ctx, tx, kind, ids[kind], docs); err != nil {
			return err
		}
	}
	if titles := ids[catalog.IndexTitle]; len(titles) > 0 {
		docs, err := x.load(ctx, tx, catalog.IndexTitle, titles)
		if err != nil {
			return err
		}
		w := x.inlineWriter(tx)
		found := map[string]bool{}
		for _, d := range docs {
			found[d.refID] = true
			if err := w.write(ctx, d); err != nil {
				return err
			}
		}
		for _, id := range titles {
			if !found[id] {
				if err := x.deleteWhere(ctx, tx, "discovery = 1 AND ref_id = ?", id); err != nil {
					return err
				}
			}
		}
	}
	return nil
}

func (x *Index) episodeIDs(ctx context.Context, q querier, seriesID string) ([]string, error) {
	return x.ids(ctx, q, "SELECT id FROM episodes WHERE series_id = ?", seriesID)
}

func (x *Index) ids(ctx context.Context, q querier, query string, args ...any) ([]string, error) {
	rows, err := q.QueryContext(ctx, x.q(query), args...)
	if err != nil {
		return nil, fmt.Errorf("search: list ids: %w", err)
	}
	defer rows.Close()
	var out []string
	for rows.Next() {
		var id string
		if err := rows.Scan(&id); err != nil {
			return nil, fmt.Errorf("search: list ids: %w", err)
		}
		out = append(out, id)
	}
	return out, rows.Err()
}

func (x *Index) DropLibrary(ctx context.Context, tx *sql.Tx, libraryID string) error {
	return x.deleteWhere(ctx, tx, "library_id = ?", libraryID)
}

// PruneLibrary deletes the library's entries whose catalog rows are gone.
func (x *Index) PruneLibrary(ctx context.Context, tx *sql.Tx, libraryID string) error {
	return x.deleteWhere(ctx, tx, `library_id = ? AND (
		(kind = ? AND NOT EXISTS (SELECT 1 FROM movies m WHERE m.id = search_docs.ref_id)) OR
		(kind = ? AND NOT EXISTS (SELECT 1 FROM series s WHERE s.id = search_docs.ref_id)) OR
		(kind = ? AND NOT EXISTS (SELECT 1 FROM episodes e WHERE e.id = search_docs.ref_id)))`,
		libraryID, catalog.OwnerMovie, catalog.OwnerSeries, catalog.OwnerEpisode)
}

// --- rebuild ---------------------------------------------------------------

// Rebuild replaces the whole index with entries built from the catalog, in
// one transaction, so searches see the old index until it commits. progress,
// when not nil, is called after each batch with the entries written so far
// and the total.
func (x *Index) Rebuild(ctx context.Context, progress func(done, total int)) error {
	tx, err := x.db.BeginTx(ctx, nil)
	if err != nil {
		return fmt.Errorf("search: rebuild: %w", err)
	}
	defer tx.Rollback()
	if err := x.deleteWhere(ctx, tx, "1 = 1"); err != nil {
		return err
	}
	if err := x.fill(ctx, tx, progress); err != nil {
		return err
	}
	if err := tx.Commit(); err != nil {
		return fmt.Errorf("search: rebuild: %w", err)
	}
	return nil
}

// fill writes an entry for every catalog row into an index that is empty.
func (x *Index) fill(ctx context.Context, tx *sql.Tx, progress func(done, total int)) error {
	sources := []struct{ kind, query string }{
		{catalog.IndexLibrary, "SELECT id FROM libraries"},
		{catalog.OwnerMovie, "SELECT id FROM movies"},
		{catalog.OwnerSeries, "SELECT id FROM series"},
		{catalog.OwnerEpisode, "SELECT id FROM episodes"},
		{catalog.IndexTitle, "SELECT id FROM titles_metadata WHERE kind IN ('movie', 'series')"},
	}
	all := make([][]string, len(sources))
	total := 0
	for i, s := range sources {
		ids, err := x.ids(ctx, tx, s.query)
		if err != nil {
			return err
		}
		all[i] = ids
		total += len(ids)
	}
	w := x.bulkWriter(tx, true)
	defer w.close()
	done := 0
	for i, s := range sources {
		for start := 0; start < len(all[i]); start += chunk {
			if err := ctx.Err(); err != nil {
				return err
			}
			part := all[i][start:min(start+chunk, len(all[i]))]
			docs, err := x.load(ctx, tx, s.kind, part)
			if err != nil {
				return err
			}
			for _, d := range docs {
				if err := w.write(ctx, d); err != nil {
					return err
				}
			}
			done += len(part)
			if progress != nil {
				progress(done, total)
			}
		}
	}
	return nil
}
