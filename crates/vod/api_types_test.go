package vod

// Tests for the public DTOs in api_types.go (api.md §3-§5). They pin the
// serialised contract: a renamed JSON tag or a lost omitempty must fail here,
// not in a media server's database.

import (
	"encoding/json"
	"reflect"
	"slices"
	"sort"
	"testing"
	"time"
)

// apiObject marshals v and decodes it as a generic object, so a test can assert
// the exact key set the JSON contract exposes.
func apiObject(t *testing.T, v any) map[string]any {
	t.Helper()
	b, err := json.Marshal(v)
	if err != nil {
		t.Fatalf("marshal %T: %v", v, err)
	}
	var m map[string]any
	if err := json.Unmarshal(b, &m); err != nil {
		t.Fatalf("unmarshal %T: %v", v, err)
	}
	return m
}

func apiKeys(t *testing.T, v any) []string {
	t.Helper()
	m := apiObject(t, v)
	keys := make([]string, 0, len(m))
	for k := range m {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	return keys
}

func apiWantKeys(t *testing.T, v any, want ...string) {
	t.Helper()
	sort.Strings(want)
	if got := apiKeys(t, v); !slices.Equal(got, want) {
		t.Errorf("%T JSON keys = %v, want %v", v, got, want)
	}
}

// apiFullMediaInfo is a MediaInfo with every field set, including optional ones.
func apiFullMediaInfo() MediaInfo {
	return MediaInfo{
		ID:         "9f3a",
		Container:  "matroska",
		Version:    "etag:abc123",
		SizeBytes:  1234567,
		DurationMS: 5000,
		BitrateBPS: 800000,
		Tracks: []Track{
			{
				Index: 0, Number: 1, Type: TrackVideo,
				Codec: "avc1.640028", CodecName: "h264",
				Language: "eng", Title: "Main", Default: true,
				DurationMS: 5000, BitrateBPS: 700000,
				Video: &VideoInfo{Width: 1920, Height: 1080, FrameRate: 23.976, HDR: "hdr10"},
			},
			{
				Index: 1, Number: 1, Type: TrackAudio,
				Codec: "mp4a.40.2", CodecName: "aac",
				Language: "eng", Default: true,
				DurationMS: 5000, BitrateBPS: 128000,
				Audio: &AudioInfo{Channels: 6, SampleRate: 48000, Layout: "5.1"},
			},
			{
				Index: 2, Number: 1, Type: TrackSubtitle,
				CodecName: "subrip", SubtitleFormat: "srt",
				Language: "eng", Forced: true,
			},
		},
		Extra: &Extra{},
	}
}

func TestAPIMediaInfoJSONRoundTrip(t *testing.T) {
	in := apiFullMediaInfo()
	b, err := json.Marshal(in)
	if err != nil {
		t.Fatalf("marshal: %v", err)
	}
	var out MediaInfo
	if err := json.Unmarshal(b, &out); err != nil {
		t.Fatalf("unmarshal: %v\n%s", err, b)
	}
	if !reflect.DeepEqual(out, in) {
		t.Errorf("round trip changed the value:\n got %+v\nwant %+v", out, in)
	}
	if out.Extra == nil {
		t.Error("extra pointer lost in round trip")
	}
	if out.Tracks[0].Video == nil || out.Tracks[1].Audio == nil {
		t.Error("video/audio pointers lost in round trip")
	}
}

func TestAPIVerdictJSONRoundTrip(t *testing.T) {
	in := Verdict{
		OK:   true,
		Mode: ModeRemux,
		Tracks: []TrackVerdict{
			{Index: 0, Served: true},
			{Index: 1, Served: true},
			{Index: 2, Served: false, Reason: ReasonSubtitleImageBased},
		},
	}
	b, err := json.Marshal(in)
	if err != nil {
		t.Fatalf("marshal: %v", err)
	}
	var out Verdict
	if err := json.Unmarshal(b, &out); err != nil {
		t.Fatalf("unmarshal: %v\n%s", err, b)
	}
	if !reflect.DeepEqual(out, in) {
		t.Errorf("round trip changed the value:\n got %+v\nwant %+v", out, in)
	}
}

// TestAPIJSONKeys pins the exact key names of every public DTO: decoding into a
// map catches a renamed or newly added tag that a struct round trip cannot.
func TestAPIJSONKeys(t *testing.T) {
	mi := apiFullMediaInfo()
	apiWantKeys(t, mi,
		"id", "container", "version", "size_bytes", "duration_ms", "bitrate_bps", "tracks", "extra")
	// A track carrying every field pins all fourteen tags; no real track has
	// both a subtitle format and a video stream.
	apiWantKeys(t, Track{
		Index: 0, Number: 1, Type: TrackVideo, Codec: "avc1.640028", CodecName: "h264",
		Language: "eng", Title: "Main", Default: true, Forced: true, SubtitleFormat: "srt",
		DurationMS: 5000, BitrateBPS: 700000, Video: &VideoInfo{}, Audio: &AudioInfo{},
	}, "index", "number", "type", "codec", "codec_name", "language", "title", "default",
		"forced", "subtitle_format", "duration_ms", "bitrate_bps", "video", "audio")
	apiWantKeys(t, *mi.Tracks[0].Video, "width", "height", "frame_rate", "hdr")
	apiWantKeys(t, *mi.Tracks[1].Audio, "channels", "sample_rate", "layout")
	apiWantKeys(t, Extra{})

	apiWantKeys(t, Target{
		Protocol: ProtocolHLS, Packager: PackagerMPEGTS,
		Video: 1, Audio: 2, Subtitle: 1, OnlySelected: true,
	}, "protocol", "packager", "video", "audio", "subtitle", "only_selected")

	apiWantKeys(t, Verdict{
		OK: true, Mode: ModeTranscode,
		Tracks: []TrackVerdict{{Index: 0, Served: true}, {Index: 1, Reason: ReasonSubtitleOnly}},
	}, "ok", "mode", "tracks")
	apiWantKeys(t, TrackVerdict{Index: 3, Served: false, Reason: ReasonNoAVTracks},
		"index", "served", "reason")
	apiWantKeys(t, TrackVerdict{Index: 3, Served: true}, "index", "served")

	apiWantKeys(t, Capabilities{
		Version: 1,
		Entries: []CapabilityEntry{{Target: Target{Protocol: ProtocolDASH, Packager: PackagerFMP4}, Codec: "h264", Mode: ModeRemux}},
	}, "version", "entries")
	apiWantKeys(t, CapabilityEntry{
		Target: Target{Protocol: ProtocolDASH, Packager: PackagerWebM}, Codec: "vp9", Mode: ModeRemux,
	}, "target", "codec", "mode")
}

// TestAPIJSONOmitEmpty keeps the optional fields out of the wire format when
// zero, so a media server can store the JSON without nulls and empty strings.
func TestAPIJSONOmitEmpty(t *testing.T) {
	// A zero Track keeps the required keys and drops every optional one.
	apiWantKeys(t, Track{},
		"index", "number", "type", "codec", "codec_name", "default", "duration_ms", "bitrate_bps")

	// MediaInfo.Extra is a pointer with omitempty: absent when nil.
	apiWantKeys(t, MediaInfo{},
		"id", "container", "version", "size_bytes", "duration_ms", "bitrate_bps", "tracks")

	// A zero Target carries only the two required fields.
	b, err := json.Marshal(Target{})
	if err != nil {
		t.Fatalf("marshal target: %v", err)
	}
	if got, want := string(b), `{"protocol":"","packager":""}`; got != want {
		t.Errorf("zero Target = %s, want %s", got, want)
	}

	// A selection with only a video number drops the other selection fields.
	apiWantKeys(t, Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Video: 2},
		"protocol", "packager", "video")

	// Video/Audio are nil for a track of the other type, which must not emit
	// an object of zeroes.
	track := Track{Type: TrackAudio, CodecName: "aac"}
	if _, ok := apiObject(t, track)["video"]; ok {
		t.Error("audio track emitted a video key")
	}
	if _, ok := apiObject(t, track)["audio"]; ok {
		t.Error("audio track with nil Audio emitted an audio key")
	}
}

