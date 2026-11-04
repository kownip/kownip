package access

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/kownip/moss/internal/platform/db"
)

// Store keeps roles, memberships and grants. It reads the users and libraries
// tables only to check that an id exists.
type Store struct {
	db *sql.DB
}

// NewStore returns a Store over database.
func NewStore(database *sql.DB) *Store { return &Store{db: database} }

func (s *Store) q(query string) string { return db.Rebind(s.db, query) }

func isUniqueViolation(err error) bool {
	m := strings.ToLower(err.Error())
	return strings.Contains(m, "unique") || strings.Contains(m, "duplicate key")
}

// CreateRole inserts r. A taken name reports ErrNameTaken.
func (s *Store) CreateRole(ctx context.Context, r Role) error {
	var one int
	err := s.db.QueryRowContext(ctx, s.q("SELECT 1 FROM roles WHERE name = ?"), r.Name).Scan(&one)
	switch {
	case err == nil:
		return ErrNameTaken
	case !errors.Is(err, sql.ErrNoRows):
		return fmt.Errorf("access: check role name: %w", err)
	}
	_, err = s.db.ExecContext(ctx, s.q("INSERT INTO roles (id, name, created_at) VALUES (?, ?, ?)"),
		r.ID, r.Name, r.CreatedAt.UnixMilli())
	if err != nil {
		if isUniqueViolation(err) {
			return ErrNameTaken
		}
		return fmt.Errorf("access: insert role: %w", err)
	}
	return nil
}

// ListRoles returns every role ordered by name.
func (s *Store) ListRoles(ctx context.Context) ([]Role, error) {
	rows, err := s.db.QueryContext(ctx, "SELECT id, name, created_at FROM roles ORDER BY name")
	if err != nil {
		return nil, fmt.Errorf("access: list roles: %w", err)
	}
	defer rows.Close()
	var out []Role
	for rows.Next() {
		r, err := scanRole(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, r)
	}
	return out, rows.Err()
}

type scanner interface{ Scan(dest ...any) error }

func scanRole(row scanner) (Role, error) {
	var r Role
	var created int64
	if err := row.Scan(&r.ID, &r.Name, &created); err != nil {
		return Role{}, fmt.Errorf("access: scan role: %w", err)
	}
	r.CreatedAt = time.UnixMilli(created).UTC()
	return r, nil
}

// RenameRole sets the name of role id and returns it. A missing role reports
// ErrNotFound, a taken name ErrNameTaken.
func (s *Store) RenameRole(ctx context.Context, id, name string) (Role, error) {
	var holder string
	err := s.db.QueryRowContext(ctx, s.q("SELECT id FROM roles WHERE name = ?"), name).Scan(&holder)
	switch {
	case err == nil && holder != id:
		return Role{}, ErrNameTaken
	case err != nil && !errors.Is(err, sql.ErrNoRows):
		return Role{}, fmt.Errorf("access: check role name: %w", err)
	}
	res, err := s.db.ExecContext(ctx, s.q("UPDATE roles SET name = ? WHERE id = ?"), name, id)
	if err != nil {
		if isUniqueViolation(err) {
			return Role{}, ErrNameTaken
		}
		return Role{}, fmt.Errorf("access: rename role: %w", err)
	}
	if n, err := res.RowsAffected(); err != nil || n == 0 {
		if err != nil {
			return Role{}, fmt.Errorf("access: rename role: %w", err)
		}
		return Role{}, ErrNotFound
	}
	return scanRole(s.db.QueryRowContext(ctx, s.q("SELECT id, name, created_at FROM roles WHERE id = ?"), id))
}

// DeleteRole removes role id with its memberships and grants in one
// transaction. A missing role reports ErrNotFound.
func (s *Store) DeleteRole(ctx context.Context, id string) error {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return fmt.Errorf("access: begin delete role: %w", err)
	}
	defer tx.Rollback()
	res, err := tx.ExecContext(ctx, s.q("DELETE FROM roles WHERE id = ?"), id)
	if err != nil {
		return fmt.Errorf("access: delete role: %w", err)
	}
	if n, err := res.RowsAffected(); err != nil {
		return fmt.Errorf("access: delete role: %w", err)
	} else if n == 0 {
		return ErrNotFound
	}
	for _, stmt := range []string{
		"DELETE FROM user_roles WHERE role_id = ?",
		"DELETE FROM access_grants WHERE principal_type = 'role' AND principal_id = ?",
	} {
		if _, err := tx.ExecContext(ctx, s.q(stmt), id); err != nil {
			return fmt.Errorf("access: delete role: %w", err)
		}
	}
	return commit(tx, "delete role")
}

