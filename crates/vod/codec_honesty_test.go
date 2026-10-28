package vod

// Codec honesty (task A1): FLAC over /hls/ AUTO and /dash/, MP3/DTS over
// /dash/.
//
// The corpus fixture avc_flac.mkv is the visible half: before A1 the /hls/
// master advertised fLaC but the playlist listed video-only .ts segments, and
// /dash/ dropped the audio track entirely. These tests assert the manifests
// and the media bytes agree: every URI a manifest lists answers 200, the
// advertised container is the one served, and ffprobe (when installed) finds
// both streams in the concatenated init+fragment.

import (
	"bytes"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/httpx/server"
	"github.com/kownip/vod/internal/source"
)

// codecHonestyHandler builds the real handler over dir.
func codecHonestyHandler(t *testing.T, dir string) http.Handler {
	t.Helper()
	engine, err := httpx.NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatalf("NewEngine: %v", err)
	}
	return server.New(engine, slog.New(slog.NewTextHandler(io.Discard, nil))).Mux()
}

// codecFetch returns the recorder so a test can look at headers too.
func codecFetch(h http.Handler, rawURL string) *httptest.ResponseRecorder {
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, rawURL, nil))
	return rec
}

func requireStatus(t *testing.T, h http.Handler, rawURL string, want int) []byte {
	t.Helper()
	rec := codecFetch(h, rawURL)
	if rec.Code != want {
		t.Fatalf("GET %s = %d, want %d: %s", rawURL, rec.Code, want, strings.TrimSpace(rec.Body.String()))
	}
	return rec.Body.Bytes()
}

