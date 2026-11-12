package catalog

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/kownip/moss/internal/vodengine"
)

const fileCols = `id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, version,
	edition, container, duration_ms, media_info, probed_at, added_at, removed_at`

func scanFile(row scanner) (VideoFile, error) {
	var (
		f                  VideoFile
		mtime, added       int64
		edition, container sql.NullString
		duration, probed   sql.NullInt64
		mediaInfo          sql.NullString
		removed            sql.NullInt64
	)
	err := row.Scan(&f.ID, &f.OwnerKind, &f.OwnerID, &f.LibraryID, &f.RelPath, &f.Size, &mtime,
		&f.Version, &edition, &container, &duration, &mediaInfo, &probed, &added, &removed)
	f.MTime = time.UnixMilli(mtime)
	f.Edition = edition.String
	f.Container = container.String
	f.DurationMS = duration.Int64
	if mediaInfo.Valid {
		f.MediaInfo = []byte(mediaInfo.String)
	}
	f.ProbedAt = fromMs(probed)
	f.AddedAt = time.UnixMilli(added)
	f.RemovedAt = fromMs(removed)
	return f, err
}

func mediaInfoOrNil(b []byte) any {
	if len(b) == 0 {
		return nil
	}
	return string(b)
}

// SaveVideoFile inserts f when f.ID is empty and updates it otherwise, then
// replaces the file's tracks with tracks, all in one transaction. Updating
// also clears RemovedAt unless f carries one.
func (s *Store) SaveVideoFile(ctx context.Context, f *VideoFile, tracks []Track) error {
	tx, err := s.conn.BeginTx(ctx, nil)
	if err != nil {
		return fmt.Errorf("catalog: save video file: %w", err)
	}
	defer tx.Rollback()

	var refs []IndexRef
	if f.ID == "" {
		f.ID = newID()
		f.AddedAt = s.now()
		_, err = tx.ExecContext(ctx, s.q(`INSERT INTO video_files (`+fileCols+`)
			VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`),
			f.ID, f.OwnerKind, f.OwnerID, f.LibraryID, f.RelPath, f.Size, f.MTime.UnixMilli(),
			f.Version, strOrNil(f.Edition), strOrNil(f.Container), intOrNil(int(f.DurationMS)),
			mediaInfoOrNil(f.MediaInfo), msOrNil(f.ProbedAt), f.AddedAt.UnixMilli(), msOrNil(f.RemovedAt))
	} else {
		// The file may move to another owner; the old one is refreshed too,
		// since it may have lost its last live file.
		var oldKind, oldID string
		err = tx.QueryRowContext(ctx, s.q("SELECT owner_kind, owner_id FROM video_files WHERE id = ?"), f.ID).
			Scan(&oldKind, &oldID)
		if errors.Is(err, sql.ErrNoRows) {
			return ErrNotFound
		}
		if err != nil {
			return fmt.Errorf("catalog: save video file: %w", err)
		}
		if oldKind != f.OwnerKind || oldID != f.OwnerID {
			refs = fileOwnerRefs(oldKind, oldID)
		}
		var res sql.Result
		res, err = tx.ExecContext(ctx, s.q(`UPDATE video_files SET
			owner_kind = ?, owner_id = ?, rel_path = ?, size = ?, mtime_ms = ?, version = ?,
			edition = ?, container = ?, duration_ms = ?, media_info = ?, probed_at = ?, removed_at = ?
			WHERE id = ?`),
			f.OwnerKind, f.OwnerID, f.RelPath, f.Size, f.MTime.UnixMilli(), f.Version,
			strOrNil(f.Edition), strOrNil(f.Container), intOrNil(int(f.DurationMS)),
			mediaInfoOrNil(f.MediaInfo), msOrNil(f.ProbedAt), msOrNil(f.RemovedAt), f.ID)
		if err == nil {
			if n, _ := res.RowsAffected(); n == 0 {
				return ErrNotFound
			}
		}
	}
	if err != nil {
		return fmt.Errorf("catalog: save video file: %w", err)
	}

	if _, err := tx.ExecContext(ctx, s.q("DELETE FROM tracks WHERE video_file_id = ?"), f.ID); err != nil {
		return fmt.Errorf("catalog: replace tracks: %w", err)
	}
	for i := range tracks {
		t := &tracks[i]
		t.ID = newID()
		t.VideoFileID = f.ID
		_, err := tx.ExecContext(ctx, s.q(`INSERT INTO tracks
			(id, video_file_id, type, number, codec, language, title, is_default, is_forced, channels, width, height, hdr_format, profile)
			VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`),
			t.ID, t.VideoFileID, t.Type, t.Number, strOrNil(t.Codec), strOrNil(t.Language),
			strOrNil(t.Title), t.Default, t.Forced, intOrNil(t.Channels), intOrNil(t.Width), intOrNil(t.Height),
			strOrNil(t.HDRFormat), strOrNil(t.Profile))
		if err != nil {
			return fmt.Errorf("catalog: insert track: %w", err)
		}
	}
	if err := s.reindex(ctx, tx, append(refs, fileOwnerRefs(f.OwnerKind, f.OwnerID)...)...); err != nil {
		return err
	}
	if err := s.touchLibrary(ctx, tx, f.LibraryID); err != nil {
		return err
	}
	if err := tx.Commit(); err != nil {
		return fmt.Errorf("catalog: save video file: %w", err)
	}
	return nil
}

