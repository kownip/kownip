// Package playback holds what the playback endpoints share, such as the
// identity of the user a request belongs to.
package playback

import (
	"context"

	"github.com/kownip/moss/internal/platform/identity"
)

// UserID returns the id of the user making the request, read from the
// identity the auth middleware stores in the context. The server only mounts
// the routes that call it behind that middleware, so a request without an
// identity never reaches them; the empty id it would get is never a real user.
func UserID(ctx context.Context) string {
	if u, ok := identity.UserFrom(ctx); ok {
		return u.ID
	}
	return ""
}
