package vod

import (
	"bytes"
	"context"
	"encoding/json"
	"flag"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/source/sourcetest"
)

// Tests for the Probe mapper (stage 4). The expected values are the corpus
// facts pinned in docs/plans/audit-mediainfo-fields.md §4.1 and the known
// deviations in §4.2, so a future edit-list, language or frame-rate change
// cannot silently alter Probe.

var updateProbeGoldens = flag.Bool("update-probe", false,
	"rewrite testdata/probe from the current Probe output")

type wantVideo struct {
	width, height int
	frameRate     float64
	hdr           string
}

type wantAudio struct {
	channels, sampleRate int
	layout               string
}

type wantTrack struct {
	index          int
	number         int
	typ            TrackType
	codec          string // RFC 6381; "" means "do not pin"
	codecName      string
	language       string
	title          string
	isDefault      bool
	forced         bool
	subtitleFormat string
	durationMS     uint64
	bitrateBPS     uint64 // 0 means "do not pin"
	video          *wantVideo
	audio          *wantAudio
}

type wantProbe struct {
	container  string
	durationMS uint64
	bitrateBPS uint64
	tracks     []wantTrack
	err        bool // Probe must fail (documented missing-metadata deviation)
}

func probeCorpusDir(t *testing.T) string {
	t.Helper()
	dir, err := filepath.Abs(filepath.Join("tests", "corpus", "files"))
	if err != nil {
		t.Fatal(err)
	}
	return dir
}

func probeNewEngine(t *testing.T, src source.Source) *httpx.Engine {
	t.Helper()
	e, err := httpx.NewEngine(src, 4000)
	if err != nil {
		t.Fatalf("NewEngine: %v", err)
	}
	return e
}

