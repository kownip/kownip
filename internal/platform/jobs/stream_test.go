package jobs

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/api"
)

// streamEvent is one parsed server-sent event. Comment holds the text of a
// comment line such as "keepalive".
type streamEvent struct {
	ID      string
	Name    string
	Data    string
	Comment string
}

func newStreamServer(t *testing.T, r *Runner) *httptest.Server {
	t.Helper()
	mux := api.NewMux()
	r.Routes(mux)
	srv := httptest.NewServer(mux)
	t.Cleanup(srv.Close)
	return srv
}

func openStream(t *testing.T, url, lastEventID string) (*http.Response, *bufio.Scanner) {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	t.Cleanup(cancel)
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, url, nil)
	if err != nil {
		t.Fatal(err)
	}
	req.Header.Set("Accept", "text/event-stream")
	if lastEventID != "" {
		req.Header.Set("Last-Event-ID", lastEventID)
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { resp.Body.Close() })
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("stream status = %d, want 200", resp.StatusCode)
	}
	if got := resp.Header.Get("Content-Type"); got != "text/event-stream" {
		t.Errorf("Content-Type = %q, want text/event-stream", got)
	}
	if got := resp.Header.Get("Cache-Control"); got != "no-cache" {
		t.Errorf("Cache-Control = %q, want no-cache", got)
	}
	if got := resp.Header.Get("X-Accel-Buffering"); got != "no" {
		t.Errorf("X-Accel-Buffering = %q, want no", got)
	}
	return resp, bufio.NewScanner(resp.Body)
}

func nextEvent(t *testing.T, sc *bufio.Scanner) streamEvent {
	t.Helper()
	var ev streamEvent
	started := false
	for sc.Scan() {
		line := sc.Text()
		if line == "" {
			if started {
				return ev
			}
			continue
		}
		started = true
		if strings.HasPrefix(line, ":") {
			ev.Comment = strings.TrimSpace(line[1:])
			continue
		}
		field, value, _ := strings.Cut(line, ":")
		value = strings.TrimPrefix(value, " ")
		switch field {
		case "id":
			ev.ID = value
		case "event":
			ev.Name = value
		case "data":
			ev.Data = value
		}
	}
	t.Fatalf("stream ended before a complete event: %v", sc.Err())
	return ev
}

func nextLogEntry(t *testing.T, sc *bufio.Scanner) LogEntry {
	t.Helper()
	ev := nextEvent(t, sc)
	if ev.Name != "log" {
		t.Fatalf("event = %+v, want log", ev)
	}
	var entry LogEntry
	if err := json.Unmarshal([]byte(ev.Data), &entry); err != nil {
		t.Fatalf("log data %q: %v", ev.Data, err)
	}
	if ev.ID != strconv.FormatInt(entry.Seq, 10) {
		t.Fatalf("event id = %q, entry seq = %d", ev.ID, entry.Seq)
	}
	return entry
}

func nextEnd(t *testing.T, sc *bufio.Scanner, want State) {
	t.Helper()
	ev := nextEvent(t, sc)
	if ev.Name != "end" {
		t.Fatalf("event = %+v, want end", ev)
	}
	var body struct {
		State State `json:"state"`
	}
	if err := json.Unmarshal([]byte(ev.Data), &body); err != nil {
		t.Fatalf("end data %q: %v", ev.Data, err)
	}
	if body.State != want {
		t.Errorf("end state = %q, want %q", body.State, want)
	}
}

func TestLogStreamReplaysCompletedJob(t *testing.T) {
	r := newRunner(t)
	mux := api.NewMux()
	r.Routes(mux)
	job, err := r.Start("test", "k", func(ctx context.Context, _ func(any)) (any, error) {
		Logger(ctx).Info("first", "path", "a.mkv")
		Logger(ctx).Warn("second")
		return nil, nil
	})
	if err != nil {
		t.Fatal(err)
	}
	waitDone(t, r, job.ID)

	srv := newStreamServer(t, r)
	_, sc := openStream(t, srv.URL+"/api/v1/jobs/"+job.ID+"/logs", "")
	first := nextLogEntry(t, sc)
	if first.Seq != 1 || first.Level != "info" || first.Fields["path"] != "a.mkv" {
		t.Errorf("first = %+v", first)
	}
	second := nextLogEntry(t, sc)
	if second.Seq != 2 || second.Level != "warn" {
		t.Errorf("second = %+v", second)
	}
	nextEnd(t, sc, StateCompleted)
}