func commit(tx *sql.Tx, what string) error {
	if err := tx.Commit(); err != nil {
		return fmt.Errorf("access: commit %s: %w", what, err)
	}
	return nil
}

// exists reports whether table has a row with that id.
func exists(ctx context.Context, tx *sql.Tx, s *Store, table, id string) (bool, error) {
	var one int
	err := tx.QueryRowContext(ctx, s.q("SELECT 1 FROM "+table+" WHERE id = ?"), id).Scan(&one)
	if errors.Is(err, sql.ErrNoRows) {
		return false, nil
	}
	if err != nil {
		return false, fmt.Errorf("access: check %s: %w", table, err)
	}
	return true, nil
}

// requireAll returns ErrNotFound unless every id exists in table.
func requireAll(ctx context.Context, tx *sql.Tx, s *Store, table string, ids []string) error {
	for _, id := range ids {
		ok, err := exists(ctx, tx, s, table, id)
		if err != nil {
			return err
		}
		if !ok {
			return ErrNotFound
		}
	}
	return nil
}

// column reads the single text column of query into a sorted slice.
func column(ctx context.Context, q interface {
	QueryContext(context.Context, string, ...any) (*sql.Rows, error)
}, query string, args ...any) ([]string, error) {
	rows, err := q.QueryContext(ctx, query, args...)
	if err != nil {
		return nil, fmt.Errorf("access: query: %w", err)
	}
	defer rows.Close()
	out := []string{}
	for rows.Next() {
		var v string
		if err := rows.Scan(&v); err != nil {
			return nil, fmt.Errorf("access: scan: %w", err)
		}
		out = append(out, v)
	}
	return out, rows.Err()
}

// UserRoleIDs returns the ids of the roles userID holds. A missing user
// reports ErrNotFound.
func (s *Store) UserRoleIDs(ctx context.Context, userID string) ([]string, error) {
	if err := s.requireOne(ctx, "users", userID); err != nil {
		return nil, err
	}
	return column(ctx, s.db, s.q("SELECT role_id FROM user_roles WHERE user_id = ? ORDER BY role_id"), userID)
}

func (s *Store) requireOne(ctx context.Context, table, id string) error {
	var one int
	err := s.db.QueryRowContext(ctx, s.q("SELECT 1 FROM "+table+" WHERE id = ?"), id).Scan(&one)
	if errors.Is(err, sql.ErrNoRows) {
		return ErrNotFound
	}
	if err != nil {
		return fmt.Errorf("access: check %s: %w", table, err)
	}
	return nil
}

// SetUserRoles replaces the roles of userID with roleIDs. An unknown user or
// role reports ErrNotFound and changes nothing.
func (s *Store) SetUserRoles(ctx context.Context, userID string, roleIDs []string) error {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return fmt.Errorf("access: begin set user roles: %w", err)
	}
	defer tx.Rollback()
	if err := requireAll(ctx, tx, s, "users", []string{userID}); err != nil {
		return err
	}
	if err := requireAll(ctx, tx, s, "roles", roleIDs); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, s.q("DELETE FROM user_roles WHERE user_id = ?"), userID); err != nil {
		return fmt.Errorf("access: clear user roles: %w", err)
	}
	for _, id := range roleIDs {
		if _, err := tx.ExecContext(ctx, s.q("INSERT INTO user_roles (user_id, role_id) VALUES (?, ?)"), userID, id); err != nil {
			return fmt.Errorf("access: insert user role: %w", err)
		}
	}
	return commit(tx, "set user roles")
}

// LibraryAccess returns the roles and users granted libraryID. A missing
// library reports ErrNotFound.
func (s *Store) LibraryAccess(ctx context.Context, libraryID string) (roleIDs, userIDs []string, err error) {
	if err := s.requireOne(ctx, "libraries", libraryID); err != nil {
		return nil, nil, err
	}
	const base = "SELECT principal_id FROM access_grants WHERE scope_type = 'library' AND scope_id = ? AND principal_type = ? ORDER BY principal_id"
	if roleIDs, err = column(ctx, s.db, s.q(base), libraryID, "role"); err != nil {
		return nil, nil, err
	}
	if userIDs, err = column(ctx, s.db, s.q(base), libraryID, "user"); err != nil {
		return nil, nil, err
	}
	return roleIDs, userIDs, nil
}

