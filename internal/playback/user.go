// Package playback holds what the playback endpoints share, such as the
// identity of the user a request belongs to.
package playback

import "context"

// LocalUser is the only user while accounts do not exist yet.
const LocalUser = "local"

type userKey struct{}

// UserID returns the id of the user making the request. There are no accounts
// yet, so every request is the local user; this is the seam where an
// authenticated id will later be read from the request context.
func UserID(ctx context.Context) string {
	if id, ok := ctx.Value(userKey{}).(string); ok && id != "" {
		return id
	}
	return LocalUser
}
