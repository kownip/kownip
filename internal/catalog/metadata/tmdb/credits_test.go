package tmdb

import (
	"context"
	"encoding/json"
	"net/http"
	"testing"

	"github.com/kownip/moss/internal/platform/secrets"
)

func TestCreditRolesJobsAndGuests(t *testing.T) {
	var r creditResponse
	err := json.Unmarshal([]byte(`{"cast":[{"id":1,"name":"Actor","order":0,"roles":[{"credit_id":"a","character":"First","episode_count":3},{"credit_id":"b","character":"Second","episode_count":1}]}],"guest_stars":[{"id":2,"name":"Guest","character":"Visitor"}],"crew":[{"id":3,"name":"Crew","department":"Writing","jobs":[{"credit_id":"c","job":"Writer","episode_count":2}]}]}`), &r)
	if err != nil {
		t.Fatal(err)
	}
	cs := r.credits()
	if cs == nil || len(*cs) != 4 {
		t.Fatalf("credits = %+v", cs)
	}
	if (*cs)[1].Character != "Second" || (*cs)[2].Character != "Visitor" || (*cs)[3].Job != "Writer" || (*cs)[3].EpisodeCount != 2 {
		t.Fatalf("credits = %+v", *cs)
	}
	var incomplete creditResponse
	if err := json.Unmarshal([]byte(`{"cast":[]}`), &incomplete); err != nil {
		t.Fatal(err)
	}
	if incomplete.credits() != nil {
		t.Fatal("incomplete response must not replace credits")
	}
}

func TestEpisodeCreditsFetchAndIncompleteResponse(t *testing.T) {
	f := newFake(t)
	f.override = func(w http.ResponseWriter, r *http.Request) bool {
		if r.URL.Path != "/tv/1399/season/1/episode/1/credits" {
			return false
		}
		w.Write([]byte(`{"cast":[{"id":1,"name":"Actor","character":"Lead","order":0}],"guest_stars":[{"id":2,"name":"Guest","character":"Guest"}],"crew":[]}`))
		return true
	}
	c := f.client(Config{APIKey: secrets.New(testKey)})
	credits, err := c.EpisodeCredits(context.Background(), "1399", 1, 1)
	if err != nil || len(credits) != 2 || credits[1].Character != "Guest" {
		t.Fatalf("credits = %+v, %v", credits, err)
	}
	f.mu.Lock()
	f.override = func(w http.ResponseWriter, r *http.Request) bool { w.Write([]byte(`{"cast":[]}`)); return true }
	f.mu.Unlock()
	if _, err := c.EpisodeCredits(context.Background(), "1399", 1, 1); err == nil {
		t.Fatal("expected incomplete response error")
	}
}