// probeWantCorpus pins the values of audit §4.1 and the deviations of §4.2.
func probeWantCorpus() []struct {
	name string
	want wantProbe
} {
	avcVideo := func(width, height int, rate float64) *wantVideo {
		return &wantVideo{width: width, height: height, frameRate: rate}
	}
	aac := func(ch int, layout string) *wantAudio {
		return &wantAudio{channels: ch, sampleRate: 48000, layout: layout}
	}
	videoTrack := func(index, number int, codec string, w *wantVideo, dur, bitrate uint64) wantTrack {
		return wantTrack{
			index: index, number: number, typ: TrackVideo,
			codec: codec, codecName: "h264", language: "und",
			isDefault: index == 0, durationMS: dur, bitrateBPS: bitrate, video: w,
		}
	}
	audioTrack := func(index, number int, codec, codecName, lang string, a *wantAudio, isDefault bool, dur, bitrate uint64) wantTrack {
		return wantTrack{
			index: index, number: number, typ: TrackAudio,
			codec: codec, codecName: codecName, language: lang,
			isDefault: isDefault, durationMS: dur, bitrateBPS: bitrate, audio: a,
		}
	}

	const mkvRate = 1000.0 / 33.0 // audit §4.2 #3: DefaultDuration 33333333 ns
	avc := avcVideo(640, 360, 30)
	tiny := avcVideo(320, 180, 25)
	bunny := avcVideo(853, 480, 24)
	vp9 := avcVideo(640, 360, 30)

	return []struct {
		name string
		want wantProbe
	}{
		{"avc_aac.mp4", wantProbe{
			container: "mp4", durationMS: 12021, bitrateBPS: 2133700,
			tracks: []wantTrack{
				videoTrack(0, 1, "avc1.42c01e", avc, 12000, 2001238),
				audioTrack(1, 1, "mp4a.40.2", "aac", "und", aac(2, "stereo"), true, 12021, 128089),
			},
		}},
		{"avc_aac_2audio.mp4", wantProbe{
			container: "mp4", durationMS: 12021, bitrateBPS: 2230791,
			tracks: []wantTrack{
				videoTrack(0, 1, "avc1.42c01e", avc, 12000, 2001238),
				audioTrack(1, 1, "mp4a.40.2", "aac", "eng", aac(1, "mono"), true, 12021, 127531),
				audioTrack(2, 2, "mp4a.40.2", "aac", "deu", aac(1, "mono"), false, 12021, 96242),
			},
		}},
		{"avc_aac_allkey.mp4", wantProbe{
			container: "mp4", durationMS: 12021, bitrateBPS: 3231494,
			tracks: []wantTrack{
				videoTrack(0, 1, "avc1.42c01e", avc, 12000, 3100997),
				audioTrack(1, 1, "mp4a.40.2", "aac", "und", aac(2, "stereo"), true, 12021, 128089),
			},
		}},
		{"avc_aac_faststart.mp4", wantProbe{
			container: "mp4", durationMS: 12021, bitrateBPS: 2133700,
			tracks: []wantTrack{
				videoTrack(0, 1, "avc1.42c01e", avc, 12000, 2001238),
				audioTrack(1, 1, "mp4a.40.2", "aac", "und", aac(2, "stereo"), true, 12021, 128089),
			},
		}},
		{"avc_aac_negcts.mp4", wantProbe{
			container: "mp4", durationMS: 12021, bitrateBPS: 911528,
			tracks: []wantTrack{
				videoTrack(0, 1, "avc1.64001e", avc, 12000, 775156),
				audioTrack(1, 1, "mp4a.40.2", "aac", "und", aac(2, "stereo"), true, 12021, 128089),
			},
		}},
		{"avc_aac_vfr.mp4", wantProbe{
			// audit §4.2 #4: VFR => FrameRate 0, never the min-frame rate.
			container: "mp4", durationMS: 12021, bitrateBPS: 1965836,
			tracks: []wantTrack{
				videoTrack(0, 1, "avc1.42c01e", avcVideo(640, 360, 0), 12000, 1833520),
				audioTrack(1, 1, "mp4a.40.2", "aac", "und", aac(2, "stereo"), true, 12021, 128089),
			},
		}},
		{"avc_ac3.mp4", wantProbe{
			// §4.2 #2: AC-3 is the MP4 case whose duration is not edit-list
			// trimmed, so SizeBytes*8*1000/DurationMS matches ffprobe exactly.
			container: "mp4", durationMS: 12000, bitrateBPS: 2197263,
			tracks: []wantTrack{
				videoTrack(0, 1, "avc1.42c01e", avc, 12000, 2001238),
				// The mdhd duration is 12000 ms; ffprobe's 11.994 s stream
				// duration is derived from the sample timing, not the
				// container (within the ±100 ms oracle tolerance).
				audioTrack(1, 1, "ac-3", "ac3", "und", aac(1, "mono"), true, 12000, 192000),
			},
		}},
		{"hevc_aac.mp4", wantProbe{
			container: "mp4", durationMS: 12021, bitrateBPS: 690131,
			tracks: []wantTrack{
				{
					index: 0, number: 1, typ: TrackVideo,
					codec: "hvc1.1.6.L63.90", codecName: "hevc", language: "und",
					isDefault: true, durationMS: 12000, bitrateBPS: 551377, video: avc,
				},
				audioTrack(1, 1, "mp4a.40.2", "aac", "und", aac(2, "stereo"), true, 12021, 128089),
			},
		}},
		{"tiny_3s.mp4", wantProbe{
			container: "mp4", durationMS: 3021, bitrateBPS: 711962,
			tracks: []wantTrack{
				videoTrack(0, 1, "avc1.42c00c", tiny, 3000, 611216),
				audioTrack(1, 1, "mp4a.40.2", "aac", "und", aac(1, "mono"), true, 3021, 96744),
			},
		}},
		{"vp9_opus.mp4", wantProbe{
			// The Opus mdhd duration rescales to 12007 ms (audit §4.2 #1
			// rounded it to 12006; the bitrate follows the DTO's duration).
			container: "mp4", durationMS: 12007, bitrateBPS: 462200,
			tracks: []wantTrack{
				{
					// §4.2 #8: the reader's VP9 name is the short form, not
					// RFC 6381 vp09.00.21.08 (a documented deviation).
					index: 0, number: 1, typ: TrackVideo,
					codec: "vp9", codecName: "vp9", language: "und",
					isDefault: true, durationMS: 12000, bitrateBPS: 332705, video: vp9,
				},
				audioTrack(1, 1, "opus", "opus", "und", aac(1, "mono"), true, 12007, 122385),
			},
		}},
		{"bunny_qt.mov", wantProbe{
			// §4.2 #6: mdhd language code 0 => "" (ffprobe's "eng" is not in
			// the file). Track durations are the pre-edit-list mdhd values.
			container: "mp4", durationMS: 10069, bitrateBPS: 2365517,
			tracks: []wantTrack{
				{
					index: 0, number: 1, typ: TrackVideo,
					codec: "avc1.4d401e", codecName: "h264", language: "",
					isDefault: true, durationMS: 10042, bitrateBPS: 1917648, video: bunny,
				},
				audioTrack(1, 1, "mp4a.40.2", "aac", "", aac(6, "5.1"), true, 10069, 445854),
			},
		}},
		{"avc_aac.mkv", wantProbe{
			container: "matroska", durationMS: 12021, bitrateBPS: 2130951,
			tracks: []wantTrack{
				{
					// §4.2 #3/#5/#7: 30.303 fps, raw "und", every track carries
					// the file duration. FlagDefault is explicitly 0.
					index: 0, number: 1, typ: TrackVideo,
					codec: "avc1.42c01e", codecName: "h264", language: "und",
					isDefault: false, forced: false, durationMS: 12021, bitrateBPS: 1997742,
					video: avcVideo(640, 360, mkvRate),
				},
				audioTrack(1, 1, "mp4a.40.2", "aac", "und", aac(2, "stereo"), false, 12021, 128093),
			},
		}},
		{"avc_flac.mkv", wantProbe{
			container: "matroska", durationMS: 12000, bitrateBPS: 2109197,
			tracks: []wantTrack{
				{
					index: 0, number: 1, typ: TrackVideo,
					codec: "avc1.42c01e", codecName: "h264", language: "und",
					isDefault: false, forced: false, durationMS: 12000,
					video: avcVideo(640, 360, mkvRate),
				},
				audioTrack(1, 1, "fLaC", "flac", "und", aac(1, "mono"), false, 12000, 0),
			},
		}},
		{"vp9_opus.mkv", wantProbe{
			container: "matroska", durationMS: 12008, bitrateBPS: 444428,
			tracks: []wantTrack{
				{
					index: 0, number: 1, typ: TrackVideo,
					codec: "vp9", codecName: "vp9", language: "und",
					isDefault: false, forced: false, durationMS: 12008, bitrateBPS: 317005,
					video: avcVideo(640, 360, mkvRate),
				},
				audioTrack(1, 1, "opus", "opus", "und", aac(1, "mono"), false, 12008, 122370),
			},
		}},
		{"avc_aac_nocues.mkv", wantProbe{
			// Backlog G6: pipe-written Matroska (unknown Segment size, no
			// Duration, no Cues) now parses: the duration is derived from
			// the frames and the cluster scan replaces the Cues index. Same
			// streams as avc_aac.mkv (12021 ms container duration); the
			// derived end is 12031 ms, within the audit's 100 ms tolerance.
			container: "matroska", durationMS: 12031, bitrateBPS: 2129893,
			tracks: []wantTrack{
				{
					index: 0, number: 1, typ: TrackVideo,
					codec: "avc1.42c01e", codecName: "h264", language: "und",
					isDefault: false, forced: false, durationMS: 12031, bitrateBPS: 1996082,
					video: avcVideo(640, 360, mkvRate),
				},
				audioTrack(1, 1, "mp4a.40.2", "aac", "und", aac(2, "stereo"), false, 12031, 127986),
			},
		}},
		{"avc_aac_subs.mkv", wantProbe{
			// Task B1b-2: the embedded-subtitle corpus fixture. Same media as
			// avc_aac.mkv plus three text subtitle tracks: SRT eng (default),
			// SRT jpn (forced), ASS eng titled "SDH". ffprobe reports the
			// same codec_name/language/disposition values.
			container: "matroska", durationMS: 12021, bitrateBPS: 2131879,
			tracks: []wantTrack{
				{
					index: 0, number: 1, typ: TrackVideo,
					codec: "avc1.42c01e", codecName: "h264", language: "und",
					isDefault: false, forced: false, durationMS: 12021, bitrateBPS: 1997742,
					video: avcVideo(640, 360, mkvRate),
				},
				audioTrack(1, 1, "mp4a.40.2", "aac", "und", aac(2, "stereo"), false, 12021, 128166),
				{
					index: 2, number: 1, typ: TrackSubtitle,
					codecName: "subrip", language: "eng",
					isDefault: true, forced: false, subtitleFormat: "srt", durationMS: 12021,
				},
				{
					index: 3, number: 2, typ: TrackSubtitle,
					codecName: "subrip", language: "jpn",
					isDefault: false, forced: true, subtitleFormat: "srt", durationMS: 12021,
				},
				{
					index: 4, number: 3, typ: TrackSubtitle,
					codecName: "ass", language: "eng", title: "SDH",
					isDefault: false, forced: false, subtitleFormat: "ass", durationMS: 12021,
				},
			},
		}},
		{"avc_aac_movtext.mp4", wantProbe{
			// Task B1c: the ISO BMFF companion of avc_aac_subs.mkv. Two
			// mov_text tracks; ISO BMFF has no default/forced flag, so Default
			// is the first-track-of-type convention and Forced is false (the
			// kind box ffmpeg writes for a forced track is not a model field).
			container: "mp4", durationMS: 12021, bitrateBPS: 2134692,
			tracks: []wantTrack{
				videoTrack(0, 1, "avc1.42c01e", avc, 12000, 2001238),
				audioTrack(1, 1, "mp4a.40.2", "aac", "und", aac(2, "stereo"), true, 12021, 128162),
				{
					index: 2, number: 1, typ: TrackSubtitle,
					codecName: "mov_text", language: "eng",
					isDefault: true, forced: false, subtitleFormat: "mov_text", durationMS: 11500,
				},
				{
					index: 3, number: 2, typ: TrackSubtitle,
					codecName: "mov_text", language: "jpn",
					isDefault: false, forced: false, subtitleFormat: "mov_text", durationMS: 9000,
				},
			},
		}},
		{"subs_en.vtt", wantProbe{
			// §4.2 #9: codec is "" for subtitles, duration is the cue
			// estimate, language comes from the side-file track.
			container: "webvtt", durationMS: 11000, bitrateBPS: 169,
			tracks: []wantTrack{
				{
					index: 0, number: 1, typ: TrackSubtitle,
					codec: "", codecName: "webvtt", language: "eng",
					isDefault: false, forced: false, subtitleFormat: "webvtt",
					durationMS: 11000, bitrateBPS: 169,
				},
			},
		}},
	}
}