func TestAPIHooks(t *testing.T) {
	t.Run("zero value is safe", func(t *testing.T) {
		var h Hooks
		h.request(RequestEvent{ID: "9f3a"})
		h.load(LoadEvent{ID: "9f3a"})
	})

	t.Run("hooks receive the event", func(t *testing.T) {
		var gotReq RequestEvent
		var gotLoad LoadEvent
		h := Hooks{
			OnRequest: func(e RequestEvent) { gotReq = e },
			OnLoad:    func(e LoadEvent) { gotLoad = e },
		}
		req := RequestEvent{
			ID: "9f3a", Kind: "segment", Segment: 2, Status: 206, Bytes: 188,
			Range: true, StartMS: 4000, EndMS: 8000, Duration: 3 * time.Millisecond,
			Err: ErrForbidden,
		}
		load := LoadEvent{
			ID: "9f3a", Version: "etag:abc", Source: "parse", IndexSaved: true,
			ReadAtCalls: 7, BytesRead: 4096, Duration: time.Millisecond,
		}
		h.request(req)
		h.load(load)
		if !reflect.DeepEqual(gotReq, req) {
			t.Errorf("OnRequest got %+v, want %+v", gotReq, req)
		}
		if !reflect.DeepEqual(gotLoad, load) {
			t.Errorf("OnLoad got %+v, want %+v", gotLoad, load)
		}
	})

	t.Run("panic is recovered", func(t *testing.T) {
		h := Hooks{
			OnRequest: func(RequestEvent) { panic("request hook") },
			OnLoad:    func(LoadEvent) { panic("load hook") },
		}
		h.request(RequestEvent{ID: "9f3a"})
		h.load(LoadEvent{ID: "9f3a"})
	})

	t.Run("a panicking hook does not poison later calls", func(t *testing.T) {
		calls := 0
		h := Hooks{OnRequest: func(RequestEvent) {
			calls++
			panic("boom")
		}}
		h.request(RequestEvent{})
		h.request(RequestEvent{})
		if calls != 2 {
			t.Errorf("hook calls = %d, want 2", calls)
		}
	})
}

