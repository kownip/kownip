package stub

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/kownip/moss/internal/vodapi"
)

const probeDir = "../../../testdata/probe"

func TestProbe(t *testing.T) {
	probes, err := LoadProbeDir(probeDir)
	if err != nil {
		t.Fatal(err)
	}
	e := New(probes)

	tests := []struct {
		name    string
		id      string
		wantErr error
	}{
		{name: "hit", id: "avc_aac.mp4"},
		{name: "second audio", id: "avc_aac_2audio.mp4"},
		{name: "miss", id: "missing.mp4", wantErr: vodapi.ErrNotFound},
		{name: "empty id", id: "", wantErr: vodapi.ErrNotFound},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			info, err := e.Probe(context.Background(), tc.id)
			if !errors.Is(err, tc.wantErr) {
				t.Fatalf("Probe(%q) error = %v, want %v", tc.id, err, tc.wantErr)
			}
			if tc.wantErr != nil {
				return
			}
			if info == nil {
				t.Fatal("Probe returned nil MediaInfo")
			}
			if info.ID != tc.id {
				t.Errorf("ID = %q, want %q", info.ID, tc.id)
			}
			if len(info.Tracks) == 0 {
				t.Error("Probe returned no tracks")
			}
		})
	}

	t.Run("cancelled context", func(t *testing.T) {
		ctx, cancel := context.WithCancel(context.Background())
		cancel()
		if _, err := e.Probe(ctx, "avc_aac.mp4"); !errors.Is(err, context.Canceled) {
			t.Fatalf("Probe error = %v, want context.Canceled", err)
		}
	})
}

func TestProbeReturnsCopy(t *testing.T) {
	e := New(map[string]*vodapi.MediaInfo{"x": baseInfo("x")})

	first, err := e.Probe(context.Background(), "x")
	if err != nil {
		t.Fatal(err)
	}
	first.Tracks[0].CodecName = "mutated"

	second, err := e.Probe(context.Background(), "x")
	if err != nil {
		t.Fatal(err)
	}
	if second.Tracks[0].CodecName != "h264" {
		t.Errorf("canned MediaInfo was mutated: %q", second.Tracks[0].CodecName)
	}
}

func TestLoadProbeDir(t *testing.T) {
	probes, err := LoadProbeDir(probeDir)
	if err != nil {
		t.Fatal(err)
	}
	for _, id := range []string{"avc_aac.mp4", "avc_aac_2audio.mp4", "subs_en.vtt"} {
		if _, ok := probes[id]; !ok {
			t.Errorf("missing id %q", id)
		}
	}
	if _, err := LoadProbeDir("does-not-exist"); err == nil {
		t.Error("LoadProbeDir on a missing dir returned nil error")
	}
}

