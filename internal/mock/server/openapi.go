package server

import (
	"net/http"

	openapi "github.com/kownip/moss/api"
	"github.com/kownip/moss/internal/platform/api"
)

// specDocument mirrors GET /openapi.yaml and /openapi.json: admin only, the
// embedded spec in one format.
func (s *Server) specDocument(contentType string, body func() ([]byte, error)) http.Handler {
	return api.Handle(func(w http.ResponseWriter, r *http.Request) error {
		u, ok := s.viewer(r)
		if !ok {
			return api.Errorf(http.StatusUnauthorized, "unauthenticated", "sign in required")
		}
		if !u.IsAdmin {
			return api.Errorf(http.StatusForbidden, "forbidden", "administrator access required")
		}
		raw, err := body()
		if err != nil {
			return err
		}
		w.Header().Set("Content-Type", contentType)
		w.Header().Set("Cache-Control", "no-cache")
		_, _ = w.Write(raw)
		return nil
	}, s.log)
}

func specYAML() ([]byte, error) { return openapi.YAML, nil }

func specJSON() ([]byte, error) { return openapi.JSON() }
