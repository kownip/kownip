package server

import (
	"log/slog"
	"net/http"

	openapi "github.com/kownip/moss/api"
	"github.com/kownip/moss/internal/platform/api"
)

// serveSpec answers the embedded API contract in one format. The bytes are the
// spec this binary was built with, so info.version always matches SpecVersion.
func serveSpec(log *slog.Logger, contentType string, body func() ([]byte, error)) http.Handler {
	return api.Handle(func(w http.ResponseWriter, _ *http.Request) error {
		raw, err := body()
		if err != nil {
			return err
		}
		w.Header().Set("Content-Type", contentType)
		w.Header().Set("Cache-Control", "no-cache")
		_, _ = w.Write(raw)
		return nil
	}, log)
}

// specYAML and specJSON are the two formats of the contract.
func specYAML() ([]byte, error) { return openapi.YAML, nil }

func specJSON() ([]byte, error) { return openapi.JSON() }
