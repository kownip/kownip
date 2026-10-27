// HLS+fMP4 transcode routes (B6c): the same master and media playlist on the
// /hlsfmp4/ location, an init segment before the media segments, and the
// artifact/container pairing the router enforces. The tests that need a real
// Manager.Init or a real fMP4 upload are marked "needs session.Init (W2)";
// they compile but fail until that branch is merged.
package server

import (
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/transcode/session"
)

// TestTranscodeFMP4MasterAndIndex pins the playlists of a -q stream on the
// fMP4 location: the same variant band and codecs as MPEG-TS (one encoder), the
// tokened init in the MAP, .m4s segment names and the fMP4 playlist version.
func TestTranscodeFMP4MasterAndIndex(t *testing.T) {
	rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{SegmentTimeout: time.Second})

	rec := rig.serve(http.MethodGet, "/hlsfmp4/avc_aac.mp4/master-v1-a1-qh0r0.m3u8", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("master status %d: %s", rec.Code, rec.Body.String())
	}
	master := rec.Body.String()
	for _, want := range []string{
		"BANDWIDTH=1826000,RESOLUTION=640x360,",
		`CODECS="avc1.640029,mp4a.40.2"`,
		"index-v1-a1-qh0r0.m3u8",
	} {
		if !strings.Contains(master, want) {
			t.Errorf("fMP4 master missing %q:\n%s", want, master)
		}
	}
	if strings.Contains(master, "I-FRAME-STREAM-INF") {
		t.Errorf("fMP4 master advertises iframe variants:\n%s", master)
	}

	rec = rig.serve(http.MethodGet, "/hlsfmp4/avc_aac.mp4/index-v1-a1-qh0r0.m3u8", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("index status %d: %s", rec.Code, rec.Body.String())
	}
	playlist := rec.Body.String()
	for _, want := range []string{
		"#EXT-X-VERSION:6\n",
		"#EXT-X-MAP:URI=\"init-v1-a1-qh0r0.mp4\"\n",
		"#EXTINF:4.000,\nseg-1-v1-a1-qh0r0.m4s\n",
		"seg-3-v1-a1-qh0r0.m4s\n",
		"#EXT-X-ENDLIST\n",
	} {
		if !strings.Contains(playlist, want) {
			t.Errorf("fMP4 playlist missing %q:\n%s", want, playlist)
		}
	}
	if strings.Contains(playlist, ".ts") {
		t.Errorf("fMP4 playlist names MPEG-TS segments:\n%s", playlist)
	}
	// One selection, one band: the container changes the muxer, not the encode.
	ts := rig.serve(http.MethodGet, "/hls/avc_aac.mp4/master-v1-a1-qh0r0.m3u8", "")
	if got, want := master, ts.Body.String(); got != want {
		t.Errorf("fMP4 and MPEG-TS masters differ:\n--- fmp4 ---\n%s\n--- mpegts ---\n%s", got, want)
	}

	if n := rig.starter.startCount(); n != 0 {
		t.Errorf("manifest requests started %d runs", n)
	}
}

