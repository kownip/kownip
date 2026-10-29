package users_test

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"testing"
	"time"

	"github.com/kownip/moss/internal/accounts/users"
	"github.com/kownip/moss/internal/platform/db/dbtest"
)

// hashedToken is the stored form of a session token.
func hashedToken(token string) string {
	sum := sha256.Sum256([]byte(token))
	return hex.EncodeToString(sum[:])
}

func TestVerify(t *testing.T) {
	ctx := context.Background()
	service, _ := newService(t)
	alice := createUser(t, service, "alice")

	got, err := service.Verify(ctx, "alice", testPassword)
	if err != nil {
		t.Fatal(err)
	}
	if got.ID != alice.ID {
		t.Fatalf("verified user = %q, want %q", got.ID, alice.ID)
	}

	if _, err := service.Verify(ctx, "alice", "wrong horse battery"); !errors.Is(err, users.ErrInvalidCredentials) {
		t.Fatalf("wrong password = %v, want ErrInvalidCredentials", err)
	}
	if _, err := service.Verify(ctx, "nobody", testPassword); !errors.Is(err, users.ErrInvalidCredentials) {
		t.Fatalf("unknown user = %v, want ErrInvalidCredentials", err)
	}

	disabled := createUser(t, service, "bob")
	if err := service.SetDisabled(ctx, disabled.ID, true); err != nil {
		t.Fatal(err)
	}
	if _, err := service.Verify(ctx, "bob", testPassword); !errors.Is(err, users.ErrInvalidCredentials) {
		t.Fatalf("disabled user = %v, want ErrInvalidCredentials", err)
	}

	newPassword := "a completely different one"
	if err := service.SetPassword(ctx, alice.ID, newPassword); err != nil {
		t.Fatal(err)
	}
	if _, err := service.Verify(ctx, "alice", testPassword); !errors.Is(err, users.ErrInvalidCredentials) {
		t.Fatalf("old password = %v, want ErrInvalidCredentials", err)
	}
	if _, err := service.Verify(ctx, "alice", newPassword); err != nil {
		t.Fatalf("new password: %v", err)
	}
}

func TestSessionLifecycle(t *testing.T) {
	ctx := context.Background()
	now := time.Date(2026, 3, 4, 5, 6, 7, 0, time.UTC)
	current := now

	store := users.NewStore(dbtest.Open(t))
	service := users.NewServiceWithClock(store, func() time.Time { return current })

	alice := createUser(t, service, "alice")
	ttl := time.Hour

	// A live session resolves to its user and does not move last_seen_at.
	live, err := service.CreateSession(ctx, alice.ID, ttl)
	if err != nil {
		t.Fatal(err)
	}
	if !live.Session.CreatedAt.Equal(now) || !live.Session.LastSeenAt.Equal(now) || !live.Session.ExpiresAt.Equal(now.Add(ttl)) {
		t.Fatalf("session times = %v/%v/%v", live.Session.CreatedAt, live.Session.LastSeenAt, live.Session.ExpiresAt)
	}
	session, user, err := service.LookupSession(ctx, live.Token)
	if err != nil {
		t.Fatal(err)
	}
	if session.ID != live.Session.ID || user.ID != alice.ID {
		t.Fatalf("lookup = session %q user %q, want session %q user %q", session.ID, user.ID, live.Session.ID, alice.ID)
	}
	if !session.LastSeenAt.Equal(now) {
		t.Errorf("last seen = %v, want %v unchanged", session.LastSeenAt, now)
	}

	// An unknown token is not found.
	if _, _, err := service.LookupSession(ctx, "not-a-token"); !errors.Is(err, users.ErrNotFound) {
		t.Fatalf("unknown token = %v, want ErrNotFound", err)
	}

	// Revoking takes the session out of use and records the time. Revoking it
	// again is not an error.
	if err := service.RevokeSession(ctx, live.Session.ID); err != nil {
		t.Fatal(err)
	}
	if _, _, err := service.LookupSession(ctx, live.Token); !errors.Is(err, users.ErrNotFound) {
		t.Fatalf("revoked session = %v, want ErrNotFound", err)
	}
	stored, err := store.SessionByTokenHash(ctx, hashedToken(live.Token))
	if err != nil {
		t.Fatal(err)
	}
	if stored.RevokedAt == nil || !stored.RevokedAt.Equal(now) {
		t.Fatalf("revoked at = %v, want %v", stored.RevokedAt, now)
	}
	if err := service.RevokeSession(ctx, live.Session.ID); err != nil {
		t.Fatalf("second revoke: %v", err)
	}

	// A disabled user's session stops resolving.
	bob := createUser(t, service, "bob")
	bobSession, err := service.CreateSession(ctx, bob.ID, ttl)
	if err != nil {
		t.Fatal(err)
	}
	if err := service.SetDisabled(ctx, bob.ID, true); err != nil {
		t.Fatal(err)
	}
	if _, _, err := service.LookupSession(ctx, bobSession.Token); !errors.Is(err, users.ErrNotFound) {
		t.Fatalf("disabled user's session = %v, want ErrNotFound", err)
	}

	// Revoking a user's sessions leaves another user's alone.
	dave := createUser(t, service, "dave")
	erin := createUser(t, service, "erin")
	first, err := service.CreateSession(ctx, dave.ID, ttl)
	if err != nil {
		t.Fatal(err)
	}
	second, err := service.CreateSession(ctx, dave.ID, ttl)
	if err != nil {
		t.Fatal(err)
	}
	other, err := service.CreateSession(ctx, erin.ID, ttl)
	if err != nil {
		t.Fatal(err)
	}
	if err := service.RevokeUserSessions(ctx, dave.ID); err != nil {
		t.Fatal(err)
	}
	for _, token := range []string{first.Token, second.Token} {
		if _, _, err := service.LookupSession(ctx, token); !errors.Is(err, users.ErrNotFound) {
			t.Fatalf("revoked user session = %v, want ErrNotFound", err)
		}
	}
	if _, _, err := service.LookupSession(ctx, other.Token); err != nil {
		t.Fatalf("other user's session: %v", err)
	}

	// A session expires as soon as expires_at is reached.
	current = now.Add(ttl)
	if _, _, err := service.LookupSession(ctx, other.Token); !errors.Is(err, users.ErrNotFound) {
		t.Fatalf("expired session = %v, want ErrNotFound", err)
	}
}
