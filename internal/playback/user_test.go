package playback

import (
	"context"
	"testing"

	"github.com/kownip/moss/internal/platform/identity"
)

func TestUserIDWithoutIdentityIsEmpty(t *testing.T) {
	if got := UserID(context.Background()); got != "" {
		t.Errorf("UserID = %q, want empty", got)
	}
}

func TestUserIDReadsIdentity(t *testing.T) {
	ctx := identity.WithUser(context.Background(), identity.User{ID: "u1"})
	if got := UserID(ctx); got != "u1" {
		t.Errorf("UserID = %q, want u1", got)
	}
}