// TestHLSFLACSelectsFMP4: /hls/ is AUTO, and a FLAC audio track selects fMP4
// (the TS muxer cannot carry it). Master, media playlist, segment extension
// and content type must all tell the same story, and the audio-only rendition
// must be reachable.
func TestHLSFLACSelectsFMP4(t *testing.T) {
	dir, err := filepath.Abs(filepath.Join("tests", "corpus", "files"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(dir, "avc_flac.mkv")); err != nil {
		t.Skipf("corpus file missing: %v", err)
	}
	h := codecHonestyHandler(t, dir)
	base := conformanceHost + "/hls/avc_flac.mkv/"

	master := requireStatus(t, h, base+"master.m3u8", http.StatusOK)
	if !bytes.Contains(master, []byte("fLaC")) {
		t.Errorf("master does not advertise FLAC:\n%s", master)
	}
	deliverable, detail := checkDeliverable(t, h, Target{Protocol: ProtocolHLS, Packager: PackagerMPEGTS}, base+"master.m3u8", master)
	if !deliverable {
		t.Fatalf("/hls/ master lists an undeliverable URI: %s", detail)
	}

	for _, playlist := range []string{"index-v1-a1.m3u8", "index-a1.m3u8"} {
		body := requireStatus(t, h, base+playlist, http.StatusOK)
		if !bytes.Contains(body, []byte("#EXT-X-MAP")) {
			t.Errorf("%s: no EXT-X-MAP, so the segments are not fMP4:\n%s", playlist, body)
		}
		if bytes.Contains(body, []byte(".ts\n")) {
			t.Errorf("%s: still lists MPEG-TS segments:\n%s", playlist, body)
		}
		if !bytes.Contains(body, []byte(".m4s\n")) {
			t.Errorf("%s: no .m4s segments:\n%s", playlist, body)
		}
		segments, init := parseMediaPlaylist(body)
		if init == "" {
			t.Errorf("%s: no EXT-X-MAP init", playlist)
		} else {
			requireStatus(t, h, base+init, http.StatusOK)
		}
		for _, seg := range segments {
			requireStatus(t, h, base+seg, http.StatusOK)
		}
	}

	// The audio-only rendition is the one that used to 404 (seg-*-a1.ts).
	seg := codecFetch(h, base+"seg-1-a1.m4s")
	if seg.Code != http.StatusOK {
		t.Fatalf("seg-1-a1.m4s = %d, want 200: %s", seg.Code, strings.TrimSpace(seg.Body.String()))
	}
	if ct := seg.Header().Get("Content-Type"); ct != "audio/mp4" {
		t.Errorf("audio-only FLAC segment content type = %q, want audio/mp4", ct)
	}
	// The muxed A/V segment carries video, so its type is video/mp4.
	segAV := codecFetch(h, base+"seg-1-v1-a1.m4s")
	if segAV.Code != http.StatusOK {
		t.Fatalf("seg-1-v1-a1.m4s = %d, want 200: %s", segAV.Code, strings.TrimSpace(segAV.Body.String()))
	}
	if ct := segAV.Header().Get("Content-Type"); ct != "video/mp4" {
		t.Errorf("muxed FLAC segment content type = %q, want video/mp4", ct)
	}
}

// TestDASHFLAC: the DASH request masks now match codecInfoFor, so the MPD
// lists the FLAC audio AdaptationSet and its init/fragments are served. The
// codec string is "flac" (the reference's DASH name), the sample entry is
// fLaC.
func TestDASHFLAC(t *testing.T) {
	dir, err := filepath.Abs(filepath.Join("tests", "corpus", "files"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(dir, "avc_flac.mkv")); err != nil {
		t.Skipf("corpus file missing: %v", err)
	}
	h := codecHonestyHandler(t, dir)
	base := conformanceHost + "/dash/avc_flac.mkv/"

	manifest := requireStatus(t, h, base+"manifest.mpd", http.StatusOK)
	for _, want := range []string{`mimeType="audio/mp4"`, `codecs="flac"`, `mimeType="video/mp4"`} {
		if !bytes.Contains(manifest, []byte(want)) {
			t.Errorf("manifest.mpd missing %s:\n%s", want, manifest)
		}
	}
	requireStatus(t, h, base+"manifest-a1.mpd", http.StatusOK)
	deliverable, detail := checkDeliverable(t, h, Target{Protocol: ProtocolDASH, Packager: PackagerFMP4}, base+"manifest.mpd", manifest)
	if !deliverable {
		t.Fatalf("/dash/ manifest lists an undeliverable URI: %s", detail)
	}
	// Every representation the MPD lists: the fixture is 12 s in 4 s
	// segments, so three fragments per representation.
	for _, rep := range []string{"v1-x3", "a1-x3"} {
		requireStatus(t, h, base+"init-"+rep+".mp4", http.StatusOK)
		for n := 1; n <= 3; n++ {
			requireStatus(t, h, fmt.Sprintf("%sfragment-%d-%s.m4s", base, n, rep), http.StatusOK)
		}
	}

	init := codecFetch(h, base+"init-a1-x3.mp4")
	if init.Code != http.StatusOK {
		t.Fatalf("init-a1-x3.mp4 = %d, want 200: %s", init.Code, strings.TrimSpace(init.Body.String()))
	}
	if ct := init.Header().Get("Content-Type"); ct != "audio/mp4" {
		t.Errorf("FLAC init content type = %q, want audio/mp4", ct)
	}
	if !bytes.Contains(init.Body.Bytes(), []byte("fLaC")) {
		t.Error("FLAC init carries no fLaC sample entry")
	}
	frag := codecFetch(h, base+"fragment-1-a1-x3.m4s")
	if frag.Code != http.StatusOK {
		t.Fatalf("fragment-1-a1-x3.m4s = %d, want 200: %s", frag.Code, strings.TrimSpace(frag.Body.String()))
	}
	if ct := frag.Header().Get("Content-Type"); ct != "audio/mp4" {
		t.Errorf("FLAC fragment content type = %q, want audio/mp4", ct)
	}
}

// TestFLACInitAndFragmentsDecode concatenates init+fragment for both
// representations and lets ffprobe name the streams. Skips without ffprobe.
func TestFLACInitAndFragmentsDecode(t *testing.T) {
	ffprobe, err := exec.LookPath("ffprobe")
	if err != nil {
		t.Skip("ffprobe not on PATH")
	}
	dir, err := filepath.Abs(filepath.Join("tests", "corpus", "files"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(dir, "avc_flac.mkv")); err != nil {
		t.Skipf("corpus file missing: %v", err)
	}
	h := codecHonestyHandler(t, dir)
	base := conformanceHost + "/dash/avc_flac.mkv/"

	cases := []struct {
		init, fragment, want string
	}{
		{"init-v1-x3.mp4", "fragment-1-v1-x3.m4s", "h264"},
		{"init-a1-x3.mp4", "fragment-1-a1-x3.m4s", "flac"},
	}
	for _, tc := range cases {
		init := requireStatus(t, h, base+tc.init, http.StatusOK)
		frag := requireStatus(t, h, base+tc.fragment, http.StatusOK)
		path := filepath.Join(t.TempDir(), "joined.mp4")
		if err := os.WriteFile(path, append(append([]byte(nil), init...), frag...), 0o644); err != nil {
			t.Fatal(err)
		}
		out, err := exec.Command(ffprobe, "-v", "error",
			"-show_entries", "stream=codec_name", "-of", "default=nokey=1:noprint_wrappers=1", path).Output()
		if err != nil {
			t.Fatalf("ffprobe %s+%s: %v", tc.init, tc.fragment, err)
		}
		if got := strings.TrimSpace(string(out)); got != tc.want {
			t.Errorf("ffprobe %s+%s codec = %q, want %q", tc.init, tc.fragment, got, tc.want)
		}
	}
}

// TestDASHAudioMaskMP3DTS generates the two fixtures the DASH mask used to
// drop (MP3- and DTS-in-MP4) and checks the manifest advertises them and the
// init/fragments decode. DTS-in-MKV is task A3 (the MKV reader rejects
// ffmpeg's CodecPrivate-less DTS), so the MP4 source is used here.
func TestDASHAudioMaskMP3DTS(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	ffprobe, probeErr := exec.LookPath("ffprobe")

	dir := t.TempDir()
	fixtures := []struct {
		name string
		args []string
		want string
	}{
		{
			name: "mp3_av.mp4",
			args: []string{"-c:v", "libx264", "-c:a", "libmp3lame"},
			want: "mp3",
		},
		{
			name: "dts_av.mp4",
			args: []string{"-c:v", "libx264", "-c:a", "dca", "-strict", "-2", "-b:a", "768k"},
			want: "dts",
		},
	}
	h := codecHonestyHandler(t, dir)
	for _, f := range fixtures {
		args := []string{"-v", "error", "-y",
			"-f", "lavfi", "-i", "testsrc=duration=4:size=320x180:rate=25",
			"-f", "lavfi", "-i", "sine=duration=4"}
		args = append(args, f.args...)
		args = append(args, "-shortest", filepath.Join(dir, f.name))
		if out, err := exec.Command(ffmpeg, args...).CombinedOutput(); err != nil {
			t.Skipf("ffmpeg cannot build %s here: %v: %s", f.name, err, out)
		}

		base := conformanceHost + "/dash/" + f.name + "/"
		manifest := requireStatus(t, h, base+"manifest.mpd", http.StatusOK)
		if !bytes.Contains(manifest, []byte(`mimeType="audio/mp4"`)) {
			t.Errorf("%s: MPD has no audio AdaptationSet:\n%s", f.name, manifest)
		}
		requireStatus(t, h, base+"manifest-a1.mpd", http.StatusOK)
		deliverable, detail := checkDeliverable(t, h, Target{Protocol: ProtocolDASH, Packager: PackagerFMP4}, base+"manifest.mpd", manifest)
		if !deliverable {
			t.Fatalf("%s: MPD lists an undeliverable URI: %s", f.name, detail)
		}
		init := requireStatus(t, h, base+"init-a1-x3.mp4", http.StatusOK)
		frag := requireStatus(t, h, base+"fragment-1-a1-x3.m4s", http.StatusOK)

		if probeErr != nil {
			continue
		}
		path := filepath.Join(t.TempDir(), "joined-"+f.want+".mp4")
		if err := os.WriteFile(path, append(append([]byte(nil), init...), frag...), 0o644); err != nil {
			t.Fatal(err)
		}
		out, err := exec.Command(ffprobe, "-v", "error",
			"-show_entries", "stream=codec_name", "-of", "default=nokey=1:noprint_wrappers=1", path).Output()
		if err != nil {
			t.Fatalf("ffprobe %s: %v", f.name, err)
		}
		if got := strings.TrimSpace(string(out)); got != f.want {
			t.Errorf("%s: ffprobe codec = %q, want %q", f.name, got, f.want)
		}
	}
}

// TestProbeAndCapabilityFLACDash sanity-checks the public verdict against the
// new table: FLAC is servable for dash+fmp4 and still refused for hls+mpegts
// (FLAC cannot be carried in MPEG-TS).
func TestProbeAndCapabilityFLACDash(t *testing.T) {
	dir, err := filepath.Abs(filepath.Join("tests", "corpus", "files"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(dir, "avc_flac.mkv")); err != nil {
		t.Skipf("corpus file missing: %v", err)
	}
	engine, err := httpx.NewEngine(source.DirSource{Root: dir}, 4000)
	if err != nil {
		t.Fatalf("NewEngine: %v", err)
	}
	asset, version, err := engine.ProbeAsset(t.Context(), "avc_flac.mkv")
	if err != nil {
		t.Fatalf("ProbeAsset: %v", err)
	}
	info := mediaInfoFromAsset(asset, version)

	for _, tc := range []struct {
		target Target
		ok     bool
	}{
		{Target{Protocol: ProtocolDASH, Packager: PackagerFMP4}, true},
		{Target{Protocol: ProtocolHLS, Packager: PackagerFMP4}, true},
		{Target{Protocol: ProtocolHLS, Packager: PackagerMPEGTS}, false},
	} {
		v, err := CanServe(info, tc.target)
		if err != nil {
			t.Fatalf("CanServe(%+v): %v", tc.target, err)
		}
		if v.OK != tc.ok {
			t.Errorf("CanServe(%+v).OK = %v, want %v: %+v", tc.target, v.OK, tc.ok, v.Tracks)
		}
	}
	// 2 was task A1 (dash+fmp4 gained MP3/DTS/FLAC); task B1b bumped it to 3
	// for the embedded text subtitle formats, and task B1c to 4 for mov_text;
	// B6 bumped it to 5 for the transcode rows, B6c to 6 for hls+fmp4.
	if CapabilitiesVersion != 6 {
		t.Errorf("CapabilitiesVersion = %d, want 6 (the matrix changed)", CapabilitiesVersion)
	}
}

// TestCapabilitiesIncludeDashAudio closes the G2/G3 drift: the DASH MP4 mask
// now carries the codecs codecInfoFor already supported.
func TestCapabilitiesIncludeDashAudio(t *testing.T) {
	want := map[string]bool{}
	for _, codec := range []string{"flac", "mp3", "dts"} {
		want[codec] = false
	}
	for _, e := range CapabilityMatrix().Entries {
		if e.Target.Protocol == ProtocolDASH && e.Target.Packager == PackagerFMP4 {
			if _, ok := want[e.Codec]; ok {
				want[e.Codec] = true
			}
		}
	}
	for codec, found := range want {
		if !found {
			t.Errorf("dash+fmp4 does not advertise %s", codec)
		}
	}
}
