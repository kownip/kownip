package registry

import (
	"reflect"
	"testing"
)

var entries = []Entry{
	{Kind: "setting", Name: "admin.settings.transcode.max_streams", Label: "Transcoded viewers",
		Description: "Playback viewers admitted to transcoding; 0 means unlimited."},
	{Kind: "setting", Name: "admin.settings.jobs.concurrency", Label: "Jobs at once",
		Description: "Jobs of one kind (scan, metadata) that run at once."},
	{Kind: "page", Name: "admin.pages.users", Label: "Users", Description: "Accounts, passwords and administrators."},
	{Kind: "setting", Name: "admin.settings.server.log_level", Label: "Log level", Description: "The process log level."},
	{Kind: "setting", Name: "admin.settings.transcode.cache_bytes", Label: "Segment cache size",
		Description: "The finished-segment cache size in bytes; 0 uses vod's default."},
}

func names(ms []Match) []string {
	out := []string{}
	for _, m := range ms {
		out = append(out, m.Name)
	}
	return out
}

func TestSearch(t *testing.T) {
	tests := []struct {
		q    string
		want []string
	}{
		{"users", []string{"admin.pages.users"}},
		{"USR", []string{}},                      // too short for a typo, and not a prefix
		{"usres", []string{"admin.pages.users"}}, // transposition; not "uses" in a description
		{"transcod", []string{"admin.settings.transcode.cache_bytes", "admin.settings.transcode.max_streams"}}, // name and label prefix
		{"max streams", []string{"admin.settings.transcode.max_streams"}},
		{"metadata", []string{"admin.settings.jobs.concurrency"}}, // description only
		{"passwrds", []string{"admin.pages.users"}},               // description with a typo
		{"log", []string{"admin.settings.server.log_level"}},
		{"concurency", []string{"admin.settings.jobs.concurrency"}},
		{"", []string{}},
	}
	for _, tc := range tests {
		got := names(Search(entries, tc.q))
		if !reflect.DeepEqual(got, tc.want) {
			t.Errorf("Search(%q) = %q, want %q", tc.q, got, tc.want)
		}
	}
	// A label match ranks above a description match.
	ms := Search(append(entries, Entry{Kind: "page", Name: "admin.pages.jobs", Label: "Jobs", Description: "Scans and refreshes."}), "jobs")
	if len(ms) != 2 || ms[0].Name != "admin.pages.jobs" || ms[0].Matched != FieldLabel {
		t.Errorf("jobs = %+v", ms)
	}
	if m := Search(entries, "usres"); !m[0].Typo || m[0].Score != 1 {
		t.Errorf("typo match = %+v", m[0])
	}
}
