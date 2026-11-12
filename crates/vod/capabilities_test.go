package vod

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"encoding/xml"
	"errors"
	"flag"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/httpx/server"
	"github.com/kownip/vod/internal/source"
)

// Table tests for the capability matrix (stage 5, docs/api.md §4).
//
// The expected matrix below is transcribed by hand from the confirmed
// Packager mapping (api.md §4) and audit §5.2, not generated from the code, so
// a table edit has to be argued in two places. The golden pins the wire form.

var updateCapabilitiesGolden = flag.Bool("update-capabilities", false,
	"rewrite testdata/capabilities.json from the current CapabilityMatrix()")

// documentedMatrix is audit §5.2, sorted the way CapabilityMatrix() renders it.
var documentedMatrix = []struct {
	protocol Protocol
	packager Packager
	codecs   []string
}{
	{ProtocolDASH, PackagerFMP4, []string{"aac", "ac3", "ass", "dts", "eac3", "flac", "h264", "hevc", "mov_text", "mp3", "srt", "ssa", "webvtt"}},
	{ProtocolDASH, PackagerWebM, []string{"ass", "av1", "mov_text", "opus", "srt", "ssa", "vorbis", "vp8", "vp9", "webvtt"}},
	{ProtocolHLS, PackagerFMP4, []string{"aac", "ac3", "ass", "av1", "dts", "eac3", "flac", "h264", "hevc", "mov_text", "mp3", "srt", "ssa", "webvtt"}},
	{ProtocolHLS, PackagerMPEGTS, []string{"aac", "ac3", "ass", "dts", "eac3", "h264", "mov_text", "mp3", "srt", "ssa", "webvtt"}},
}

func TestCapabilitiesMatchesDocumentedMatrix(t *testing.T) {
	var want []CapabilityEntry
	for _, row := range documentedMatrix {
		for _, codec := range row.codecs {
			want = append(want, CapabilityEntry{
				Target: Target{Protocol: row.protocol, Packager: row.packager},
				Codec:  codec,
				Mode:   ModeRemux,
			})
		}
	}
	got := CapabilityMatrix()
	if got.Version != CapabilitiesVersion {
		t.Errorf("version = %d, want %d", got.Version, CapabilitiesVersion)
	}
	if len(got.Entries) != len(want) {
		t.Fatalf("entries = %d, want %d", len(got.Entries), len(want))
	}
	for i := range want {
		if got.Entries[i] != want[i] {
			t.Errorf("entry %d = %+v, want %+v", i, got.Entries[i], want[i])
		}
	}
}

func TestCapabilitiesSorted(t *testing.T) {
	got := CapabilityMatrix().Entries
	for i := 1; i < len(got); i++ {
		a, b := got[i-1], got[i]
		if a.Target.Protocol > b.Target.Protocol ||
			(a.Target.Protocol == b.Target.Protocol && a.Target.Packager > b.Target.Packager) ||
			(a.Target.Protocol == b.Target.Protocol && a.Target.Packager == b.Target.Packager && a.Codec >= b.Codec) {
			t.Fatalf("entries not sorted at %d: %+v then %+v", i, a, b)
		}
	}
}

func TestCapabilitiesGolden(t *testing.T) {
	b, err := json.MarshalIndent(CapabilityMatrix(), "", "  ")
	if err != nil {
		t.Fatalf("marshal: %v", err)
	}
	b = append(b, '\n')
	path := filepath.Join("testdata", "capabilities.json")
	if *updateCapabilitiesGolden {
		if err := os.WriteFile(path, b, 0o644); err != nil {
			t.Fatal(err)
		}
		return
	}
	want, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("golden %s missing (run: go test . -run TestCapabilitiesGolden -update-capabilities): %v", path, err)
	}
	if !bytes.Equal(b, want) {
		t.Errorf("golden %s differs:\n--- got ---\n%s\n--- want ---\n%s", path, b, want)
	}
}

func TestCanServeRejectsUnsupportedTargets(t *testing.T) {
	info := &MediaInfo{Tracks: []Track{{Index: 0, Number: 1, Type: TrackVideo, CodecName: "h264"}}}
	for _, target := range []Target{
		{Protocol: ProtocolHLS, Packager: PackagerWebM},
		{Protocol: ProtocolDASH, Packager: PackagerMPEGTS},
		{Protocol: "rtmp", Packager: PackagerFMP4},
		{},
	} {
		_, err := CanServe(info, target)
		if !errors.Is(err, ErrUnsupportedFormat) {
			t.Errorf("CanServe(%+v) error = %v, want ErrUnsupportedFormat", target, err)
		}
	}
}

func TestCanServeRejectsMissingTrackNumbers(t *testing.T) {
	info := &MediaInfo{Tracks: []Track{
		{Index: 0, Number: 1, Type: TrackVideo, CodecName: "h264"},
		{Index: 1, Number: 1, Type: TrackAudio, CodecName: "aac"},
	}}
	target := Target{Protocol: ProtocolHLS, Packager: PackagerFMP4}
	for _, bad := range []Target{
		{Protocol: target.Protocol, Packager: target.Packager, Video: 2},
		{Protocol: target.Protocol, Packager: target.Packager, Audio: 2},
		{Protocol: target.Protocol, Packager: target.Packager, Subtitle: 1},
		{Protocol: target.Protocol, Packager: target.Packager, Video: -1},
	} {
		if _, err := CanServe(info, bad); err == nil || errors.Is(err, ErrUnsupportedFormat) {
			t.Errorf("CanServe(%+v) error = %v, want a plain track-number error", bad, err)
		}
	}
}