func (s *Store) GetVideoFile(ctx context.Context, id string) (VideoFile, error) {
	f, err := scanFile(s.conn.QueryRowContext(ctx,
		s.q("SELECT "+fileCols+" FROM video_files WHERE id = ?"), id))
	if errors.Is(err, sql.ErrNoRows) {
		return VideoFile{}, ErrNotFound
	}
	if err != nil {
		return VideoFile{}, fmt.Errorf("catalog: get video file: %w", err)
	}
	return f, nil
}

// ListVideoFiles returns every file of the library, removed ones included, so
// a scan can recognise a file that came back.
func (s *Store) ListVideoFiles(ctx context.Context, libraryID string) ([]VideoFile, error) {
	rows, err := s.conn.QueryContext(ctx,
		s.q("SELECT "+fileCols+" FROM video_files WHERE library_id = ? ORDER BY rel_path"), libraryID)
	if err != nil {
		return nil, fmt.Errorf("catalog: list video files: %w", err)
	}
	defer rows.Close()
	var out []VideoFile
	for rows.Next() {
		f, err := scanFile(rows)
		if err != nil {
			return nil, fmt.Errorf("catalog: list video files: %w", err)
		}
		out = append(out, f)
	}
	return out, rows.Err()
}

func (s *Store) ListTracks(ctx context.Context, videoFileID string) ([]Track, error) {
	rows, err := s.conn.QueryContext(ctx, s.q(`SELECT id, video_file_id, type, number, codec,
		language, title, is_default, is_forced, channels, width, height, hdr_format, profile
		FROM tracks WHERE video_file_id = ? ORDER BY type, number`), videoFileID)
	if err != nil {
		return nil, fmt.Errorf("catalog: list tracks: %w", err)
	}
	return readTracks(rows)
}

// ListSeasonTracks returns tracks for all live episode files in a season.
func (s *Store) ListSeasonTracks(ctx context.Context, seasonID string) ([]Track, error) {
	rows, err := s.conn.QueryContext(ctx, s.q(`SELECT id, video_file_id, type, number, codec,
 language, title, is_default, is_forced, channels, width, height, hdr_format, profile
 FROM tracks WHERE video_file_id IN (SELECT id FROM video_files WHERE owner_kind = ? AND removed_at IS NULL
 AND owner_id IN (SELECT id FROM episodes WHERE season_id = ?)) ORDER BY type, number`), OwnerEpisode, seasonID)
	if err != nil {
		return nil, fmt.Errorf("catalog: list season tracks: %w", err)
	}
	return readTracks(rows)
}

// ListSeriesTrackLanguages returns raw language tags on live, probed episode files.
func (s *Store) ListSeriesTrackLanguages(ctx context.Context, seriesID string) (map[string][]string, error) {
	rows, err := s.conn.QueryContext(ctx, s.q(`SELECT DISTINCT t.type, t.language FROM tracks t
 JOIN video_files f ON f.id = t.video_file_id
 JOIN episodes e ON e.id = f.owner_id
 WHERE f.owner_kind = ? AND e.series_id = ? AND f.removed_at IS NULL AND f.probed_at IS NOT NULL
 AND t.type IN ('audio', 'subtitle') AND t.language IS NOT NULL AND t.language <> ''`), OwnerEpisode, seriesID)
	if err != nil {
		return nil, fmt.Errorf("catalog: list series track languages: %w", err)
	}
	defer rows.Close()
	out := map[string][]string{"audio": {}, "subtitle": {}}
	for rows.Next() {
		var kind, lang string
		if err := rows.Scan(&kind, &lang); err != nil {
			return nil, err
		}
		out[kind] = append(out[kind], lang)
	}
	return out, rows.Err()
}

