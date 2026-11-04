// Package users stores local accounts: the user rows, their argon2id password
// credentials and their login sessions. A session holds only the hash of the
// token handed to the client.
package users

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/kownip/moss/internal/platform/db"
)

const (
	userColumns    = "id, username, display_name, is_admin, disabled, created_at, updated_at"
	sessionColumns = "id, user_id, created_at, last_seen_at, expires_at, revoked_at"
)

// Store keeps users, credentials and auth sessions.
type Store struct {
	db *sql.DB
}

// NewStore returns a Store over database.
func NewStore(database *sql.DB) *Store { return &Store{db: database} }

// CreateUser inserts u and its password hash in one transaction, so a user
// never exists without credentials. A username another row uses reports
// ErrUsernameTaken.
func (s *Store) CreateUser(ctx context.Context, u User, passwordHash string) error {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return fmt.Errorf("users: begin create: %w", err)
	}
	defer tx.Rollback()

	var exists int
	err = tx.QueryRowContext(ctx, db.Rebind(s.db, "SELECT 1 FROM users WHERE username = ?"), u.Username).Scan(&exists)
	switch {
	case err == nil:
		return ErrUsernameTaken
	case !errors.Is(err, sql.ErrNoRows):
		return fmt.Errorf("users: check username: %w", err)
	}

	insertUser := db.Rebind(s.db, "INSERT INTO users ("+userColumns+") VALUES (?, ?, ?, ?, ?, ?, ?)")
	if _, err := tx.ExecContext(ctx, insertUser, u.ID, u.Username, u.DisplayName, u.IsAdmin, u.Disabled,
		u.CreatedAt.UnixMilli(), u.UpdatedAt.UnixMilli()); err != nil {
		if isUniqueViolation(err) {
			return ErrUsernameTaken
		}
		return fmt.Errorf("users: insert user: %w", err)
	}

	insertCredentials := db.Rebind(s.db, "INSERT INTO credentials (user_id, password_hash, updated_at) VALUES (?, ?, ?)")
	if _, err := tx.ExecContext(ctx, insertCredentials, u.ID, passwordHash, u.UpdatedAt.UnixMilli()); err != nil {
		return fmt.Errorf("users: insert credentials: %w", err)
	}

	if err := tx.Commit(); err != nil {
		return fmt.Errorf("users: commit create: %w", err)
	}
	return nil
}

// isUniqueViolation reports whether err is a duplicate key, which SQLite and
// Postgres word differently.
func isUniqueViolation(err error) bool {
	msg := err.Error()
	return strings.Contains(msg, "UNIQUE") || strings.Contains(msg, "duplicate key")
}

// UserByID returns the user with the given id, or ErrNotFound.
func (s *Store) UserByID(ctx context.Context, id string) (User, error) {
	query := db.Rebind(s.db, "SELECT "+userColumns+" FROM users WHERE id = ?")
	u, err := scanUser(s.db.QueryRowContext(ctx, query, id))
	if errors.Is(err, sql.ErrNoRows) {
		return User{}, ErrNotFound
	}
	if err != nil {
		return User{}, fmt.Errorf("users: get user by id: %w", err)
	}
	return u, nil
}

// UserByUsername returns the user with the given username, or ErrNotFound.
func (s *Store) UserByUsername(ctx context.Context, username string) (User, error) {
	query := db.Rebind(s.db, "SELECT "+userColumns+" FROM users WHERE username = ?")
	u, err := scanUser(s.db.QueryRowContext(ctx, query, username))
	if errors.Is(err, sql.ErrNoRows) {
		return User{}, ErrNotFound
	}
	if err != nil {
		return User{}, fmt.Errorf("users: get user by username: %w", err)
	}
	return u, nil
}

// ListUsers returns every user, ordered by username.
func (s *Store) ListUsers(ctx context.Context) ([]User, error) {
	rows, err := s.db.QueryContext(ctx, "SELECT "+userColumns+" FROM users ORDER BY username")
	if err != nil {
		return nil, fmt.Errorf("users: list users: %w", err)
	}
	defer rows.Close()

	var out []User
	for rows.Next() {
		u, err := scanUser(rows)
		if err != nil {
			return nil, fmt.Errorf("users: scan user: %w", err)
		}
		out = append(out, u)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("users: list users: %w", err)
	}
	return out, nil
}

