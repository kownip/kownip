package ffargs

import (
	"strings"
	"testing"

	"github.com/kownip/vod/internal/transcode/spec"
)

func tmJob(tm ToneMap, enc Profile, burn int) Job {
	return Job{FFmpeg: "ffmpeg", InputURL: "http://x/src", SegmentMS: 4000, VideoPos: 0, AudioPos: -1, BurnPos: burn,
		SrcWidth: 3840, SrcHeight: 2160, Spec: spec.Spec{VideoCodec: "h264", MaxHeight: 1080},
		OutputBase: "http://x/out/t", Encoder: enc, ToneMap: tm}
}

func vfOf(argv []string) string {
	for i, a := range argv {
		if a == "-vf" || a == "-filter_complex" {
			return argv[i+1]
		}
	}
	return ""
}

func TestToneMapChains(t *testing.T) {
	scale := "scale=w=-2:h=1080:flags=bicubic"
	for _, c := range []struct {
		name string
		tm   ToneMap
		enc  Profile
		want string
	}{
		{"zscale software", ToneMapZscale, Profile{},
			scale + ",zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=tonemap=mobius:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p,format=yuv420p"},
		{"libplacebo nvenc", ToneMapPlacebo, Profile{Backend: BackendNVENC},
			scale + ",libplacebo=tonemapping=bt.2390:colorspace=bt709:color_primaries=bt709:color_trc=bt709:format=yuv420p,format=yuv420p"},
		{"vaapi device chain replaces upload", ToneMapVAAPI, Profile{Backend: BackendVAAPI},
			scale + ",format=p010le,hwupload,tonemap_vaapi=format=nv12:p=bt709:t=bt709:m=bt709"},
		{"qsv device chain replaces upload", ToneMapQSV, Profile{Backend: BackendQSV},
			scale + ",format=p010le,hwupload=extra_hw_frames=64,vpp_qsv=tonemap=1:format=nv12"},
		{"opencl then the encoder's upload", ToneMapOpenCL, Profile{Backend: BackendVAAPI},
			scale + ",format=p010le,hwupload,tonemap_opencl=tonemap=bt2390:format=nv12:p=bt709:t=bt709:m=bt709,hwdownload,format=nv12,format=nv12,hwupload"},
		{"videotoolbox full", ToneMapVT, Profile{Backend: BackendVideoToolbox, Full: true},
			"scale_vt=w=-2:h=1080,tonemap_videotoolbox=format=nv12:p=bt709:t=bt709:m=bt709"},
	} {
		got := vfOf(Build(tmJob(c.tm, c.enc, -1)))
		if got != c.want {
			t.Errorf("%s:\n got %s\nwant %s", c.name, got, c.want)
		}
	}
}

func TestToneMapNoneIsUnchanged(t *testing.T) {
	a := strings.Join(Build(tmJob(ToneMapNone, Profile{}, -1)), " ")
	if strings.Contains(a, "tonemap") || strings.Contains(a, "zscale") {
		t.Errorf("none adds a chain: %s", a)
	}
}

func TestToneMapBurnIgnoresDeviceChain(t *testing.T) {
	got := strings.Join(Build(tmJob(ToneMapVAAPI, Profile{Backend: BackendVAAPI}, 3)), " ")
	if strings.Contains(got, "tonemap_vaapi") {
		t.Errorf("device chain with burn-in: %s", got)
	}
	if got := strings.Join(Build(tmJob(ToneMapZscale, Profile{}, 3)), " "); !strings.Contains(got, "zscale=t=linear") {
		t.Errorf("software chain dropped with burn-in: %s", got)
	}
}

func TestToneMapAvailableAndFits(t *testing.T) {
	info := Info{Filters: map[string]bool{"zscale": true, "tonemap": true, "tonemap_vaapi": true}}
	if !ToneMapZscale.Available(info) || !ToneMapVAAPI.Available(info) || ToneMapQSV.Available(info) || ToneMapNone.Available(info) {
		t.Error("Available")
	}
	if !ToneMapVAAPI.Fits(BackendVAAPI) || ToneMapVAAPI.Fits(BackendQSV) || !ToneMapZscale.Fits(BackendNVENC) {
		t.Error("Fits")
	}
	if !ToneMapVT.NeedsFull() || ToneMapZscale.NeedsFull() {
		t.Error("NeedsFull")
	}
}