func checkWantTrack(t *testing.T, got Track, want wantTrack) {
	t.Helper()
	if got.Index != want.index {
		t.Errorf("index = %d, want %d", got.Index, want.index)
	}
	if got.Number != want.number {
		t.Errorf("number = %d, want %d", got.Number, want.number)
	}
	if got.Type != want.typ {
		t.Errorf("type = %q, want %q", got.Type, want.typ)
	}
	if want.codec != "" && got.Codec != want.codec {
		t.Errorf("codec = %q, want %q", got.Codec, want.codec)
	}
	if got.CodecName != want.codecName {
		t.Errorf("codec_name = %q, want %q", got.CodecName, want.codecName)
	}
	if got.Language != want.language {
		t.Errorf("language = %q, want %q", got.Language, want.language)
	}
	if got.Title != want.title {
		t.Errorf("title = %q, want %q", got.Title, want.title)
	}
	if got.Default != want.isDefault {
		t.Errorf("default = %v, want %v", got.Default, want.isDefault)
	}
	if got.Forced != want.forced {
		t.Errorf("forced = %v, want %v", got.Forced, want.forced)
	}
	if got.SubtitleFormat != want.subtitleFormat {
		t.Errorf("subtitle_format = %q, want %q", got.SubtitleFormat, want.subtitleFormat)
	}
	if got.DurationMS != want.durationMS {
		t.Errorf("duration_ms = %d, want %d", got.DurationMS, want.durationMS)
	}
	if want.bitrateBPS != 0 && got.BitrateBPS != want.bitrateBPS {
		t.Errorf("bitrate_bps = %d, want %d", got.BitrateBPS, want.bitrateBPS)
	}

	switch {
	case want.video == nil && got.Video != nil:
		t.Errorf("unexpected video info %+v", *got.Video)
	case want.video != nil && got.Video == nil:
		t.Errorf("missing video info (want %+v)", *want.video)
	case want.video != nil:
		if got.Video.Width != want.video.width || got.Video.Height != want.video.height {
			t.Errorf("dimensions = %dx%d, want %dx%d",
				got.Video.Width, got.Video.Height, want.video.width, want.video.height)
		}
		if diff := got.Video.FrameRate - want.video.frameRate; diff > 1e-6 || diff < -1e-6 {
			t.Errorf("frame_rate = %f, want %f", got.Video.FrameRate, want.video.frameRate)
		}
		if got.Video.HDR != want.video.hdr {
			t.Errorf("hdr = %q, want %q", got.Video.HDR, want.video.hdr)
		}
	}

	switch {
	case want.audio == nil && got.Audio != nil:
		t.Errorf("unexpected audio info %+v", *got.Audio)
	case want.audio != nil && got.Audio == nil:
		t.Errorf("missing audio info (want %+v)", *want.audio)
	case want.audio != nil:
		if got.Audio.Channels != want.audio.channels || got.Audio.SampleRate != want.audio.sampleRate {
			t.Errorf("audio = %dch/%dHz, want %dch/%dHz",
				got.Audio.Channels, got.Audio.SampleRate, want.audio.channels, want.audio.sampleRate)
		}
		if got.Audio.Layout != want.audio.layout {
			t.Errorf("layout = %q, want %q", got.Audio.Layout, want.audio.layout)
		}
	}
}