func TestCanServePerTrackAndSelection(t *testing.T) {
	info := &MediaInfo{Tracks: []Track{
		{Index: 0, Number: 1, Type: TrackVideo, CodecName: "h264"},
		{Index: 1, Number: 1, Type: TrackAudio, CodecName: "aac"},
		{Index: 2, Number: 1, Type: TrackSubtitle, CodecName: "webvtt", SubtitleFormat: "webvtt"},
		{Index: 3, Number: 2, Type: TrackSubtitle, CodecName: "hdmv_pgs_subtitle", SubtitleFormat: "pgs"},
	}}
	target := Target{Protocol: ProtocolHLS, Packager: PackagerFMP4}

	// OnlySelected=false keeps every track listed, so the image-based
	// subtitle is in scope and makes the target not fully servable. The
	// per-track verdicts still say the A/V tracks are fine.
	v, err := CanServe(info, target)
	if err != nil {
		t.Fatal(err)
	}
	if v.OK {
		t.Errorf("OK = true, want false (an in-scope image-based subtitle is refused): %+v", v)
	}
	if !v.Tracks[0].Served || !v.Tracks[1].Served || !v.Tracks[2].Served {
		t.Errorf("served = %+v, want video/audio/webvtt served", v.Tracks)
	}
	if v.Tracks[3].Served || v.Tracks[3].Reason != ReasonSubtitleImageBased {
		t.Errorf("pgs verdict = %+v, want refused as %q", v.Tracks[3], ReasonSubtitleImageBased)
	}

	// Selecting only the servable tracks hides the image-based one.
	v, err = CanServe(info, Target{
		Protocol: ProtocolHLS, Packager: PackagerFMP4,
		Video: 1, Audio: 1, Subtitle: 1, OnlySelected: true,
	})
	if err != nil {
		t.Fatal(err)
	}
	if !v.OK {
		t.Errorf("OnlySelected OK = false, want true: %+v", v)
	}

	// Selecting the image-based subtitle makes the target unservable.
	v, err = CanServe(info, Target{
		Protocol: ProtocolHLS, Packager: PackagerFMP4,
		Video: 1, Audio: 1, Subtitle: 2, OnlySelected: true,
	})
	if err != nil {
		t.Fatal(err)
	}
	if v.OK {
		t.Errorf("OK = true for a target selecting an image-based subtitle: %+v", v)
	}
	if v.Tracks[3].Reason != ReasonSubtitleImageBased {
		t.Errorf("pgs reason = %q, want %q", v.Tracks[3].Reason, ReasonSubtitleImageBased)
	}
}

// TestCanServeEmbeddedTextSubtitles pins the phase-B1b contract: every text
// subtitle format (webvtt, srt, ass, ssa) is served — converted to WebVTT — on
// every valid target, while an image-based track stays
// subtitle_image_based. (Phase B1a pinned the opposite until the renditions
// existed.)
func TestCanServeEmbeddedTextSubtitles(t *testing.T) {
	info := &MediaInfo{Tracks: []Track{
		{Index: 0, Number: 1, Type: TrackVideo, CodecName: "h264"},
		{Index: 1, Number: 1, Type: TrackAudio, CodecName: "aac"},
		{Index: 2, Number: 1, Type: TrackSubtitle, CodecName: "subrip", SubtitleFormat: "srt"},
		{Index: 3, Number: 2, Type: TrackSubtitle, CodecName: "ass", SubtitleFormat: "ass"},
		{Index: 4, Number: 3, Type: TrackSubtitle, CodecName: "hdmv_pgs_subtitle", SubtitleFormat: "pgs"},
	}}
	for _, target := range []Target{
		{Protocol: ProtocolHLS, Packager: PackagerFMP4},
		{Protocol: ProtocolHLS, Packager: PackagerMPEGTS},
		{Protocol: ProtocolDASH, Packager: PackagerFMP4},
		{Protocol: ProtocolDASH, Packager: PackagerWebM},
	} {
		v, err := CanServe(info, target)
		if err != nil {
			t.Fatalf("CanServe(%+v): %v", target, err)
		}
		for _, i := range []int{2, 3} {
			if !v.Tracks[i].Served {
				t.Errorf("%+v track %d = %+v, want served (text subtitles are output as WebVTT)",
					target, i, v.Tracks[i])
			}
		}
		if v.Tracks[4].Served || v.Tracks[4].Reason != ReasonSubtitleImageBased {
			t.Errorf("%+v pgs = %+v, want refused as %q", target, v.Tracks[4], ReasonSubtitleImageBased)
		}
	}
}

func TestCanServeSubtitleOnlyAsset(t *testing.T) {
	info := &MediaInfo{Tracks: []Track{
		{Index: 0, Number: 1, Type: TrackSubtitle, CodecName: "webvtt", SubtitleFormat: "webvtt"},
	}}
	for _, target := range []Target{
		{Protocol: ProtocolHLS, Packager: PackagerFMP4},
		{Protocol: ProtocolDASH, Packager: PackagerFMP4},
	} {
		v, err := CanServe(info, target)
		if err != nil {
			t.Fatalf("CanServe(%+v): %v", target, err)
		}
		if v.OK {
			t.Errorf("CanServe(%+v).OK = true for a subtitle-only asset", target)
		}
		if v.Mode != ModeRemux {
			t.Errorf("mode = %q, want %q", v.Mode, ModeRemux)
		}
		if target.Protocol == ProtocolHLS {
			if v.Tracks[0].Served || v.Tracks[0].Reason != ReasonSubtitleOnly {
				t.Errorf("HLS subtitle verdict = %+v, want refused as %q", v.Tracks[0], ReasonSubtitleOnly)
			}
		} else if !v.Tracks[0].Served {
			t.Errorf("DASH subtitle verdict = %+v, want served (the MPD lists it)", v.Tracks[0])
		}
	}
}