// TestTranscodeArtifactContainerPairing: a -q route names the segment artifact
// of its location's container, and nothing else. The router refuses the other
// spellings; the handler would too, which the direct guard case below covers.
func TestTranscodeArtifactContainerPairing(t *testing.T) {
	rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{SegmentTimeout: time.Second})
	for _, tc := range []struct {
		target string
		status int
	}{
		{"/hlsfmp4/avc_aac.mp4/seg-1-v1-a1-qh0r0.ts", http.StatusNotFound},  // .ts belongs to /hls/
		{"/hls/avc_aac.mp4/seg-1-v1-a1-qh0r0.m4s", http.StatusNotFound},     // .m4s belongs to /hlsfmp4/
		{"/hls/avc_aac.mp4/init-v1-a1-qh0r0.mp4", http.StatusNotFound},      // no init on an MPEG-TS stream
		{"/hlsfmp4/avc_aac.mp4/iframes-v1-qh0r0.m3u8", http.StatusNotFound}, // no iframe variants
		{"/dash/avc_aac.mp4/manifest-v1-a1-qh0r0.mpd", http.StatusNotFound}, // DASH is out of scope
		{"/dash/avc_aac.mp4/fragment-1-v1-qh0r0.m4s", http.StatusNotFound},  // DASH is out of scope
		{"/hlsfmp4/avc_aac.mp4/index-v1-a1-qh0720r0.m3u8", http.StatusBadRequest},
	} {
		t.Run(tc.target, func(t *testing.T) {
			rec := rig.serve(http.MethodGet, tc.target, "")
			if rec.Code != tc.status {
				t.Fatalf("status %d, want %d: %s", rec.Code, tc.status, rec.Body.String())
			}
		})
	}
	if n := rig.starter.startCount(); n != 0 {
		t.Errorf("refused -q routes started %d runs", n)
	}
}

// TestTranscodeArtifactFor is the handler's own guard: even a hand-built route
// whose kind does not match its container's stream is refused, so an fMP4 key
// can never be served as a .ts answer.
func TestTranscodeArtifactFor(t *testing.T) {
	for _, tc := range []struct {
		proto httpx.Proto
		kind  httpx.Kind
		want  bool
	}{
		{httpx.ProtoHLS, httpx.KindHLSTS, true},
		{httpx.ProtoHLS, httpx.KindHLSFMP4, false},
		{httpx.ProtoHLS, httpx.KindHLSInit, false},
		{httpx.ProtoHLSFMP4, httpx.KindHLSTS, false},
		{httpx.ProtoHLSFMP4, httpx.KindHLSFMP4, true},
		{httpx.ProtoHLSFMP4, httpx.KindHLSInit, true},
		{httpx.ProtoHLS, httpx.KindHLSIndex, true},
	} {
		route := &httpx.Route{Proto: tc.proto, Kind: tc.kind}
		if got := transcodeArtifactFor(route); got != tc.want {
			t.Errorf("proto %v kind %v: artifact match = %v, want %v", tc.proto, tc.kind, got, tc.want)
		}
	}
}

// TestTranscodeFMP4SubtitleRendition: the rendition URLs carry the token on
// the fMP4 location too, and the transcoded .vtt keeps the +10 s MPEGTS map
// while the remux rendition of the same track has none (the map is a transcode
// timeline property, not an fMP4 one).
func TestTranscodeFMP4SubtitleRendition(t *testing.T) {
	rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{SegmentTimeout: time.Second})

	rec := rig.serve(http.MethodGet, "/hlsfmp4/avc_aac_subs.mkv/master-v1-a1-t1-qh720r3000.m3u8", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("master status %d: %s", rec.Code, rec.Body.String())
	}
	if !strings.Contains(rec.Body.String(), `URI="index-t1-qh720r3000.m3u8"`) {
		t.Errorf("master does not advertise the transcoded rendition:\n%s", rec.Body.String())
	}

	rec = rig.serve(http.MethodGet, "/hlsfmp4/avc_aac_subs.mkv/index-t1-qh720r3000.m3u8", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("rendition playlist status %d: %s", rec.Code, rec.Body.String())
	}
	playlist := rec.Body.String()
	if !strings.Contains(playlist, "seg-1-t1-qh720r3000.vtt\n") {
		t.Errorf("rendition playlist lacks the tokened segment name:\n%s", playlist)
	}
	if strings.Contains(playlist, "EXT-X-MAP") {
		t.Errorf("a .vtt rendition carries an fMP4 MAP:\n%s", playlist)
	}

	const mapLine = "X-TIMESTAMP-MAP=MPEGTS:900000,LOCAL:00:00:00.000"
	rec = rig.serve(http.MethodGet, "/hlsfmp4/avc_aac_subs.mkv/seg-1-v1-a1-t1-qh720r3000.vtt", "")
	if rec.Code != http.StatusOK {
		t.Fatalf(".vtt segment status %d: %s", rec.Code, rec.Body.String())
	}
	if !strings.HasPrefix(rec.Body.String(), "WEBVTT\n"+mapLine+"\n\n") {
		t.Errorf("transcoded fMP4 .vtt header:\n%q\nwant WEBVTT followed by %q", rec.Body.String(), mapLine)
	}

	rec = rig.serve(http.MethodGet, "/hlsfmp4/avc_aac_subs.mkv/seg-1-t1.vtt", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("remux .vtt status %d: %s", rec.Code, rec.Body.String())
	}
	if strings.Contains(rec.Body.String(), "MPEGTS:900000") {
		t.Errorf("remux fMP4 .vtt carries the transcode map:\n%q", rec.Body.String())
	}
}

