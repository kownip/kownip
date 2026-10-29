package identity

import (
	"context"
	"testing"
)

func TestUserFromEmpty(t *testing.T) {
	if u, ok := UserFrom(context.Background()); ok || u != (User{}) {
		t.Errorf("UserFrom(empty) = %+v, %v; want the zero User and false", u, ok)
	}
}

func TestWithUserRoundTrip(t *testing.T) {
	want := User{ID: "u1", Username: "alice", DisplayName: "Alice", IsAdmin: true}
	got, ok := UserFrom(WithUser(context.Background(), want))
	if !ok || got != want {
		t.Errorf("UserFrom(WithUser(want)) = %+v, %v; want %+v, true", got, ok, want)
	}
}