func TestLogStreamResumeFromLastEventID(t *testing.T) {
	r := newRunner(t)
	job, err := r.Start("test", "k", func(ctx context.Context, _ func(any)) (any, error) {
		Logger(ctx).Info("one")
		Logger(ctx).Info("two")
		return nil, nil
	})
	if err != nil {
		t.Fatal(err)
	}
	waitDone(t, r, job.ID)
	srv := newStreamServer(t, r)

	// Last-Event-ID wins over after: event 1 was already seen.
	_, sc := openStream(t, srv.URL+"/api/v1/jobs/"+job.ID+"/logs?after=0", "1")
	if entry := nextLogEntry(t, sc); entry.Seq != 2 {
		t.Errorf("first resumed entry = %+v, want seq 2", entry)
	}
	nextEnd(t, sc, StateCompleted)
}

func TestLogStreamLiveEntries(t *testing.T) {
	r := newRunner(t)
	started := make(chan struct{})
	release := make(chan struct{})
	job, err := r.Start("test", "k", func(ctx context.Context, _ func(any)) (any, error) {
		Logger(ctx).Info("one")
		close(started)
		<-release
		Logger(ctx).Info("two")
		return nil, nil
	})
	if err != nil {
		t.Fatal(err)
	}
	<-started
	srv := newStreamServer(t, r)
	_, sc := openStream(t, srv.URL+"/api/v1/jobs/"+job.ID+"/logs", "")
	if entry := nextLogEntry(t, sc); entry.Message != "one" {
		t.Errorf("live entry = %+v", entry)
	}
	close(release)
	if entry := nextLogEntry(t, sc); entry.Message != "two" {
		t.Errorf("live entry = %+v", entry)
	}
	nextEnd(t, sc, StateCompleted)
}

func TestLogStreamEndsOnFailure(t *testing.T) {
	r := newRunner(t)
	job, err := r.Start("test", "k", func(ctx context.Context, _ func(any)) (any, error) {
		Logger(ctx).Info("working")
		return nil, errors.New("boom")
	})
	if err != nil {
		t.Fatal(err)
	}
	waitDone(t, r, job.ID)
	srv := newStreamServer(t, r)
	_, sc := openStream(t, srv.URL+"/api/v1/jobs/"+job.ID+"/logs", "")
	if entry := nextLogEntry(t, sc); entry.Message != "working" {
		t.Errorf("entry = %+v", entry)
	}
	if entry := nextLogEntry(t, sc); entry.Message != "job failed" || entry.Level != "error" {
		t.Errorf("failure entry = %+v", entry)
	}
	nextEnd(t, sc, StateFailed)
}

