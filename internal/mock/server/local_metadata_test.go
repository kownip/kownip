package server_test

import (
	"net/http"
	"net/url"
	"testing"
)

func TestLocalMetadataListDetailAndRefresh(t *testing.T) {
	for _, kind := range []string{"movie", "series"} {
		t.Run(kind, func(t *testing.T) {
			srv, state := newServer(t)
			slowPace(t, srv)
			owner, lib := state.Movies[0].ID, state.Movies[0].LibraryID
			if kind == "series" {
				owner, lib = state.Series[0].ID, state.Series[0].LibraryID
			}
			rec, page := asUser(t, srv, "mock-token", "GET", "/api/v1/libraries/"+lib+"/titles?limit=100")
			if rec.Code != http.StatusOK {
				t.Fatalf("list = %d %v", rec.Code, page)
			}
			var metadataID string
			for _, raw := range page["items"].([]any) {
				row := raw.(map[string]any)
				if row["id"] == owner {
					metadataID, _ = row["metadata_id"].(string)
				}
			}
			if metadataID == "" || metadataID == owner {
				t.Fatalf("metadata id = %q for owner %s", metadataID, owner)
			}
			path := "/api/v1/metadata/" + url.PathEscape(metadataID)
			rec, detail := asUser(t, srv, "mock-token", "GET", path)
			if rec.Code != http.StatusOK || detail["id"] != metadataID || detail["kind"] != kind {
				t.Fatalf("metadata = %d %v", rec.Code, detail)
			}
			links := detail["library_items"].([]any)
			if len(links) != 1 {
				t.Fatalf("links = %v", links)
			}
			link := links[0].(map[string]any)
			if link["id"] != owner || link["kind"] != kind || link["library_id"] != lib {
				t.Fatalf("wrong owner link = %v", link)
			}
			rec, result := asUser(t, srv, "mock-token", "POST", path+"/refresh")
			if rec.Code != http.StatusAccepted || number(result, "queued") != 1 {
				t.Fatalf("refresh = %d %v", rec.Code, result)
			}
			waitFor(t, "the exact local owner refresh to run", func() bool {
				_, q := asUser(t, srv, "mock-token", "GET", "/api/v1/admin/queue")
				for _, raw := range q["running_tasks"].([]any) {
					task := raw.(map[string]any)
					if task["kind"] == "metadata."+kind && task["key"] == owner {
						return true
					}
				}
				return false
			})
			for _, method := range []string{"GET", "POST"} {
				suffix := ""
				if method == "POST" {
					suffix = "/refresh"
				}
				rec, _ := asUser(t, srv, "mock-token", method, "/api/v1/metadata/mock-"+kind+"-missing"+suffix)
				if rec.Code != http.StatusNotFound {
					t.Fatalf("unknown %s = %d", method, rec.Code)
				}
				rec, _ = asUser(t, srv, "mock-token", method, "/api/v1/metadata/"+url.PathEscape(owner)+suffix)
				if rec.Code != http.StatusNotFound {
					t.Fatalf("owner id accepted as metadata for %s: %d", method, rec.Code)
				}
			}
		})
	}
}

func TestLocalMetadataRespectsLibraryAndAdminAccess(t *testing.T) {
	srv, state := newServer(t)
	token := login(t, srv, "carol")
	_, libraries := asUser(t, srv, token, "GET", "/api/v1/libraries")
	visible := map[string]bool{}
	for _, raw := range libraries["items"].([]any) {
		visible[raw.(map[string]any)["id"].(string)] = true
	}
	hidden, allowed := 0, 0
	for _, m := range state.Movies {
		path := "/api/v1/metadata/mock-movie-" + m.ID
		rec, detail := asUser(t, srv, token, "GET", path)
		if visible[m.LibraryID] {
			allowed++
			if rec.Code != http.StatusOK {
				t.Fatalf("visible metadata = %d %v", rec.Code, detail)
			}
		} else {
			hidden++
			if rec.Code != http.StatusNotFound {
				t.Fatalf("hidden metadata = %d %v", rec.Code, detail)
			}
		}
		rec, _ = asUser(t, srv, token, "POST", path+"/refresh")
		if rec.Code != http.StatusForbidden {
			t.Fatalf("viewer refresh = %d", rec.Code)
		}
	}
	if hidden == 0 || allowed == 0 {
		t.Fatalf("fixture must exercise visible and hidden movies: %d/%d", allowed, hidden)
	}
	rec, _ := asUser(t, srv, "", "GET", "/api/v1/metadata/mock-movie-"+state.Movies[0].ID)
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("signed-out metadata = %d", rec.Code)
	}
	rec, _ = asUser(t, srv, "", "POST", "/api/v1/metadata/mock-movie-"+state.Movies[0].ID+"/refresh")
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("signed-out refresh = %d", rec.Code)
	}
}
