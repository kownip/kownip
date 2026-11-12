package server

import (
	"net/http"

	"github.com/kownip/moss/internal/platform/api"
)

// getTranscodeHardware serves GET /api/v1/admin/transcode/hardware with a
// fixed sample: one working backend, one that failed and software.
func (s *Server) getTranscodeHardware(w http.ResponseWriter, _ *http.Request) error {
	api.WriteJSON(w, http.StatusOK, map[string]any{
		"enabled": true,
		"active":  "vaapi",
		"backends": []map[string]any{
			{"name": "vaapi", "usable": true, "experimental": false, "codecs": []string{"h264"}, "speed": 8.2, "first_segment": 1.4},
			{"name": "nvenc", "usable": false, "reason": "device_missing", "detail": "Cannot load libcuda.so.1", "experimental": true, "codecs": []string{}, "speed": 0, "first_segment": 0},
			{"name": "software", "usable": true, "experimental": false, "codecs": []string{"h264"}, "speed": 3.1, "first_segment": 1.9},
		},
	})
	return nil
}
