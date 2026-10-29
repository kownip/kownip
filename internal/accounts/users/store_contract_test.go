package users_test

import (
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"errors"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/accounts/users"
	"github.com/kownip/moss/internal/platform/db"
	"github.com/kownip/moss/internal/platform/db/dbtest"
)

const testPassword = "correct horse battery"

// newService returns a service over a database of its own.
func newService(t *testing.T) (*users.Service, *sql.DB) {
	t.Helper()
	database := dbtest.Open(t)
	return users.NewService(users.NewStore(database)), database
}

// createUser creates user username with testPassword.
func createUser(t *testing.T, service *users.Service, username string) users.User {
	t.Helper()
	user, err := service.Create(context.Background(), username, "", testPassword, false)
	if err != nil {
		t.Fatalf("create %s: %v", username, err)
	}
	return user
}

// checkSameUser compares the stored fields of got and want.
func checkSameUser(t *testing.T, got, want users.User) {
	t.Helper()
	if got.ID != want.ID || got.Username != want.Username || got.DisplayName != want.DisplayName ||
		got.IsAdmin != want.IsAdmin || got.Disabled != want.Disabled {
		t.Fatalf("user = %+v, want %+v", got, want)
	}
	if got.CreatedAt.UnixMilli() != want.CreatedAt.UnixMilli() || got.UpdatedAt.UnixMilli() != want.UpdatedAt.UnixMilli() {
		t.Fatalf("timestamps = %v/%v, want %v/%v", got.CreatedAt, got.UpdatedAt, want.CreatedAt, want.UpdatedAt)
	}
}

func TestValidateUsername(t *testing.T) {
	tests := []struct {
		name    string
		input   string
		wantErr bool
	}{
		{name: "short ok", input: "abc"},
		{name: "punctuation ok", input: "a.b_c-d"},
		{name: "longest ok", input: strings.Repeat("a", 32)},
		{name: "too short", input: "ab", wantErr: true},
		{name: "too long", input: strings.Repeat("a", 33), wantErr: true},
		{name: "uppercase", input: "Abc", wantErr: true},
		{name: "space", input: "a b", wantErr: true},
		{name: "at sign", input: "a@b", wantErr: true},
		{name: "empty", input: "", wantErr: true},
		{name: "non-ascii", input: "é12", wantErr: true},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			err := users.ValidateUsername(test.input)
			if gotErr := err != nil; gotErr != test.wantErr {
				t.Fatalf("ValidateUsername(%q) error = %v, wantErr %v", test.input, err, test.wantErr)
			}
			if err != nil && !errors.Is(err, users.ErrInvalidUsername) {
				t.Fatalf("ValidateUsername(%q) = %v, want ErrInvalidUsername", test.input, err)
			}
		})
	}
}

func TestValidatePassword(t *testing.T) {
	tests := []struct {
		name    string
		input   string
		wantErr bool
	}{
		{name: "shortest ok", input: strings.Repeat("a", 12)},
		{name: "longest ok", input: strings.Repeat("a", 1024)},
		{name: "multibyte ok", input: strings.Repeat("é", 12)},
		{name: "too short", input: strings.Repeat("a", 11), wantErr: true},
		{name: "too long", input: strings.Repeat("a", 1025), wantErr: true},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			err := users.ValidatePassword(test.input)
			if gotErr := err != nil; gotErr != test.wantErr {
				t.Fatalf("ValidatePassword(%d bytes) error = %v, wantErr %v", len(test.input), err, test.wantErr)
			}
			if err != nil && !errors.Is(err, users.ErrInvalidPassword) {
				t.Fatalf("ValidatePassword(%d bytes) = %v, want ErrInvalidPassword", len(test.input), err)
			}
		})
	}
}