func readTracks(rows *sql.Rows) ([]Track, error) {
	defer rows.Close()
	var out []Track
	for rows.Next() {
		var (
			t                       Track
			codec, language, title  sql.NullString
			channels, width, height sql.NullInt64
			hdrFormat, profile      sql.NullString
		)
		err := rows.Scan(&t.ID, &t.VideoFileID, &t.Type, &t.Number, &codec, &language, &title,
			&t.Default, &t.Forced, &channels, &width, &height, &hdrFormat, &profile)
		if err != nil {
			return nil, fmt.Errorf("catalog: list tracks: %w", err)
		}
		t.Codec, t.Language, t.Title = codec.String, language.String, title.String
		t.HDRFormat, t.Profile = hdrFormat.String, profile.String
		t.Channels, t.Width, t.Height = int(channels.Int64), int(width.Int64), int(height.Int64)
		out = append(out, t)
	}
	return out, rows.Err()
}

// MarkFileRemoved flags a file as gone from disk. The row, its tracks and its
// movie stay, so a returning file (or a remounted drive) loses nothing.
func (s *Store) MarkFileRemoved(ctx context.Context, id string, at time.Time) error {
	err := s.updateFile(ctx, id, "UPDATE video_files SET removed_at = ? WHERE id = ? AND removed_at IS NULL", at.UnixMilli(), id)
	if err != nil {
		return fmt.Errorf("catalog: mark file removed: %w", err)
	}
	return nil
}

// MarkFileRestored clears the removed flag of a file that is back on disk
// unchanged, keeping its probe result and tracks.
func (s *Store) MarkFileRestored(ctx context.Context, id string) error {
	err := s.updateFile(ctx, id, "UPDATE video_files SET removed_at = NULL WHERE id = ?", id)
	if err != nil {
		return fmt.Errorf("catalog: mark file restored: %w", err)
	}
	return nil
}

// updateFile runs stmt on file id and reindexes the file's owner, whose
// visibility in search follows its live files.
func (s *Store) updateFile(ctx context.Context, id, stmt string, args ...any) error {
	tx, err := s.conn.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if _, err := tx.ExecContext(ctx, s.q(stmt), args...); err != nil {
		return err
	}
	if err := s.touchRowLibrary(ctx, tx, "video_files", id); err != nil {
		return err
	}
	if s.index != nil {
		var kind, owner string
		err := tx.QueryRowContext(ctx, s.q("SELECT owner_kind, owner_id FROM video_files WHERE id = ?"), id).
			Scan(&kind, &owner)
		if err != nil && !errors.Is(err, sql.ErrNoRows) {
			return err
		}
		if err := s.reindex(ctx, tx, fileOwnerRefs(kind, owner)...); err != nil {
			return err
		}
	}
	return tx.Commit()
}

// Locate resolves a vod id to its library root and relative path. It makes
// Store usable as a local.Locator. Removed files are reported as not found.
func (s *Store) Locate(ctx context.Context, id string) (root, relPath string, err error) {
	err = s.conn.QueryRowContext(ctx, s.q(`SELECT l.root_path, f.rel_path
		FROM video_files f JOIN libraries l ON l.id = f.library_id
		WHERE f.id = ? AND f.removed_at IS NULL`), id).Scan(&root, &relPath)
	if errors.Is(err, sql.ErrNoRows) {
		return "", "", vodengine.ErrNotFound
	}
	if err != nil {
		return "", "", fmt.Errorf("catalog: locate %q: %w", id, err)
	}
	return root, relPath, nil
}