// TestCanServeTextSubtitleFormats pins the B1b/B1c mapping for every text
// input format on every target, and that a text format this build cannot
// convert (TTML, CEA-608) is refused for the target rather than promised.
// mov_text joined the served set in task B1c.
func TestCanServeTextSubtitleFormats(t *testing.T) {
	base := func(format, codecName string) *MediaInfo {
		return &MediaInfo{Tracks: []Track{
			{Index: 0, Number: 1, Type: TrackVideo, CodecName: "h264"},
			{Index: 1, Number: 1, Type: TrackAudio, CodecName: "aac"},
			{Index: 2, Number: 1, Type: TrackSubtitle, CodecName: codecName, SubtitleFormat: format},
		}}
	}
	targets := []Target{
		{Protocol: ProtocolHLS, Packager: PackagerFMP4},
		{Protocol: ProtocolHLS, Packager: PackagerMPEGTS},
		{Protocol: ProtocolDASH, Packager: PackagerFMP4},
		{Protocol: ProtocolDASH, Packager: PackagerWebM},
	}
	for _, tc := range []struct{ format, codecName string }{
		{"webvtt", "webvtt"},
		{"srt", "subrip"},
		{"ass", "ass"},
		{"ssa", "ass"},
		{"mov_text", "mov_text"},
	} {
		for _, target := range targets {
			v, err := CanServe(base(tc.format, tc.codecName), target)
			if err != nil {
				t.Fatalf("%s %+v: %v", tc.format, target, err)
			}
			if !v.Tracks[2].Served || v.Tracks[2].Reason != "" {
				t.Errorf("%s %+v: track verdict = %+v, want served", tc.format, target, v.Tracks[2])
			}
			// The fixture's AVC/AAC tracks are not WebM codecs, so
			// dash+webm correctly reports OK=false; only the subtitle
			// verdict is format-independent.
			if target.Packager != PackagerWebM && !v.OK {
				t.Errorf("%s %+v: OK = false, want true: %+v", tc.format, target, v.Tracks)
			}
		}
	}

	// The MP4 text entries this build recognises but cannot convert are
	// refused for every target (Probe still lists them). wvtt reports the
	// "webvtt" format, which is a servable output, so it is not covered here;
	// the handler does not emit it yet (backlog B1d candidate).
	for _, format := range []string{"ttml", "cea608"} {
		info := base(format, format)
		for _, target := range targets {
			v, err := CanServe(info, target)
			if err != nil {
				t.Fatalf("%s %+v: %v", format, target, err)
			}
			if v.Tracks[2].Served || v.Tracks[2].Reason != ReasonCodecUnsupportedForTarget {
				t.Errorf("%s %+v = %+v, want refused as %q",
					format, target, v.Tracks[2], ReasonCodecUnsupportedForTarget)
			}
		}
	}
}

// Conformance test for CanServe (stage 5, the important one).
//
// For every corpus file and every valid (protocol, packager) target it asks the
// public verdict and the real HTTP handler the same question, then asserts:
//
//	Verdict.OK <=> the manifest is 200 AND every URI it lists answers 200
//	               with a non-empty body
//
// The handler URLs are the Packager mapping from docs/api.md §4:
//
//	hls+fmp4   /hlsfmp4/<id>/master.m3u8
//	hls+mpegts /hls/<id>/master.m3u8
//	dash+*     /dash/<id>/manifest.mpd
//
// Where CanServe and the handler disagree today, the cell is named in
// conformanceGaps with the backlog id that explains it. The test asserts the
// disagreement STILL EXISTS, so fixing the handler forces removing the entry
// instead of leaving a dead allowance behind.

// conformanceTargets are the four supported protocol/packager pairs.
var conformanceTargets = []Target{
	{Protocol: ProtocolHLS, Packager: PackagerFMP4},
	{Protocol: ProtocolHLS, Packager: PackagerMPEGTS},
	{Protocol: ProtocolDASH, Packager: PackagerFMP4},
	{Protocol: ProtocolDASH, Packager: PackagerWebM},
}

// conformanceUnsupported are the two combinations with no muxer.
var conformanceUnsupported = []Target{
	{Protocol: ProtocolHLS, Packager: PackagerWebM},
	{Protocol: ProtocolDASH, Packager: PackagerMPEGTS},
}

// conformanceGaps is the cell -> backlog id map. A cell is
// "<file>|<protocol>|<packager>".
//
// Ids are docs/backlog.md §G. G11 is a new finding from this test (the lead
// adds it): /dash/ is packager-blind, so a DASH target whose packager does not
// fit the file's codecs still gets a 200 manifest in the other container
// (fMP4 for AVC/AAC, WebM for VP9/Opus). The verdict is right and the URL
// cannot express the refusal today.
//
// The G8 cells (subtitle-only DASH) are a deliberate divergence, not an open
// bug: CanServe refuses the target with ReasonSubtitleOnly ("the stream target
// has nothing to play"), while the handler serves a valid subtitle-only MPD.
// Backlog G8 records the decision.
var conformanceGaps = map[string]string{
	// Task A1 closed G1 (FLAC was silently dropped from the .ts segments) and
	// G2 (FLAC was dropped from DASH): the handler now delivers both. What
	// remains is the AUTO-container class G4: /hls/ picks fMP4 because
	// MPEG-TS cannot carry FLAC, so the URL named "mpegts" still serves a
	// playable fMP4 stream while CanServe (correctly, per the mapping)
	// refuses FLAC for the mpegts packager.
	"avc_flac.mkv|hls|mpegts": "G4",
	"hevc_aac.mp4|hls|mpegts": "G4", // /hls/ AUTO silently emits fMP4 for HEVC
	"subs_en.vtt|dash|fmp4":   "G8", // deliberate divergence: CanServe says subtitle_only, the handler serves a valid subtitle-only MPD
	"subs_en.vtt|dash|webm":   "G8", // same deliberate divergence as the fmp4 cell above

	"vp9_opus.mkv|dash|fmp4": "G11",
	"vp9_opus.mp4|dash|fmp4": "G11",

	"avc_aac.mkv|dash|webm":           "G11",
	"avc_aac.mp4|dash|webm":           "G11",
	"avc_aac_2audio.mp4|dash|webm":    "G11",
	"avc_aac_movtext.mp4|dash|webm":   "G11",
	"avc_aac_allkey.mp4|dash|webm":    "G11",
	"avc_aac_faststart.mp4|dash|webm": "G11",
	"avc_aac_negcts.mp4|dash|webm":    "G11",
	"avc_aac_nocues.mkv|dash|webm":    "G11",
	"avc_aac_subs.mkv|dash|webm":      "G11",
	"avc_aac_vfr.mp4|dash|webm":       "G11",
	"avc_ac3.mp4|dash|webm":           "G11",
	"avc_flac.mkv|dash|webm":          "G11",
	"bunny_qt.mov|dash|webm":          "G11",
	"hevc_aac.mp4|dash|webm":          "G11",
	"tiny_3s.mp4|dash|webm":           "G11",
}

