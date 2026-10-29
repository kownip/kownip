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