// PurgeRemoved permanently deletes files of the library that were removed
// before the cutoff, then deletes any movie left with no files at all along
// with its external ids and images. For shows it deletes the emptied chain:
// episodes whose file rows are all gone, then their empty seasons and series,
// each with its external ids and images, and the purged episodes' watch
// progress. An episode without a file row that a
// still-present file named (the later part of a multi-episode file) is
// recreated by the next scan, so sweeping by emptiness is safe. It returns the
// number of files purged.
func (s *Store) PurgeRemoved(ctx context.Context, libraryID string, before time.Time) (int, error) {
	tx, err := s.conn.BeginTx(ctx, nil)
	if err != nil {
		return 0, fmt.Errorf("catalog: purge: %w", err)
	}
	defer tx.Rollback()

	rows, err := tx.QueryContext(ctx, s.q(`SELECT id, owner_kind, owner_id FROM video_files
		WHERE library_id = ? AND removed_at IS NOT NULL AND removed_at < ?`), libraryID, before.UnixMilli())
	if err != nil {
		return 0, fmt.Errorf("catalog: purge: %w", err)
	}
	type owner struct{ kind, id string }
	var ids []string
	owners := map[owner]bool{}
	for rows.Next() {
		var id string
		var o owner
		if err := rows.Scan(&id, &o.kind, &o.id); err != nil {
			rows.Close()
			return 0, fmt.Errorf("catalog: purge: %w", err)
		}
		ids = append(ids, id)
		owners[o] = true
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		return 0, fmt.Errorf("catalog: purge: %w", err)
	}

	for _, id := range ids {
		if _, err := tx.ExecContext(ctx, s.q("DELETE FROM video_files WHERE id = ?"), id); err != nil {
			return 0, fmt.Errorf("catalog: purge: %w", err)
		}
	}
	for o := range owners {
		var left int
		err := tx.QueryRowContext(ctx, s.q(
			"SELECT COUNT(*) FROM video_files WHERE owner_kind = ? AND owner_id = ?"), o.kind, o.id).Scan(&left)
		if err != nil {
			return 0, fmt.Errorf("catalog: purge: %w", err)
		}
		if left > 0 || o.kind != OwnerMovie {
			continue
		}
		for _, stmt := range []string{
			"DELETE FROM credits WHERE owner_kind = ? AND owner_id = ?",
			"DELETE FROM external_ids WHERE owner_kind = ? AND owner_id = ?",
			"DELETE FROM images WHERE owner_kind = ? AND owner_id = ?",
			"DELETE FROM watch_progress WHERE owner_kind = ? AND owner_id = ?",
		} {
			if _, err := tx.ExecContext(ctx, s.q(stmt), o.kind, o.id); err != nil {
				return 0, fmt.Errorf("catalog: purge: %w", err)
			}
		}
		if _, err := tx.ExecContext(ctx, s.q("DELETE FROM movies WHERE id = ?"), o.id); err != nil {
			return 0, fmt.Errorf("catalog: purge: %w", err)
		}
	}

	// Shows: the purged episode files hand their owner rows to the emptied
	// chain. An episode that loses its last file row deletes its external ids
	// and images, then itself; its emptied season and series follow, same
	// order. Episodes without a file row that a still-present file named (the
	// later part of a multi-episode file) are swept only when their season is
	// affected; the next scan recreates them, so nothing is lost.
	type purged struct{ seasonID, seriesID string }
	var affected []purged
	for o := range owners {
		if o.kind != OwnerEpisode {
			continue
		}
		var left int
		if err := tx.QueryRowContext(ctx, s.q(
			"SELECT COUNT(*) FROM video_files WHERE owner_kind = ? AND owner_id = ?"), o.kind, o.id).Scan(&left); err != nil {
			return 0, fmt.Errorf("catalog: purge: %w", err)
		}
		if left > 0 {
			continue
		}
		var seasonID, seriesID string
		if err := tx.QueryRowContext(ctx, s.q(
			"SELECT season_id, series_id FROM episodes WHERE id = ?"), o.id).Scan(&seasonID, &seriesID); err != nil {
			if errors.Is(err, sql.ErrNoRows) {
				continue
			}
			return 0, fmt.Errorf("catalog: purge: %w", err)
		}
		affected = append(affected, purged{seasonID: seasonID, seriesID: seriesID})
	}
	for _, a := range affected {
		type step struct {
			sql  string
			args []any
		}
		var steps []step
		// refs deletes the external ids and images of the rows the guard
		// selects, so one level's refs only go when that level itself goes.
		refs := func(ownerKind, guard string, guardArgs ...any) {
			for _, table := range []string{"external_ids", "images", "credits"} {
				steps = append(steps, step{
					sql:  fmt.Sprintf(`DELETE FROM %s WHERE owner_kind = ? AND owner_id IN (%s)`, table, guard),
					args: append([]any{ownerKind}, guardArgs...),
				})
			}
		}
		episodeEmpty := `SELECT e.id FROM episodes e
			WHERE e.season_id = ? AND NOT EXISTS (
				SELECT 1 FROM video_files f WHERE f.owner_kind = ? AND f.owner_id = e.id)`
		seasonEmpty := `SELECT id FROM seasons WHERE id = ? AND NOT EXISTS (
			SELECT 1 FROM episodes e WHERE e.season_id = seasons.id)`
		seriesEmpty := `SELECT id FROM series WHERE id = ? AND NOT EXISTS (
			SELECT 1 FROM seasons se WHERE se.series_id = series.id)`

		// Level order matters: episodes and their refs first, then the season
		// and its refs, then the series and its refs, so each level is judged
		// after the level below it is gone.
		refs(OwnerEpisode, episodeEmpty, a.seasonID, OwnerEpisode)
		// watch_progress only knows the movie and episode owner kinds, and the
		// episodes selected by the guard are about to disappear.
		steps = append(steps, step{
			sql:  `DELETE FROM watch_progress WHERE owner_kind = ? AND owner_id IN (` + episodeEmpty + `)`,
			args: []any{OwnerEpisode, a.seasonID, OwnerEpisode},
		})
		steps = append(steps, step{
			sql:  `DELETE FROM episodes WHERE id IN (` + episodeEmpty + `)`,
			args: []any{a.seasonID, OwnerEpisode},
		})
		refs(OwnerSeason, seasonEmpty, a.seasonID)
		steps = append(steps, step{
			sql: `DELETE FROM seasons WHERE id = ? AND NOT EXISTS (
				SELECT 1 FROM episodes e WHERE e.season_id = seasons.id)`,
			args: []any{a.seasonID},
		})
		refs(OwnerSeries, seriesEmpty, a.seriesID)
		steps = append(steps, step{
			sql: `DELETE FROM series WHERE id = ? AND NOT EXISTS (
				SELECT 1 FROM seasons se WHERE se.series_id = series.id)`,
			args: []any{a.seriesID},
		})
		for _, st := range steps {
			if _, err := tx.ExecContext(ctx, s.q(st.sql), st.args...); err != nil {
				return 0, fmt.Errorf("catalog: purge: %w", err)
			}
		}
	}
	if s.index != nil && len(ids) > 0 {
		if err := s.index.PruneLibrary(ctx, tx, libraryID); err != nil {
			return 0, fmt.Errorf("catalog: purge: search index: %w", err)
		}
	}
	if err := s.touchLibrary(ctx, tx, libraryID); err != nil {
		return 0, err
	}
	if err := tx.Commit(); err != nil {
		return 0, fmt.Errorf("catalog: purge: %w", err)
	}
	return len(ids), nil
}