// SetLibraryAccess replaces the grants on libraryID. An unknown library, role
// or user reports ErrNotFound and changes nothing.
func (s *Store) SetLibraryAccess(ctx context.Context, libraryID string, roleIDs, userIDs []string) error {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return fmt.Errorf("access: begin set library access: %w", err)
	}
	defer tx.Rollback()
	if err := requireAll(ctx, tx, s, "libraries", []string{libraryID}); err != nil {
		return err
	}
	if err := requireAll(ctx, tx, s, "roles", roleIDs); err != nil {
		return err
	}
	if err := requireAll(ctx, tx, s, "users", userIDs); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, s.q("DELETE FROM access_grants WHERE scope_type = 'library' AND scope_id = ?"), libraryID); err != nil {
		return fmt.Errorf("access: clear grants: %w", err)
	}
	now := time.Now().UnixMilli()
	insert := s.q("INSERT INTO access_grants (principal_type, principal_id, scope_type, scope_id, created_at) VALUES (?, ?, 'library', ?, ?)")
	for _, id := range roleIDs {
		if _, err := tx.ExecContext(ctx, insert, "role", id, libraryID, now); err != nil {
			return fmt.Errorf("access: insert grant: %w", err)
		}
	}
	for _, id := range userIDs {
		if _, err := tx.ExecContext(ctx, insert, "user", id, libraryID, now); err != nil {
			return fmt.Errorf("access: insert grant: %w", err)
		}
	}
	// A change of who may see the library moves its stamp, so the cached title
	// lists of everyone who could see it revalidate.
	if _, err := tx.ExecContext(ctx, s.q("UPDATE libraries SET updated_at = CASE WHEN updated_at >= ? THEN updated_at + 1 ELSE ? END WHERE id = ?"),
		now, now, libraryID); err != nil {
		return fmt.Errorf("access: touch library: %w", err)
	}
	return commit(tx, "set library access")
}

// grantedLibraries are the libraries userID may see through a direct grant or
// one of their roles.
const grantedLibraries = `SELECT DISTINCT g.scope_id FROM access_grants g
	WHERE g.scope_type = 'library' AND (
		(g.principal_type = 'user' AND g.principal_id = ?)
		OR (g.principal_type = 'role' AND g.principal_id IN (SELECT role_id FROM user_roles WHERE user_id = ?)))
	AND g.scope_id IN (SELECT id FROM libraries) ORDER BY g.scope_id`

// GrantedLibraryIDs returns the libraries granted to userID, by role or
// directly. It ignores the admin flag.
func (s *Store) GrantedLibraryIDs(ctx context.Context, userID string) ([]string, error) {
	return column(ctx, s.db, s.q(grantedLibraries), userID, userID)
}

// AllLibraryIDs returns every library id.
func (s *Store) AllLibraryIDs(ctx context.Context) ([]string, error) {
	return column(ctx, s.db, "SELECT id FROM libraries ORDER BY id")
}

// pairMap reads two text columns of query into a map from the first to the
// sorted list of the second. Rows whose key has no entry are simply absent.
func (s *Store) pairMap(ctx context.Context, query string, args ...any) (map[string][]string, error) {
	rows, err := s.db.QueryContext(ctx, s.q(query), args...)
	if err != nil {
		return nil, fmt.Errorf("access: query: %w", err)
	}
	defer rows.Close()
	out := map[string][]string{}
	for rows.Next() {
		var key, value string
		if err := rows.Scan(&key, &value); err != nil {
			return nil, fmt.Errorf("access: scan: %w", err)
		}
		out[key] = append(out[key], value)
	}
	return out, rows.Err()
}

// UserRoleMap returns, per user id, the ids of the roles the user holds.
func (s *Store) UserRoleMap(ctx context.Context) (map[string][]string, error) {
	return s.pairMap(ctx, "SELECT user_id, role_id FROM user_roles WHERE user_id IN (SELECT id FROM users) ORDER BY user_id, role_id")
}

// RoleMemberMap returns, per role id, the ids of the users who hold the role.
func (s *Store) RoleMemberMap(ctx context.Context) (map[string][]string, error) {
	return s.pairMap(ctx, "SELECT role_id, user_id FROM user_roles WHERE user_id IN (SELECT id FROM users) ORDER BY role_id, user_id")
}

// UserLibraryMap returns, per user id, the libraries granted to that user
// directly, not through a role.
func (s *Store) UserLibraryMap(ctx context.Context) (map[string][]string, error) {
	return s.pairMap(ctx, "SELECT principal_id, scope_id FROM access_grants WHERE scope_type = 'library' AND principal_type = 'user' "+
		"AND scope_id IN (SELECT id FROM libraries) ORDER BY principal_id, scope_id")
}

// RoleLibraryMap returns, per role id, the libraries granted to that role.
func (s *Store) RoleLibraryMap(ctx context.Context) (map[string][]string, error) {
	return s.pairMap(ctx, "SELECT principal_id, scope_id FROM access_grants WHERE scope_type = 'library' AND principal_type = 'role' "+
		"AND scope_id IN (SELECT id FROM libraries) ORDER BY principal_id, scope_id")
}