// ListUsersPage returns up to limit users whose username sorts after
// afterUsername ("" for the first page), ordered by username.
func (s *Store) ListUsersPage(ctx context.Context, afterUsername string, limit int) ([]User, error) {
	query := db.Rebind(s.db, "SELECT "+userColumns+" FROM users WHERE username > ? ORDER BY username LIMIT ?")
	rows, err := s.db.QueryContext(ctx, query, afterUsername, limit)
	if err != nil {
		return nil, fmt.Errorf("users: list users page: %w", err)
	}
	defer rows.Close()

	var out []User
	for rows.Next() {
		u, err := scanUser(rows)
		if err != nil {
			return nil, fmt.Errorf("users: scan user: %w", err)
		}
		out = append(out, u)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("users: list users page: %w", err)
	}
	return out, nil
}

// LastSeenByUser returns, per user id, the newest last_seen_at of that user's
// sessions, revoked ones included. A user who never signed in has no entry.
func (s *Store) LastSeenByUser(ctx context.Context) (map[string]time.Time, error) {
	rows, err := s.db.QueryContext(ctx, "SELECT user_id, MAX(last_seen_at) FROM auth_sessions GROUP BY user_id")
	if err != nil {
		return nil, fmt.Errorf("users: last seen: %w", err)
	}
	defer rows.Close()

	out := map[string]time.Time{}
	for rows.Next() {
		var (
			userID string
			seenAt int64
		)
		if err := rows.Scan(&userID, &seenAt); err != nil {
			return nil, fmt.Errorf("users: scan last seen: %w", err)
		}
		out[userID] = time.UnixMilli(seenAt).UTC()
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("users: last seen: %w", err)
	}
	return out, nil
}

// CountEnabledAdmins returns how many users are administrators and not disabled.
func (s *Store) CountEnabledAdmins(ctx context.Context) (int, error) {
	var n int
	query := db.Rebind(s.db, "SELECT COUNT(*) FROM users WHERE is_admin = ? AND disabled = ?")
	if err := s.db.QueryRowContext(ctx, query, true, false).Scan(&n); err != nil {
		return 0, fmt.Errorf("users: count admins: %w", err)
	}
	return n, nil
}

// SetDisplayName sets the display name of user id and bumps updated_at. A
// missing user reports ErrNotFound.
func (s *Store) SetDisplayName(ctx context.Context, id, name string) error {
	query := db.Rebind(s.db, "UPDATE users SET display_name = ?, updated_at = ? WHERE id = ?")
	result, err := s.db.ExecContext(ctx, query, name, time.Now().UnixMilli(), id)
	if err != nil {
		return fmt.Errorf("users: set display name: %w", err)
	}
	if n, err := result.RowsAffected(); err != nil {
		return fmt.Errorf("users: set display name: %w", err)
	} else if n == 0 {
		return ErrNotFound
	}
	return nil
}

// CountUsers returns how many users exist.
func (s *Store) CountUsers(ctx context.Context) (int, error) {
	var n int
	if err := s.db.QueryRowContext(ctx, "SELECT COUNT(*) FROM users").Scan(&n); err != nil {
		return 0, fmt.Errorf("users: count users: %w", err)
	}
	return n, nil
}

// PasswordHash returns the stored hash for userID, or ErrNotFound.
func (s *Store) PasswordHash(ctx context.Context, userID string) (string, error) {
	var hash string
	err := s.db.QueryRowContext(ctx, db.Rebind(s.db, "SELECT password_hash FROM credentials WHERE user_id = ?"),
		userID).Scan(&hash)
	if errors.Is(err, sql.ErrNoRows) {
		return "", ErrNotFound
	}
	if err != nil {
		return "", fmt.Errorf("users: get password hash: %w", err)
	}
	return hash, nil
}