func checkProbeGolden(t *testing.T, name string, info *MediaInfo) {
	t.Helper()
	golden := *info
	// Version is the File's (size, mtime, inode) fingerprint. It would make
	// the golden depend on checkout metadata, so it is normalised; the value
	// itself is covered by TestProbeReturnsFileVersion.
	golden.Version = "normalised"
	b, err := json.MarshalIndent(&golden, "", "  ")
	if err != nil {
		t.Fatalf("marshal golden: %v", err)
	}
	b = append(b, '\n')
	path := filepath.Join("testdata", "probe", name+".json")
	if *updateProbeGoldens {
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, b, 0o644); err != nil {
			t.Fatal(err)
		}
		return
	}
	want, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("golden %s missing (run: go test -run TestProbeCorpus -update-probe): %v", path, err)
	}
	if !bytes.Equal(b, want) {
		t.Errorf("golden %s differs:\n--- got ---\n%s\n--- want ---\n%s", path, b, want)
	}
}

func TestProbeCorpus(t *testing.T) {
	dir := probeCorpusDir(t)
	for _, tc := range probeWantCorpus() {
		t.Run(tc.name, func(t *testing.T) {
			if _, err := os.Stat(filepath.Join(dir, tc.name)); err != nil {
				t.Skipf("corpus file missing: %v", err)
			}
			e := probeNewEngine(t, source.DirSource{Root: dir})
			asset, version, err := e.ProbeAsset(context.Background(), tc.name)
			if tc.want.err {
				if err == nil {
					t.Fatalf("Probe succeeded, want the documented failure")
				}
				if code := httpx.StatusCode(err); code != 404 {
					t.Errorf("Probe status = %d, want 404 (%v)", code, err)
				}
				return
			}
			if err != nil {
				t.Fatalf("ProbeAsset: %v", err)
			}
			if asset == nil {
				t.Fatal("ProbeAsset returned a nil asset")
			}
			info := mediaInfoFromAsset(asset, version)
			if info.ID != tc.name {
				t.Errorf("id = %q, want %q", info.ID, tc.name)
			}
			if info.Version != version || version == "" {
				t.Errorf("version = %q, file version %q", info.Version, version)
			}
			if info.Container != tc.want.container {
				t.Errorf("container = %q, want %q", info.Container, tc.want.container)
			}
			if info.DurationMS != tc.want.durationMS {
				t.Errorf("duration_ms = %d, want %d", info.DurationMS, tc.want.durationMS)
			}
			if info.BitrateBPS != tc.want.bitrateBPS {
				t.Errorf("bitrate_bps = %d, want %d", info.BitrateBPS, tc.want.bitrateBPS)
			}
			if len(info.Tracks) != len(tc.want.tracks) {
				t.Fatalf("tracks = %d, want %d", len(info.Tracks), len(tc.want.tracks))
			}
			for i, w := range tc.want.tracks {
				checkWantTrack(t, info.Tracks[i], w)
			}
			checkProbeGolden(t, tc.name, info)
		})
	}
}