func TestAPIConstants(t *testing.T) {
	types := []struct {
		got  string
		want string
	}{
		{string(TrackVideo), "video"},
		{string(TrackAudio), "audio"},
		{string(TrackSubtitle), "subtitle"},
		{string(ProtocolHLS), "hls"},
		{string(ProtocolDASH), "dash"},
		{string(PackagerMPEGTS), "mpegts"},
		{string(PackagerFMP4), "fmp4"},
		{string(PackagerWebM), "webm"},
		{string(ModeRemux), "remux"},
		{string(ModeTranscode), "transcode"},
		{string(ReasonCodecUnsupportedForTarget), "codec_unsupported_for_target"},
		{string(ReasonNoAVTracks), "no_av_tracks"},
		{string(ReasonSubtitleOnly), "subtitle_only"},
		{string(ReasonSubtitleImageBased), "subtitle_image_based"},
		{string(ReasonContainerUnsupported), "container_unsupported"},
	}
	for _, tc := range types {
		if tc.got != tc.want {
			t.Errorf("constant = %q, want %q", tc.got, tc.want)
		}
	}
}

func TestAPIErrors(t *testing.T) {
	errs := []struct {
		name string
		err  error
		want string
	}{
		{"ErrUnauthorized", ErrUnauthorized, "vod: unauthorized"},
		{"ErrForbidden", ErrForbidden, "vod: forbidden"},
		{"ErrUnsupportedFormat", ErrUnsupportedFormat, "vod: unsupported container format"},
		{"ErrUnsupportedCodec", ErrUnsupportedCodec, "vod: unsupported codec for target"},
	}
	for _, tc := range errs {
		if tc.err == nil {
			t.Errorf("%s is nil", tc.name)
			continue
		}
		if got := tc.err.Error(); got != tc.want {
			t.Errorf("%s = %q, want %q", tc.name, got, tc.want)
		}
	}
}

// TestAPITranscodeSpecJSON pins the transcode wire form: the zero optional
// fields are omitted, so a remux-equivalent spec has one spelling.
func TestAPITranscodeSpecJSON(t *testing.T) {
	full := TranscodeSpec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3_000_000, BurnSubtitle: 1}
	apiWantKeys(t, full, "video_codec", "max_height", "max_bitrate_bps", "burn_subtitle")
	apiWantKeys(t, TranscodeSpec{VideoCodec: "h264"}, "video_codec")

	for _, in := range []TranscodeSpec{
		full,
		{VideoCodec: "h264"},
		{VideoCodec: "h264", BurnSubtitle: 2},
	} {
		b, err := json.Marshal(in)
		if err != nil {
			t.Fatal(err)
		}
		var out TranscodeSpec
		if err := json.Unmarshal(b, &out); err != nil {
			t.Fatalf("unmarshal %s: %v", b, err)
		}
		if !reflect.DeepEqual(out, in) {
			t.Errorf("round trip changed the value:\n got %+v\nwant %+v", out, in)
		}
	}
}

// TestAPITargetTranscodeJSON: a Target with Transcode round-trips, and a remux
// Target has no transcode key at all, so the existing wire form is unchanged.
func TestAPITargetTranscodeJSON(t *testing.T) {
	remux := Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Video: 1, Audio: 2, OnlySelected: true}
	if _, ok := apiObject(t, remux)["transcode"]; ok {
		t.Errorf("remux Target has a transcode key: %v", apiObject(t, remux))
	}

	in := Target{
		Protocol: ProtocolHLS, Packager: PackagerMPEGTS, Video: 1, Subtitle: 3,
		OnlySelected: true,
		Transcode:    &TranscodeSpec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3_000_000},
	}
	apiWantKeys(t, in, "protocol", "packager", "video", "subtitle", "only_selected", "transcode")
	b, err := json.Marshal(in)
	if err != nil {
		t.Fatal(err)
	}
	var out Target
	if err := json.Unmarshal(b, &out); err != nil {
		t.Fatalf("unmarshal %s: %v", b, err)
	}
	if !reflect.DeepEqual(out, in) {
		t.Errorf("round trip changed the value:\n got %+v\nwant %+v", out, in)
	}
}

