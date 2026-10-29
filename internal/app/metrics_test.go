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

func TestRecordMediaBytes(t *testing.T) {
	reg := metrics.New()
	media := recordMediaBytes(reg)

	media.Add(1024)
	media.Add(0)
	media.Add(512)
	if got := media.Total(); got != 1536 {
		t.Errorf("Total() = %d, want 1536", got)
	}

	rec := httptest.NewRecorder()
	reg.Handler().ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/metrics", nil))
	out := rec.Body.String()
	if !strings.Contains(out, "moss_media_bytes_sent_total 1536\n") {
		t.Errorf("metrics lack the media byte total:\n%s", out)
	}
}