// FileMatch is a video file found by SearchFiles.
type FileMatch struct {
	ID          string
	LibraryID   string
	LibraryName string
	RootPath    string
	RelPath     string
	OwnerKind   string
	OwnerID     string
	Removed     bool
}

// SearchFiles finds live and removed files whose path relative to the library
// root contains every word of query, case-insensitively (the admin search,
// decision Q3: raw paths are for administrators only). Ordered by path.
func (s *Store) SearchFiles(ctx context.Context, query string, limit int) ([]FileMatch, error) {
	terms := strings.Fields(strings.ToLower(query))
	if len(terms) == 0 || limit <= 0 {
		return nil, nil
	}
	where := make([]string, 0, len(terms))
	args := make([]any, 0, len(terms)+1)
	for _, t := range terms {
		where = append(where, `LOWER(f.rel_path) LIKE ? ESCAPE '\'`)
		args = append(args, "%"+escapeLike(t)+"%")
	}
	args = append(args, limit)
	rows, err := s.conn.QueryContext(ctx, s.q(`SELECT f.id, f.library_id, l.name, l.root_path, f.rel_path,
		f.owner_kind, f.owner_id, f.removed_at IS NOT NULL
		FROM video_files f JOIN libraries l ON l.id = f.library_id
		WHERE `+strings.Join(where, " AND ")+` ORDER BY f.rel_path, f.id LIMIT ?`), args...)
	if err != nil {
		return nil, fmt.Errorf("catalog: search files: %w", err)
	}
	defer rows.Close()
	var out []FileMatch
	for rows.Next() {
		var m FileMatch
		if err := rows.Scan(&m.ID, &m.LibraryID, &m.LibraryName, &m.RootPath, &m.RelPath,
			&m.OwnerKind, &m.OwnerID, &m.Removed); err != nil {
			return nil, fmt.Errorf("catalog: search files: %w", err)
		}
		out = append(out, m)
	}
	return out, rows.Err()
}

// fileBatch is how many ids or paths one statement of the scan helpers
// carries: well under every driver's bound-variable limit.
const fileBatch = 500

