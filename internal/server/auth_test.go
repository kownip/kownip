package server

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"testing"
)

func TestAuthFlow(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	if _, err := e.app.Users.Create(context.Background(), "alice", "", "correct horse battery", false); err != nil {
		t.Fatal(err)
	}

	status, body, _ := e.call("POST", "/api/v1/auth/login", obj{
		"username": "alice", "password": "correct horse battery",
	})
	if status != http.StatusOK {
		t.Fatalf("login = %d %v", status, body)
	}
	token, _ := body["token"].(string)
	if token == "" {
		t.Fatal("login returned no token")
	}

	req, err := http.NewRequest("GET", e.ts.URL+"/api/v1/auth/me", nil)
	if err != nil {
		t.Fatal(err)
	}
	req.Header.Set("Authorization", "Bearer "+token)
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(resp.Body)
	var me obj
	if err := json.Unmarshal(bytes.TrimSpace(raw), &me); err != nil {
		t.Fatalf("me = %d %q: %v", resp.StatusCode, raw, err)
	}
	if resp.StatusCode != http.StatusOK || str(me, "username") != "alice" {
		t.Errorf("me = %d %v", resp.StatusCode, me)
	}

	// Nothing is enforced yet: a request without a session still works.
	if status, body, _ := e.call("GET", "/api/v1/continue-watching", nil); status != http.StatusOK {
		t.Errorf("continue-watching without a session = %d %v", status, body)
	}
}