func TestLogStreamEndsOnCancel(t *testing.T) {
	r := newRunner(t)
	release := make(chan struct{})
	defer close(release)
	started := make(chan struct{})
	job, err := r.Start("test", "k", func(ctx context.Context, _ func(any)) (any, error) {
		Logger(ctx).Info("working")
		close(started)
		select {
		case <-release:
			return nil, nil
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	})
	if err != nil {
		t.Fatal(err)
	}
	<-started
	srv := newStreamServer(t, r)
	_, sc := openStream(t, srv.URL+"/api/v1/jobs/"+job.ID+"/logs", "")
	if entry := nextLogEntry(t, sc); entry.Message != "working" {
		t.Fatalf("entry = %+v", entry)
	}
	if !r.Cancel(job.ID) {
		t.Fatal("Cancel returned false")
	}
	if entry := nextLogEntry(t, sc); entry.Message != "job canceled" || entry.Level != "warn" {
		t.Errorf("cancel entry = %+v", entry)
	}
	nextEnd(t, sc, StateCanceled)
}

func TestLogStreamDroppedEvent(t *testing.T) {
	r := newRunner(t)
	r.MaxLogEntries = 2
	job, err := r.Start("test", "k", func(ctx context.Context, _ func(any)) (any, error) {
		Logger(ctx).Info("one")
		Logger(ctx).Info("two")
		Logger(ctx).Info("three")
		return nil, nil
	})
	if err != nil {
		t.Fatal(err)
	}
	waitDone(t, r, job.ID)
	srv := newStreamServer(t, r)
	_, sc := openStream(t, srv.URL+"/api/v1/jobs/"+job.ID+"/logs", "")

	ev := nextEvent(t, sc)
	if ev.Name != "dropped" || ev.Data != `{"dropped":1}` {
		t.Fatalf("dropped event = %+v, want {dropped:1}", ev)
	}
	if entry := nextLogEntry(t, sc); entry.Seq != 2 || entry.Message != "two" {
		t.Errorf("first retained entry = %+v", entry)
	}
	if entry := nextLogEntry(t, sc); entry.Seq != 3 || entry.Message != "three" {
		t.Errorf("second retained entry = %+v", entry)
	}
	nextEnd(t, sc, StateCompleted)
}

func TestLogStreamHeartbeat(t *testing.T) {
	old := logHeartbeat
	logHeartbeat = 20 * time.Millisecond
	t.Cleanup(func() { logHeartbeat = old })

	r := newRunner(t)
	release := make(chan struct{})
	started := make(chan struct{})
	job, err := r.Start("test", "k", func(ctx context.Context, _ func(any)) (any, error) {
		Logger(ctx).Info("working")
		close(started)
		select {
		case <-release:
			return nil, nil
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	})
	if err != nil {
		t.Fatal(err)
	}
	<-started
	srv := newStreamServer(t, r)
	_, sc := openStream(t, srv.URL+"/api/v1/jobs/"+job.ID+"/logs", "")
	if entry := nextLogEntry(t, sc); entry.Message != "working" {
		t.Fatalf("entry = %+v", entry)
	}
	for {
		ev := nextEvent(t, sc)
		if ev.Comment == "keepalive" {
			break
		}
		if ev.Name == "end" {
			t.Fatal("stream ended before a heartbeat")
		}
	}
	close(release)
	nextEnd(t, sc, StateCompleted)
}

func TestLogStreamPausedJobStaysOpen(t *testing.T) {
	old := logHeartbeat
	logHeartbeat = 20 * time.Millisecond
	t.Cleanup(func() { logHeartbeat = old })

	r := newRunner(t)
	release := make(chan struct{})
	defer close(release)
	started := make(chan struct{})
	job, err := r.Start("test", "k", func(ctx context.Context, _ func(any)) (any, error) {
		close(started)
		select {
		case <-release:
			return nil, nil
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	})
	if err != nil {
		t.Fatal(err)
	}
	<-started
	if !r.Pause(job.ID) {
		t.Fatal("Pause returned false")
	}
	waitFor(t, "job to pause", func() bool {
		got, _ := r.Get(job.ID)
		return got.State == StatePaused
	})

	srv := newStreamServer(t, r)
	_, sc := openStream(t, srv.URL+"/api/v1/jobs/"+job.ID+"/logs", "")
	sawPaused := false
	for !sawPaused {
		ev := nextEvent(t, sc)
		switch {
		case ev.Name == "log" && strings.Contains(ev.Data, "job paused"):
			sawPaused = true
		case ev.Name == "end":
			t.Fatalf("stream of a paused job ended: %+v", ev)
		}
	}
	// A paused job keeps the stream open, so a heartbeat still arrives.
	for {
		ev := nextEvent(t, sc)
		if ev.Comment == "keepalive" {
			break
		}
		if ev.Name == "end" {
			t.Fatalf("stream of a paused job ended: %+v", ev)
		}
	}
	if !r.Cancel(job.ID) {
		t.Fatal("Cancel returned false")
	}
	// Canceling a paused job appends its cancellation line before the end.
	for {
		ev := nextEvent(t, sc)
		if ev.Name == "log" {
			continue
		}
		if ev.Name != "end" {
			t.Fatalf("event = %+v, want end", ev)
		}
		var body struct {
			State State `json:"state"`
		}
		if err := json.Unmarshal([]byte(ev.Data), &body); err != nil {
			t.Fatal(err)
		}
		if body.State != StateCanceled {
			t.Errorf("end state = %q, want canceled", body.State)
		}
		break
	}
}

func TestLogStreamClientDisconnect(t *testing.T) {
	r := newRunner(t)
	release := make(chan struct{})
	defer close(release)
	started := make(chan struct{})
	job, err := r.Start("test", "k", func(ctx context.Context, _ func(any)) (any, error) {
		Logger(ctx).Info("working")
		close(started)
		select {
		case <-release:
			return nil, nil
		case <-ctx.Done():
			return nil, ctx.Err()
		}
	})
	if err != nil {
		t.Fatal(err)
	}
	<-started

	mux := api.NewMux()
	r.Routes(mux)
	handlerDone := make(chan struct{})
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, req *http.Request) {
		mux.ServeHTTP(w, req)
		close(handlerDone)
	}))
	t.Cleanup(srv.Close)

	ctx, cancel := context.WithCancel(context.Background())
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, srv.URL+"/api/v1/jobs/"+job.ID+"/logs", nil)
	if err != nil {
		t.Fatal(err)
	}
	req.Header.Set("Accept", "text/event-stream")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	sc := bufio.NewScanner(resp.Body)
	if entry := nextLogEntry(t, sc); entry.Message != "working" {
		t.Fatalf("entry = %+v", entry)
	}
	cancel()
	resp.Body.Close()
	select {
	case <-handlerDone:
	case <-time.After(5 * time.Second):
		t.Fatal("handler did not return after the client disconnected")
	}
}

