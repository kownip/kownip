package browse

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"reflect"
	"testing"
)

// do sends a request as user ("" = none) with a JSON body (nil = none).
func (e *titlesEnv) do(method, user, target string, body any) (int, map[string]any, []byte) {
	e.t.Helper()
	var reader io.Reader
	if body != nil {
		raw, err := json.Marshal(body)
		if err != nil {
			e.t.Fatal(err)
		}
		reader = bytes.NewReader(raw)
	}
	req, err := http.NewRequest(method, e.url+target, reader)
	if err != nil {
		e.t.Fatal(err)
	}
	if user != "" {
		req.Header.Set("X-User", user)
	}
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		e.t.Fatal(err)
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(resp.Body)
	var out map[string]any
	if len(raw) > 0 && raw[0] == '{' {
		if err := json.Unmarshal(raw, &out); err != nil {
			e.t.Fatalf("response is not JSON: %v: %s", err, raw)
		}
	}
	return resp.StatusCode, out, raw
}

// users adds the users the tests sign in as; shortcuts belong to a user row.
func (e *titlesEnv) users(ids ...string) {
	e.t.Helper()
	for _, id := range ids {
		if _, err := e.db.Exec("INSERT INTO users (id, username, display_name, created_at, updated_at) VALUES (?, ?, ?, 1, 1)",
			id, id, id); err != nil {
			e.t.Fatal(err)
		}
	}
}

func TestShortcutsCreateListPatchDelete(t *testing.T) {
	e := newTitlesEnv(t, nil)
	e.users("u1", "u2")

	status, created, raw := e.do(http.MethodPost, "u1", "/api/v1/me/shortcuts", map[string]any{
		"name": "  Anime  ", "filter": map[string]any{"genre": "Anime"}, "pinned": true, "position": 1,
	})
	if status != http.StatusCreated {
		t.Fatalf("create = %d: %s", status, raw)
	}
	id := created["id"].(string)
	wantFilter := map[string]any{"kind": "", "library_id": []any{}, "tag": "", "genre": "Anime", "year": float64(0), "collection_id": ""}
	if created["name"] != "Anime" || created["pinned"] != true || created["position"] != float64(1) || !reflect.DeepEqual(created["filter"], wantFilter) {
		t.Errorf("created = %v", created)
	}

	_, list, _ := e.do(http.MethodGet, "u1", "/api/v1/me/shortcuts", nil)
	if items := list["items"].([]any); len(items) != 1 || items[0].(map[string]any)["id"] != id {
		t.Errorf("u1 list = %v", list)
	}
	if _, list, _ := e.do(http.MethodGet, "u2", "/api/v1/me/shortcuts", nil); len(list["items"].([]any)) != 0 {
		t.Errorf("u2 sees u1's shortcuts: %v", list)
	}

	status, patched, raw := e.do(http.MethodPatch, "u1", "/api/v1/me/shortcuts/"+id, map[string]any{
		"id": id, "name": "Anime shows", "filter": map[string]any{"kind": "series", "library_id": []string{}}, "pinned": false,
	})
	if status != http.StatusOK || patched["name"] != "Anime shows" || patched["pinned"] != false ||
		patched["filter"].(map[string]any)["kind"] != "series" || patched["position"] != float64(1) {
		t.Errorf("patch = %d %v: %s", status, patched, raw)
	}

	if status, _, raw := e.do(http.MethodDelete, "u1", "/api/v1/me/shortcuts/"+id, nil); status != http.StatusNoContent {
		t.Errorf("delete = %d: %s", status, raw)
	}
	if _, list, _ := e.do(http.MethodGet, "u1", "/api/v1/me/shortcuts", nil); len(list["items"].([]any)) != 0 {
		t.Errorf("list after delete = %v", list)
	}
}

