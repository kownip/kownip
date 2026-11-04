package users_test

import (
	"context"
	"errors"
	"testing"
	"time"

	"github.com/kownip/moss/internal/accounts/users"
)

func ptr[T any](v T) *T { return &v }

func TestUpdateGuardsTheLastAdmin(t *testing.T) {
	ctx := context.Background()
	service, _ := newService(t)
	root, err := service.Create(ctx, "root", "", testPassword, true)
	if err != nil {
		t.Fatal(err)
	}

	for name, u := range map[string]users.Update{
		"demote":  {IsAdmin: ptr(false)},
		"disable": {Disabled: ptr(true)},
	} {
		if _, err := service.Update(ctx, root.ID, u); !errors.Is(err, users.ErrLastAdmin) {
			t.Errorf("%s the only admin = %v, want ErrLastAdmin", name, err)
		}
	}

	// With a second admin either change is fine, and then the other is last.
	second, err := service.Create(ctx, "second", "", testPassword, true)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := service.Update(ctx, root.ID, users.Update{IsAdmin: ptr(false)}); err != nil {
		t.Fatalf("demote with a second admin: %v", err)
	}
	if _, err := service.Update(ctx, second.ID, users.Update{Disabled: ptr(true)}); !errors.Is(err, users.ErrLastAdmin) {
		t.Fatalf("disable the remaining admin = %v, want ErrLastAdmin", err)
	}
}

func TestUpdateFieldsAndValidation(t *testing.T) {
	ctx := context.Background()
	service, _ := newService(t)
	alice := createUser(t, service, "alice")

	got, err := service.Update(ctx, alice.ID, users.Update{DisplayName: ptr("Alice A")})
	if err != nil {
		t.Fatal(err)
	}
	if got.DisplayName != "Alice A" || got.IsAdmin || got.Disabled {
		t.Fatalf("updated = %+v", got)
	}
	if _, err := service.Update(ctx, alice.ID, users.Update{DisplayName: ptr("  ")}); !errors.Is(err, users.ErrInvalidDisplayName) {
		t.Fatalf("blank name = %v", err)
	}
	if _, err := service.Update(ctx, alice.ID, users.Update{Password: ptr("short")}); !errors.Is(err, users.ErrInvalidPassword) {
		t.Fatalf("short password = %v", err)
	}
	if _, err := service.Update(ctx, "missing", users.Update{DisplayName: ptr("x")}); !errors.Is(err, users.ErrNotFound) {
		t.Fatalf("missing user = %v", err)
	}
}

func TestUpdateRevokesSessions(t *testing.T) {
	ctx := context.Background()
	service, _ := newService(t)
	alice := createUser(t, service, "alice")

	for name, u := range map[string]users.Update{
		"disable":        {Disabled: ptr(true)},
		"password reset": {Password: ptr("a brand new password")},
	} {
		s, err := service.CreateSession(ctx, alice.ID, time.Hour)
		if err != nil {
			t.Fatal(err)
		}
		if _, err := service.Update(ctx, alice.ID, u); err != nil {
			t.Fatal(err)
		}
		if _, _, err := service.LookupSession(ctx, s.Token); !errors.Is(err, users.ErrNotFound) {
			t.Errorf("%s: session = %v, want ErrNotFound", name, err)
		}
	}
}

// TestDemotionEndsSessions: a demoted administrator is signed out at once, so
// no session (cached or not) keeps the admin flag (search decision Q9).
func TestDemotionEndsSessions(t *testing.T) {
	ctx := context.Background()
	service, _ := newService(t)
	if _, err := service.Create(ctx, "root", "", testPassword, true); err != nil {
		t.Fatal(err)
	}
	alice, err := service.Create(ctx, "alice", "", testPassword, true)
	if err != nil {
		t.Fatal(err)
	}
	s, err := service.CreateSession(ctx, alice.ID, time.Hour)
	if err != nil {
		t.Fatal(err)
	}
	if _, u, err := service.LookupSession(ctx, s.Token); err != nil || !u.IsAdmin {
		t.Fatalf("session before demotion = %+v, %v", u, err)
	}
	// Changing something else keeps the session.
	if _, err := service.Update(ctx, alice.ID, users.Update{IsAdmin: ptr(true), DisplayName: ptr("Alice")}); err != nil {
		t.Fatal(err)
	}
	if _, _, err := service.LookupSession(ctx, s.Token); err != nil {
		t.Fatalf("session after a no-op admin update = %v", err)
	}
	if _, err := service.Update(ctx, alice.ID, users.Update{IsAdmin: ptr(false)}); err != nil {
		t.Fatal(err)
	}
	if _, _, err := service.LookupSession(ctx, s.Token); !errors.Is(err, users.ErrNotFound) {
		t.Errorf("session after demotion = %v, want ErrNotFound", err)
	}
	// Promotion does not sign anyone out.
	s2, err := service.CreateSession(ctx, alice.ID, time.Hour)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := service.Update(ctx, alice.ID, users.Update{IsAdmin: ptr(true)}); err != nil {
		t.Fatal(err)
	}
	if _, _, err := service.LookupSession(ctx, s2.Token); err != nil {
		t.Errorf("session after promotion = %v, want kept", err)
	}
}

func TestChangePasswordKeepsOnlyTheCurrentSession(t *testing.T) {
	ctx := context.Background()
	service, _ := newService(t)
	alice := createUser(t, service, "alice")
	keep, _ := service.CreateSession(ctx, alice.ID, time.Hour)
	drop, _ := service.CreateSession(ctx, alice.ID, time.Hour)

	if err := service.ChangePassword(ctx, alice.ID, "another long password", keep.Session.ID); err != nil {
		t.Fatal(err)
	}
	if _, _, err := service.LookupSession(ctx, keep.Token); err != nil {
		t.Errorf("current session = %v, want kept", err)
	}
	if _, _, err := service.LookupSession(ctx, drop.Token); !errors.Is(err, users.ErrNotFound) {
		t.Errorf("other session = %v, want revoked", err)
	}
	if _, err := service.Verify(ctx, "alice", "another long password"); err != nil {
		t.Errorf("new password: %v", err)
	}
}

func TestListPage(t *testing.T) {
	ctx := context.Background()
	service, _ := newService(t)
	for _, n := range []string{"dave", "alice", "carol", "bob"} {
		createUser(t, service, n)
	}
	page, err := service.ListPage(ctx, "alice", 2)
	if err != nil {
		t.Fatal(err)
	}
	if len(page) != 2 || page[0].Username != "bob" || page[1].Username != "carol" {
		t.Fatalf("page = %+v", page)
	}
}