// conformanceFiles is the corpus list (audit B used the same 16 files, plus
// avc_aac_subs.mkv from task B1b-2). A missing file skips its subtest.
var conformanceFiles = []string{
	"avc_aac.mkv",
	"avc_aac.mp4",
	"avc_aac_2audio.mp4",
	"avc_aac_allkey.mp4",
	"avc_aac_faststart.mp4",
	"avc_aac_movtext.mp4",
	"avc_aac_negcts.mp4",
	"avc_aac_nocues.mkv",
	"avc_aac_subs.mkv",
	"avc_aac_vfr.mp4",
	"avc_ac3.mp4",
	"avc_flac.mkv",
	"bunny_qt.mov",
	"hevc_aac.mp4",
	"subs_en.vtt",
	"tiny_3s.mp4",
	"vp9_opus.mkv",
	"vp9_opus.mp4",
}

const conformanceHost = "http://vod.test"

func conformanceURL(target Target, id, artifact string) string {
	return conformanceHost + "/" + conformanceProtoDir(target) + "/" + id + "/" + artifact
}

func conformanceProtoDir(target Target) string {
	switch target.Protocol {
	case ProtocolHLS:
		if target.Packager == PackagerFMP4 {
			return "hlsfmp4"
		}
		return "hls"
	case ProtocolDASH:
		return "dash"
	}
	return ""
}

func conformanceFetch(h http.Handler, rawURL string) (int, []byte) {
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, rawURL, nil))
	return rec.Code, rec.Body.Bytes()
}

// manifestURIs returns every URI the manifest entry point lists plus the first
// segment and init reachable from the playlists it advertises (HLS) or the
// first init/fragment of each representation (DASH).
func manifestURIs(t *testing.T, h http.Handler, target Target, manifestURL string, body []byte) ([]string, []string) {
	t.Helper()
	if target.Protocol == ProtocolHLS {
		return hlsURIs(t, h, manifestURL, body)
	}
	return dashURIs(t, manifestURL, body)
}

// hlsURIs parses a master or media playlist. From a master it follows every
// URI (variants, EXT-X-MEDIA, iframe variants), and from each media playlist
// it adds the first segment and EXT-X-MAP init.
func hlsURIs(t *testing.T, h http.Handler, manifestURL string, body []byte) (listed, probes []string) {
	t.Helper()
	seen := map[string]bool{}
	add := func(dst *[]string, uri string) {
		uri = strings.TrimSpace(uri)
		if uri == "" || seen[uri] {
			return
		}
		seen[uri] = true
		*dst = append(*dst, uri)
	}
	direct, playlist := parseHLS(body)
	for _, u := range direct {
		add(&listed, resolveURI(manifestURL, u))
	}
	for _, u := range playlist {
		add(&listed, resolveURI(manifestURL, u))
	}
	for _, u := range listed {
		status, b := conformanceFetch(h, u)
		if status != 200 || len(b) == 0 {
			continue
		}
		if !bytes.HasPrefix(b, []byte("#EXTM3U")) {
			continue
		}
		uris, init := parseMediaPlaylist(b)
		if len(uris) > 0 {
			add(&probes, resolveURI(u, uris[0]))
		}
		if init != "" {
			add(&probes, resolveURI(u, init))
		}
	}
	return listed, probes
}

// resolveURI turns a playlist-relative URI into an absolute one. The master
// emits absolute URLs, but a media playlist may address its segments
// relatively (measured on /hls/ index-v1-a1.m3u8).
func resolveURI(base, ref string) string {
	b, err := url.Parse(base)
	if err != nil {
		return ref
	}
	r, err := url.Parse(ref)
	if err != nil {
		return ref
	}
	return b.ResolveReference(r).String()
}

// parseHLS splits a playlist into plain URI lines and URI="..." attributes.
func parseHLS(body []byte) (lines, attrs []string) {
	sc := bufio.NewScanner(bytes.NewReader(body))
	for sc.Scan() {
		line := strings.TrimSpace(sc.Text())
		if line == "" {
			continue
		}
		if strings.HasPrefix(line, "#") {
			if i := strings.Index(line, `URI="`); i >= 0 {
				rest := line[i+len(`URI="`):]
				if j := strings.IndexByte(rest, '"'); j >= 0 {
					attrs = append(attrs, rest[:j])
				}
			}
			continue
		}
		lines = append(lines, line)
	}
	return lines, attrs
}

// parseMediaPlaylist returns the segment URI lines and the EXT-X-MAP init URI.
func parseMediaPlaylist(body []byte) (segments []string, init string) {
	sc := bufio.NewScanner(bytes.NewReader(body))
	for sc.Scan() {
		line := strings.TrimSpace(sc.Text())
		if line == "" {
			continue
		}
		if strings.HasPrefix(line, "#EXT-X-MAP:") {
			if i := strings.Index(line, `URI="`); i >= 0 {
				rest := line[i+len(`URI="`):]
				if j := strings.IndexByte(rest, '"'); j >= 0 {
					init = rest[:j]
				}
			}
			continue
		}
		if strings.HasPrefix(line, "#") {
			continue
		}
		segments = append(segments, line)
	}
	return segments, init
}

// mpdRepresentation is one Representation's id and optional BaseURL. A
// subtitle Representation carries its whole-file URL here instead of a
// SegmentTemplate (measured on subs_en.vtt).
type mpdRepresentation struct {
	ID      string `xml:"id,attr"`
	BaseURL string `xml:"BaseURL"`
}