// TestTranscodeFMP4Segment needs session.Init (W2) for the fMP4 upload path:
// today segmentIndex accepts only "seg-N.ts", so the uploaded segment is
// refused and the request times out. Once W2 lands, the same handler must
// answer video/mp4 from the fMP4 key.
func TestTranscodeFMP4Segment(t *testing.T) {
	rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{SegmentTimeout: 5 * time.Second})
	done := make(chan *httptest.ResponseRecorder, 1)
	go func() { done <- rig.serve(http.MethodGet, "/hlsfmp4/avc_aac.mp4/seg-1-v1-a1-qh0r0.m4s", "") }()
	rig.waitStarts(1)
	if code := rig.reg.get(0).upload("seg-0.m4s", strings.NewReader("fmp4-segment")); code != http.StatusCreated {
		t.Fatalf("upload answered %d, want 201", code)
	}
	rec := <-done
	if rec.Code != http.StatusOK {
		t.Fatalf("status %d: %s", rec.Code, rec.Body.String())
	}
	if got := rec.Header().Get("Content-Type"); got != "video/mp4" {
		t.Errorf("Content-Type = %q, want video/mp4", got)
	}
	if got := rec.Header().Get("Access-Control-Allow-Origin"); got != "*" {
		t.Errorf("Access-Control-Allow-Origin = %q, want *", got)
	}
	if got := rec.Body.String(); got != "fmp4-segment" {
		t.Errorf("body = %q, want %q", got, "fmp4-segment")
	}
	ev := rig.lastEvent()
	if ev.Kind != "segment" || ev.Segment != 1 || ev.Status != http.StatusOK {
		t.Errorf("event = %+v, want kind segment, segment 1, status 200", ev)
	}
}

// TestTranscodeInitServes needs session.Init (W2): a cold init request starts
// one run at segment 0, waits for the upload and then answers the init bytes
// with CORS, an exact Content-Length and no validator headers. HEAD and Range
// are http.ServeContent's.
func TestTranscodeInitServes(t *testing.T) {
	for _, tc := range []struct {
		name   string
		method string
		rng    string
		status int
		body   string
	}{
		{"get", http.MethodGet, "", http.StatusOK, "init-bytes"},
		{"head", http.MethodHead, "", http.StatusOK, ""},
		{"range", http.MethodGet, "bytes=0-3", http.StatusPartialContent, "init"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{SegmentTimeout: 5 * time.Second})
			done := make(chan *httptest.ResponseRecorder, 1)
			go func() {
				done <- rig.serve(tc.method, "/hlsfmp4/avc_aac.mp4/init-v1-a1-qh0r0.mp4", tc.rng)
			}()
			rig.waitStarts(1)
			if code := rig.reg.get(0).upload("init.mp4", strings.NewReader("init-bytes")); code != http.StatusCreated {
				t.Fatalf("init upload answered %d, want 201", code)
			}
			rec := <-done
			if rec.Code != tc.status {
				t.Fatalf("status %d, want %d: %s", rec.Code, tc.status, rec.Body.String())
			}
			if got := rec.Header().Get("Content-Type"); got != "video/mp4" {
				t.Errorf("Content-Type = %q, want video/mp4", got)
			}
			if got := rec.Header().Get("Access-Control-Allow-Origin"); got != "*" {
				t.Errorf("Access-Control-Allow-Origin = %q, want *", got)
			}
			if got := rec.Header().Get("ETag"); got != "" {
				t.Errorf("ETag = %q; a generated init must not be validated by one", got)
			}
			if got := rec.Header().Get("Last-Modified"); got != "" {
				t.Errorf("Last-Modified = %q, want none", got)
			}
			if got := rec.Header().Get("Cache-Control"); got != "" {
				t.Errorf("Cache-Control = %q, want none", got)
			}
			if tc.status == http.StatusOK {
				if got := rec.Header().Get("Content-Length"); got != "10" {
					t.Errorf("Content-Length = %q, want 10", got)
				}
			}
			if got := rec.Body.String(); got != tc.body {
				t.Errorf("body = %q, want %q", got, tc.body)
			}
			ev := rig.lastEvent()
			if ev.Kind != "init" || ev.Status != tc.status {
				t.Errorf("event = %+v, want kind init, status %d", ev, tc.status)
			}
		})
	}
}