// TestAPITrackVerdictModeKeys: mode is set on served tracks and burn_in only
// when the track is burned in, so a remux verdict gains a mode key and nothing
// else.
func TestAPITrackVerdictModeKeys(t *testing.T) {
	apiWantKeys(t, TrackVerdict{Index: 0, Served: true}, "index", "served")
	apiWantKeys(t, TrackVerdict{Index: 0, Served: true, Mode: ModeRemux}, "index", "served", "mode")
	apiWantKeys(t, TrackVerdict{Index: 2, Served: true, Mode: ModeTranscode, BurnIn: true},
		"index", "served", "mode", "burn_in")
	apiWantKeys(t, TrackVerdict{Index: 2, Reason: ReasonTranscodeUnavailable}, "index", "served", "reason")
}

func TestDefaultTranscodeBitrateByHeight(t *testing.T) {
	for _, tc := range []struct {
		height int
		want   uint64
	}{
		{240, 1_500_000}, {480, 1_500_000},
		{481, 4_000_000}, {720, 4_000_000},
		{721, 8_000_000}, {1080, 8_000_000},
		{1081, 20_000_000}, {2160, 20_000_000},
	} {
		if got := DefaultTranscodeBitrate(tc.height); got != tc.want {
			t.Errorf("DefaultTranscodeBitrate(%d) = %d, want %d", tc.height, got, tc.want)
		}
	}
}

// TestAPITranscodeHookRecovers: OnTranscode is a no-op when unset, receives its
// event, and a panic in it is recovered (the same contract as OnRequest).
func TestAPITranscodeHookRecovers(t *testing.T) {
	var zero Hooks
	zero.transcode(TranscodeEvent{Kind: "start"})

	var got TranscodeEvent
	ev := TranscodeEvent{Kind: "end", ID: "9f3a", RunID: 7, Segments: 3, Reason: "idle",
		Spec: TranscodeSpec{VideoCodec: "h264", MaxHeight: 720}, Running: 1, Duration: time.Second}
	h := Hooks{OnTranscode: func(e TranscodeEvent) { got = e }}
	h.transcode(ev)
	if !reflect.DeepEqual(got, ev) {
		t.Errorf("OnTranscode got %+v, want %+v", got, ev)
	}

	panicking := Hooks{OnTranscode: func(TranscodeEvent) { panic("transcode hook") }}
	panicking.transcode(ev)
}

// TestValidateTranscodeOptions: zero values are the documented defaults and
// pass; a value that could never mean anything is an error.
func TestValidateTranscodeOptions(t *testing.T) {
	good := []TranscodeOptions{
		{},
		{Storage: StorageDisk, Preset: "veryfast"},
		{Storage: StorageMemory, Preset: "placebo", MaxConcurrent: 2, CacheBytes: 1 << 20, MaxAhead: 15, Threads: 4},
		{IdleTimeout: time.Minute, SegmentTimeout: 30 * time.Second},
	}
	for _, o := range good {
		if err := validateTranscode(o); err != nil {
			t.Errorf("validateTranscode(%+v) = %v, want nil", o, err)
		}
	}

	bad := []TranscodeOptions{
		{Storage: "ram"},
		{Preset: "superslow"},
		{Preset: "Medium"},
		{IdleTimeout: -time.Second},
		{SegmentTimeout: -1},
		{MaxConcurrent: -1},
		{CacheBytes: -1},
		{MaxAhead: -1},
		{Threads: -1},
	}
	for _, o := range bad {
		if err := validateTranscode(o); err == nil {
			t.Errorf("validateTranscode(%+v) = nil, want an error", o)
		}
	}
}

// TestNewRejectsTranscodeOptions: New reports a bad transcode option before it
// builds anything, and a zero Transcode is accepted as before.
func TestNewRejectsTranscodeOptions(t *testing.T) {
	dir := t.TempDir()
	if _, err := New(Options{Root: dir, Transcode: TranscodeOptions{Storage: "ram"}}); err == nil {
		t.Error("New with an unknown Storage: error = nil")
	}
	e, err := New(Options{Root: dir})
	if err != nil {
		t.Fatalf("New with the zero Transcode: %v", err)
	}
	e.Close()
}