func TestCanServe(t *testing.T) {
	subInfo := baseInfo("subs")
	subInfo.Tracks = append(subInfo.Tracks, vodapi.Track{
		Index: 2, Number: 1, Type: vodapi.TrackSubtitle,
		CodecName: "pgs", SubtitleFormat: "pgs",
	})
	hevcInfo := baseInfo("hevc")
	hevcInfo.Tracks[0].CodecName = "hevc"
	subtitleOnly := &vodapi.MediaInfo{
		ID: "subs-only", Container: "webvtt",
		Tracks: []vodapi.Track{{
			Index: 0, Number: 1, Type: vodapi.TrackSubtitle,
			CodecName: "webvtt", SubtitleFormat: "webvtt",
		}},
	}
	onlyHEVC := &vodapi.MediaInfo{
		ID: "hevc-only", Container: "mp4",
		Tracks: []vodapi.Track{{
			Index: 0, Number: 1, Type: vodapi.TrackVideo,
			CodecName: "hevc", Default: true,
		}},
	}

	hlsTS := vodapi.Target{Protocol: vodapi.ProtocolHLS, Packager: vodapi.PackagerMPEGTS}
	hlsFMP4 := vodapi.Target{Protocol: vodapi.ProtocolHLS, Packager: vodapi.PackagerFMP4}

	tests := []struct {
		name       string
		info       *vodapi.MediaInfo
		target     vodapi.Target
		wantOK     bool
		wantServed []bool
		wantReason []vodapi.Reason
		wantErr    bool
	}{
		{
			name: "hls mpegts remux", info: baseInfo("x"), target: hlsTS,
			wantOK: true, wantServed: []bool{true, true}, wantReason: []vodapi.Reason{"", ""},
		},
		{
			name: "image subtitle refused", info: subInfo, target: hlsTS,
			wantOK:     true,
			wantServed: []bool{true, true, false},
			wantReason: []vodapi.Reason{"", "", vodapi.ReasonSubtitleImageBased},
		},
		{
			name: "hevc over mpegts refused", info: hevcInfo, target: hlsTS,
			wantOK:     true,
			wantServed: []bool{false, true},
			wantReason: []vodapi.Reason{vodapi.ReasonCodecUnsupportedForTarget, ""},
		},
		{
			name: "hevc over fmp4 served", info: hevcInfo, target: hlsFMP4,
			wantOK: true, wantServed: []bool{true, true}, wantReason: []vodapi.Reason{"", ""},
		},
		{
			name: "subtitle only", info: subtitleOnly, target: hlsTS,
			wantOK:     false,
			wantServed: []bool{false},
			wantReason: []vodapi.Reason{vodapi.ReasonSubtitleOnly},
		},
		{
			name: "no serveable A/V", info: onlyHEVC, target: hlsTS,
			wantOK:     false,
			wantServed: []bool{false},
			wantReason: []vodapi.Reason{vodapi.ReasonCodecUnsupportedForTarget},
		},
		{
			name: "missing selected track", info: baseInfo("x"),
			target:  vodapi.Target{Protocol: vodapi.ProtocolHLS, Packager: vodapi.PackagerMPEGTS, Audio: 9},
			wantErr: true,
		},
		{
			name: "unsupported packager", info: baseInfo("x"),
			target:  vodapi.Target{Protocol: vodapi.ProtocolHLS, Packager: vodapi.PackagerWebM},
			wantErr: true,
		},
		{
			name: "nil info", info: nil, target: hlsTS, wantErr: true,
		},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			got, err := New(nil).CanServe(tc.info, tc.target)
			if tc.wantErr {
				if err == nil {
					t.Fatal("CanServe returned nil error")
				}
				return
			}
			if err != nil {
				t.Fatalf("CanServe: %v", err)
			}
			if got.OK != tc.wantOK {
				t.Errorf("OK = %v, want %v", got.OK, tc.wantOK)
			}
			if len(got.Tracks) != len(tc.wantServed) {
				t.Fatalf("got %d track verdicts, want %d", len(got.Tracks), len(tc.wantServed))
			}
			for i, tv := range got.Tracks {
				if tv.Served != tc.wantServed[i] {
					t.Errorf("track %d served = %v, want %v", i, tv.Served, tc.wantServed[i])
				}
				if tv.Reason != tc.wantReason[i] {
					t.Errorf("track %d reason = %q, want %q", i, tv.Reason, tc.wantReason[i])
				}
			}
		})
	}
}

func TestLocation(t *testing.T) {
	e := New(nil)
	tests := []struct {
		name    string
		id      string
		target  vodapi.Target
		want    string
		wantErr error
	}{
		{
			name: "hls mpegts", id: "abc",
			target: vodapi.Target{Protocol: vodapi.ProtocolHLS, Packager: vodapi.PackagerMPEGTS},
			want:   "hls/abc/master.m3u8",
		},
		{
			name: "hls fmp4", id: "abc",
			target: vodapi.Target{Protocol: vodapi.ProtocolHLS, Packager: vodapi.PackagerFMP4},
			want:   "hlsfmp4/abc/master.m3u8",
		},
		{
			name: "dash fmp4", id: "abc",
			target: vodapi.Target{Protocol: vodapi.ProtocolDASH, Packager: vodapi.PackagerFMP4},
			want:   "dash/abc/manifest.mpd",
		},
		{
			name: "dash webm", id: "abc",
			target: vodapi.Target{Protocol: vodapi.ProtocolDASH, Packager: vodapi.PackagerWebM},
			want:   "dash/abc/manifest.mpd",
		},
		{
			name: "escaped id", id: "a/b",
			target: vodapi.Target{Protocol: vodapi.ProtocolHLS, Packager: vodapi.PackagerMPEGTS},
			want:   "hls/a%2Fb/master.m3u8",
		},
		{
			name: "empty id", id: "",
			target:  vodapi.Target{Protocol: vodapi.ProtocolHLS, Packager: vodapi.PackagerMPEGTS},
			wantErr: vodapi.ErrNotFound,
		},
		{
			name: "unsupported target", id: "abc",
			target:  vodapi.Target{Protocol: vodapi.ProtocolHLS, Packager: vodapi.PackagerWebM},
			wantErr: vodapi.ErrUnsupportedFormat,
		},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			got, err := e.Location(tc.id, tc.target)
			if !errors.Is(err, tc.wantErr) {
				t.Fatalf("Location error = %v, want %v", err, tc.wantErr)
			}
			if got != tc.want {
				t.Errorf("Location = %q, want %q", got, tc.want)
			}
		})
	}
}

