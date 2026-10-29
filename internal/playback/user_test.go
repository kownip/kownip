package playback

import (
	"context"
	"testing"

	"github.com/kownip/moss/internal/platform/identity"
)

func TestUserIDDefaultsToLocal(t *testing.T) {
	if got := UserID(context.Background()); got != LocalUser {
		t.Errorf("UserID = %q, want %q", got, LocalUser)
	}
}

func TestUserIDReadsIdentity(t *testing.T) {
	ctx := identity.WithUser(context.Background(), identity.User{ID: "u1"})
	if got := UserID(ctx); got != "u1" {
		t.Errorf("UserID = %q, want u1", got)
	}
}