// FilesByPath returns the library's files (removed ones included) at the given
// slash-separated relative paths, keyed by path. A path with no row is absent.
// The walk looks files up a batch at a time instead of loading the library.
func (s *Store) FilesByPath(ctx context.Context, libraryID string, rels []string) (map[string]VideoFile, error) {
	out := make(map[string]VideoFile, len(rels))
	for start := 0; start < len(rels); start += fileBatch {
		batch := rels[start:min(start+fileBatch, len(rels))]
		args := make([]any, 0, len(batch)+1)
		args = append(args, libraryID)
		for _, r := range batch {
			args = append(args, r)
		}
		rows, err := s.conn.QueryContext(ctx, s.q("SELECT "+fileCols+" FROM video_files WHERE library_id = ? AND rel_path IN ("+
			strings.TrimSuffix(strings.Repeat("?,", len(batch)), ",")+")"), args...)
		if err != nil {
			return nil, fmt.Errorf("catalog: files by path: %w", err)
		}
		for rows.Next() {
			f, err := scanFile(rows)
			if err != nil {
				rows.Close()
				return nil, fmt.Errorf("catalog: files by path: %w", err)
			}
			out[f.RelPath] = f
		}
		err = rows.Err()
		rows.Close()
		if err != nil {
			return nil, fmt.Errorf("catalog: files by path: %w", err)
		}
	}
	return out, nil
}

// StampFiles records scanID as the last scan that saw each file.
func (s *Store) StampFiles(ctx context.Context, ids []string, scanID string) error {
	for start := 0; start < len(ids); start += fileBatch {
		batch := ids[start:min(start+fileBatch, len(ids))]
		args := make([]any, 0, len(batch)+1)
		args = append(args, scanID)
		for _, id := range batch {
			args = append(args, id)
		}
		_, err := s.conn.ExecContext(ctx, s.q("UPDATE video_files SET scan_id = ? WHERE id IN ("+
			strings.TrimSuffix(strings.Repeat("?,", len(batch)), ",")+")"), args...)
		if err != nil {
			return fmt.Errorf("catalog: stamp files: %w", err)
		}
	}
	return nil
}

// UnstampedFiles lists the library's live (not removed) files that scanID did
// not stamp: the files a finished walk did not see. Only ID and RelPath are
// filled.
func (s *Store) UnstampedFiles(ctx context.Context, libraryID, scanID string) ([]VideoFile, error) {
	rows, err := s.conn.QueryContext(ctx, s.q(`SELECT id, rel_path FROM video_files
		WHERE library_id = ? AND removed_at IS NULL AND (scan_id IS NULL OR scan_id <> ?)
		ORDER BY rel_path`), libraryID, scanID)
	if err != nil {
		return nil, fmt.Errorf("catalog: unstamped files: %w", err)
	}
	defer rows.Close()
	var out []VideoFile
	for rows.Next() {
		var f VideoFile
		if err := rows.Scan(&f.ID, &f.RelPath); err != nil {
			return nil, fmt.Errorf("catalog: unstamped files: %w", err)
		}
		out = append(out, f)
	}
	return out, rows.Err()
}

// UnprobedFiles lists the library's live files that have never been probed,
// ordered by path, starting after the path `after` (empty for the first page),
// at most limit of them (limit <= 0 means all), with the count of all of them.
// Only ID, RelPath, Size and Version are filled.
func (s *Store) UnprobedFiles(ctx context.Context, libraryID, after string, limit int) (files []VideoFile, total int, err error) {
	const live = "library_id = ? AND removed_at IS NULL AND probed_at IS NULL"
	if err := s.conn.QueryRowContext(ctx, s.q("SELECT COUNT(*) FROM video_files WHERE "+live), libraryID).Scan(&total); err != nil {
		return nil, 0, fmt.Errorf("catalog: count unprobed files: %w", err)
	}
	query := "SELECT id, rel_path, size, version FROM video_files WHERE " + live + " AND rel_path > ? ORDER BY rel_path"
	args := []any{libraryID, after}
	if limit > 0 {
		query += " LIMIT ?"
		args = append(args, limit)
	}
	rows, err := s.conn.QueryContext(ctx, s.q(query), args...)
	if err != nil {
		return nil, 0, fmt.Errorf("catalog: unprobed files: %w", err)
	}
	defer rows.Close()
	for rows.Next() {
		var f VideoFile
		if err := rows.Scan(&f.ID, &f.RelPath, &f.Size, &f.Version); err != nil {
			return nil, 0, fmt.Errorf("catalog: unprobed files: %w", err)
		}
		files = append(files, f)
	}
	return files, total, rows.Err()
}