func TestHandler(t *testing.T) {
	e := New(map[string]*vodapi.MediaInfo{"avc_aac.mp4": baseInfo("avc_aac.mp4")})
	tests := []struct {
		name       string
		path       string
		wantStatus int
		wantBody   string
	}{
		{name: "hls master", path: "/hls/avc_aac.mp4/master.m3u8", wantStatus: http.StatusOK, wantBody: "#EXTM3U"},
		{name: "hlsfmp4 master", path: "/hlsfmp4/avc_aac.mp4/master.m3u8", wantStatus: http.StatusOK, wantBody: "#EXTM3U"},
		{name: "dash manifest", path: "/dash/avc_aac.mp4/manifest.mpd", wantStatus: http.StatusOK, wantBody: "<?xml"},
		{name: "unknown id", path: "/hls/missing/master.m3u8", wantStatus: http.StatusNotFound},
		{name: "unknown artifact", path: "/hls/avc_aac.mp4/seg-1.ts", wantStatus: http.StatusNotFound},
		{name: "unknown protocol", path: "/nope/avc_aac.mp4/master.m3u8", wantStatus: http.StatusNotFound},
		{name: "short path", path: "/hls/avc_aac.mp4", wantStatus: http.StatusNotFound},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			rec := httptest.NewRecorder()
			e.Handler().ServeHTTP(rec, httptest.NewRequest(http.MethodGet, tc.path, nil))
			if rec.Code != tc.wantStatus {
				t.Fatalf("status = %d, want %d", rec.Code, tc.wantStatus)
			}
			if tc.wantBody != "" && !strings.HasPrefix(rec.Body.String(), tc.wantBody) {
				t.Errorf("body = %q, want prefix %q", rec.Body.String(), tc.wantBody)
			}
		})
	}
}

func TestInvalidateAndClose(t *testing.T) {
	e := New(nil)
	e.Invalidate("one")
	e.Invalidate("two")
	if got, want := e.Invalidated(), []string{"one", "two"}; !equalStrings(got, want) {
		t.Errorf("Invalidated = %v, want %v", got, want)
	}
	if err := e.Close(); err != nil {
		t.Errorf("Close: %v", err)
	}
}

func TestCapabilities(t *testing.T) {
	caps := New(nil).Capabilities()
	if caps.Version == 0 || len(caps.Entries) == 0 {
		t.Fatalf("Capabilities = %+v", caps)
	}
}

func baseInfo(id string) *vodapi.MediaInfo {
	return &vodapi.MediaInfo{
		ID:        id,
		Container: "mp4",
		Version:   "v1",
		Tracks: []vodapi.Track{
			{
				Index: 0, Number: 1, Type: vodapi.TrackVideo,
				Codec: "avc1.42c01e", CodecName: "h264", Default: true,
				Video: &vodapi.VideoInfo{Width: 640, Height: 360, FrameRate: 30},
			},
			{
				Index: 1, Number: 1, Type: vodapi.TrackAudio,
				Codec: "mp4a.40.2", CodecName: "aac", Default: true,
				Audio: &vodapi.AudioInfo{Channels: 2, SampleRate: 48000, Layout: "stereo"},
			},
		},
	}
}

func equalStrings(a, b []string) bool {
	if len(a) != len(b) {
		return false
	}
	for i := range a {
		if a[i] != b[i] {
			return false
		}
	}
	return true
}
