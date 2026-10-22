package libraries

import (
	"context"
	"net/http"
	"testing"
)

func TestCreateLibraryKinds(t *testing.T) {
	cases := []struct {
		name     string
		kind     string
		status   int
		wantCode string
	}{
		{"movies", "movies", http.StatusCreated, ""},
		{"shows", "shows", http.StatusCreated, ""},
		{"unknown", "music", http.StatusBadRequest, "invalid_kind"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			store, ts := newTestServer(t)
			status, body := callJSON(t, ts, "POST", "/api/v1/libraries", map[string]any{
				"name": "Library", "kind": tc.kind, "root_path": t.TempDir(),
			})
			if status != tc.status {
				t.Fatalf("POST = %d %v, want %d", status, body, tc.status)
			}
			if tc.wantCode != "" {
				if got := patchErrorCode(body); got != tc.wantCode {
					t.Errorf("error code = %q, want %q", got, tc.wantCode)
				}
				return
			}
			if body["kind"] != tc.kind {
				t.Errorf("kind = %v, want %q", body["kind"], tc.kind)
			}
			libs, err := store.ListLibraries(context.Background())
			if err != nil || len(libs) != 1 || libs[0].Kind != tc.kind {
				t.Errorf("stored libraries = %+v, %v", libs, err)
			}
		})
	}
}
