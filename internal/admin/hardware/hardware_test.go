package hardware

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/kownip/moss/internal/vodengine"
)

type fakeSource vodengine.Capabilities

func (f fakeSource) Capabilities() vodengine.Capabilities { return vodengine.Capabilities(f) }

func get(t *testing.T, c vodengine.Capabilities) Body {
	t.Helper()
	mux := http.NewServeMux()
	New(fakeSource(c), nil).Routes(mux)
	rec := httptest.NewRecorder()
	mux.ServeHTTP(rec, httptest.NewRequest("GET", "/api/v1/admin/transcode/hardware", nil))
	if rec.Code != 200 {
		t.Fatalf("status %d: %s", rec.Code, rec.Body)
	}
	var b Body
	if err := json.Unmarshal(rec.Body.Bytes(), &b); err != nil {
		t.Fatal(err)
	}
	return b
}

func TestReport(t *testing.T) {
	var c vodengine.Capabilities
	c.Transcode = &vodengine.TranscodeCapabilities{HWAccel: "qsv"}
	c.Transcode.HWBackends = []vodengine.HWBackendStatus{
		{Name: "qsv", Usable: true, Codecs: []string{"h264"}, Speed: 6.5, FirstSegment: 1.1},
		{Name: "vaapi", Reason: "device_missing", Detail: "no render node"},
	}
	b := get(t, c)
	if !b.Enabled || b.Active != "qsv" || len(b.Backends) != 2 {
		t.Fatalf("body = %+v", b)
	}
	if b.Backends[1].Reason != "device_missing" || b.Backends[1].Codecs == nil {
		t.Errorf("failed backend = %+v", b.Backends[1])
	}
}

func TestEmptyIsAnArray(t *testing.T) {
	if b := get(t, vodengine.Capabilities{}); b.Backends == nil || b.Enabled {
		t.Errorf("body = %+v", b)
	}
}