// TestTranscodeInitTimeout needs session.Init (W2): a run that never uploads
// the init is the segment timeout row of plan §8, 503 with Retry-After 2.
func TestTranscodeInitTimeout(t *testing.T) {
	rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{SegmentTimeout: 50 * time.Millisecond})
	rec := rig.serve(http.MethodGet, "/hlsfmp4/avc_aac.mp4/init-v1-a1-qh0r0.mp4", "")
	if rec.Code != http.StatusServiceUnavailable {
		t.Fatalf("status %d, want 503: %s", rec.Code, rec.Body.String())
	}
	if got := rec.Header().Get("Retry-After"); got != "2" {
		t.Errorf("Retry-After = %q, want 2", got)
	}
}

// TestTranscodeInitBusy needs session.Init (W2): the concurrency cap is the
// busy row, 503 with Retry-After 5.
func TestTranscodeInitBusy(t *testing.T) {
	rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{
		MaxConcurrent: 1, SegmentTimeout: 5 * time.Second,
	})
	done := make(chan *httptest.ResponseRecorder, 1)
	go func() { done <- rig.serve(http.MethodGet, "/hls/avc_aac.mp4/seg-1-v1-a1-qh720r3000.ts", "") }()
	rig.waitStarts(1)

	rec := rig.serve(http.MethodGet, "/hlsfmp4/avc_aac.mp4/init-v1-a1-qh480r1000.mp4", "")
	if rec.Code != http.StatusServiceUnavailable {
		t.Fatalf("status %d, want 503: %s", rec.Code, rec.Body.String())
	}
	if got := rec.Header().Get("Retry-After"); got != "5" {
		t.Errorf("Retry-After = %q, want 5", got)
	}
	_ = rig.reg.get(0).upload("seg-0.ts", strings.NewReader("x"))
	<-done
}

// TestTranscodeInitEncoderFailure needs session.Init (W2): an ffmpeg that dies
// before the init is pinned is the encoder row, 502.
func TestTranscodeInitEncoderFailure(t *testing.T) {
	rig := newTranscodeRig(t, transcodeCorpus(t), session.Config{SegmentTimeout: 5 * time.Second})
	done := make(chan *httptest.ResponseRecorder, 1)
	go func() { done <- rig.serve(http.MethodGet, "/hlsfmp4/avc_aac.mp4/init-v1-a1-qh0r0.mp4", "") }()
	rig.waitStarts(1)
	rig.starter.proc(0).finish(errors.New("exit status 1"), "boom")
	rec := <-done
	if rec.Code != http.StatusBadGateway {
		t.Fatalf("status %d, want 502: %s", rec.Code, rec.Body.String())
	}
}
