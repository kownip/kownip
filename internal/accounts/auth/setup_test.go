package auth_test

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"log/slog"
	"net/http"
	"strings"
	"sync"
	"testing"

	"github.com/kownip/moss/internal/accounts/auth"
	"github.com/kownip/moss/internal/accounts/users"
	"github.com/kownip/moss/internal/platform/db/dbtest"
)

const testSetupCode = "preset-setup-code"

func setupBody(code, username string) string {
	return fmt.Sprintf(`{"setup_code":%q,"username":%q,"display_name":"Admin","password":%q}`, code, username, testPassword)
}

func TestSetupCreatesFirstAdmin(t *testing.T) {
	h := newHarness(t, auth.Config{SetupCode: testSetupCode})

	resp := h.do("GET", "/api/v1/auth/setup", "")
	if resp.status != http.StatusOK || !strings.Contains(string(resp.body), `"needs_setup":true`) {
		t.Fatalf("state = %d %s", resp.status, resp.body)
	}

	resp = h.do("POST", "/api/v1/auth/setup", setupBody(testSetupCode, "admin"))
	if resp.status != http.StatusOK {
		t.Fatalf("setup = %d %s", resp.status, resp.body)
	}
	var body struct {
		Token string `json:"token"`
		User  struct {
			IsAdmin bool `json:"is_admin"`
		} `json:"user"`
	}
	if err := json.Unmarshal(resp.body, &body); err != nil {
		t.Fatal(err)
	}
	if body.Token == "" || !body.User.IsAdmin {
		t.Fatalf("setup body = %s", resp.body)
	}
	if strings.Contains(string(resp.body), testSetupCode) {
		t.Error("setup code appears in the response")
	}
	var cookie *http.Cookie
	for _, c := range resp.cookies {
		if c.Name == auth.CookieName {
			cookie = c
		}
	}
	if cookie == nil || cookie.Value != body.Token {
		t.Errorf("session cookie = %+v", cookie)
	}
	if me := h.do("GET", "/api/v1/auth/me", "", withBearer(body.Token)); me.status != http.StatusOK {
		t.Errorf("me with setup token = %d", me.status)
	}

	if resp = h.do("GET", "/api/v1/auth/setup", ""); !strings.Contains(string(resp.body), `"needs_setup":false`) {
		t.Errorf("state after setup = %s", resp.body)
	}
	resp = h.do("POST", "/api/v1/auth/setup", setupBody(testSetupCode, "second"))
	if resp.status != http.StatusConflict || !strings.Contains(string(resp.body), "already_set_up") {
		t.Errorf("second setup = %d %s", resp.status, resp.body)
	}
}

func TestSetupWrongCode(t *testing.T) {
	h := newHarness(t, auth.Config{SetupCode: testSetupCode})
	resp := h.do("POST", "/api/v1/auth/setup", setupBody("nope", "admin"))
	if resp.status != http.StatusForbidden || !strings.Contains(string(resp.body), "invalid_setup_code") {
		t.Fatalf("wrong code = %d %s", resp.status, resp.body)
	}
	if strings.Contains(string(resp.body), testSetupCode) {
		t.Error("setup code appears in the error")
	}
	n, err := h.users.Count(context.Background())
	if err != nil || n != 0 {
		t.Errorf("users = %d, %v; want none", n, err)
	}
}

func TestSetupInvalidUsernameAndPassword(t *testing.T) {
	h := newHarness(t, auth.Config{SetupCode: testSetupCode})
	resp := h.do("POST", "/api/v1/auth/setup", setupBody(testSetupCode, "A"))
	if resp.status != http.StatusBadRequest || !strings.Contains(string(resp.body), "invalid_username") {
		t.Errorf("bad username = %d %s", resp.status, resp.body)
	}
	resp = h.do("POST", "/api/v1/auth/setup",
		fmt.Sprintf(`{"setup_code":%q,"username":"admin","password":"short"}`, testSetupCode))
	if resp.status != http.StatusBadRequest || !strings.Contains(string(resp.body), "invalid_password") {
		t.Errorf("bad password = %d %s", resp.status, resp.body)
	}
	// A rejected attempt leaves setup open.
	if resp = h.do("POST", "/api/v1/auth/setup", setupBody(testSetupCode, "admin")); resp.status != http.StatusOK {
		t.Errorf("setup after rejects = %d %s", resp.status, resp.body)
	}
}

func TestSetupConcurrentCreatesOneAdmin(t *testing.T) {
	h := newHarness(t, auth.Config{SetupCode: testSetupCode})
	const attempts = 8
	statuses := make([]int, attempts)
	var wg sync.WaitGroup
	for i := range attempts {
		wg.Add(1)
		go func() {
			defer wg.Done()
			statuses[i] = h.do("POST", "/api/v1/auth/setup", setupBody(testSetupCode, fmt.Sprintf("admin%d", i))).status
		}()
	}
	wg.Wait()
	ok, conflict := 0, 0
	for _, s := range statuses {
		switch s {
		case http.StatusOK:
			ok++
		case http.StatusConflict:
			conflict++
		}
	}
	if ok != 1 || conflict != attempts-1 {
		t.Errorf("statuses = %v; want one 200 and the rest 409", statuses)
	}
	if n, _ := h.users.Count(context.Background()); n != 1 {
		t.Errorf("users = %d, want 1", n)
	}
}

func TestSetupCodeLogging(t *testing.T) {
	var buf bytes.Buffer
	log := slog.New(slog.NewTextHandler(&buf, nil))
	database := dbtest.Open(t)
	userSvc := users.NewService(users.NewStore(database))
	ctx := context.Background()

	generated := auth.New(userSvc, auth.Config{}, log)
	if err := generated.AnnounceSetup(ctx); err != nil {
		t.Fatal(err)
	}
	code, ok, err := generated.SetupCode(ctx)
	if err != nil || !ok || code == "" || !strings.Contains(buf.String(), code) {
		t.Fatalf("generated code %q ok=%v err=%v; log %q", code, ok, err, buf.String())
	}
	other := auth.New(userSvc, auth.Config{}, log)
	if again, _, _ := other.SetupCode(ctx); again == code {
		t.Error("two services generated the same code")
	}

	if _, err := userSvc.Create(ctx, "admin", "", testPassword, true); err != nil {
		t.Fatal(err)
	}
	buf.Reset()
	if err := generated.AnnounceSetup(ctx); err != nil {
		t.Fatal(err)
	}
	if buf.Len() != 0 {
		t.Errorf("logged with users present: %s", buf.String())
	}
}
