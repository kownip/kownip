package server

import (
	"bytes"
	"encoding/json"
	"net/http"
	"time"

	userprefs "github.com/kownip/moss/internal/accounts/preferences"
	"github.com/kownip/moss/internal/platform/api"
)

// storedPreference is one saved document with the time it was saved.
type storedPreference struct {
	value json.RawMessage
	at    time.Time
}

type preferenceBody struct {
	Key       string          `json:"key"`
	Value     json.RawMessage `json:"value"`
	UpdatedAt time.Time       `json:"updated_at"`
}

// getPreference answers like moss: 404 unknown_preference for a key moss does
// not take, 404 no_preference until one is saved.
func (s *Server) getPreference(w http.ResponseWriter, r *http.Request) error {
	key := userprefs.Resolve(r.PathValue("key"))
	if err := userprefs.Check(key, json.RawMessage(`{"version":1}`)); err != nil && isUnknownPreference(err) {
		return err
	}
	s.prefMu.Lock()
	p, ok := s.prefs[key]
	s.prefMu.Unlock()
	if !ok {
		return api.Errorf(http.StatusNotFound, "no_preference", "nothing stored for %q", key)
	}
	api.WriteJSON(w, http.StatusOK, preferenceBody{Key: key, Value: p.value, UpdatedAt: p.at})
	return nil
}

func (s *Server) putPreference(w http.ResponseWriter, r *http.Request) error {
	key := userprefs.Resolve(r.PathValue("key"))
	var body struct {
		Value json.RawMessage `json:"value"`
	}
	if err := api.DecodeJSON(w, r, &body); err != nil {
		return err
	}
	if err := userprefs.Check(key, body.Value); err != nil {
		return err
	}
	var compact bytes.Buffer
	if err := json.Compact(&compact, body.Value); err != nil {
		return api.BadRequest("invalid_preference", "value must be a JSON object")
	}
	p := storedPreference{value: compact.Bytes(), at: time.Now().UTC().Truncate(time.Millisecond)}
	s.prefMu.Lock()
	if s.prefs == nil {
		s.prefs = map[string]storedPreference{}
	}
	s.prefs[key] = p
	s.prefMu.Unlock()
	api.WriteJSON(w, http.StatusOK, preferenceBody{Key: key, Value: p.value, UpdatedAt: p.at})
	return nil
}

func (s *Server) deletePreference(w http.ResponseWriter, r *http.Request) error {
	key := userprefs.Resolve(r.PathValue("key"))
	if err := userprefs.Check(key, json.RawMessage(`{"version":1}`)); err != nil && isUnknownPreference(err) {
		return err
	}
	s.prefMu.Lock()
	delete(s.prefs, key)
	s.prefMu.Unlock()
	w.WriteHeader(http.StatusNoContent)
	return nil
}

// isUnknownPreference reports whether err is the 404 for a key moss does not take.
func isUnknownPreference(err error) bool {
	e, ok := err.(*api.Error)
	return ok && e.Code == "unknown_preference"
}
