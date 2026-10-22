package playback

import (
	"context"
	"testing"
)

func TestUserIDDefaultsToLocal(t *testing.T) {
	if got := UserID(context.Background()); got != LocalUser {
		t.Errorf("UserID = %q, want %q", got, LocalUser)
	}
}
