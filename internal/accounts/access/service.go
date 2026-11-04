package access

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"fmt"
	"slices"
	"time"

	"github.com/kownip/moss/internal/accounts/users"
)

// Service manages roles and grants and answers access questions.
type Service struct {
	store *Store
	users *users.Service
}

// NewService returns a Service. users supplies the administrator flag.
func NewService(store *Store, userService *users.Service) *Service {
	return &Service{store: store, users: userService}
}

// CreateRole creates a role named name.
func (s *Service) CreateRole(ctx context.Context, name string) (Role, error) {
	if err := ValidateName(name); err != nil {
		return Role{}, err
	}
	id, err := newID()
	if err != nil {
		return Role{}, err
	}
	r := Role{ID: id, Name: name, CreatedAt: time.Now().UTC().Truncate(time.Millisecond)}
	if err := s.store.CreateRole(ctx, r); err != nil {
		return Role{}, err
	}
	return r, nil
}

// ListRoles returns every role ordered by name.
func (s *Service) ListRoles(ctx context.Context) ([]Role, error) { return s.store.ListRoles(ctx) }

// RenameRole renames role id.
func (s *Service) RenameRole(ctx context.Context, id, name string) (Role, error) {
	if err := ValidateName(name); err != nil {
		return Role{}, err
	}
	return s.store.RenameRole(ctx, id, name)
}

// DeleteRole deletes role id with its memberships and grants.
func (s *Service) DeleteRole(ctx context.Context, id string) error {
	return s.store.DeleteRole(ctx, id)
}

// UserRoles returns the role ids of userID.
func (s *Service) UserRoles(ctx context.Context, userID string) ([]string, error) {
	return s.store.UserRoleIDs(ctx, userID)
}

// SetUserRoles replaces the roles of userID.
func (s *Service) SetUserRoles(ctx context.Context, userID string, roleIDs []string) error {
	return s.store.SetUserRoles(ctx, userID, unique(roleIDs))
}

// LibraryAccess returns the roles and users granted libraryID.
func (s *Service) LibraryAccess(ctx context.Context, libraryID string) (roleIDs, userIDs []string, err error) {
	return s.store.LibraryAccess(ctx, libraryID)
}

// SetLibraryAccess replaces the grants on libraryID.
func (s *Service) SetLibraryAccess(ctx context.Context, libraryID string, roleIDs, userIDs []string) error {
	return s.store.SetLibraryAccess(ctx, libraryID, unique(roleIDs), unique(userIDs))
}

// Grants is the role and library view of every user and role, read in one
// pass. Each map is keyed by a user or role id; a missing key means none.
type Grants struct {
	// UserRoles maps a user id to the ids of the roles they hold.
	UserRoles map[string][]string
	// UserLibraries maps a user id to the libraries granted to them directly.
	UserLibraries map[string][]string
	// RoleMembers maps a role id to the ids of the users who hold it.
	RoleMembers map[string][]string
	// RoleLibraries maps a role id to the libraries granted to it.
	RoleLibraries map[string][]string
}

// AllGrants returns the grants of every user and role.
func (s *Service) AllGrants(ctx context.Context) (Grants, error) {
	var (
		g   Grants
		err error
	)
	if g.UserRoles, err = s.store.UserRoleMap(ctx); err != nil {
		return Grants{}, err
	}
	if g.UserLibraries, err = s.store.UserLibraryMap(ctx); err != nil {
		return Grants{}, err
	}
	if g.RoleMembers, err = s.store.RoleMemberMap(ctx); err != nil {
		return Grants{}, err
	}
	if g.RoleLibraries, err = s.store.RoleLibraryMap(ctx); err != nil {
		return Grants{}, err
	}
	return g, nil
}

// Libraries returns the ids of the libraries userID may see: all of them for
// an administrator, else those granted through a role or directly. A missing
// or disabled user sees none.
func (s *Service) Libraries(ctx context.Context, userID string) ([]string, error) {
	admin, ok, err := s.visible(ctx, userID)
	if err != nil || !ok {
		return []string{}, err
	}
	if admin {
		return s.store.AllLibraryIDs(ctx)
	}
	return s.store.GrantedLibraryIDs(ctx, userID)
}

// Allowed reports whether userID may see libraryID.
func (s *Service) Allowed(ctx context.Context, userID, libraryID string) (bool, error) {
	ids, err := s.Libraries(ctx, userID)
	if err != nil {
		return false, err
	}
	return slices.Contains(ids, libraryID), nil
}

// visible reports whether userID is an enabled user and whether they administer.
func (s *Service) visible(ctx context.Context, userID string) (admin, ok bool, err error) {
	u, err := s.users.ByID(ctx, userID)
	if errors.Is(err, users.ErrNotFound) {
		return false, false, nil
	}
	if err != nil {
		return false, false, err
	}
	return u.IsAdmin, !u.Disabled, nil
}

// unique drops repeated ids, keeping order.
func unique(ids []string) []string {
	out := make([]string, 0, len(ids))
	seen := map[string]bool{}
	for _, id := range ids {
		if !seen[id] {
			seen[id] = true
			out = append(out, id)
		}
	}
	return out
}

// newID returns a random role id.
func newID() (string, error) {
	b := make([]byte, 16)
	if _, err := rand.Read(b); err != nil {
		return "", fmt.Errorf("access: read id: %w", err)
	}
	return hex.EncodeToString(b), nil
}
