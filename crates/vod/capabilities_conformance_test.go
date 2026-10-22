package vod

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

import (
	"bufio"
	"bytes"
	"context"
	"encoding/xml"
	"errors"
	"fmt"
	"io"
	"log"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/httpx/server"
	"github.com/kownip/vod/internal/source"
)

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
var conformanceGaps = map[string]string{
	// Task A1 closed G1 (FLAC was silently dropped from the .ts segments) and
	// G2 (FLAC was dropped from DASH): the handler now delivers both. What
	// remains is the AUTO-container class G4: /hls/ picks fMP4 because
	// MPEG-TS cannot carry FLAC, so the URL named "mpegts" still serves a
	// playable fMP4 stream while CanServe (correctly, per the mapping)
	// refuses FLAC for the mpegts packager.
	"avc_flac.mkv|hls|mpegts": "G4",
	"hevc_aac.mp4|hls|mpegts": "G4", // /hls/ AUTO silently emits fMP4 for HEVC
	"subs_en.vtt|dash|fmp4":   "G8", // subtitle-only MPD is 200 with no A/V to play
	"subs_en.vtt|dash|webm":   "G8",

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
	h := server.New(engine, log.New(io.Discard, "", 0)).Mux()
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