// mpdManifest is the subset of the MPD the conformance test crawls.
type mpdManifest struct {
	Periods []struct {
		AdaptationSets []struct {
			BaseURLs        []string            `xml:"BaseURL"`
			Representations []mpdRepresentation `xml:"Representation"`
			Template        struct {
				Media          string `xml:"media,attr"`
				Initialization string `xml:"initialization,attr"`
			} `xml:"SegmentTemplate"`
		} `xml:"AdaptationSet"`
	} `xml:"Period"`
}

func dashURIs(t *testing.T, manifestURL string, body []byte) (listed, probes []string) {
	t.Helper()
	var m mpdManifest
	if err := xml.Unmarshal(body, &m); err != nil {
		t.Fatalf("parse MPD: %v", err)
	}
	expand := func(tmpl, repID string, number int) string {
		s := strings.ReplaceAll(tmpl, "$RepresentationID$", repID)
		return strings.ReplaceAll(s, "$Number$", fmt.Sprintf("%d", number))
	}
	for _, period := range m.Periods {
		for _, set := range period.AdaptationSets {
			for _, base := range set.BaseURLs {
				listed = append(listed, resolveURI(manifestURL, base))
			}
			reps := set.Representations
			if len(reps) == 0 {
				reps = append(reps, mpdRepresentation{})
			}
			for _, rep := range reps {
				if rep.BaseURL != "" {
					listed = append(listed, resolveURI(manifestURL, rep.BaseURL))
				}
				if set.Template.Media == "" {
					continue
				}
				// Stage 6 part A: SegmentTemplate URIs are relative to the
				// manifest, so resolve them before fetching.
				if set.Template.Initialization != "" {
					probes = append(probes, resolveURI(manifestURL, expand(set.Template.Initialization, rep.ID, 1)))
				}
				probes = append(probes, resolveURI(manifestURL, expand(set.Template.Media, rep.ID, 1)))
			}
		}
	}
	return listed, probes
}

// checkDeliverable fetches every URI and returns whether the manifest and all
// of them answered 200 with a body, plus a short detail for failures.
func checkDeliverable(t *testing.T, h http.Handler, target Target, manifestURL string, body []byte) (bool, string) {
	t.Helper()
	listed, probes := manifestURIs(t, h, target, manifestURL, body)
	all := append(append([]string(nil), listed...), probes...)
	if len(all) == 0 {
		// A crawl that finds nothing would make every comparison vacuous.
		return false, "manifest is 200 but lists no URI to crawl"
	}
	for _, u := range all {
		status, b := conformanceFetch(h, u)
		if status != 200 {
			return false, fmt.Sprintf("%s -> %d", u, status)
		}
		if len(b) == 0 {
			return false, fmt.Sprintf("%s -> 200 with empty body", u)
		}
	}
	return true, ""
}

func TestCanServeConformance(t *testing.T) {
	dir, err := filepath.Abs(filepath.Join("tests", "corpus", "files"))
	if err != nil {
		t.Fatal(err)
	}
	engine, err := httpx.NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatalf("NewEngine: %v", err)
	}
	h := server.New(engine, slog.New(slog.NewTextHandler(io.Discard, nil))).Mux()
	visited := map[string]bool{}

	for _, name := range conformanceFiles {
		name := name
		t.Run(name, func(t *testing.T) {
			if _, err := os.Stat(filepath.Join(dir, name)); err != nil {
				t.Skipf("corpus file missing: %v", err)
			}
			ctx := context.Background()
			asset, version, probeErr := engine.ProbeAsset(ctx, name)
			var info *MediaInfo
			if probeErr == nil {
				info = mediaInfoFromAsset(asset, version)
			}

			if probeErr != nil {
				// Documented unprobeable corpus file (backlog G5/G6): no
				// verdict exists, so the handler must refuse every target.
				for _, target := range conformanceTargets {
					status, _ := conformanceFetch(h, conformanceURL(target, name, manifestArtifact(target)))
					if status == 200 {
						t.Errorf("%s: Probe fails but handler serves %s (status 200)",
							cellName(name, target), manifestArtifact(target))
					}
				}
				t.Logf("probe fails as documented (%v); handler refuses every target", probeErr)
				// The unsupported pairs do not need a parsed asset.
				for _, target := range conformanceUnsupported {
					if _, err := CanServe(&MediaInfo{ID: name}, target); !errors.Is(err, ErrUnsupportedFormat) {
						t.Errorf("%s: CanServe error = %v, want ErrUnsupportedFormat",
							cellName(name, target), err)
					}
				}
				return
			}

			for _, target := range conformanceTargets {
				verdict, err := CanServe(info, target)
				if err != nil {
					t.Errorf("%s: CanServe: %v", cellName(name, target), err)
					continue
				}
				cell := cellName(name, target)
				visited[cell] = true
				artifact := manifestArtifact(target)
				status, body := conformanceFetch(h, conformanceURL(target, name, artifact))
				deliverable := false
				detail := fmt.Sprintf("%s -> %d", artifact, status)
				if status == 200 {
					deliverable, detail = checkDeliverable(t, h, target, conformanceURL(target, name, artifact), body)
				}
				gap, known := conformanceGaps[cell]
				switch {
				case verdict.OK == deliverable && known:
					t.Errorf("%s: known gap %s appears fixed (verdict and handler agree: OK=%v); remove it from conformanceGaps",
						cell, gap, verdict.OK)
				case verdict.OK != deliverable && !known:
					t.Errorf("%s: DISAGREEMENT: CanServe OK=%v, handler deliverable=%v (%s); verdict tracks=%+v",
						cell, verdict.OK, deliverable, detail, verdict.Tracks)
				case known:
					t.Logf("%s: known gap %s still present (CanServe OK=%v, handler deliverable=%v)",
						cell, gap, verdict.OK, deliverable)
				}
			}

			for _, target := range conformanceUnsupported {
				_, err := CanServe(info, target)
				if !errors.Is(err, ErrUnsupportedFormat) {
					t.Errorf("%s: CanServe error = %v, want ErrUnsupportedFormat",
						cellName(name, target), err)
				}
			}
		})
	}

	// A stale allowance must not be able to hide: every gap key has to name a
	// cell this run actually measured.
	for cell := range conformanceGaps {
		if !visited[cell] {
			t.Errorf("conformanceGaps entry %q matches no tested cell", cell)
		}
	}
}

