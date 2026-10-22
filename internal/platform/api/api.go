// Package api holds what every HTTP feature shares: error responses, JSON
// decoding and a route registry. Features register their own routes on a
// Router; internal/server mounts them all in one place.
package api

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"sort"
)

// Router is where features register routes, using Go's method-and-wildcard
// patterns such as "GET /api/v1/libraries/{id}".
type Router interface {
	Handle(pattern string, h http.Handler)
}

// Mux is a ServeMux that remembers every pattern registered on it, so a test
// can pin the full route list.
type Mux struct {
	mux      *http.ServeMux
	patterns []string
}

func NewMux() *Mux { return &Mux{mux: http.NewServeMux()} }

func (m *Mux) Handle(pattern string, h http.Handler) {
	m.mux.Handle(pattern, h)
	m.patterns = append(m.patterns, pattern)
}

func (m *Mux) ServeHTTP(w http.ResponseWriter, r *http.Request) { m.mux.ServeHTTP(w, r) }

// Routes returns the registered patterns, sorted.
func (m *Mux) Routes() []string {
	out := append([]string(nil), m.patterns...)
	sort.Strings(out)
	return out
}

// Error is an error with an HTTP status and a stable, machine-readable code.
// Clients branch on Code, never on Message.
type Error struct {
	Status  int
	Code    string
	Message string
	Details any // optional extra body, for example the job that is already running
}

func (e *Error) Error() string { return e.Code + ": " + e.Message }

// WithDetails returns a copy of e carrying details.
func (e *Error) WithDetails(d any) *Error {
	c := *e
	c.Details = d
	return &c
}

func Errorf(status int, code, format string, args ...any) *Error {
	return &Error{Status: status, Code: code, Message: fmt.Sprintf(format, args...)}
}

func BadRequest(code, format string, args ...any) *Error {
	return Errorf(http.StatusBadRequest, code, format, args...)
}

func NotFound(format string, args ...any) *Error {
	return Errorf(http.StatusNotFound, "not_found", format, args...)
}

func Conflict(code, format string, args ...any) *Error {
	return Errorf(http.StatusConflict, code, format, args...)
}

type errorBody struct {
	Error struct {
		Code    string `json:"code"`
		Message string `json:"message"`
		Details any    `json:"details,omitempty"`
	} `json:"error"`
}

// WriteJSON writes v as the response body with the given status.
func WriteJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	if err := json.NewEncoder(w).Encode(v); err != nil {
		// The status line is already out; there is nothing useful left to send.
		slog.Default().Warn("api: write response", "error", err)
	}
}

// WriteError writes err as the standard error body. An *Error keeps its status
// and code; anything else is an internal error whose details stay in the log.
func WriteError(w http.ResponseWriter, logger *slog.Logger, err error) {
	var apiErr *Error
	if !errors.As(err, &apiErr) {
		if logger != nil {
			logger.Error("api: internal error", "error", err)
		}
		apiErr = Errorf(http.StatusInternalServerError, "internal", "internal error")
	}
	var body errorBody
	body.Error.Code, body.Error.Message, body.Error.Details = apiErr.Code, apiErr.Message, apiErr.Details
	WriteJSON(w, apiErr.Status, body)
}

// HandlerFunc is a handler that returns its error; Handle turns it into the
// standard error response.
type HandlerFunc func(w http.ResponseWriter, r *http.Request) error

// Handle adapts f to an http.Handler. A nil logger drops internal-error logs.
func Handle(f HandlerFunc, logger *slog.Logger) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if err := f(w, r); err != nil {
			WriteError(w, logger, err)
		}
	})
}

// MaxBodyBytes caps a JSON request body.
const MaxBodyBytes = 1 << 20

// DecodeJSON reads one JSON value into dst. Unknown fields, a second value
// and bodies over MaxBodyBytes are rejected, so a typo in a field name is an
// error instead of a silently ignored setting.
func DecodeJSON(w http.ResponseWriter, r *http.Request, dst any) error {
	dec := json.NewDecoder(http.MaxBytesReader(w, r.Body, MaxBodyBytes))
	dec.DisallowUnknownFields()
	if err := dec.Decode(dst); err != nil {
		var tooBig *http.MaxBytesError
		if errors.As(err, &tooBig) {
			return Errorf(http.StatusRequestEntityTooLarge, "body_too_large", "request body exceeds %d bytes", MaxBodyBytes)
		}
		return BadRequest("invalid_json", "invalid JSON body: %v", err)
	}
	if _, err := dec.Token(); !errors.Is(err, io.EOF) {
		return BadRequest("invalid_json", "request body must hold a single JSON value")
	}
	return nil
}