// TestProbeReturnsFileVersion pins that the DTO's Version is the one the held
// File reported, not a cache or mtime approximation.
func TestProbeReturnsFileVersion(t *testing.T) {
	dir := probeCorpusDir(t)
	const name = "avc_aac.mp4"
	if _, err := os.Stat(filepath.Join(dir, name)); err != nil {
		t.Skipf("corpus file missing: %v", err)
	}
	f, err := (source.DirSource{Root: dir}).Open(context.Background(), name)
	if err != nil {
		t.Fatal(err)
	}
	want := f.Version()
	_ = f.Close()
	if want == "" {
		t.Fatal("DirSource returned an empty version")
	}
	e := probeNewEngine(t, source.DirSource{Root: dir})
	_, got, err := e.ProbeAsset(context.Background(), name)
	if err != nil {
		t.Fatal(err)
	}
	if got != want {
		t.Errorf("Probe version = %q, want %q", got, want)
	}
}

// TestProbeDoesNotTouchCache is test-plan #4: a library scan must neither
// populate nor evict the serving cache and must not advance LoadCount.
func TestProbeDoesNotTouchCache(t *testing.T) {
	dir := probeCorpusDir(t)
	const name = "avc_aac.mp4"
	if _, err := os.Stat(filepath.Join(dir, name)); err != nil {
		t.Skipf("corpus file missing: %v", err)
	}
	e := probeNewEngine(t, source.DirSource{Root: dir})
	ctx := context.Background()

	// Cold probe: no cache traffic at all.
	if _, _, err := e.ProbeAsset(ctx, name); err != nil {
		t.Fatal(err)
	}
	if h, m, ev := e.CacheStats(); h != 0 || m != 0 || ev != 0 {
		t.Errorf("cold probe touched the cache: hits=%d misses=%d evictions=%d", h, m, ev)
	}
	if n := e.LoadCount(); n != 0 {
		t.Errorf("cold probe advanced LoadCount to %d", n)
	}

	// Warm the cache through the serving path, then probe repeatedly.
	cached, err := e.LoadAsset(ctx, name)
	if err != nil {
		t.Fatal(err)
	}
	hits, misses, evictions := e.CacheStats()
	loads := e.LoadCount()
	for i := 0; i < 5; i++ {
		if _, _, err := e.ProbeAsset(ctx, name); err != nil {
			t.Fatal(err)
		}
	}
	if h, m, ev := e.CacheStats(); h != hits || m != misses || ev != evictions {
		t.Errorf("probe changed cache stats: got %d/%d/%d, want %d/%d/%d",
			h, m, ev, hits, misses, evictions)
	}
	if n := e.LoadCount(); n != loads {
		t.Errorf("probe changed LoadCount: got %d, want %d", n, loads)
	}
	again, err := e.LoadAsset(ctx, name)
	if err != nil {
		t.Fatal(err)
	}
	if again != cached {
		t.Error("probe evicted the cached asset")
	}
}

// TestProbeClosesTheSourceFile pins the ownership contract: ProbeAsset opens
// one File and closes it before returning, so a library scan cannot leak
// handles.
func TestProbeClosesTheSourceFile(t *testing.T) {
	dir := probeCorpusDir(t)
	const name = "avc_aac.mp4"
	if _, err := os.Stat(filepath.Join(dir, name)); err != nil {
		t.Skipf("corpus file missing: %v", err)
	}
	tracker := sourcetest.NewCloseTracker(source.DirSource{Root: dir})
	e := probeNewEngine(t, tracker)
	if _, _, err := e.ProbeAsset(context.Background(), name); err != nil {
		t.Fatal(err)
	}
	if tracker.Opens() != 1 || tracker.Closes() != 1 {
		t.Errorf("opens/closes = %d/%d, want 1/1", tracker.Opens(), tracker.Closes())
	}
}