func manifestArtifact(target Target) string {
	if target.Protocol == ProtocolDASH {
		return "manifest.mpd"
	}
	return "master.m3u8"
}

func cellName(id string, target Target) string {
	return id + "|" + string(target.Protocol) + "|" + string(target.Packager)
}

// Transcode verdicts (plan §4.4). The corpus rows use the real Probe output;
// the synthetic rows build the cases the corpus does not have (PGS, HDR, a
// codec the transcode path cannot decode).

// wantTrackVerdict is one expected TrackVerdict, in MediaInfo track order.
type wantTrackVerdict struct {
	served bool
	reason Reason
	mode   Mode
	burnIn bool
}

type transcodeCase struct {
	name   string
	info   *MediaInfo
	target Target
	err    error // non-nil: CanServe fails with an error wrapping this (or any error when it is errAny)
	ok     bool
	tracks []wantTrackVerdict
}

var errAny = errors.New("any error")

// transcodeTarget is hls+mpegts with a transcode spec; the Video/Audio/Subtitle
// and OnlySelected fields are set per case.
func transcodeTarget(spec TranscodeSpec) Target {
	return Target{Protocol: ProtocolHLS, Packager: PackagerMPEGTS, Transcode: &spec}
}

func withSelection(t Target, video, audio, subtitle int, only bool) Target {
	t.Video, t.Audio, t.Subtitle, t.OnlySelected = video, audio, subtitle, only
	return t
}

// transcodeSyntheticPGS: h264 SDR video, aac, a PGS track (1), a WebVTT track (2)
// and a second PGS track (3).
func transcodeSyntheticPGS() *MediaInfo {
	return &MediaInfo{Container: "matroska", Tracks: []Track{
		{Index: 0, Number: 1, Type: TrackVideo, CodecName: "h264", Default: true, Video: &VideoInfo{Width: 1920, Height: 1080}},
		{Index: 1, Number: 1, Type: TrackAudio, CodecName: "aac", Default: true},
		{Index: 2, Number: 1, Type: TrackSubtitle, CodecName: "hdmv_pgs_subtitle", SubtitleFormat: "pgs"},
		{Index: 3, Number: 2, Type: TrackSubtitle, CodecName: "webvtt", SubtitleFormat: "webvtt"},
		{Index: 4, Number: 3, Type: TrackSubtitle, CodecName: "hdmv_pgs_subtitle", SubtitleFormat: "pgs"},
	}}
}

// transcodeSyntheticHDR: an HDR10 HEVC video with AAC.
func transcodeSyntheticHDR() *MediaInfo {
	return &MediaInfo{Container: "matroska", Tracks: []Track{
		{Index: 0, Number: 1, Type: TrackVideo, CodecName: "hevc", Default: true, Video: &VideoInfo{Width: 3840, Height: 2160, HDR: "hdr10"}},
		{Index: 1, Number: 1, Type: TrackAudio, CodecName: "aac", Default: true},
	}}
}

// transcodeSyntheticMPEG4: a video codec outside the transcode input list.
func transcodeSyntheticMPEG4() *MediaInfo {
	return &MediaInfo{Container: "matroska", Tracks: []Track{
		{Index: 0, Number: 1, Type: TrackVideo, CodecName: "mpeg4", Default: true, Video: &VideoInfo{Width: 640, Height: 480}},
		{Index: 1, Number: 1, Type: TrackAudio, CodecName: "aac", Default: true},
	}}
}

func transcodeCorpus(t *testing.T, name string) *MediaInfo {
	t.Helper()
	dir := probeCorpusDir(t)
	e := probeNewEngine(t, source.DirSource{Root: dir})
	asset, version, err := e.ProbeAsset(context.Background(), name)
	if err != nil {
		t.Fatalf("ProbeAsset(%s): %v", name, err)
	}
	return mediaInfoFromAsset(asset, version)
}

