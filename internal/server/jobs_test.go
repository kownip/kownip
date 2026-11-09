package server

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"mime"
	"net/http"
	"strings"
	"testing"
	"time"

	"github.com/getkin/kin-openapi/openapi3"
)

// contractCall sends a request to the real server as token, checks that the
// status and the body are documented for specPattern ("METHOD /path" as in the
// spec) and returns the decoded body.
func (e *env) contractCall(doc *openapi3.T, token, specPattern, path string, body any, wantStatus int) obj {
	e.t.Helper()
	method, specPath, _ := strings.Cut(specPattern, " ")
	var rd io.Reader
	if body != nil {
		raw, _ := json.Marshal(body)
		rd = bytes.NewReader(raw)
	}
	req, err := http.NewRequest(method, e.ts.URL+path, rd)
	if err != nil {
		e.t.Fatal(err)
	}
	if token != "" {
		req.Header.Set("Authorization", "Bearer "+token)
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		e.t.Fatal(err)
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(resp.Body)
	if resp.StatusCode != wantStatus {
		e.t.Fatalf("%s %s = %d %s, want %d", method, path, resp.StatusCode, raw, wantStatus)
	}
	var out obj
	if len(raw) > 0 {
		if err := json.Unmarshal(raw, &out); err != nil {
			e.t.Fatalf("%s %s: %v: %s", method, path, err, raw)
		}
	}
	if wantStatus == 401 || wantStatus == 403 {
		return out
	}
	op := doc.Paths.Find(specPath).GetOperation(method)
	if op == nil {
		e.t.Fatalf("spec has no %s", specPattern)
	}
	ref := op.Responses.Status(resp.StatusCode)
	if ref == nil {
		e.t.Fatalf("%s: status %d is not documented (body %s)", specPattern, resp.StatusCode, raw)
	}
	gotType, _, _ := mime.ParseMediaType(resp.Header.Get("Content-Type"))
	media := ref.Value.Content[gotType]
	if media == nil {
		e.t.Fatalf("%s: content type %q is not documented for %d", specPattern, gotType, resp.StatusCode)
	}
	if err := media.Schema.Value.VisitJSON(map[string]any(out)); err != nil {
		e.t.Fatalf("%s: body does not match the spec: %v\n%s", specPattern, err, raw)
	}
	return out
}

func loadDoc(t *testing.T) *openapi3.T {
	t.Helper()
	doc, err := openapi3.NewLoader().LoadFromFile(specPath)
	if err != nil {
		t.Fatal(err)
	}
	if err := doc.Validate(context.Background()); err != nil {
		t.Fatal(err)
	}
	return doc
}

// The real server, scheduler and spec agree on every job, task, queue and file
// route: documented statuses, content types and body shapes.
func TestContractJobRoutesMatchTheSpec(t *testing.T) {
	doc := loadDoc(t)
	e := newEnv(t, &fakeEngine{})
	tok := e.token
	lib, _ := e.newLibrary("Tiny Film (2020).mkv")

	scan := e.contractCall(doc, tok, "POST /api/v1/libraries/{id}/scan", "/api/v1/libraries/"+lib+"/scan", nil, 202)
	if scan["promoted"] == nil || scan["priority"] != "requested" || scan["tasks"] == nil {
		t.Errorf("scan job = %v", scan)
	}
	jobPath := "/api/v1/jobs/" + str(scan, "id")
	done := e.waitState("/api/v1/libraries/"+lib+"/scan", "completed")
	if str(done, "id") != str(scan, "id") {
		t.Errorf("latest scan = %v", done)
	}
	e.contractCall(doc, tok, "GET /api/v1/libraries/{id}/scan", "/api/v1/libraries/"+lib+"/scan", nil, 200)
	e.contractCall(doc, tok, "GET /api/v1/jobs/{id}", jobPath, nil, 200)
	list := e.contractCall(doc, tok, "GET /api/v1/jobs", "/api/v1/jobs?state=completed", nil, 200)
	if len(list["items"].([]any)) == 0 {
		t.Errorf("jobs = %v", list)
	}
	logs := e.contractCall(doc, tok, "GET /api/v1/jobs/{id}/logs", jobPath+"/logs", nil, 200)
	if len(logs["items"].([]any)) == 0 {
		t.Errorf("a finished scan has no stored log lines: %v", logs)
	}
	e.contractCall(doc, tok, "GET /api/v1/jobs/{id}/tasks", jobPath+"/tasks", nil, 200)
	e.contractCall(doc, tok, "GET /api/v1/jobs/{id}/tasks", "/api/v1/jobs/nope/tasks", nil, 404)
	e.contractCall(doc, tok, "POST /api/v1/jobs/{id}/promote", jobPath+"/promote", nil, 409)
	e.contractCall(doc, tok, "POST /api/v1/jobs/{id}/cancel", jobPath+"/cancel", nil, 409)
	e.contractCall(doc, tok, "POST /api/v1/jobs/{id}/pause", jobPath+"/pause", nil, 409)
	e.contractCall(doc, tok, "POST /api/v1/jobs/{id}/resume", jobPath+"/resume", nil, 409)
	e.contractCall(doc, tok, "GET /api/v1/jobs/{id}", "/api/v1/jobs/nope", nil, 404)
	e.contractCall(doc, tok, "GET /api/v1/tasks/{id}", "/api/v1/tasks/nope", nil, 404)
	e.contractCall(doc, tok, "POST /api/v1/tasks/{id}/retry", "/api/v1/tasks/nope/retry", nil, 404)
	e.contractCall(doc, tok, "POST /api/v1/jobs/{id}/promote", jobPath+"/promote", obj{"priority": "urgent"}, 400)

	q := e.contractCall(doc, tok, "GET /api/v1/admin/queue", "/api/v1/admin/queue", nil, 200)
	if len(q["lanes"].([]any)) == 0 {
		t.Errorf("queue = %v", q)
	}
	e.contractCall(doc, tok, "GET /api/v1/libraries/{id}/files", "/api/v1/libraries/"+lib+"/files", nil, 200)
	e.contractCall(doc, tok, "GET /api/v1/libraries/{id}/files", "/api/v1/libraries/"+lib+"/files?state=failed", nil, 200)
	e.contractCall(doc, tok, "GET /api/v1/libraries/{id}/files", "/api/v1/libraries/"+lib+"/files?state=x", nil, 400)
	e.contractCall(doc, tok, "GET /api/v1/libraries/{id}/files", "/api/v1/libraries/nope/files", nil, 404)

	meta := e.contractCall(doc, tok, "POST /api/v1/libraries/{id}/metadata/refresh", "/api/v1/libraries/"+lib+"/metadata/refresh", nil, 202)
	if meta["kind"] != "metadata" {
		t.Errorf("metadata job = %v", meta)
	}
	e.waitState("/api/v1/libraries/"+lib+"/metadata/refresh", "completed")
	e.contractCall(doc, tok, "GET /api/v1/libraries/{id}/metadata/refresh", "/api/v1/libraries/"+lib+"/metadata/refresh", nil, 200)
	e.contractCall(doc, tok, "POST /api/v1/libraries/{id}/scan", "/api/v1/libraries/nope/scan", nil, 404)
	e.contractCall(doc, tok, "POST /api/v1/metadata/{id}/refresh", "/api/v1/metadata/nope/refresh", nil, 404)

	re := e.contractCall(doc, tok, "POST /api/v1/admin/search/reindex", "/api/v1/admin/search/reindex", nil, 202)
	if re["kind"] != "reindex" || re["key"] != "search" {
		t.Errorf("reindex job = %v", re)
	}
	dash := e.contractCall(doc, tok, "GET /api/v1/admin/dashboard", "/api/v1/admin/dashboard?jobs=5", nil, 200)
	if _, ok := dash["jobs"].(obj); !ok {
		t.Errorf("dashboard jobs section = %v", dash["jobs"])
	}
}

// Every new route is admin only: 401 without a session, 403 for a user.
func TestJobRoutesNeedAnAdministrator(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	user := e.signIn("viewer", false)
	for _, r := range []struct{ method, path string }{
		{"GET", "/api/v1/jobs"}, {"GET", "/api/v1/jobs/x"}, {"GET", "/api/v1/jobs/x/logs"}, {"GET", "/api/v1/jobs/x/tasks"},
		{"POST", "/api/v1/jobs/x/cancel"}, {"POST", "/api/v1/jobs/x/pause"}, {"POST", "/api/v1/jobs/x/resume"},
		{"POST", "/api/v1/jobs/x/promote"}, {"GET", "/api/v1/tasks/x"}, {"POST", "/api/v1/tasks/x/retry"},
		{"GET", "/api/v1/admin/queue"}, {"GET", "/api/v1/admin/queue/logs/stream"},
		{"POST", "/api/v1/admin/search/reindex"}, {"POST", "/api/v1/libraries/x/scan"}, {"GET", "/api/v1/libraries/x/scan"},
		{"POST", "/api/v1/libraries/x/metadata/refresh"}, {"GET", "/api/v1/libraries/x/metadata/refresh"},
		{"POST", "/api/v1/metadata/x/refresh"}, {"GET", "/api/v1/libraries/x/files"},
	} {
		if status, body, _ := e.callWith("", r.method, r.path, nil); status != 401 || str(body, "error", "code") != "unauthenticated" {
			t.Errorf("%s %s without a session = %d %v", r.method, r.path, status, body)
		}
		if status, body, _ := e.callWith(user, r.method, r.path, nil); status != 403 || str(body, "error", "code") != "forbidden" {
			t.Errorf("%s %s as a user = %d %v", r.method, r.path, status, body)
		}
	}
}

// The dashboard's jobs section counts active jobs and lists the newest ones,
// which include a finished scan.
func TestScanJobIsListedOnTheDashboard(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	lib, _ := e.newLibrary("Tiny Film (2020).mkv")
	if status, _, _ := e.call("POST", "/api/v1/libraries/"+lib+"/scan", nil); status != 202 {
		t.Fatalf("scan = %d", status)
	}
	e.waitState("/api/v1/libraries/"+lib+"/scan", "completed")
	deadline := time.Now().Add(5 * time.Second)
	for {
		_, dash, _ := e.call("GET", "/api/v1/admin/dashboard?jobs=10", nil)
		jobs, _ := dash["jobs"].(obj)
		recent, _ := jobs["recent"].([]any)
		for _, j := range recent {
			if str(j.(obj), "kind") == "scan" && str(j.(obj), "state") == "completed" && num(jobs, "running") == 0 && num(jobs, "queued") == 0 {
				return
			}
		}
		if time.Now().After(deadline) {
			t.Fatalf("dashboard jobs = %v, want the finished scan", dash["jobs"])
		}
		time.Sleep(5 * time.Millisecond)
	}
}
