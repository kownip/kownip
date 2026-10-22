package vod_test

// Stage 6 Part A: every artifact URL a manifest emits is the bare file name.
// All artifacts of one item live in the same directory as the manifest that
// references them, so the handler must never put a scheme, host, mount path,
// item id or leading slash in a manifest.

import (
	"net/http"
	"regexp"
	"strings"
	"testing"
)

// manifestURLs extracts every artifact reference from a manifest body: plain
// URI lines and the URI=, media=, initialization=, sourceURL= and <BaseURL>
// forms the HLS and DASH builders emit.
func manifestURLs(body string) []string {
	var urls []string
	attr := regexp.MustCompile(`(?:URI|media|initialization|sourceURL)="([^"]*)"`)
	for _, m := range attr.FindAllStringSubmatch(body, -1) {
		urls = append(urls, m[1])
	}
	base := regexp.MustCompile(`<BaseURL>([^<]*)</BaseURL>`)
	for _, m := range base.FindAllStringSubmatch(body, -1) {
		urls = append(urls, m[1])
	}
	for _, line := range strings.Split(body, "\n") {
		line = strings.TrimSpace(line)
		if line == "" || strings.HasPrefix(line, "#") || strings.HasPrefix(line, "<") ||
			strings.Contains(line, "=") {
			continue // XML attributes and namespace declarations, handled above
		}
		urls = append(urls, line)
	}
	return urls
}

// TestManifestURLsAreRelative pins the Part A contract for every corpus file
// and every manifest the five locations serve.
func TestManifestURLsAreRelative(t *testing.T) {
	root := snapshotCorpusDir(t)
	h := snapshotHandler(t, root)

	artifacts := []struct{ proto, artifact string }{
		{"hls", "master.m3u8"},
		{"hls", "index.m3u8"},
		{"hls", "index-v1-a1.m3u8"},
		{"hls", "iframes.m3u8"},
		{"hlsfmp4", "master.m3u8"},
		{"hlsfmp4", "index.m3u8"},
		{"dash", "manifest.mpd"},
	}
	for _, fixture := range snapshotFixtures {
		for _, a := range artifacts {
			target := "/" + a.proto + "/" + fixture + "/" + a.artifact
			rec := get(t, h, target)
			if rec.Code != http.StatusOK {
				continue // the shape is not servable for this fixture
			}
			body := rec.Body.String()
			for _, u := range manifestURLs(body) {
				if u == "" {
					continue
				}
				if strings.Contains(u, "://") {
					t.Errorf("%s: absolute URL %q", target, u)
				}
				if strings.HasPrefix(u, "/") {
					t.Errorf("%s: root-relative URL %q", target, u)
				}
			}
			if strings.Contains(body, fixture) {
				t.Errorf("%s: manifest still mentions the item id %q", target, fixture)
			}
			if strings.Contains(body, "vod.test") {
				t.Errorf("%s: manifest still mentions the request host", target)
			}
		}
	}
}

// TestRelativeURLsRoundTrip is the behavioural half: resolve every URL the
// manifest emits against the manifest's own directory and the handler must
// answer it. Under relative URLs this is what a player does.
func TestRelativeURLsRoundTrip(t *testing.T) {
	root := snapshotCorpusDir(t)
	h := snapshotHandler(t, root)

	for _, c := range []struct{ proto, fixture, manifest, artifact, reference string }{
		{"hls", "avc_aac.mp4", "master.m3u8", "index-v1-a1.m3u8", "index-v1-a1.m3u8"},
		{"hls", "avc_aac.mp4", "index.m3u8", "seg-1-v1-a1.ts", "seg-1-v1-a1.ts"},
		{"hlsfmp4", "avc_aac.mp4", "index.m3u8", "init-v1-a1.mp4", "init-v1-a1.mp4"},
		{"hlsfmp4", "avc_aac.mp4", "index.m3u8", "seg-1-v1-a1.m4s", "seg-1-v1-a1.m4s"},
		{"dash", "avc_aac.mp4", "manifest.mpd", "init-v1-x3.mp4", "init-$RepresentationID$.mp4"},
		{"dash", "avc_aac.mp4", "manifest.mpd", "fragment-1-v1-x3.m4s", "fragment-$Number$-$RepresentationID$.m4s"},
	} {
		manifestURL := "/" + c.proto + "/" + c.fixture + "/" + c.manifest
		rec := get(t, h, manifestURL)
		if rec.Code != http.StatusOK {
			t.Fatalf("%s: status = %d, want 200", manifestURL, rec.Code)
		}
		body := rec.Body.String()
		if !strings.Contains(body, c.reference) {
			t.Fatalf("%s does not reference %q:\n%s", manifestURL, c.reference, body)
		}
		// Resolve the bare name against the manifest directory.
		resolved := "/" + c.proto + "/" + c.fixture + "/" + c.artifact
		if got := get(t, h, resolved); got.Code != http.StatusOK {
			t.Errorf("%s (referenced from %s): status = %d, want 200", resolved, manifestURL, got.Code)
		}
	}
}