func transcodeCases(t *testing.T) []transcodeCase {
	h264 := TranscodeSpec{VideoCodec: "h264", MaxHeight: 720, MaxBitrateBPS: 3_000_000}
	avcAAC := transcodeCorpus(t, "avc_aac.mp4")
	hevcAAC := transcodeCorpus(t, "hevc_aac.mp4")
	avcAC3 := transcodeCorpus(t, "avc_ac3.mp4")
	vp9Opus := transcodeCorpus(t, "vp9_opus.mp4")
	subs := transcodeCorpus(t, "avc_aac_subs.mkv")
	pgs := transcodeSyntheticPGS()
	hdr := transcodeSyntheticHDR()
	mpeg4 := transcodeSyntheticMPEG4()

	av := func(served bool, reason Reason) wantTrackVerdict {
		if served {
			return wantTrackVerdict{served: true, mode: ModeTranscode}
		}
		return wantTrackVerdict{reason: reason}
	}
	remux := wantTrackVerdict{served: true, mode: ModeRemux}
	imageOut := wantTrackVerdict{reason: ReasonSubtitleImageBased}
	notSelected := wantTrackVerdict{reason: ReasonNotSelected}
	burn := wantTrackVerdict{served: true, mode: ModeTranscode, burnIn: true}
	burnRefused := wantTrackVerdict{reason: ReasonBurnInUnsupported}
	ok := wantTrackVerdict{served: true, mode: ModeTranscode}

	return []transcodeCase{
		// Corpus fixtures: the selected video and audio transcode, and the
		// other A/V tracks of the file are not_selected.
		{
			name: "avc_aac video and audio", info: avcAAC,
			target: withSelection(transcodeTarget(h264), 1, 1, 0, true),
			ok:     true, tracks: []wantTrackVerdict{ok, ok},
		},
		{
			name: "avc_aac no audio is an explicit choice", info: avcAAC,
			target: withSelection(transcodeTarget(h264), 1, 0, 0, true),
			ok:     true, tracks: []wantTrackVerdict{ok, notSelected},
		},
		{
			name: "avc_aac OnlySelected false keeps the selection and the rest is not in scope", info: avcAAC,
			target: withSelection(transcodeTarget(h264), 1, 1, 0, false),
			ok:     true, tracks: []wantTrackVerdict{ok, ok},
		},
		{
			name: "hevc_aac: hevc input is decodable", info: hevcAAC,
			target: withSelection(transcodeTarget(h264), 1, 1, 0, true),
			ok:     true, tracks: []wantTrackVerdict{ok, ok},
		},
		{
			name: "avc_ac3: ac3 audio is transcoded to aac", info: avcAC3,
			target: withSelection(transcodeTarget(h264), 1, 1, 0, true),
			ok:     true, tracks: []wantTrackVerdict{ok, ok},
		},
		{
			name: "vp9_opus: vp9 input is decodable", info: vp9Opus,
			target: withSelection(transcodeTarget(h264), 1, 1, 0, true),
			ok:     true, tracks: []wantTrackVerdict{ok, ok},
		},
		{
			name: "avc_aac_subs text subtitle keeps the remux rule", info: subs,
			target: withSelection(transcodeTarget(h264), 1, 1, 3, true),
			ok:     true, tracks: []wantTrackVerdict{ok, ok, remux, remux, remux},
		},
		{
			name: "avc_aac_subs OnlySelected false keeps every text subtitle in scope", info: subs,
			target: withSelection(transcodeTarget(h264), 1, 1, 0, false),
			ok:     true, tracks: []wantTrackVerdict{ok, ok, remux, remux, remux},
		},
		{
			name: "avc_aac_subs burning a text subtitle is refused", info: subs,
			target: withSelection(transcodeTarget(TranscodeSpec{VideoCodec: "h264", BurnSubtitle: 2}), 1, 1, 0, true),
			ok:     false, tracks: []wantTrackVerdict{ok, ok, remux, burnRefused, remux},
		},

		// Synthetic PGS track. A burn-in is in scope; other image subtitles are
		// not, so they do not make the verdict fail.
		{
			name: "pgs burn-in with OnlySelected: other image subtitle is not in scope", info: pgs,
			target: withSelection(transcodeTarget(TranscodeSpec{VideoCodec: "h264", MaxHeight: 720, BurnSubtitle: 1}), 1, 1, 0, true),
			ok:     true, tracks: []wantTrackVerdict{ok, ok, burn, remux, imageOut},
		},
		{
			name: "pgs burn-in with OnlySelected false: the webvtt track is in scope and served", info: pgs,
			target: withSelection(transcodeTarget(TranscodeSpec{VideoCodec: "h264", BurnSubtitle: 3}), 1, 1, 0, false),
			ok:     true, tracks: []wantTrackVerdict{ok, ok, imageOut, remux, burn},
		},
		{
			name: "burn-in of a webvtt track is burn_in_unsupported", info: pgs,
			target: withSelection(transcodeTarget(TranscodeSpec{VideoCodec: "h264", BurnSubtitle: 2}), 1, 1, 0, true),
			ok:     false, tracks: []wantTrackVerdict{ok, ok, imageOut, burnRefused, imageOut},
		},
		{
			name: "burn-in and a selected subtitle must be different tracks", info: pgs,
			target: withSelection(transcodeTarget(TranscodeSpec{VideoCodec: "h264", BurnSubtitle: 1}), 1, 1, 1, true),
			err:    errAny,
		},
		{
			name: "burn-in naming no subtitle track is an error", info: pgs,
			target: withSelection(transcodeTarget(TranscodeSpec{VideoCodec: "h264", BurnSubtitle: 9}), 1, 1, 0, true),
			err:    errAny,
		},

		// HDR and codecs the transcode path cannot decode are refused for the
		// selected video.
		{
			name: "hdr source is refused: no tone mapping", info: hdr,
			target: withSelection(transcodeTarget(h264), 1, 1, 0, true),
			ok:     false, tracks: []wantTrackVerdict{{reason: ReasonHDRUnsupported}, ok},
		},
		{
			name: "undecodable video codec is refused for the target", info: mpeg4,
			target: withSelection(transcodeTarget(h264), 1, 1, 0, true),
			ok:     false, tracks: []wantTrackVerdict{av(false, ReasonCodecUnsupportedForTarget), ok},
		},

		// Input errors, which are errors and not verdicts.
		{
			name: "video codec other than h264 is an error", info: avcAAC,
			target: withSelection(transcodeTarget(TranscodeSpec{VideoCodec: "hevc"}), 1, 1, 0, true),
			err:    errAny,
		},
		{
			name: "video 0 is an error: transcode names its video", info: avcAAC,
			target: withSelection(transcodeTarget(h264), 0, 1, 0, true),
			err:    errAny,
		},
		{
			name: "max height above 2160 is an error", info: avcAAC,
			target: withSelection(transcodeTarget(TranscodeSpec{VideoCodec: "h264", MaxHeight: 4322}), 1, 1, 0, true),
			err:    errAny,
		},
		{
			name: "max height that is odd is an error", info: avcAAC,
			target: withSelection(transcodeTarget(TranscodeSpec{VideoCodec: "h264", MaxHeight: 721}), 1, 1, 0, true),
			err:    errAny,
		},
		{
			name: "bitrate that is not a multiple of 1000 is an error", info: avcAAC,
			target: withSelection(transcodeTarget(TranscodeSpec{VideoCodec: "h264", MaxBitrateBPS: 3_000_500}), 1, 1, 0, true),
			err:    errAny,
		},
		{
			name: "bitrate below 100 kbps is an error", info: avcAAC,
			target: withSelection(transcodeTarget(TranscodeSpec{VideoCodec: "h264", MaxBitrateBPS: 99_000}), 1, 1, 0, true),
			err:    errAny,
		},
		{
			name: "transcode on hls+fmp4 is allowed like hls+mpegts", info: avcAAC,
			target: withSelection(Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Transcode: &h264}, 1, 1, 0, true),
			ok:     true, tracks: []wantTrackVerdict{ok, ok},
		},
		{
			name: "hdr on hls+fmp4 is refused: no tone mapping", info: hdr,
			target: withSelection(Target{Protocol: ProtocolHLS, Packager: PackagerFMP4, Transcode: &h264}, 1, 1, 0, true),
			ok:     false, tracks: []wantTrackVerdict{{reason: ReasonHDRUnsupported}, ok},
		},
		{
			name: "transcode on dash+fmp4 is unsupported", info: avcAAC,
			target: withSelection(Target{Protocol: ProtocolDASH, Packager: PackagerFMP4, Transcode: &TranscodeSpec{VideoCodec: "h264"}}, 1, 1, 0, true),
			err:    ErrUnsupportedFormat,
		},
		{
			name: "transcode on dash+webm is unsupported", info: avcAAC,
			target: withSelection(Target{Protocol: ProtocolDASH, Packager: PackagerWebM, Transcode: &TranscodeSpec{VideoCodec: "h264"}}, 1, 1, 0, true),
			err:    ErrUnsupportedFormat,
		},
	}
}

