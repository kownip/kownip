package catalog

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
)

// DeletedLibrary is what DeleteLibrary removed. The caller needs the file ids
// to invalidate caches and the image paths to delete the files after the
// transaction commits.
type DeletedLibrary struct {
	FileIDs    []string
	ImagePaths []string
	// FilePaths are the library's video files, relative to its root. Nothing in the
	// store touches them; the caller decides whether to delete them from disk.
	FilePaths []string
}

// DeleteLibrary permanently deletes a library with its movies, shows, files,
// tracks, images, external ids, watch progress and provider data in one
// transaction. It returns ErrNotFound when the library does not exist, and
// changes nothing then.
//
// external_ids and images have no foreign key to their owner, and neither does
// watch_progress, so they are deleted through subqueries on the library's
// owners. Subqueries also keep the statement parameter count independent of
// the number of owners. Series, seasons and episodes only cascade from
// libraries, so their rows are cleaned up before the library itself is
// deleted.
func (s *Store) DeleteLibrary(ctx context.Context, id string) (DeletedLibrary, error) {
	tx, err := s.conn.BeginTx(ctx, nil)
	if err != nil {
		return DeletedLibrary{}, fmt.Errorf("catalog: delete library: %w", err)
	}
	defer tx.Rollback()

	var one int
	err = tx.QueryRowContext(ctx, s.q("SELECT 1 FROM libraries WHERE id = ?"), id).Scan(&one)
	if errors.Is(err, sql.ErrNoRows) {
		return DeletedLibrary{}, ErrNotFound
	}
	if err != nil {
		return DeletedLibrary{}, fmt.Errorf("catalog: delete library: %w", err)
	}

	var out DeletedLibrary
	rows, err := tx.QueryContext(ctx, s.q("SELECT id, rel_path FROM video_files WHERE library_id = ?"), id)
	if err != nil {
		return DeletedLibrary{}, fmt.Errorf("catalog: delete library: %w", err)
	}
	for rows.Next() {
		var fileID, rel string
		if err := rows.Scan(&fileID, &rel); err != nil {
			rows.Close()
			return DeletedLibrary{}, fmt.Errorf("catalog: delete library: %w", err)
		}
		out.FileIDs = append(out.FileIDs, fileID)
		out.FilePaths = append(out.FilePaths, rel)
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		return DeletedLibrary{}, fmt.Errorf("catalog: delete library: %w", err)
	}

	rows, err = tx.QueryContext(ctx, s.q(`SELECT file_path FROM images
		WHERE owner_kind = ? AND owner_id IN (SELECT id FROM movies WHERE library_id = ?)`),
		OwnerMovie, id)
	if err != nil {
		return DeletedLibrary{}, fmt.Errorf("catalog: delete library: %w", err)
	}
	for rows.Next() {
		var path string
		if err := rows.Scan(&path); err != nil {
			rows.Close()
			return DeletedLibrary{}, fmt.Errorf("catalog: delete library: %w", err)
		}
		out.ImagePaths = append(out.ImagePaths, path)
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		return DeletedLibrary{}, fmt.Errorf("catalog: delete library: %w", err)
	}

	for _, stmt := range []string{
		`DELETE FROM credits WHERE owner_kind = ?
			AND owner_id IN (SELECT id FROM movies WHERE library_id = ?)`,
		`DELETE FROM external_ids WHERE owner_kind = ?
			AND owner_id IN (SELECT id FROM movies WHERE library_id = ?)`,
		`DELETE FROM images WHERE owner_kind = ?
			AND owner_id IN (SELECT id FROM movies WHERE library_id = ?)`,
		// Watch progress is owned by the playback package but lives in the same
		// database and also has no foreign key to movies.
		`DELETE FROM watch_progress WHERE owner_kind = ?
			AND owner_id IN (SELECT id FROM movies WHERE library_id = ?)`,
	} {
		if _, err := tx.ExecContext(ctx, s.q(stmt), OwnerMovie, id); err != nil {
			return DeletedLibrary{}, fmt.Errorf("catalog: delete library: %w", err)
		}
	}
	// Shows: series, seasons and episodes cascade from the library, but their
	// external ids, images and (for episodes) watch progress have no foreign
	// key, so they need the same subquery treatment before the cascade runs.
	// Episodes carry series_id as well as season_id, so one series subquery
	// reaches every level.
	levels := []struct {
		ownerKind string
		owners    string
		watch     bool
	}{
		{OwnerSeries, `SELECT id FROM series WHERE library_id = ?`, false},
		{OwnerSeason, `SELECT id FROM seasons
			WHERE series_id IN (SELECT id FROM series WHERE library_id = ?)`, false},
		{OwnerEpisode, `SELECT id FROM episodes
			WHERE series_id IN (SELECT id FROM series WHERE library_id = ?)`, true},
	}
	for _, level := range levels {
		imgRows, err := tx.QueryContext(ctx, s.q(`SELECT file_path FROM images
			WHERE owner_kind = ? AND owner_id IN (`+level.owners+`)`), level.ownerKind, id)
		if err != nil {
			return DeletedLibrary{}, fmt.Errorf("catalog: delete library: %w", err)
		}
		for imgRows.Next() {
			var path string
			if err := imgRows.Scan(&path); err != nil {
				imgRows.Close()
				return DeletedLibrary{}, fmt.Errorf("catalog: delete library: %w", err)
			}
			out.ImagePaths = append(out.ImagePaths, path)
		}
		imgRows.Close()
		if err := imgRows.Err(); err != nil {
			return DeletedLibrary{}, fmt.Errorf("catalog: delete library: %w", err)
		}

		stmts := []string{
			`DELETE FROM credits WHERE owner_kind = ?
				AND owner_id IN (` + level.owners + `)`,
			`DELETE FROM external_ids WHERE owner_kind = ?
				AND owner_id IN (` + level.owners + `)`,
			`DELETE FROM images WHERE owner_kind = ?
				AND owner_id IN (` + level.owners + `)`,
		}
		// watch_progress only knows the movie and episode owner kinds.
		if level.watch {
			stmts = append(stmts, `DELETE FROM watch_progress WHERE owner_kind = ?
				AND owner_id IN (`+level.owners+`)`)
		}
		for _, stmt := range stmts {
			if _, err := tx.ExecContext(ctx, s.q(stmt), level.ownerKind, id); err != nil {
				return DeletedLibrary{}, fmt.Errorf("catalog: delete library: %w", err)
			}
		}
	}

	// tracks cascade from video_files and movie_provider_data from movies.
	if _, err := tx.ExecContext(ctx, s.q("DELETE FROM video_files WHERE library_id = ?"), id); err != nil {
		return DeletedLibrary{}, fmt.Errorf("catalog: delete library: %w", err)
	}
	if _, err := tx.ExecContext(ctx, s.q("DELETE FROM movies WHERE library_id = ?"), id); err != nil {
		return DeletedLibrary{}, fmt.Errorf("catalog: delete library: %w", err)
	}
	// Grants belong to the accounts package but live in the same database and
	// have no foreign key to the library.
	if _, err := tx.ExecContext(ctx, s.q("DELETE FROM access_grants WHERE scope_type = 'library' AND scope_id = ?"), id); err != nil {
		return DeletedLibrary{}, fmt.Errorf("catalog: delete library: %w", err)
	}
	if _, err := tx.ExecContext(ctx, s.q("DELETE FROM libraries WHERE id = ?"), id); err != nil {
		return DeletedLibrary{}, fmt.Errorf("catalog: delete library: %w", err)
	}
	if s.index != nil {
		if err := s.index.DropLibrary(ctx, tx, id); err != nil {
			return DeletedLibrary{}, fmt.Errorf("catalog: delete library: search index: %w", err)
		}
	}
	if err := tx.Commit(); err != nil {
		return DeletedLibrary{}, fmt.Errorf("catalog: delete library: %w", err)
	}
	return out, nil
}