// SetPasswordHash stores hash for userID, creating the credentials row when
// the user has none yet, and bumps the user's updated_at. A missing user
// reports ErrNotFound.
func (s *Store) SetPasswordHash(ctx context.Context, userID, hash string) error {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return fmt.Errorf("users: begin set password: %w", err)
	}
	defer tx.Rollback()

	now := time.Now().UnixMilli()
	touch := db.Rebind(s.db, "UPDATE users SET updated_at = ? WHERE id = ?")
	result, err := tx.ExecContext(ctx, touch, now, userID)
	if err != nil {
		return fmt.Errorf("users: touch user: %w", err)
	}
	if n, err := result.RowsAffected(); err != nil {
		return fmt.Errorf("users: touch user: %w", err)
	} else if n == 0 {
		return ErrNotFound
	}

	upsert := db.Rebind(s.db, "INSERT INTO credentials (user_id, password_hash, updated_at) VALUES (?, ?, ?) "+
		"ON CONFLICT (user_id) DO UPDATE SET password_hash = excluded.password_hash, updated_at = excluded.updated_at")
	if _, err := tx.ExecContext(ctx, upsert, userID, hash, now); err != nil {
		return fmt.Errorf("users: store password hash: %w", err)
	}

	if err := tx.Commit(); err != nil {
		return fmt.Errorf("users: commit set password: %w", err)
	}
	return nil
}

// SetAdmin sets the admin flag of user id and bumps updated_at. A missing user
// reports ErrNotFound.
func (s *Store) SetAdmin(ctx context.Context, id string, admin bool) error {
	return s.setFlag(ctx, "is_admin", id, admin)
}

// SetDisabled sets the disabled flag of user id and bumps updated_at. A
// missing user reports ErrNotFound.
func (s *Store) SetDisabled(ctx context.Context, id string, disabled bool) error {
	return s.setFlag(ctx, "disabled", id, disabled)
}

func (s *Store) setFlag(ctx context.Context, column, id string, value bool) error {
	query := db.Rebind(s.db, "UPDATE users SET "+column+" = ?, updated_at = ? WHERE id = ?")
	result, err := s.db.ExecContext(ctx, query, value, time.Now().UnixMilli(), id)
	if err != nil {
		return fmt.Errorf("users: set %s: %w", column, err)
	}
	n, err := result.RowsAffected()
	if err != nil {
		return fmt.Errorf("users: set %s: %w", column, err)
	}
	if n == 0 {
		return ErrNotFound
	}
	return nil
}

// CreateSession inserts s, storing only tokenHash.
func (s *Store) CreateSession(ctx context.Context, session AuthSession, tokenHash string) error {
	query := db.Rebind(s.db, "INSERT INTO auth_sessions (id, user_id, token_hash, created_at, last_seen_at, expires_at, revoked_at) "+
		"VALUES (?, ?, ?, ?, ?, ?, ?)")
	var revokedAt any
	if session.RevokedAt != nil {
		revokedAt = session.RevokedAt.UnixMilli()
	}
	if _, err := s.db.ExecContext(ctx, query, session.ID, session.UserID, tokenHash,
		session.CreatedAt.UnixMilli(), session.LastSeenAt.UnixMilli(), session.ExpiresAt.UnixMilli(), revokedAt); err != nil {
		return fmt.Errorf("users: insert session: %w", err)
	}
	return nil
}

// SessionByTokenHash returns the session with the given token hash, revoked or
// expired ones included, so the caller decides what state means. It reports
// ErrNotFound for an unknown hash.
func (s *Store) SessionByTokenHash(ctx context.Context, tokenHash string) (AuthSession, error) {
	query := db.Rebind(s.db, "SELECT "+sessionColumns+" FROM auth_sessions WHERE token_hash = ?")
	session, err := scanSession(s.db.QueryRowContext(ctx, query, tokenHash))
	if errors.Is(err, sql.ErrNoRows) {
		return AuthSession{}, ErrNotFound
	}
	if err != nil {
		return AuthSession{}, fmt.Errorf("users: get session: %w", err)
	}
	return session, nil
}