// TestProbeMKVReadsAtMostFileSize is test-plan #11: a counting File must see
// no more bytes than the file holds, even for a cold full-range MKV parse.
// Embedded subtitle payloads (avc_aac_subs.mkv) are captured from the frame
// window the parse already reads (task B1c), so they add no bytes either.
func TestProbeMKVReadsAtMostFileSize(t *testing.T) {
	dir := probeCorpusDir(t)
	for _, name := range []string{"avc_aac.mkv", "avc_aac_nocues.mkv", "avc_aac_subs.mkv", "avc_flac.mkv", "vp9_opus.mkv"} {
		t.Run(name, func(t *testing.T) {
			path := filepath.Join(dir, name)
			st, err := os.Stat(path)
			if err != nil {
				t.Skipf("corpus file missing: %v", err)
			}
			counting := sourcetest.NewCountingSource(source.DirSource{Root: dir})
			e := probeNewEngine(t, counting)
			if _, _, err := e.ProbeAsset(context.Background(), name); err != nil {
				t.Fatalf("ProbeAsset: %v", err)
			}
			got := counting.BytesRead()
			t.Logf("Probe read %d bytes, file is %d", got, st.Size())
			if got > st.Size() {
				t.Errorf("Probe read %d bytes, file is %d", got, st.Size())
			}
			if counting.ReadAtCalls() == 0 {
				t.Error("Probe made no ReadAt calls")
			}
		})
	}
}

// TestProbeContainerNameWebM pins the EBML DocType retention: a Matroska
// container with DocType "webm" reports "webm", not "matroska".
func TestProbeContainerNameWebM(t *testing.T) {
	for _, tc := range []struct {
		format media.FormatID
		doc    string
		want   string
	}{
		{media.FormatIDMP4, "", "mp4"},
		{media.FormatIDMKV, "matroska", "matroska"},
		{media.FormatIDMKV, "webm", "webm"},
		{media.FormatIDWebVTT, "", "webvtt"},
	} {
		got := containerName(&httpx.Asset{Format: tc.format, DocType: tc.doc})
		if got != tc.want {
			t.Errorf("containerName(%v,%q) = %q, want %q", tc.format, tc.doc, got, tc.want)
		}
	}
}

// ffprobeStream is the subset of -show_streams the oracle compares.
type ffprobeStream struct {
	CodecType  string `json:"codec_type"`
	CodecName  string `json:"codec_name"`
	Width      int    `json:"width"`
	Height     int    `json:"height"`
	Channels   int    `json:"channels"`
	SampleRate string `json:"sample_rate"`
	Duration   string `json:"duration"`
}

type ffprobeOutput struct {
	Streams []ffprobeStream `json:"streams"`
	Format  struct {
		Duration string `json:"duration"`
	} `json:"format"`
}

// editListFiles are the MP4s whose mdhd durations precede the edit-list trim
// (audit §4.2 #1). Their durations are pinned separately, not against
// ffprobe.
var editListFiles = map[string]bool{
	"avc_aac.mp4":           true,
	"avc_aac_2audio.mp4":    true,
	"avc_aac_allkey.mp4":    true,
	"avc_aac_faststart.mp4": true,
	"avc_aac_negcts.mp4":    true,
	"avc_aac_vfr.mp4":       true,
	"hevc_aac.mp4":          true,
	"tiny_3s.mp4":           true,
	"vp9_opus.mp4":          true,
	"bunny_qt.mov":          true,
}

func ffprobeSeconds(s string) (float64, bool) {
	if s == "" || s == "N/A" {
		return 0, false
	}
	v, err := strconv.ParseFloat(s, 64)
	if err != nil {
		return 0, false
	}
	return v, true
}

func absMillis(a, b float64) float64 {
	d := a - b
	if d < 0 {
		return -d
	}
	return d
}

