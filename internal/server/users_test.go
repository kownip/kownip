package server

import (
	"context"
	"net/http"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/playback/sessions"
)

func TestProgressIsPerUser(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	libID, _ := e.newLibrary()
	movie := newMovie(t, e, libID)
	alice, bob := e.signIn("alice", false), e.signIn("bob", false)

	path := "/api/v1/items/" + movie + "/progress"
	if status, body, _ := e.callWith(alice, "PUT", path, obj{"position_ms": 60000, "duration_ms": 600000}); status != http.StatusOK {
		t.Fatalf("alice put = %d %v", status, body)
	}
	if status, body, _ := e.callWith(bob, "GET", path, nil); status != http.StatusNotFound {
		t.Errorf("bob sees alice's progress: %d %v", status, body)
	}
	if status, body, _ := e.callWith(alice, "GET", path, nil); status != http.StatusOK || num(body, "position_ms") != 60000 {
		t.Errorf("alice get = %d %v", status, body)
	}
	_, cont, _ := e.callWith(bob, "GET", "/api/v1/continue-watching", nil)
	if items, _ := cont["items"].([]any); len(items) != 0 {
		t.Errorf("bob continue-watching = %v", cont)
	}
	_, cont, _ = e.callWith(alice, "GET", "/api/v1/continue-watching", nil)
	if items, _ := cont["items"].([]any); len(items) != 1 {
		t.Errorf("alice continue-watching = %v", cont)
	}
	if status, _, _ := e.callWith(bob, "PUT", path, obj{"position_ms": 5000, "duration_ms": 600000}); status != http.StatusOK {
		t.Fatalf("bob put = %d", status)
	}
	if _, body, _ := e.callWith(alice, "GET", path, nil); num(body, "position_ms") != 60000 {
		t.Errorf("bob's write changed alice's progress: %v", body)
	}
}

func TestStreamsShowDisplayNames(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	user, err := e.app.Users.Create(context.Background(), "carol", "Carol C.", "correct horse battery", false)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := e.app.Sessions.Start(sessionFor(user.ID), testNow()); err != nil {
		t.Fatal(err)
	}
	if _, err := e.app.Sessions.Start(sessionFor("deleted-user"), testNow()); err != nil {
		t.Fatal(err)
	}
	status, body, _ := e.call("GET", "/api/v1/admin/streams", nil)
	if status != http.StatusOK {
		t.Fatalf("streams = %d %v", status, body)
	}
	names := map[string]string{}
	for _, item := range body["items"].([]any) {
		names[str(item.(obj), "user", "id")] = str(item.(obj), "user", "name")
	}
	if names[user.ID] != "Carol C." || names["deleted-user"] != "deleted-user" {
		t.Errorf("names = %v", names)
	}
	viewer := e.signIn("viewer", false)
	if status, _, _ := e.callWith(viewer, "GET", "/api/v1/admin/streams", nil); status != http.StatusForbidden {
		t.Errorf("non-admin streams = %d, want 403", status)
	}
}

func newMovie(t *testing.T, e *env, libraryID string) string {
	t.Helper()
	movie := catalog.Movie{LibraryID: libraryID, Title: "Dune", SortTitle: "Dune"}
	if err := e.app.Store.CreateMovie(context.Background(), &movie); err != nil {
		t.Fatal(err)
	}
	return movie.ID
}

func testNow() time.Time { return time.Now() }

func sessionFor(userID string) sessions.Session {
	return sessions.Session{
		User:      sessions.User{ID: userID},
		Item:      sessions.Item{ID: "m1", Kind: "movie", Title: "Dune"},
		Mode:      "remux",
		ExpiresAt: time.Now().Add(time.Hour),
	}
}
