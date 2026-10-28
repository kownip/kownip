package jobs

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/api"
)

func TestLogRingDropsOldest(t *testing.T) {
	ring := newLogRing(3)
	for i := 1; i <= 5; i++ {
		ring.add("info", "line", time.Now(), map[string]any{"n": i})
	}
	entries, next, dropped := ring.snapshot(0, 10)
	if len(entries) != 3 || dropped != 2 || next != 5 {
		t.Fatalf("snapshot = %d entries, next %d, dropped %d; want 3, 5, 2", len(entries), next, dropped)
	}
	for i, want := range []int64{3, 4, 5} {
		if entries[i].Seq != want {
			t.Errorf("entry %d seq = %d, want %d", i, entries[i].Seq, want)
		}
	}
}

func TestLogRingAfterPaging(t *testing.T) {
	ring := newLogRing(10)
	for i := 0; i < 5; i++ {
		ring.add("info", "line", time.Now(), nil)
	}
	tests := []struct {
		after    int64
		limit    int
		wantSeq  []int64
		wantNext int64
	}{
		{0, 2, []int64{1, 2}, 2},
		{2, 2, []int64{3, 4}, 4},
		{4, 2, []int64{5}, 5},
		{5, 2, nil, 5}, // caught up: next echoes after
		{99, 2, nil, 99},
	}
	for _, tc := range tests {
		entries, next, dropped := ring.snapshot(tc.after, tc.limit)
		var seqs []int64
		for _, e := range entries {
			seqs = append(seqs, e.Seq)
		}
		if !slices.Equal(seqs, tc.wantSeq) || next != tc.wantNext || dropped != 0 {
			t.Errorf("snapshot(%d, %d) = %v next %d dropped %d; want %v next %d",
				tc.after, tc.limit, seqs, next, dropped, tc.wantSeq, tc.wantNext)
		}
	}
}

// after older than the retained window returns from the oldest entry.
func TestLogRingAfterOlderThanOldest(t *testing.T) {
	ring := newLogRing(2)
	for i := 0; i < 5; i++ {
		ring.add("info", "line", time.Now(), nil)
	}
	entries, next, dropped := ring.snapshot(1, 10)
	if len(entries) != 2 || entries[0].Seq != 4 || entries[1].Seq != 5 || next != 5 || dropped != 3 {
		t.Errorf("snapshot = %v next %d dropped %d", entries, next, dropped)
	}
}

func TestLogRingConcurrentWriters(t *testing.T) {
	const (
		writers = 8
		each    = 100
		limit   = 200
	)
	ring := newLogRing(limit)
	var wg sync.WaitGroup
	for w := 0; w < writers; w++ {
		wg.Add(1)
		go func(w int) {
			defer wg.Done()
			for i := 0; i < each; i++ {
				ring.add("info", "line", time.Now(), map[string]any{"writer": w, "i": i})
			}
		}(w)
	}
	wg.Wait()

	entries, next, dropped := ring.snapshot(0, limit)
	if len(entries) != limit || dropped != writers*each-limit || next != writers*each {
		t.Fatalf("snapshot = %d entries, next %d, dropped %d; want %d, %d, %d",
			len(entries), next, dropped, limit, writers*each, writers*each-limit)
	}
	for i, e := range entries {
		if want := int64(writers*each - limit + i + 1); e.Seq != want { // the window is the tail of 1..800
			t.Fatalf("entry %d seq = %d, want %d", i, e.Seq, want)
		}
	}
}

