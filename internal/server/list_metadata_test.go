package server

import (
	"context"
	"net/http"
	"testing"

	"github.com/kownip/moss/internal/catalog"
)

func TestTitleListsExposeMetadataIDWithinLibraryAccess(t *testing.T) {
	for _, kind := range []string{catalog.TitleMovie, catalog.TitleSeries} {
		t.Run(kind, func(t *testing.T) {
			e := newEnv(t, &fakeEngine{})
			f := e.fixture()
			ctx := context.Background()
			libID, itemID, owner := f.movieLib, f.movie, catalog.OwnerMovie
			if kind == catalog.TitleSeries {
				libID, itemID, owner = f.showLib, f.series, catalog.OwnerSeries
			}
			path := "/api/v1/libraries/" + libID + "/titles"
			viewer := e.signIn("viewer", false)
			assertItem := func(token string, want any) {
				t.Helper()
				status, body, _ := e.callWith(token, "GET", path, nil)
				if status != http.StatusOK {
					t.Fatalf("list = %d %v", status, body)
				}
				rows := items(body)
				if len(rows) != 1 || rows[0]["id"] != itemID {
					t.Fatalf("list items = %v, want only %s", rows, itemID)
				}
				got, present := rows[0]["metadata_id"]
				if !present || got != want {
					t.Errorf("metadata_id = %v (present %v), want %v", got, present, want)
				}
			}
			assertDenied := func() {
				t.Helper()
				status, body, _ := e.callWith(viewer, "GET", path, nil)
				if status != http.StatusNotFound || str(body, "error", "code") != "not_found" {
					t.Fatalf("ungranted list = %d %v, want 404 not_found", status, body)
				}
				status, body, _ = e.callWith(viewer, "GET", "/api/v1/titles", nil)
				if status != http.StatusOK || len(items(body)) != 0 {
					t.Fatalf("ungranted global list = %d %v, want no items", status, body)
				}
			}
			grant := func(users []string) {
				t.Helper()
				status, body, _ := e.call("PUT", "/api/v1/admin/libraries/"+libID+"/access", obj{
					"role_ids": []string{}, "user_ids": users,
				})
				if status != http.StatusOK {
					t.Fatalf("set access = %d %v", status, body)
				}
			}
			assertItem(e.token, nil)
			assertDenied()
			grant([]string{e.userID("viewer")})
			assertItem(viewer, nil)
			metadata := catalog.TitleMetadata{Kind: kind, Provider: "tmdb", ProviderID: "42", Title: "Provider title", Detailed: true}
			if err := e.app.Store.UpsertTitleMetadata(ctx, &metadata); err != nil {
				t.Fatal(err)
			}
			if err := e.app.Store.LinkMetadata(ctx, owner, itemID, metadata.ID); err != nil {
				t.Fatal(err)
			}
			assertItem(e.token, metadata.ID)
			assertItem(viewer, metadata.ID)
			grant([]string{})
			assertDenied()
			assertItem(e.token, metadata.ID)
		})
	}
}