func TestCanServeTranscodeRules(t *testing.T) {
	for _, tc := range transcodeCases(t) {
		t.Run(tc.name, func(t *testing.T) {
			v, err := CanServe(tc.info, tc.target)
			if tc.err != nil {
				if err == nil {
					t.Fatalf("CanServe error = nil, want %v; verdict %+v", tc.err, v)
				}
				if tc.err != errAny && !errors.Is(err, tc.err) {
					t.Fatalf("CanServe error = %v, want %v", err, tc.err)
				}
				return
			}
			if err != nil {
				t.Fatalf("CanServe: %v", err)
			}
			if v.Mode != ModeTranscode {
				t.Errorf("verdict Mode = %q, want %q", v.Mode, ModeTranscode)
			}
			if v.OK != tc.ok {
				t.Errorf("OK = %v, want %v: %+v", v.OK, tc.ok, v.Tracks)
			}
			if len(v.Tracks) != len(tc.tracks) {
				t.Fatalf("tracks = %d, want %d", len(v.Tracks), len(tc.tracks))
			}
			for i, want := range tc.tracks {
				got := v.Tracks[i]
				if got.Served != want.served || got.Reason != want.reason || got.Mode != want.mode || got.BurnIn != want.burnIn {
					t.Errorf("track %d = %+v, want served=%v reason=%q mode=%q burnIn=%v",
						i, got, want.served, want.reason, want.mode, want.burnIn)
				}
			}
		})
	}
}

// TestCanServeTranscodeUnavailable: without ffmpeg (the engine's availability
// is off, which is the only state until the transcode wiring lands) every
// transcode Target is refused as transcode_unavailable, not an error. Input
// errors still come first, because they do not depend on the engine.
func TestCanServeTranscodeUnavailable(t *testing.T) {
	avcAAC := transcodeCorpus(t, "avc_aac.mp4")
	target := withSelection(transcodeTarget(TranscodeSpec{VideoCodec: "h264", MaxHeight: 720}), 1, 1, 0, true)

	off := &Engine{}
	v, err := off.CanServe(avcAAC, target)
	if err != nil {
		t.Fatalf("Engine.CanServe: %v", err)
	}
	if v.OK || v.Mode != ModeTranscode {
		t.Errorf("OK = %v, Mode = %q; want OK false, Mode transcode", v.OK, v.Mode)
	}
	for i, tv := range v.Tracks {
		if tv.Served || tv.Reason != ReasonTranscodeUnavailable || tv.Mode != "" {
			t.Errorf("track %d = %+v, want refused as %q", i, tv, ReasonTranscodeUnavailable)
		}
	}

	if _, err := off.CanServe(avcAAC, withSelection(transcodeTarget(TranscodeSpec{VideoCodec: "h264"}), 0, 1, 0, true)); err == nil {
		t.Error("video 0 with a transcode on a disabled engine: error = nil, want the input error")
	}

	// The same target on an engine with the availability on gives the
	// package-level answer: the static table, as if ffmpeg were present.
	on := &Engine{transcodeOn: true}
	got, err := on.CanServe(avcAAC, target)
	if err != nil {
		t.Fatalf("Engine.CanServe (enabled): %v", err)
	}
	want, err := CanServe(avcAAC, target)
	if err != nil {
		t.Fatalf("CanServe: %v", err)
	}
	if !reflect.DeepEqual(got, want) || !got.OK {
		t.Errorf("enabled engine = %+v, want the package answer %+v", got, want)
	}
}

// TestCanServeRemuxModeIsRemux: a remux verdict sets Mode remux on every served
// track and leaves it empty on a refused one, and the matrix is version 6.
func TestCanServeRemuxModeIsRemux(t *testing.T) {
	if CapabilitiesVersion != 7 || CapabilityMatrix().Version != 7 {
		t.Errorf("CapabilitiesVersion = %d, matrix version %d; want 7", CapabilitiesVersion, CapabilityMatrix().Version)
	}
	subs := transcodeCorpus(t, "avc_aac_subs.mkv")
	v, err := CanServe(subs, Target{Protocol: ProtocolHLS, Packager: PackagerMPEGTS})
	if err != nil {
		t.Fatal(err)
	}
	for i, tv := range v.Tracks {
		switch {
		case tv.Served && tv.Mode != ModeRemux:
			t.Errorf("track %d served with Mode %q, want remux", i, tv.Mode)
		case !tv.Served && tv.Mode != "":
			t.Errorf("track %d refused with Mode %q, want empty", i, tv.Mode)
		}
	}
	if v.Mode != ModeRemux {
		t.Errorf("verdict Mode = %q, want remux", v.Mode)
	}
}
