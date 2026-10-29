// Package playback holds what the playback endpoints share, such as the
// identity of the user a request belongs to.
package playback

import (
	"context"

	"github.com/kownip/moss/internal/platform/identity"
)

// LocalUser is the user every request falls back to while accounts do not
// exist or a request carries no session.
const LocalUser = "local"

// UserID returns the id of the user making the request. It is read from the
// identity the auth middleware stores in the context; a request without one is
// still the local user until the fallback is removed.
func UserID(ctx context.Context) string {
	if u, ok := identity.UserFrom(ctx); ok && u.ID != "" {
		return u.ID
	}
	return LocalUser
}
