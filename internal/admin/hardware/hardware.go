// Package hardware serves GET /api/v1/admin/transcode/hardware: what vod's
// startup probe found about the host's hardware encoders (backlog B8, plan
// phase P2). moss never probes itself; vod owns the encoder.
package hardware

import (
	"log/slog"
	"net/http"

	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/vodengine"
)

// Source is the engine's capabilities, read per request because the probe
// finishes after startup.
type Source interface {
	Capabilities() vodengine.Capabilities
}

// Backend is one probed backend. Software is listed last when it was probed.
type Backend struct {
	Name         string   `json:"name"`
	Usable       bool     `json:"usable"`
	Reason       string   `json:"reason,omitempty"`
	Detail       string   `json:"detail,omitempty"`
	Experimental bool     `json:"experimental"`
	Codecs       []string `json:"codecs"`
	Speed        float64  `json:"speed"`
	FirstSegment float64  `json:"first_segment"`
}

// Body is the response.
type Body struct {
	// Enabled is true when transcoding is on (ffmpeg configured).
	Enabled bool `json:"enabled"`
	// Active is the backend new streams use; empty means software.
	Active string `json:"active"`
	// Backends is the probe report; empty until the probe has finished or when
	// hardware encoding is off.
	Backends []Backend `json:"backends"`
}

// Handler serves the endpoint.
type Handler struct {
	src Source
	log *slog.Logger
}

// New builds the handler. log may be nil.
func New(src Source, log *slog.Logger) *Handler { return &Handler{src: src, log: log} }

// Routes registers the endpoint on r.
func (h *Handler) Routes(r api.Router) {
	r.Handle("GET /api/v1/admin/transcode/hardware", api.Handle(h.get, h.log))
}

// Body builds the response from the engine's current capabilities.
func (h *Handler) Body() Body {
	c := h.src.Capabilities()
	body := Body{Backends: []Backend{}}
	if c.Transcode == nil {
		return body
	}
	body.Enabled, body.Active = true, c.Transcode.HWAccel
	for _, b := range c.Transcode.HWBackends {
		codecs := b.Codecs
		if codecs == nil {
			codecs = []string{}
		}
		body.Backends = append(body.Backends, Backend{
			Name: b.Name, Usable: b.Usable, Reason: b.Reason, Detail: b.Detail,
			Experimental: b.Experimental, Codecs: codecs, Speed: b.Speed, FirstSegment: b.FirstSegment,
		})
	}
	return body
}

func (h *Handler) get(w http.ResponseWriter, _ *http.Request) error {
	api.WriteJSON(w, http.StatusOK, h.Body())
	return nil
}
