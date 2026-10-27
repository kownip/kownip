package app

import (
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/kownip/moss/internal/platform/metrics"
	"github.com/kownip/moss/internal/vodengine"
)

func TestRecordTranscodes(t *testing.T) {
	reg := metrics.New()
	onTranscode, rejected := recordTranscodes(reg)

	onTranscode(vodengine.TranscodeEvent{Kind: "start", Running: 2})
	onTranscode(vodengine.TranscodeEvent{Kind: "reject", Reason: "busy", Running: 2})
	onTranscode(vodengine.TranscodeEvent{Kind: "end", Running: 1, Err: errors.New("encoder failed")})
	onTranscode(vodengine.TranscodeEvent{Kind: "end", Running: 0})
	rejected()

	rec := httptest.NewRecorder()
	reg.Handler().ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/metrics", nil))
	out := rec.Body.String()
	for _, want := range []string{
		"moss_transcodes_active 0\n",
		"moss_transcode_rejections_total 2\n",
		"moss_transcode_failures_total 1\n",
	} {
		if !strings.Contains(out, want) {
			t.Errorf("metrics lack %q:\n%s", want, out)
		}
	}
}