func TestJobLogsEndpoint(t *testing.T) {
	r := newRunner(t)
	mux := api.NewMux()
	r.Routes(mux)

	started, err := r.Start("test", "k", func(ctx context.Context, report func(any)) (any, error) {
		log := Logger(ctx)
		if log == nil {
			return nil, errors.New("Logger(ctx) is nil inside a job")
		}
		log.Info("first", "path", "a.mkv")
		log.Warn("second")
		return nil, nil
	})
	if err != nil {
		t.Fatal(err)
	}
	waitDone(t, r, started.ID)

	get := func(path string) (int, LogPage, string) {
		t.Helper()
		rec := httptest.NewRecorder()
		mux.ServeHTTP(rec, httptest.NewRequest("GET", path, nil))
		var page LogPage
		if rec.Body.Len() > 0 {
			if err := json.Unmarshal(rec.Body.Bytes(), &page); err != nil {
				t.Fatalf("GET %s: %v: %s", path, err, rec.Body)
			}
		}
		return rec.Code, page, rec.Body.String()
	}

	status, page, _ := get("/api/v1/jobs/" + started.ID + "/logs")
	if status != http.StatusOK || len(page.Items) != 2 || page.Next != 2 || page.Dropped != 0 {
		t.Fatalf("logs = %d %+v", status, page)
	}
	first := page.Items[0]
	if first.Seq != 1 || first.Level != "info" || first.Message != "first" ||
		first.Fields["path"] != "a.mkv" || first.Time.IsZero() {
		t.Errorf("first entry = %+v", first)
	}
	if second := page.Items[1]; second.Seq != 2 || second.Level != "warn" || second.Fields != nil {
		t.Errorf("second entry = %+v", second)
	}

	// Paging continues after next; an unknown id is 404; bad params are 400.
	status, page, _ = get("/api/v1/jobs/" + started.ID + "/logs?after=1&limit=1")
	if status != http.StatusOK || len(page.Items) != 1 || page.Items[0].Seq != 2 || page.Next != 2 {
		t.Errorf("page after 1 = %d %+v", status, page)
	}
	status, page, raw := get("/api/v1/jobs/" + started.ID + "/logs?after=99")
	if status != http.StatusOK || len(page.Items) != 0 || page.Next != 99 || !strings.Contains(raw, `"items":[]`) {
		t.Errorf("empty page = %d %+v %s", status, page, raw)
	}

	for _, tc := range []struct {
		path   string
		status int
		code   string
	}{
		{"/api/v1/jobs/nope/logs", http.StatusNotFound, "not_found"},
		{"/api/v1/jobs/" + started.ID + "/logs?after=-1", http.StatusBadRequest, "invalid_after"},
		{"/api/v1/jobs/" + started.ID + "/logs?after=abc", http.StatusBadRequest, "invalid_after"},
		{"/api/v1/jobs/" + started.ID + "/logs?limit=0", http.StatusBadRequest, "invalid_limit"},
		{"/api/v1/jobs/" + started.ID + "/logs?limit=501", http.StatusBadRequest, "invalid_limit"},
		{"/api/v1/jobs/" + started.ID + "/logs?limit=x", http.StatusBadRequest, "invalid_limit"},
	} {
		rec := httptest.NewRecorder()
		mux.ServeHTTP(rec, httptest.NewRequest("GET", tc.path, nil))
		var body struct {
			Error struct {
				Code string `json:"code"`
			} `json:"error"`
		}
		json.Unmarshal(rec.Body.Bytes(), &body)
		if rec.Code != tc.status || body.Error.Code != tc.code {
			t.Errorf("GET %s = %d %q, want %d %q", tc.path, rec.Code, body.Error.Code, tc.status, tc.code)
		}
	}

	// A malformed query string is a 400 rather than the defaults.
	rec := httptest.NewRecorder()
	req := httptest.NewRequest("GET", "/api/v1/jobs/"+started.ID+"/logs", nil)
	req.URL.RawQuery = "limit=%zz"
	mux.ServeHTTP(rec, req)
	if rec.Code != http.StatusBadRequest || !strings.Contains(rec.Body.String(), `"invalid_query_string"`) {
		t.Errorf("malformed query = %d %s", rec.Code, rec.Body)
	}
}

func TestJobLogsQueuedAndCanceledJobs(t *testing.T) {
	r := newRunner(t)
	r.MaxRunningPerKind = 1
	started := make(chan string)
	release := make(chan struct{})

	running, _ := r.Start("scan", "a", gated("a", started, release))
	recv(t, "a to start", started)
	queued, _ := r.Start("scan", "b", gated("b", started, release))

	// A queued job has a ring of its own, still empty because it has not run.
	page, ok := r.Logs(queued.ID, 0, 10)
	if !ok || len(page.Items) != 0 || page.Next != 0 {
		t.Fatalf("queued job logs = %+v, %v; want an empty page", page, ok)
	}

	// Canceling it before it starts leaves one line saying so.
	if !r.Cancel(queued.ID) {
		t.Fatal("Cancel of a queued job returned false")
	}
	page, _ = r.Logs(queued.ID, 0, 10)
	if len(page.Items) != 1 || page.Items[0].Level != "warn" ||
		page.Items[0].Message != "job canceled before it started" {
		t.Fatalf("canceled queued job logs = %+v", page.Items)
	}

	// A running job canceled mid-work gets its line when it stops.
	if !r.Cancel(running.ID) {
		t.Fatal("Cancel of a running job returned false")
	}
	waitDone(t, r, running.ID)
	page, _ = r.Logs(running.ID, 0, 10)
	last := page.Items[len(page.Items)-1]
	if last.Message != "job canceled" || last.Level != "warn" {
		t.Errorf("last log of a canceled job = %+v", last)
	}
}

func TestJobLogsRingDiesWithJob(t *testing.T) {
	r := newRunner(t)
	r.MaxHistory = 1
	r.MaxLogEntries = 2
	quick := func(ctx context.Context, report func(any)) (any, error) {
		Logger(ctx).Info("line")
		Logger(ctx).Info("line")
		Logger(ctx).Info("line")
		return nil, nil
	}
	first, _ := r.Start("test", "a", quick)
	waitDone(t, r, first.ID)
	if page, ok := r.Logs(first.ID, 0, 10); !ok || len(page.Items) != 2 || page.Dropped != 1 {
		t.Fatalf("logs = %+v, %v", page, ok)
	}

	second, _ := r.Start("test", "b", quick)
	waitDone(t, r, second.ID)
	if _, ok := r.Logs(first.ID, 0, 10); ok {
		t.Error("logs of a forgotten job are still readable")
	}
}