// TestProbeMatchesFFprobe compares codec_name, dimensions, channels, sample
// rate and duration against ffprobe (audit §4.2 methodology). ffprobe is an
// oracle only; without it the test skips.
func TestProbeMatchesFFprobe(t *testing.T) {
	ffprobe, err := exec.LookPath("ffprobe")
	if err != nil {
		t.Skip("ffprobe not on PATH")
	}
	dir := probeCorpusDir(t)
	for _, tc := range probeWantCorpus() {
		if tc.want.err {
			continue
		}
		t.Run(tc.name, func(t *testing.T) {
			path := filepath.Join(dir, tc.name)
			if _, err := os.Stat(path); err != nil {
				t.Skipf("corpus file missing: %v", err)
			}
			out, err := exec.Command(ffprobe, "-v", "error", "-show_streams", "-show_format", "-of", "json", path).Output()
			if err != nil {
				t.Fatalf("ffprobe: %v", err)
			}
			var probe ffprobeOutput
			if err := json.Unmarshal(out, &probe); err != nil {
				t.Fatalf("ffprobe JSON: %v", err)
			}
			var av []ffprobeStream
			for _, s := range probe.Streams {
				if s.CodecType == "video" || s.CodecType == "audio" || s.CodecType == "subtitle" {
					av = append(av, s)
				}
			}

			e := probeNewEngine(t, source.DirSource{Root: dir})
			asset, version, err := e.ProbeAsset(context.Background(), tc.name)
			if err != nil {
				t.Fatalf("ProbeAsset: %v", err)
			}
			info := mediaInfoFromAsset(asset, version)
			if len(av) != len(info.Tracks) {
				t.Fatalf("ffprobe streams = %d, Probe tracks = %d", len(av), len(info.Tracks))
			}

			for i, s := range av {
				got := info.Tracks[i]
				if got.CodecName != s.CodecName {
					t.Errorf("track %d codec_name = %q, ffprobe %q", i, got.CodecName, s.CodecName)
				}
				if got.Video != nil {
					if got.Video.Width != s.Width || got.Video.Height != s.Height {
						t.Errorf("track %d dimensions = %dx%d, ffprobe %dx%d",
							i, got.Video.Width, got.Video.Height, s.Width, s.Height)
					}
				}
				if got.Audio != nil {
					if got.Audio.Channels != s.Channels {
						t.Errorf("track %d channels = %d, ffprobe %d", i, got.Audio.Channels, s.Channels)
					}
					if rate, ok := ffprobeSeconds(s.SampleRate); ok && int(rate) != got.Audio.SampleRate {
						t.Errorf("track %d sample_rate = %d, ffprobe %d", i, got.Audio.SampleRate, int(rate))
					}
				}
				// Per-stream MP4 durations are edit-list trimmed; the MKV
				// per-stream duration is absent (only format.duration exists).
				if s.CodecType != "video" && s.CodecType != "audio" {
					continue
				}
				if editListFiles[tc.name] {
					continue
				}
				if d, ok := ffprobeSeconds(s.Duration); ok {
					if diff := absMillis(float64(got.DurationMS), d*1000); diff > 100 {
						t.Errorf("track %d duration = %d ms, ffprobe %.3f s", i, got.DurationMS, d)
					}
				}
			}

			// MKV carries one format duration; so does the asset summary.
			if got, ok := ffprobeSeconds(probe.Format.Duration); ok && tc.want.container == "matroska" {
				if diff := absMillis(float64(info.DurationMS), got*1000); diff > 100 {
					t.Errorf("asset duration = %d ms, ffprobe format %.3f s", info.DurationMS, got)
				}
			}
		})
	}
}

// Task B1a: Probe must list embedded Matroska subtitle tracks with their
// format, language, title, default and forced flags. The fixture is generated
// with ffmpeg; the corpus goldens (which have no embedded subtitle tracks) stay
// untouched.

const probeSRT = `1
00:00:00,500 --> 00:00:02,000
Hello

2
00:00:02,500 --> 00:00:04,000
Second cue
`

const probeASS = `[Script Info]
ScriptType: v4.00+
PlayResX: 640
PlayResY: 360

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Arial,16,&Hffffff,&Hffffff,&H0,&H0,0,0,0,0,100,100,0,0,1,1,0,2,10,10,10,0

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.50,0:00:02.00,Default,,0,0,0,,{\i1}Italic{\i0}
Dialogue: 0,0:00:02.50,0:00:04.00,Default,,0,0,0,,Second
`

const probeVTT = `WEBVTT

00:00:00.600 --> 00:00:02.100
WebVTT cue one

00:00:02.600 --> 00:00:04.000
WebVTT cue two
`

func probeSubtitleFixtureDir(t *testing.T) string {
	t.Helper()
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	dir := t.TempDir()
	write := func(name, content string) string {
		path := filepath.Join(dir, name)
		if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
		return path
	}
	en := write("en.srt", probeSRT)
	jp := write("jp.srt", strings.Replace(probeSRT, "Hello", "Konnichiwa", 1))
	ass := write("a.ass", probeASS)
	vtt := write("w.vtt", probeVTT)
	out := filepath.Join(dir, "subs.mkv")
	cmd := exec.Command(ffmpeg, "-v", "error", "-y",
		"-f", "lavfi", "-i", "testsrc=size=320x180:rate=25:duration=4",
		"-f", "lavfi", "-i", "sine=frequency=440:duration=4",
		"-i", en, "-i", jp, "-i", ass, "-i", vtt,
		"-map", "0:v", "-map", "1:a", "-map", "2:s", "-map", "3:s", "-map", "4:s", "-map", "5:s",
		"-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac",
		"-c:s:0", "srt", "-c:s:1", "srt", "-c:s:2", "ass", "-c:s:3", "webvtt",
		"-metadata:s:s:0", "language=eng",
		"-metadata:s:s:1", "language=jpn",
		"-disposition:s:1", "forced",
		"-metadata:s:s:2", "language=eng", "-metadata:s:s:2", "title=Styled",
		"-metadata:s:s:3", "language=eng", "-metadata:s:s:3", "title=Web",
		"-disposition:s:0", "default",
		out)
	if output, err := cmd.CombinedOutput(); err != nil {
		t.Skipf("ffmpeg cannot mux the subtitle fixture (%v): %s", err, output)
	}
	return dir
}

