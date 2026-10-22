package api

import (
	"bytes"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"reflect"
	"strings"
	"testing"
)

func TestMuxRoutesAreSorted(t *testing.T) {
	m := NewMux()
	ok := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {})
	for _, p := range []string{"POST /b", "GET /a", "GET /b/{id}"} {
		m.Handle(p, ok)
	}
	want := []string{"GET /a", "GET /b/{id}", "POST /b"}
	if got := m.Routes(); !reflect.DeepEqual(got, want) {
		t.Errorf("Routes = %v, want %v", got, want)
	}
	rec := httptest.NewRecorder()
	m.ServeHTTP(rec, httptest.NewRequest("GET", "/a", nil))
	if rec.Code != 200 {
		t.Errorf("registered route served %d", rec.Code)
	}
}

func decodeErr(t *testing.T, rec *httptest.ResponseRecorder) (code, message string, details any) {
	t.Helper()
	var body struct {
		Error struct {
			Code    string `json:"code"`
			Message string `json:"message"`
			Details any    `json:"details"`
		} `json:"error"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil {
		t.Fatalf("error body is not JSON: %v: %s", err, rec.Body)
	}
	return body.Error.Code, body.Error.Message, body.Error.Details
}

func TestWriteError(t *testing.T) {
	tests := []struct {
		name        string
		err         error
		wantStatus  int
		wantCode    string
		wantMessage string
	}{
		{"not found", NotFound("no library %q", "x"), 404, "not_found", `no library "x"`},
		{"bad request", BadRequest("invalid_name", "name is empty"), 400, "invalid_name", "name is empty"},
		{"conflict", Conflict("already_running", "busy"), 409, "already_running", "busy"},
		{"wrapped api error", errors.Join(errors.New("ctx"), NotFound("gone")), 404, "not_found", "gone"},
		{"unknown error hides details", errors.New("pq: password=hunter2"), 500, "internal", "internal error"},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			rec := httptest.NewRecorder()
			var logs bytes.Buffer
			WriteError(rec, slog.New(slog.NewTextHandler(&logs, nil)), tc.err)
			if rec.Code != tc.wantStatus || rec.Header().Get("Content-Type") != "application/json" {
				t.Errorf("status %d, type %q", rec.Code, rec.Header().Get("Content-Type"))
			}
			code, msg, _ := decodeErr(t, rec)
			if code != tc.wantCode || msg != tc.wantMessage {
				t.Errorf("code %q message %q, want %q %q", code, msg, tc.wantCode, tc.wantMessage)
			}
			if tc.wantStatus == 500 {
				if strings.Contains(rec.Body.String(), "hunter2") {
					t.Error("an internal error's details reached the client")
				}
				if !strings.Contains(logs.String(), "hunter2") {
					t.Error("the internal error was not logged")
				}
			}
		})
	}
}

func TestWriteErrorDetails(t *testing.T) {
	rec := httptest.NewRecorder()
	WriteError(rec, nil, Conflict("already_running", "busy").WithDetails(map[string]string{"job": "abc"}))
	if _, _, d := decodeErr(t, rec); !reflect.DeepEqual(d, map[string]any{"job": "abc"}) {
		t.Errorf("details = %v", d)
	}
}

func TestHandle(t *testing.T) {
	h := Handle(func(w http.ResponseWriter, r *http.Request) error {
		if r.URL.Query().Get("fail") != "" {
			return NotFound("nope")
		}
		WriteJSON(w, 201, map[string]int{"n": 1})
		return nil
	}, nil)

	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest("GET", "/", nil))
	if rec.Code != 201 || strings.TrimSpace(rec.Body.String()) != `{"n":1}` {
		t.Errorf("success: %d %s", rec.Code, rec.Body)
	}
	rec = httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest("GET", "/?fail=1", nil))
	if code, _, _ := decodeErr(t, rec); rec.Code != 404 || code != "not_found" {
		t.Errorf("failure: %d %s", rec.Code, rec.Body)
	}
}

func TestDecodeJSON(t *testing.T) {
	type req struct {
		Name string `json:"name"`
	}
	tests := []struct {
		name       string
		body       string
		wantName   string
		wantStatus int // 0 = success
		wantCode   string
	}{
		{"valid", `{"name":"x"}`, "x", 0, ""},
		{"unknown field", `{"name":"x","nmae":"y"}`, "", 400, "invalid_json"},
		{"not json", `name=x`, "", 400, "invalid_json"},
		{"empty body", ``, "", 400, "invalid_json"},
		{"two values", `{"name":"x"}{"name":"y"}`, "", 400, "invalid_json"},
		{"trailing junk", `{"name":"x"} extra`, "", 400, "invalid_json"},
		{"too large", `{"name":"` + strings.Repeat("a", MaxBodyBytes) + `"}`, "", 413, "body_too_large"},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			rec := httptest.NewRecorder()
			r := httptest.NewRequest("POST", "/", io.NopCloser(strings.NewReader(tc.body)))
			var got req
			err := DecodeJSON(rec, r, &got)
			if tc.wantStatus == 0 {
				if err != nil || got.Name != tc.wantName {
					t.Fatalf("got %+v, %v", got, err)
				}
				return
			}
			var apiErr *Error
			if !errors.As(err, &apiErr) || apiErr.Status != tc.wantStatus || apiErr.Code != tc.wantCode {
				t.Errorf("err = %v, want status %d code %s", err, tc.wantStatus, tc.wantCode)
			}
		})
	}
}