func TestLogStreamErrorsBeforeStreaming(t *testing.T) {
	r := newRunner(t)
	job, err := r.Start("test", "k", func(ctx context.Context, _ func(any)) (any, error) {
		Logger(ctx).Info("one")
		return nil, nil
	})
	if err != nil {
		t.Fatal(err)
	}
	waitDone(t, r, job.ID)
	mux := api.NewMux()
	r.Routes(mux)

	tests := []struct {
		name   string
		path   string
		lastID string
		status int
		code   string
	}{
		{"unknown job", "/api/v1/jobs/nope/logs", "", http.StatusNotFound, "not_found"},
		{"bad after", "/api/v1/jobs/" + job.ID + "/logs?after=-1", "", http.StatusBadRequest, "invalid_after"},
		{"bad last event id", "/api/v1/jobs/" + job.ID + "/logs", "abc", http.StatusBadRequest, "invalid_last_event_id"},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			rec := httptest.NewRecorder()
			req := httptest.NewRequest(http.MethodGet, tc.path, nil)
			req.Header.Set("Accept", "text/event-stream")
			if tc.lastID != "" {
				req.Header.Set("Last-Event-ID", tc.lastID)
			}
			mux.ServeHTTP(rec, req)
			if rec.Code != tc.status {
				t.Errorf("status = %d, want %d", rec.Code, tc.status)
			}
			if got := rec.Header().Get("Content-Type"); got != "application/json" {
				t.Errorf("Content-Type = %q, want application/json", got)
			}
			if !strings.Contains(rec.Body.String(), tc.code) {
				t.Errorf("body = %s, want code %q", rec.Body, tc.code)
			}
		})
	}
}

func TestLogStreamPollingUnchangedWithJSONAccept(t *testing.T) {
	r := newRunner(t)
	job, err := r.Start("test", "k", func(ctx context.Context, _ func(any)) (any, error) {
		Logger(ctx).Info("one")
		return nil, nil
	})
	if err != nil {
		t.Fatal(err)
	}
	waitDone(t, r, job.ID)
	mux := api.NewMux()
	r.Routes(mux)

	rec := httptest.NewRecorder()
	req := httptest.NewRequest(http.MethodGet, "/api/v1/jobs/"+job.ID+"/logs", nil)
	req.Header.Set("Accept", "application/json")
	mux.ServeHTTP(rec, req)
	if rec.Code != http.StatusOK || rec.Header().Get("Content-Type") != "application/json" {
		t.Fatalf("polling = %d %q", rec.Code, rec.Header().Get("Content-Type"))
	}
	var page LogPage
	if err := json.Unmarshal(rec.Body.Bytes(), &page); err != nil {
		t.Fatal(err)
	}
	if len(page.Items) != 1 || page.Items[0].Seq != 1 || page.Next != 1 {
		t.Errorf("page = %+v", page)
	}
}
