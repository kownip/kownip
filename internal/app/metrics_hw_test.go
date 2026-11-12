package app

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/kownip/moss/internal/platform/metrics"
	"github.com/kownip/moss/internal/vodengine"
)

func TestTranscodeRunsByEncoder(t *testing.T) {
	reg := metrics.New()
	on, _ := recordTranscodes(reg)
	on(vodengine.TranscodeEvent{Kind: "start", Encoder: "qsv"})
	on(vodengine.TranscodeEvent{Kind: "start"})
	on(vodengine.TranscodeEvent{Kind: "end", Encoder: "qsv"})
	rec := httptest.NewRecorder()
	reg.Handler().ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/metrics", nil))
	out := rec.Body.String()
	for _, w := range []string{`moss_transcode_runs_total{encoder="qsv"} 1`, `moss_transcode_runs_total{encoder="software"} 1`} {
		if !strings.Contains(out, w) {
			t.Errorf("missing %q in:\n%s", w, out)
		}
	}
}
