// Package identity carries the signed-in user through a request context. It
// sits under every feature so playback and the auth middleware share it
// without importing each other.
package identity

import "context"

// User is the identity of a signed-in user.
type User struct {
	ID          string
	Username    string
	DisplayName string
	IsAdmin     bool
}

type key struct{}

// WithUser returns ctx carrying u.
func WithUser(ctx context.Context, u User) context.Context {
	return context.WithValue(ctx, key{}, u)
}

// UserFrom returns the user in ctx, if the request was authenticated.
func UserFrom(ctx context.Context) (User, bool) {
	u, ok := ctx.Value(key{}).(User)
	return u, ok
}

// Access answers which libraries a user may see. It is the one question the
// features ask of the accounts package, so they do not import it.
type Access interface {
	// Libraries returns the ids of the libraries userID may see.
	Libraries(ctx context.Context, userID string) ([]string, error)
}

// Visible returns a predicate over library ids for the user in ctx. A nil
// Access allows everything (tests and tools without accounts). A request with
// no signed-in user sees nothing, and an administrator sees everything.
func Visible(ctx context.Context, a Access) (func(libraryID string) bool, error) {
	if a == nil {
		return func(string) bool { return true }, nil
	}
	u, ok := UserFrom(ctx)
	if !ok {
		return func(string) bool { return false }, nil
	}
	if u.IsAdmin {
		return func(string) bool { return true }, nil
	}
	ids, err := a.Libraries(ctx, u.ID)
	if err != nil {
		return nil, err
	}
	set := make(map[string]bool, len(ids))
	for _, id := range ids {
		set[id] = true
	}
	return func(id string) bool { return set[id] }, nil
}

// CanSee reports whether the user in ctx may see libraryID.
func CanSee(ctx context.Context, a Access, libraryID string) (bool, error) {
	visible, err := Visible(ctx, a)
	if err != nil {
		return false, err
	}
	return visible(libraryID), nil
}

// VisibleLibraries is Visible as data, for callers that filter in SQL: all is
// true when every library is visible, otherwise ids lists the visible ones
// (none for a request with no signed-in user).
func VisibleLibraries(ctx context.Context, a Access) (all bool, ids []string, err error) {
	if a == nil {
		return true, nil, nil
	}
	u, ok := UserFrom(ctx)
	if !ok {
		return false, nil, nil
	}
	if u.IsAdmin {
		return true, nil, nil
	}
	ids, err = a.Libraries(ctx, u.ID)
	if err != nil {
		return false, nil, err
	}
	return false, ids, nil
}