func TestProbeEmbeddedSubtitles(t *testing.T) {
	dir := probeSubtitleFixtureDir(t)
	e := probeNewEngine(t, source.DirSource{Root: dir})
	asset, version, err := e.ProbeAsset(context.Background(), "subs.mkv")
	if err != nil {
		t.Fatalf("ProbeAsset: %v", err)
	}
	info := mediaInfoFromAsset(asset, version)
	if got, want := len(info.Tracks), 6; got != want {
		t.Fatalf("tracks = %d, want %d", got, want)
	}

	type want struct {
		format      string
		codecName   string
		lang        string
		title       string
		forced, def bool
		number      int
	}
	wants := []want{
		{"srt", "subrip", "eng", "", false, true, 1},
		{"srt", "subrip", "jpn", "", true, false, 2},
		{"ass", "ass", "eng", "Styled", false, false, 3},
		{"webvtt", "webvtt", "eng", "Web", false, false, 4},
	}
	for i, w := range wants {
		got := info.Tracks[2+i]
		if got.Type != TrackSubtitle {
			t.Errorf("track %d type = %q, want subtitle", i, got.Type)
		}
		if got.SubtitleFormat != w.format {
			t.Errorf("track %d subtitle_format = %q, want %q", i, got.SubtitleFormat, w.format)
		}
		if got.CodecName != w.codecName {
			t.Errorf("track %d codec_name = %q, want %q", i, got.CodecName, w.codecName)
		}
		if got.Codec != "" {
			t.Errorf("track %d codec = %q, want empty for subtitles", i, got.Codec)
		}
		if got.Language != w.lang {
			t.Errorf("track %d language = %q, want %q", i, got.Language, w.lang)
		}
		if got.Title != w.title {
			t.Errorf("track %d title = %q, want %q", i, got.Title, w.title)
		}
		if got.Forced != w.forced || got.Default != w.def {
			t.Errorf("track %d forced/default = %v/%v, want %v/%v", i, got.Forced, got.Default, w.forced, w.def)
		}
		if got.Number != w.number {
			t.Errorf("track %d number = %d, want %d", i, got.Number, w.number)
		}
		if got.Video != nil || got.Audio != nil {
			t.Errorf("track %d carries A/V info: %+v/%+v", i, got.Video, got.Audio)
		}
	}
}

// TestProbeSubtitleFormatMapping pins every subtitle codec's DTO format,
// including the image-based ones (which ffmpeg cannot generate from text).
func TestProbeSubtitleFormatMapping(t *testing.T) {
	for _, tc := range []struct {
		codec media.CodecID
		want  string
	}{
		{media.CodecWebVTT, "webvtt"},
		{media.CodecSRT, "srt"},
		{media.CodecASS, "ass"},
		{media.CodecSSA, "ssa"},
		{media.CodecMovText, "mov_text"},
		{media.CodecTTML, "ttml"},
		{media.CodecCEA608, "cea608"},
		{media.CodecPGS, "pgs"},
		{media.CodecVobSub, "vobsub"},
		{media.CodecDVBSub, "dvb"},
		{media.CodecAAC, ""},
	} {
		if got := probeSubtitleFormat(tc.codec); got != tc.want {
			t.Errorf("probeSubtitleFormat(%d) = %q, want %q", tc.codec, got, tc.want)
		}
	}
}

// TestProbeRawSubtitle pins the B4b raw-route hint: an MKV PGS track names its
// .sup route from its 1-based per-type number; every other track, and a PGS
// track in a container the route refuses, carries no name.
func TestProbeRawSubtitle(t *testing.T) {
	pgs := func(number uint32) *media.Track {
		return &media.Track{Index: number, MediaInfo: media.MediaInfo{
			MediaType: media.MediaTypeSubtitle, CodecID: media.CodecPGS}}
	}
	for _, tc := range []struct {
		format media.FormatID
		track  *media.Track
		want   string
	}{
		{media.FormatIDMKV, pgs(0), "sub-t1.sup"},
		{media.FormatIDMKV, pgs(1), "sub-t2.sup"},
		{media.FormatIDMP4, pgs(0), ""},
		{media.FormatIDMKV, &media.Track{MediaInfo: media.MediaInfo{
			MediaType: media.MediaTypeSubtitle, CodecID: media.CodecSRT}}, ""},
		{media.FormatIDMKV, &media.Track{MediaInfo: media.MediaInfo{
			MediaType: media.MediaTypeVideo, CodecID: media.CodecAVC}}, ""},
	} {
		if got := probeTrack(0, tc.format, tc.track).RawSubtitle; got != tc.want {
			t.Errorf("%v PGS track %d: raw_subtitle = %q, want %q",
				tc.format, tc.track.Index, got, tc.want)
		}
	}
}

func TestProbeMP4WebVTTIsNotServable(t *testing.T) {
	tr := &media.Track{MediaInfo: media.MediaInfo{MediaType: media.MediaTypeSubtitle, CodecID: media.CodecWebVTT}}
	if got := probeTrack(0, media.FormatIDMP4, tr).SubtitleFormat; got != "wvtt" {
		t.Errorf("MP4 wvtt format = %q, want wvtt (unserved)", got)
	}
	if got := probeTrack(0, media.FormatIDMKV, tr).SubtitleFormat; got != "webvtt" {
		t.Errorf("MKV webvtt format = %q, want webvtt", got)
	}
}
