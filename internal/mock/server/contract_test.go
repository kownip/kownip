package server_test

import (
	"context"
	"encoding/json"
	"mime"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/getkin/kin-openapi/openapi3"
	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/mock/server"
)

// contractSpecPath is the hand-written contract every mock response must obey.
const contractSpecPath = "../../../api/openapi.yaml"

type contractIDs struct {
	library string
	movie   string
	series  string
	season  string
	episode string
	job     string
	task    string
}

func loadContractSpec(t *testing.T) *openapi3.T {
	t.Helper()
	loader := openapi3.NewLoader()
	doc, err := loader.LoadFromFile(contractSpecPath)
	if err != nil {
		t.Fatalf("load %s: %v", contractSpecPath, err)
	}
	// The hand-written spec is validated by internal/server's tests; running a
	// full openapi3 validation here as well catches flow-mapping and schema
	// mistakes the contract checks would otherwise mask.
	if err := doc.Validate(context.Background()); err != nil {
		t.Fatalf("validate %s: %v", contractSpecPath, err)
	}
	return doc
}

// idsOf picks one real id of every kind from a generated state.
func idsOf(t *testing.T, state *fixtures.State) contractIDs {
	t.Helper()
	ids := contractIDs{}
	for i := range state.Libraries {
		lib := state.Libraries[i]
		if lib.Kind == "movies" {
			ids.library = lib.ID
			break
		}
	}
	if ids.library == "" {
		t.Fatal("fixtures have no movies library")
	}
	if len(state.Movies) > 0 {
		ids.movie = state.Movies[0].ID
	}
	if len(state.Series) > 0 {
		ids.series = state.Series[0].ID
		if len(state.Series[0].Seasons) > 0 {
			ids.season = state.Series[0].Seasons[0].ID
		}
	}
	for _, ep := range state.EpisodeByID {
		if ep.SeriesID == ids.series {
			ids.episode = ep.ID
			break
		}
	}
	return ids
}

// urlFor fills a spec path with fixture values.
func urlFor(path string, ids contractIDs) string {
	replacer := strings.NewReplacer("{token}", "mock-token", "{path}", "index.m3u8")
	switch {
	case strings.HasPrefix(path, "/images/movies/"):
		return replacer.Replace(strings.Replace(path, "{id}", ids.movie, 1))
	case strings.HasPrefix(path, "/images/series/"):
		return replacer.Replace(strings.Replace(path, "{id}", ids.series, 1))
	case strings.HasPrefix(path, "/images/seasons/"):
		return replacer.Replace(strings.Replace(path, "{id}", ids.season, 1))
	case strings.HasPrefix(path, "/images/episodes/"):
		return replacer.Replace(strings.Replace(path, "{id}", ids.episode, 1))
	case strings.HasPrefix(path, "/api/v1/movies/"):
		return replacer.Replace(strings.Replace(path, "{id}", ids.movie, 1))
	case strings.HasPrefix(path, "/api/v1/series/"):
		return replacer.Replace(strings.Replace(path, "{id}", ids.series, 1))
	case strings.HasPrefix(path, "/api/v1/seasons/"):
		return replacer.Replace(strings.Replace(path, "{id}", ids.season, 1))
	case strings.HasPrefix(path, "/api/v1/episodes/"):
		return replacer.Replace(strings.Replace(path, "{id}", ids.episode, 1))
	case strings.HasPrefix(path, "/api/v1/jobs/"):
		return replacer.Replace(strings.Replace(path, "{id}", ids.job, 1))
	case strings.HasPrefix(path, "/api/v1/tasks/"):
		return replacer.Replace(strings.Replace(path, "{id}", ids.task, 1))
	case strings.HasPrefix(path, "/api/v1/items/"):
		return replacer.Replace(strings.Replace(path, "{id}", ids.movie, 1))
	default:
		return replacer.Replace(strings.Replace(path, "{id}", ids.library, 1))
	}
}