func TestShortcutsAreOnlyForTheirUser(t *testing.T) {
	e := newTitlesEnv(t, nil)
	e.users("u1", "u2")
	status, created, _ := e.do(http.MethodPost, "u1", "/api/v1/me/shortcuts", map[string]any{"name": "Mine"})
	if status != http.StatusCreated {
		t.Fatalf("create = %d", status)
	}
	id := created["id"].(string)
	target := "/api/v1/me/shortcuts/" + id

	if status, _, _ := e.do(http.MethodPatch, "u2", target, map[string]any{"name": "Theirs"}); status != http.StatusNotFound {
		t.Errorf("u2 patch = %d, want 404", status)
	}
	if status, _, _ := e.do(http.MethodDelete, "u2", target, nil); status != http.StatusNotFound {
		t.Errorf("u2 delete = %d, want 404", status)
	}
	for _, c := range []struct {
		method, target string
		body           any
	}{
		{http.MethodGet, "/api/v1/me/shortcuts", nil},
		{http.MethodPost, "/api/v1/me/shortcuts", map[string]any{"name": "x"}},
		{http.MethodPatch, target, map[string]any{"name": "x"}},
		{http.MethodDelete, target, nil},
	} {
		if status, _, raw := e.do(c.method, "", c.target, c.body); status != http.StatusUnauthorized {
			t.Errorf("%s %s without a user = %d %s, want 401", c.method, c.target, status, raw)
		}
	}
}

func TestShortcutValidation(t *testing.T) {
	e := newTitlesEnv(t, nil)
	e.users("u1")
	cases := []struct {
		name string
		body map[string]any
		code string
	}{
		{"blank name", map[string]any{"name": "   "}, "invalid_name"},
		{"long name", map[string]any{"name": longName()}, "invalid_name"},
		{"bad kind", map[string]any{"name": "x", "filter": map[string]any{"kind": "album"}}, "invalid_kind"},
		{"free text", map[string]any{"name": "x", "filter": map[string]any{"q": "alpha"}}, "invalid_json"},
		{"unknown filter field", map[string]any{"name": "x", "filter": map[string]any{"rating": 9}}, "invalid_json"},
		{"bad year", map[string]any{"name": "x", "filter": map[string]any{"year": 99999}}, "invalid_year"},
		{"negative position", map[string]any{"name": "x", "position": -1}, "invalid_position"},
	}
	for _, c := range cases {
		status, _, raw := e.do(http.MethodPost, "u1", "/api/v1/me/shortcuts", c.body)
		if status != http.StatusBadRequest || errorCode(t, raw) != c.code {
			t.Errorf("%s = %d %s, want 400 %s", c.name, status, raw, c.code)
		}
	}

	status, created, _ := e.do(http.MethodPost, "u1", "/api/v1/me/shortcuts", map[string]any{"name": "Keep"})
	if status != http.StatusCreated {
		t.Fatalf("create = %d", status)
	}
	target := "/api/v1/me/shortcuts/" + created["id"].(string)
	if status, _, raw := e.do(http.MethodPatch, "u1", target, map[string]any{"id": "other", "name": "x"}); status != http.StatusBadRequest || errorCode(t, raw) != "invalid_id" {
		t.Errorf("mismatched id = %d %s", status, raw)
	}
	if status, _, raw := e.do(http.MethodPatch, "u1", target, map[string]any{"name": ""}); status != http.StatusBadRequest || errorCode(t, raw) != "invalid_name" {
		t.Errorf("blank patch name = %d %s", status, raw)
	}
}

func TestShortcutLimit(t *testing.T) {
	e := newTitlesEnv(t, nil)
	e.users("u1")
	for i := 0; i < maxShortcuts; i++ {
		if status, _, raw := e.do(http.MethodPost, "u1", "/api/v1/me/shortcuts", map[string]any{"name": fmt.Sprint("s", i)}); status != http.StatusCreated {
			t.Fatalf("shortcut %d = %d %s", i, status, raw)
		}
	}
	status, _, raw := e.do(http.MethodPost, "u1", "/api/v1/me/shortcuts", map[string]any{"name": "one too many"})
	if status != http.StatusBadRequest || errorCode(t, raw) != "too_many_shortcuts" {
		t.Errorf("shortcut %d = %d %s, want too_many_shortcuts", maxShortcuts+1, status, raw)
	}
}

func longName() string {
	name := make([]byte, maxShortcutName+1)
	for i := range name {
		name[i] = 'a'
	}
	return string(name)
}