// RevokeSession marks session id revoked at at. Revoking an already revoked
// session is not an error; an unknown id reports ErrNotFound.
func (s *Store) RevokeSession(ctx context.Context, id string, at time.Time) error {
	query := db.Rebind(s.db, "UPDATE auth_sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
	result, err := s.db.ExecContext(ctx, query, at.UnixMilli(), id)
	if err != nil {
		return fmt.Errorf("users: revoke session: %w", err)
	}
	n, err := result.RowsAffected()
	if err != nil {
		return fmt.Errorf("users: revoke session: %w", err)
	}
	if n > 0 {
		return nil
	}

	var exists int
	err = s.db.QueryRowContext(ctx, db.Rebind(s.db, "SELECT 1 FROM auth_sessions WHERE id = ?"), id).Scan(&exists)
	if errors.Is(err, sql.ErrNoRows) {
		return ErrNotFound
	}
	if err != nil {
		return fmt.Errorf("users: check session: %w", err)
	}
	return nil
}

// RevokeUserSessions marks every session of userID revoked at at. A user with
// nothing left to revoke is not an error.
func (s *Store) RevokeUserSessions(ctx context.Context, userID string, at time.Time) error {
	query := db.Rebind(s.db, "UPDATE auth_sessions SET revoked_at = ? WHERE user_id = ? AND revoked_at IS NULL")
	if _, err := s.db.ExecContext(ctx, query, at.UnixMilli(), userID); err != nil {
		return fmt.Errorf("users: revoke user sessions: %w", err)
	}
	return nil
}

// RevokeOtherSessions marks every open session of userID except keepID revoked.
func (s *Store) RevokeOtherSessions(ctx context.Context, userID, keepID string, at time.Time) error {
	query := db.Rebind(s.db, "UPDATE auth_sessions SET revoked_at = ? WHERE user_id = ? AND id <> ? AND revoked_at IS NULL")
	if _, err := s.db.ExecContext(ctx, query, at.UnixMilli(), userID, keepID); err != nil {
		return fmt.Errorf("users: revoke other sessions: %w", err)
	}
	return nil
}

// UpdateSession sets last_seen_at and expires_at of an open session. A revoked
// or unknown id changes nothing and is not an error.
func (s *Store) UpdateSession(ctx context.Context, id string, lastSeen, expires time.Time) error {
	query := db.Rebind(s.db, "UPDATE auth_sessions SET last_seen_at = ?, expires_at = ? WHERE id = ? AND revoked_at IS NULL")
	if _, err := s.db.ExecContext(ctx, query, lastSeen.UnixMilli(), expires.UnixMilli(), id); err != nil {
		return fmt.Errorf("users: update session: %w", err)
	}
	return nil
}

// scanUser reads one row of userColumns.
func scanUser(row interface{ Scan(...any) error }) (User, error) {
	var (
		u                    User
		createdAt, updatedAt int64
	)
	if err := row.Scan(&u.ID, &u.Username, &u.DisplayName, &u.IsAdmin, &u.Disabled, &createdAt, &updatedAt); err != nil {
		return User{}, err
	}
	u.CreatedAt = time.UnixMilli(createdAt).UTC()
	u.UpdatedAt = time.UnixMilli(updatedAt).UTC()
	return u, nil
}

// scanSession reads one row of sessionColumns.
func scanSession(row interface{ Scan(...any) error }) (AuthSession, error) {
	var (
		session                          AuthSession
		createdAt, lastSeenAt, expiresAt int64
		revokedAt                        sql.NullInt64
	)
	if err := row.Scan(&session.ID, &session.UserID, &createdAt, &lastSeenAt, &expiresAt, &revokedAt); err != nil {
		return AuthSession{}, err
	}
	session.CreatedAt = time.UnixMilli(createdAt).UTC()
	session.LastSeenAt = time.UnixMilli(lastSeenAt).UTC()
	session.ExpiresAt = time.UnixMilli(expiresAt).UTC()
	if revokedAt.Valid {
		at := time.UnixMilli(revokedAt.Int64).UTC()
		session.RevokedAt = &at
	}
	return session, nil
}