// bodyFor returns the request body an operation needs to succeed.
func bodyFor(operationID string, ids contractIDs) string {
	switch operationID {
	case "createLibrary":
		return `{"name":"Contract","kind":"movies","root_path":"/mock/contract"}`
	case "patchLibrary":
		return `{"name":"Renamed"}`
	case "patchConfig":
		return `{"MOSS_LOG_LEVEL":"debug"}`
	case "startPlayback":
		return `{"profile":{"protocols":["hls"],"packagers":["fmp4"],"video_codecs":["h264"],"audio_codecs":["aac"]}}`
	case "putProgress":
		return `{"position_ms":1000,"duration_ms":10000}`
	case "login":
		return `{"username":"alice","password":"correct horse battery"}`
	default:
		return ""
	}
}

// fallbackResponse reports whether the mock answered with its generic
// unknown-route response instead of a real handler.
func fallbackResponse(rec *httptest.ResponseRecorder) bool {
	if rec.Code == http.StatusMethodNotAllowed {
		return true
	}
	if rec.Code != http.StatusNotFound || !strings.HasPrefix(rec.Header().Get("Content-Type"), "application/json") {
		return false
	}
	var body struct {
		Error struct {
			Message string `json:"message"`
		} `json:"error"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil {
		return false
	}
	return body.Error.Message == "no such endpoint"
}

// normalizePattern turns a spec path into the pattern the mock registers.
func normalizePattern(method, path string) string {
	if strings.HasPrefix(path, "/video/") {
		path = strings.Replace(path, "{path}", "{path...}", 1)
	}
	return strings.ToUpper(method) + " " + path
}

// validateResponse checks one response against the operation's documented
// status, content type and schema.
func validateResponse(t *testing.T, op *openapi3.Operation, rec *httptest.ResponseRecorder) {
	t.Helper()
	ref := op.Responses.Status(rec.Code)
	if ref == nil {
		t.Fatalf("status %d is not documented for %s %s (body %q)",
			rec.Code, op.OperationID, "", rec.Body.String())
	}
	if ref.Value == nil || len(ref.Value.Content) == 0 {
		return
	}
	gotType, _, err := mime.ParseMediaType(rec.Header().Get("Content-Type"))
	if err != nil {
		gotType = rec.Header().Get("Content-Type")
	}
	var media *openapi3.MediaType
	for specType, candidate := range ref.Value.Content {
		if specType == gotType || specType == "*/*" || strings.HasPrefix(specType, gotType+";") {
			media = candidate
			break
		}
	}
	if media == nil {
		t.Fatalf("%s: content type %q is not documented for status %d (want one of %v)",
			op.OperationID, rec.Header().Get("Content-Type"), rec.Code, ref.Value.Content)
	}
	if media.Schema == nil || media.Schema.Value == nil {
		return
	}
	switch {
	case gotType == "application/json":
		var value any
		if err := json.Unmarshal(rec.Body.Bytes(), &value); err != nil {
			t.Fatalf("%s: decode JSON: %v (body %q)", op.OperationID, err, rec.Body.String())
		}
		if err := media.Schema.Value.VisitJSON(value); err != nil {
			t.Fatalf("%s: response does not match the spec: %v\nbody: %s",
				op.OperationID, err, rec.Body.String())
		}
	case gotType == "text/event-stream":
		// A stream is checked by content type only; the test ends it by
		// canceling the request, and a quiet one has sent nothing.
	case gotType == "text/plain":
		if err := media.Schema.Value.VisitJSON(rec.Body.String()); err != nil {
			t.Fatalf("%s: text response does not match the spec: %v", op.OperationID, err)
		}
	default:
		// Binary bodies (images, media) are checked by content type only.
		if rec.Body.Len() == 0 {
			t.Fatalf("%s: empty %s body", op.OperationID, gotType)
		}
	}
}

// TestContractEveryOperationIsServedAndValid walks every operation in the spec,
// requests it with real fixture ids and validates the response. It also pins
// the registered patterns, so a route that silently falls through to the
// generic 404 or 405 fails even when that status happens to be documented.
func TestContractEveryOperationIsServedAndValid(t *testing.T) {
	doc := loadContractSpec(t)
	state := fixtures.Generate(fixtures.Config{Seed: 21, Libraries: 4, ItemsPerLibrary: 4})
	ids := idsOf(t, state)
	srv := server.New(state, nil)
	t.Cleanup(srv.Close)
	prepareJobs(t, srv, &ids)

	registered := map[string]bool{}
	for _, route := range srv.Mux().Routes() {
		registered[route] = true
	}

	operations := 0
	for specPath, item := range doc.Paths.Map() {
		for method, op := range item.Operations() {
			operations++
			pattern := normalizePattern(method, specPath)
			if !registered[pattern] {
				t.Errorf("spec operation %s is not registered on the mock (have %v)",
					pattern, srv.Mux().Routes())
				continue
			}

			url := urlFor(specPath, ids)
			body := bodyFor(op.OperationID, ids)
			req := httptest.NewRequest(strings.ToUpper(method), url, strings.NewReader(body))
			if schedulerRequest(url) {
				req.Header.Set("Authorization", "Bearer mock-token")
			}
			if body != "" {
				req.Header.Set("Content-Type", "application/json")
			}
			if op.OperationID == "streamQueueLogs" {
				// The stream ends when the client goes away.
				ctx, cancel := context.WithTimeout(req.Context(), 200*time.Millisecond)
				defer cancel()
				req = req.WithContext(ctx)
			}
			rec := httptest.NewRecorder()
			srv.ServeHTTP(rec, req)

			if fallbackResponse(rec) {
				t.Errorf("%s: answered by the generic fallback (%d %q)",
					pattern, rec.Code, rec.Body.String())
				continue
			}
			if op.Responses.Status(rec.Code) == nil {
				t.Errorf("%s: status %d is not documented (body %q)",
					pattern, rec.Code, rec.Body.String())
				continue
			}
			validateResponse(t, op, rec)
		}
	}
	if operations == 0 {
		t.Fatal("the spec has no operations")
	}
}

// TestContractKnownSchemasCatchInvalidBodies proves the validator rejects
// bodies the spec forbids, so a green run means something.
func TestContractKnownSchemasCatchInvalidBodies(t *testing.T) {
	doc := loadContractSpec(t)
	schema := doc.Components.Schemas["Job"].Value
	if err := schema.VisitJSON(map[string]any{"id": "x"}); err == nil {
		t.Error("Job schema accepted an object with no state, kind or key")
	}
	schema = doc.Components.Schemas["ScanProgress"].Value
	if err := schema.VisitJSON(map[string]any{
		"phase": "walking", "found": 1, "to_probe": 0, "probed": 0,
	}); err != nil {
		t.Errorf("ScanProgress rejected a valid object: %v", err)
	}
}

func contractRequest(t *testing.T, srv http.Handler, method, path, body string) *httptest.ResponseRecorder {
	t.Helper()
	req := httptest.NewRequest(method, path, strings.NewReader(body))
	if schedulerRequest(path) {
		req.Header.Set("Authorization", "Bearer mock-token")
	}
	if body != "" {
		req.Header.Set("Content-Type", "application/json")
	}
	rec := httptest.NewRecorder()
	srv.ServeHTTP(rec, req)
	return rec
}

// prepareJobs runs one scan whose probes fail, so the job and task routes have
// a finished job and a failed task to answer for.
func prepareJobs(t *testing.T, srv *server.Server, ids *contractIDs) {
	t.Helper()
	do(t, srv, "POST", "/__mock/pace", `{"walk_ms":10,"task_ms":1}`)
	do(t, srv, "POST", "/__mock/fail", `{"kind":"probe","count":-1,"message":"contract failure"}`)
	rec, job := do(t, srv, "POST", "/__mock/jobs", `{"kind":"scan","library_id":"`+ids.library+`","priority":"requested"}`)
	if rec.Code != http.StatusAccepted {
		t.Fatalf("start scan: %d %s", rec.Code, rec.Body.String())
	}
	ids.job = job["id"].(string)
	waitJobState(t, srv, ids.job, "completed")
	_, failed := do(t, srv, "GET", "/api/v1/jobs/"+ids.job+"/tasks?state=failed", "")
	items, _ := failed["items"].([]any)
	if len(items) == 0 {
		t.Fatal("the scan has no failed task")
	}
	ids.task = items[0].(map[string]any)["id"].(string)
	do(t, srv, "POST", "/__mock/fail", `{"clear":true}`)
}

func waitJobState(t *testing.T, srv http.Handler, id, state string) {
	t.Helper()
	waitFor(t, "job "+id+" to be "+state, func() bool {
		_, job := do(t, srv, "GET", "/api/v1/jobs/"+id, "")
		return job["state"] == state
	})
}
