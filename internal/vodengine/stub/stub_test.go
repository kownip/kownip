package stub

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/kownip/moss/internal/vodengine"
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
		{name: "miss", id: "missing.mp4", wantErr: vodengine.ErrNotFound},
		{name: "empty id", id: "", wantErr: vodengine.ErrNotFound},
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
	e := New(map[string]*vodengine.MediaInfo{"x": baseInfo("x")})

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
	subInfo.Tracks = append(subInfo.Tracks, vodengine.Track{
		Index: 2, Number: 1, Type: vodengine.TrackSubtitle,
		CodecName: "pgs", SubtitleFormat: "pgs",
	})
	hevcInfo := baseInfo("hevc")
	hevcInfo.Tracks[0].CodecName = "hevc"
	subtitleOnly := &vodengine.MediaInfo{
		ID: "subs-only", Container: "webvtt",
		Tracks: []vodengine.Track{{
			Index: 0, Number: 1, Type: vodengine.TrackSubtitle,
			CodecName: "webvtt", SubtitleFormat: "webvtt",
		}},
	}
	onlyHEVC := &vodengine.MediaInfo{
		ID: "hevc-only", Container: "mp4",
		Tracks: []vodengine.Track{{
			Index: 0, Number: 1, Type: vodengine.TrackVideo,
			CodecName: "hevc", Default: true,
		}},
	}

	hlsTS := vodengine.Target{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerMPEGTS}
	hlsFMP4 := vodengine.Target{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerFMP4}

	tests := []struct {
		name       string
		info       *vodengine.MediaInfo
		target     vodengine.Target
		wantOK     bool
		wantServed []bool
		wantReason []vodengine.Reason
		wantErr    bool
	}{
		{
			name: "hls mpegts remux", info: baseInfo("x"), target: hlsTS,
			wantOK: true, wantServed: []bool{true, true}, wantReason: []vodengine.Reason{"", ""},
		},
		{
			name: "image subtitle refused", info: subInfo, target: hlsTS,
			wantOK:     true,
			wantServed: []bool{true, true, false},
			wantReason: []vodengine.Reason{"", "", vodengine.ReasonSubtitleImageBased},
		},
		{
			name: "hevc over mpegts refused", info: hevcInfo, target: hlsTS,
			wantOK:     true,
			wantServed: []bool{false, true},
			wantReason: []vodengine.Reason{vodengine.ReasonCodecUnsupportedForTarget, ""},
		},
		{
			name: "hevc over fmp4 served", info: hevcInfo, target: hlsFMP4,
			wantOK: true, wantServed: []bool{true, true}, wantReason: []vodengine.Reason{"", ""},
		},
		{
			name: "subtitle only", info: subtitleOnly, target: hlsTS,
			wantOK:     false,
			wantServed: []bool{false},
			wantReason: []vodengine.Reason{vodengine.ReasonSubtitleOnly},
		},
		{
			name: "no serveable A/V", info: onlyHEVC, target: hlsTS,
			wantOK:     false,
			wantServed: []bool{false},
			wantReason: []vodengine.Reason{vodengine.ReasonCodecUnsupportedForTarget},
		},
		{
			name: "missing selected track", info: baseInfo("x"),
			target:  vodengine.Target{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerMPEGTS, Audio: 9},
			wantErr: true,
		},
		{
			name: "unsupported packager", info: baseInfo("x"),
			target:  vodengine.Target{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerWebM},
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
		target  vodengine.Target
		want    string
		wantErr error
	}{
		{
			name: "hls mpegts", id: "abc",
			target: vodengine.Target{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerMPEGTS},
			want:   "hls/abc/master.m3u8",
		},
		{
			name: "hls fmp4", id: "abc",
			target: vodengine.Target{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerFMP4},
			want:   "hlsfmp4/abc/master.m3u8",
		},
		{
			name: "dash fmp4", id: "abc",
			target: vodengine.Target{Protocol: vodengine.ProtocolDASH, Packager: vodengine.PackagerFMP4},
			want:   "dash/abc/manifest.mpd",
		},
		{
			name: "dash webm", id: "abc",
			target: vodengine.Target{Protocol: vodengine.ProtocolDASH, Packager: vodengine.PackagerWebM},
			want:   "dash/abc/manifest.mpd",
		},
		{
			name: "escaped id", id: "a/b",
			target: vodengine.Target{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerMPEGTS},
			want:   "hls/a%2Fb/master.m3u8",
		},
		{
			name: "empty id", id: "",
			target:  vodengine.Target{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerMPEGTS},
			wantErr: vodengine.ErrNotFound,
		},
		{
			name: "unsupported target", id: "abc",
			target:  vodengine.Target{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerWebM},
			wantErr: vodengine.ErrUnsupportedFormat,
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
	e := New(map[string]*vodengine.MediaInfo{"avc_aac.mp4": baseInfo("avc_aac.mp4")})
	tests := []struct {
		name       string
		path       string
		wantStatus int
		wantBody   string
	}{
		{name: "hls master", path: "/hls/avc_aac.mp4/master.m3u8", wantStatus: http.StatusOK, wantBody: "#EXTM3U"},
		{name: "hlsfmp4 master", path: "/hlsfmp4/avc_aac.mp4/master.m3u8", wantStatus: http.StatusOK, wantBody: "#EXTM3U"},
		{name: "transcode master", path: "/hls/avc_aac.mp4/master-qh720r0.m3u8", wantStatus: http.StatusOK, wantBody: "#EXTM3U"},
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
	if caps.Transcode == nil || len(caps.Transcode.Targets) == 0 {
		t.Fatalf("Capabilities.Transcode = %+v, want targets", caps.Transcode)
	}
	transcodeRows := 0
	for _, entry := range caps.Entries {
		if entry.Mode == vodengine.ModeTranscode {
			transcodeRows++
		}
	}
	if transcodeRows == 0 {
		t.Error("Capabilities.Entries has no transcode rows")
	}
}

func TestTranscode(t *testing.T) {
	info := baseInfo("x")
	hlsTS := vodengine.Target{
		Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerMPEGTS,
		Video: 1, Audio: 1,
		Transcode: &vodengine.TranscodeSpec{VideoCodec: "h264", MaxHeight: 720},
	}
	hlsFMP4 := hlsTS
	hlsFMP4.Packager = vodengine.PackagerFMP4

	for _, target := range []vodengine.Target{hlsTS, hlsFMP4} {
		verdict, err := New(nil).CanServe(info, target)
		if err != nil {
			t.Fatalf("%s/%s: %v", target.Protocol, target.Packager, err)
		}
		if !verdict.OK || verdict.Mode != vodengine.ModeTranscode {
			t.Fatalf("verdict = %+v, want OK in transcode mode", verdict)
		}
		for _, tv := range verdict.Tracks {
			if !tv.Served || tv.Mode != vodengine.ModeTranscode {
				t.Errorf("track %d = %+v, want served transcode", tv.Index, tv)
			}
		}
		loc, err := New(nil).Location("abc", target)
		if err != nil {
			t.Fatal(err)
		}
		if want := "master-qh720r0.m3u8"; !strings.HasSuffix(loc, want) {
			t.Errorf("Location = %q, want suffix %q", loc, want)
		}
	}
}

func TestTranscodeRefusals(t *testing.T) {
	info := baseInfo("x")
	tests := []struct {
		name    string
		target  vodengine.Target
		wantErr bool
	}{
		{
			name: "no video track selected",
			target: vodengine.Target{
				Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerMPEGTS,
				Transcode: &vodengine.TranscodeSpec{VideoCodec: "h264"},
			},
			wantErr: true,
		},
		{
			name: "unsupported codec",
			target: vodengine.Target{
				Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerMPEGTS, Video: 1,
				Transcode: &vodengine.TranscodeSpec{VideoCodec: "hevc"},
			},
			wantErr: true,
		},
		{
			name: "dash has no transcode",
			target: vodengine.Target{
				Protocol: vodengine.ProtocolDASH, Packager: vodengine.PackagerFMP4, Video: 1,
				Transcode: &vodengine.TranscodeSpec{VideoCodec: "h264"},
			},
			wantErr: true,
		},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			_, err := New(nil).CanServe(info, tc.target)
			if (err != nil) != tc.wantErr {
				t.Fatalf("CanServe error = %v, wantErr %v", err, tc.wantErr)
			}
			if _, err := New(nil).Location("abc", tc.target); (err != nil) != tc.wantErr {
				t.Fatalf("Location error = %v, wantErr %v", err, tc.wantErr)
			}
		})
	}
}

func baseInfo(id string) *vodengine.MediaInfo {
	return &vodengine.MediaInfo{
		ID:        id,
		Container: "mp4",
		Version:   "v1",
		Tracks: []vodengine.Track{
			{
				Index: 0, Number: 1, Type: vodengine.TrackVideo,
				Codec: "avc1.42c01e", CodecName: "h264", Default: true,
				Video: &vodengine.VideoInfo{Width: 640, Height: 360, FrameRate: 30},
			},
			{
				Index: 1, Number: 1, Type: vodengine.TrackAudio,
				Codec: "mp4a.40.2", CodecName: "aac", Default: true,
				Audio: &vodengine.AudioInfo{Channels: 2, SampleRate: 48000, Layout: "stereo"},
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