func TestCreateAndGet(t *testing.T) {
	ctx := context.Background()
	service, _ := newService(t)

	created, err := service.Create(ctx, "alice", "Alice A.", testPassword, true)
	if err != nil {
		t.Fatal(err)
	}
	if created.ID == "" {
		t.Error("id is empty")
	}
	if !created.IsAdmin || created.Disabled {
		t.Errorf("flags = admin %v, disabled %v; want admin true, disabled false", created.IsAdmin, created.Disabled)
	}
	if created.CreatedAt.IsZero() || created.CreatedAt.UnixMilli() != created.UpdatedAt.UnixMilli() {
		t.Errorf("timestamps = %v/%v", created.CreatedAt, created.UpdatedAt)
	}

	byID, err := service.ByID(ctx, created.ID)
	if err != nil {
		t.Fatal(err)
	}
	checkSameUser(t, byID, created)

	byName, err := service.ByUsername(ctx, "alice")
	if err != nil {
		t.Fatal(err)
	}
	checkSameUser(t, byName, created)

	defaulted := createUser(t, service, "bob")
	if defaulted.DisplayName != "bob" {
		t.Errorf("display name = %q, want the username", defaulted.DisplayName)
	}
}

func TestDuplicateUsername(t *testing.T) {
	ctx := context.Background()
	service, _ := newService(t)
	createUser(t, service, "alice")

	_, err := service.Create(ctx, "alice", "Someone Else", testPassword, false)
	if !errors.Is(err, users.ErrUsernameTaken) {
		t.Fatalf("second create = %v, want ErrUsernameTaken", err)
	}

	count, err := service.Count(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if count != 1 {
		t.Fatalf("count = %d, want 1", count)
	}
}

func TestSetAdminDisabled(t *testing.T) {
	ctx := context.Background()
	service, _ := newService(t)
	user := createUser(t, service, "alice")

	if err := service.SetAdmin(ctx, user.ID, true); err != nil {
		t.Fatal(err)
	}
	if err := service.SetDisabled(ctx, user.ID, true); err != nil {
		t.Fatal(err)
	}
	got, err := service.ByID(ctx, user.ID)
	if err != nil {
		t.Fatal(err)
	}
	if !got.IsAdmin || !got.Disabled {
		t.Fatalf("flags = admin %v, disabled %v; want both true", got.IsAdmin, got.Disabled)
	}

	if err := service.SetAdmin(ctx, user.ID, false); err != nil {
		t.Fatal(err)
	}
	if err := service.SetDisabled(ctx, user.ID, false); err != nil {
		t.Fatal(err)
	}
	got, err = service.ByID(ctx, user.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.IsAdmin || got.Disabled {
		t.Fatalf("flags = admin %v, disabled %v; want both false", got.IsAdmin, got.Disabled)
	}

	for _, err := range []error{service.SetAdmin(ctx, "missing", true), service.SetDisabled(ctx, "missing", true)} {
		if !errors.Is(err, users.ErrNotFound) {
			t.Fatalf("unknown id = %v, want ErrNotFound", err)
		}
	}
}

func TestListCount(t *testing.T) {
	ctx := context.Background()
	service, _ := newService(t)
	for _, username := range []string{"carol", "alice", "bob"} {
		createUser(t, service, username)
	}

	list, err := service.List(ctx)
	if err != nil {
		t.Fatal(err)
	}
	got := make([]string, len(list))
	for i, user := range list {
		got[i] = user.Username
	}
	if strings.Join(got, ",") != "alice,bob,carol" {
		t.Fatalf("list = %v, want alice,bob,carol", got)
	}

	count, err := service.Count(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if count != len(list) {
		t.Fatalf("count = %d, list = %d", count, len(list))
	}
}

func TestPasswordHashFormat(t *testing.T) {
	ctx := context.Background()
	service, database := newService(t)
	user := createUser(t, service, "alice")

	var hash string
	query := db.Rebind(database, "SELECT password_hash FROM credentials WHERE user_id = ?")
	if err := database.QueryRowContext(ctx, query, user.ID).Scan(&hash); err != nil {
		t.Fatal(err)
	}
	if !strings.HasPrefix(hash, "$argon2id$v=19$m=19456,t=2,p=1$") {
		t.Errorf("hash = %q, want the argon2id PHC prefix", hash)
	}
	if strings.Contains(hash, testPassword) {
		t.Error("stored hash contains the password")
	}
}

func TestUpdateSession(t *testing.T) {
	ctx := context.Background()
	service, _ := newService(t)
	user := createUser(t, service, "alice")

	issued, err := service.CreateSession(ctx, user.ID, time.Hour)
	if err != nil {
		t.Fatal(err)
	}
	lastSeen := issued.Session.CreatedAt.Add(5 * time.Minute)
	expires := issued.Session.CreatedAt.Add(2 * time.Hour)
	if err := service.UpdateSession(ctx, issued.Session.ID, lastSeen, expires); err != nil {
		t.Fatal(err)
	}

	session, _, err := service.LookupSession(ctx, issued.Token)
	if err != nil {
		t.Fatal(err)
	}
	if session.LastSeenAt.UnixMilli() != lastSeen.UnixMilli() || session.ExpiresAt.UnixMilli() != expires.UnixMilli() {
		t.Errorf("session = last seen %v, expires %v; want %v and %v",
			session.LastSeenAt, session.ExpiresAt, lastSeen, expires)
	}

	if err := service.RevokeSession(ctx, issued.Session.ID); err != nil {
		t.Fatal(err)
	}
	if err := service.UpdateSession(ctx, issued.Session.ID, lastSeen.Add(time.Minute), expires.Add(time.Minute)); err != nil {
		t.Fatalf("update of a revoked session = %v, want nil", err)
	}
	if _, _, err := service.LookupSession(ctx, issued.Token); !errors.Is(err, users.ErrNotFound) {
		t.Fatalf("lookup after revoked update = %v, want ErrNotFound", err)
	}
}

func TestSessionTokenStoredHashed(t *testing.T) {
	ctx := context.Background()
	service, database := newService(t)
	user := createUser(t, service, "alice")

	issued, err := service.CreateSession(ctx, user.ID, time.Hour)
	if err != nil {
		t.Fatal(err)
	}

	var (
		id, userID, tokenHash            string
		createdAt, lastSeenAt, expiresAt int64
		revokedAt                        sql.NullInt64
	)
	query := db.Rebind(database, "SELECT id, user_id, token_hash, created_at, last_seen_at, expires_at, revoked_at FROM auth_sessions WHERE id = ?")
	if err := database.QueryRowContext(ctx, query, issued.Session.ID).
		Scan(&id, &userID, &tokenHash, &createdAt, &lastSeenAt, &expiresAt, &revokedAt); err != nil {
		t.Fatal(err)
	}

	if tokenHash == issued.Token {
		t.Error("token stored as-is")
	}
	sum := sha256.Sum256([]byte(issued.Token))
	if want := hex.EncodeToString(sum[:]); tokenHash != want {
		t.Errorf("token hash = %q, want sha256 hex %q", tokenHash, want)
	}
	revoked := ""
	if revokedAt.Valid {
		revoked = strconv.FormatInt(revokedAt.Int64, 10)
	}
	for _, column := range []string{id, userID, tokenHash,
		strconv.FormatInt(createdAt, 10), strconv.FormatInt(lastSeenAt, 10),
		strconv.FormatInt(expiresAt, 10), revoked} {
		if strings.Contains(column, issued.Token) {
			t.Fatalf("token appears in a stored column: %q", column)
		}
	}

	session, got, err := service.LookupSession(ctx, issued.Token)
	if err != nil {
		t.Fatal(err)
	}
	if session.ID != issued.Session.ID || got.ID != user.ID {
		t.Fatalf("lookup = session %q user %q, want session %q user %q", session.ID, got.ID, issued.Session.ID, user.ID)
	}
}
