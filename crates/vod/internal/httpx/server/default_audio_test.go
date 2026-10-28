// Stage 5b manifest tests: the -da<N> default-audio token and the Matroska
// TrackFlagDefault reaching the HLS master.
package server

import (
	"bytes"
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
	"github.com/kownip/vod/internal/source"
)

func corpusDir(t *testing.T) string {
	t.Helper()
	dir := filepath.Join("..", "..", "..", "tests", "corpus", "files")
	if _, err := os.Stat(dir); err != nil {
		t.Skipf("corpus missing: %v", err)
	}
	return dir
}

func testServer(t *testing.T, root string) http.Handler {
	t.Helper()
	engine, err := httpx.NewEngine(source.DirSource{Root: root}, 4000)
	if err != nil {
		t.Fatalf("NewEngine: %v", err)
	}
	return New(engine, slog.New(slog.NewTextHandler(io.Discard, nil))).Mux()
}

func fetch(t *testing.T, h http.Handler, path string) (int, []byte) {
	t.Helper()
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "http://vod.test"+path, nil))
	return rec.Code, rec.Body.Bytes()
}

func requireCorpusFile(t *testing.T, root, name string) {
	t.Helper()
	if _, err := os.Stat(filepath.Join(root, name)); err != nil {
		t.Skipf("corpus file %s missing: %v", name, err)
	}
}

// audioMediaLines returns the EXT-X-MEDIA audio lines of a master playlist.
func audioMediaLines(body []byte) []string {
	var out []string
	for _, line := range strings.Split(string(body), "\n") {
		if strings.HasPrefix(line, "#EXT-X-MEDIA:TYPE=AUDIO") {
			out = append(out, line)
		}
	}
	return out
}

func lineWith(line []string, sub string) string {
	for _, l := range line {
		if strings.Contains(l, sub) {
			return l
		}
	}
	return ""
}

func TestHLSMasterDefaultAudioToken(t *testing.T) {
	root := corpusDir(t)
	requireCorpusFile(t, root, "avc_aac_2audio.mp4")
	h := testServer(t, root)

	// No token: the master body is byte-identical to the recorded snapshot
	// (a1 stays DEFAULT=YES, a2 DEFAULT=NO).
	status, body := fetch(t, h, "/hls/avc_aac_2audio.mp4/master.m3u8")
	if status != http.StatusOK {
		t.Fatalf("master.m3u8 -> %d", status)
	}
	golden, err := os.ReadFile(filepath.Join("..", "..", "..", "testdata", "snapshots", "bodies", "hls", "avc_aac_2audio.mp4", "master.m3u8"))
	if err != nil {
		t.Fatalf("read golden: %v", err)
	}
	if !bytes.Equal(body, golden) {
		t.Errorf("master.m3u8 changed:\n--- got ---\n%s\n--- want ---\n%s", body, golden)
	}

	// da2: still two renditions, a2 default, a1 not.
	status, body = fetch(t, h, "/hls/avc_aac_2audio.mp4/master-da2.m3u8")
	if status != http.StatusOK {
		t.Fatalf("master-da2.m3u8 -> %d (%s)", status, body)
	}
	media := audioMediaLines(body)
	if len(media) != 2 {
		t.Fatalf("master-da2 has %d EXT-X-MEDIA audio lines, want 2:\n%s", len(media), body)
	}
	de := lineWith(media, `LANGUAGE="de"`)
	en := lineWith(media, `LANGUAGE="en"`)
	if de == "" || en == "" {
		t.Fatalf("missing language renditions:\n%s", body)
	}
	if !strings.Contains(de, "DEFAULT=YES") || !strings.Contains(de, "AUTOSELECT=YES") {
		t.Errorf("a2 (de) is not the default: %s", de)
	}
	if !strings.Contains(en, "DEFAULT=NO") {
		t.Errorf("a1 (en) still default: %s", en)
	}
	if !strings.Contains(string(body), "index-a1.m3u8") || !strings.Contains(string(body), "index-a2.m3u8") {
		t.Errorf("both audio renditions must stay listed:\n%s", body)
	}

	// An audio number that does not exist is a 400.
	if status, body = fetch(t, h, "/hls/avc_aac_2audio.mp4/master-da3.m3u8"); status != http.StatusBadRequest {
		t.Errorf("master-da3.m3u8 -> %d, want 400 (%s)", status, body)
	}

	// v1-a2 lists only a2; no EXT-X-MEDIA group remains.
	status, body = fetch(t, h, "/hls/avc_aac_2audio.mp4/master-v1-a2.m3u8")
	if status != http.StatusOK {
		t.Fatalf("master-v1-a2.m3u8 -> %d (%s)", status, body)
	}
	if len(audioMediaLines(body)) != 0 {
		t.Errorf("master-v1-a2 must not carry EXT-X-MEDIA:\n%s", body)
	}
	if !strings.Contains(string(body), "index-v1-a2.m3u8") || strings.Contains(string(body), "index-a1.m3u8") {
		t.Errorf("master-v1-a2 must list only a2:\n%s", body)
	}
}

func TestDASHManifestDefaultAudioToken(t *testing.T) {
	root := corpusDir(t)
	requireCorpusFile(t, root, "avc_aac_2audio.mp4")
	h := testServer(t, root)

	status, body := fetch(t, h, "/dash/avc_aac_2audio.mp4/manifest.mpd")
	if status != http.StatusOK {
		t.Fatalf("manifest.mpd -> %d", status)
	}
	en := strings.Index(string(body), `lang="en"`)
	de := strings.Index(string(body), `lang="de"`)
	if en < 0 || de < 0 || en > de {
		t.Fatalf("baseline audio order is not en then de:\n%s", body)
	}

	// da2 moves the a2 AdaptationSet to the first audio position; the
	// representation ids stay tied to their tracks.
	status, body = fetch(t, h, "/dash/avc_aac_2audio.mp4/manifest-da2.mpd")
	if status != http.StatusOK {
		t.Fatalf("manifest-da2.mpd -> %d (%s)", status, body)
	}
	en = strings.Index(string(body), `lang="en"`)
	de = strings.Index(string(body), `lang="de"`)
	if de < 0 || en < 0 {
		t.Fatalf("missing audio AdaptationSets:\n%s", body)
	}
	if de > en {
		t.Errorf("manifest-da2 must list de (a2) before en (a1):\n%s", body)
	}
	if !strings.Contains(string(body), `id="a2-`) || !strings.Contains(string(body), `id="a1-`) {
		t.Errorf("representation ids must stay stable:\n%s", body)
	}

	if status, body = fetch(t, h, "/dash/avc_aac_2audio.mp4/manifest-da3.mpd"); status != http.StatusBadRequest {
		t.Errorf("manifest-da3.mpd -> %d, want 400 (%s)", status, body)
	}
}

// TestMKVContainerDefaultAudio proves the Matroska TrackFlagDefault reaches
// the HLS master when no da token is given: a2 is flagged default in the
// container, a1 explicitly is not.
func TestMKVContainerDefaultAudio(t *testing.T) {
	ffmpeg, err := exec.LookPath("ffmpeg")
	if err != nil {
		t.Skip("ffmpeg not on PATH")
	}
	dir := t.TempDir()
	out := filepath.Join(dir, "two_audio.mkv")
	cmd := exec.Command(ffmpeg,
		"-hide_banner", "-loglevel", "error", "-y",
		"-f", "lavfi", "-i", "testsrc2=size=160x120:rate=10:duration=4",
		"-f", "lavfi", "-i", "sine=frequency=440:duration=4",
		"-f", "lavfi", "-i", "sine=frequency=660:duration=4",
		"-map", "0:v:0", "-map", "1:a:0", "-map", "2:a:0",
		"-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-g", "10",
		"-c:a", "aac", "-b:a", "64k",
		"-metadata:s:a:0", "language=eng", "-metadata:s:a:1", "language=deu",
		"-disposition:a:0", "0", "-disposition:a:1", "default",
		out,
	)
	if msg, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("ffmpeg: %v\n%s", err, msg)
	}

	h := testServer(t, dir)
	status, body := fetch(t, h, "/hls/two_audio.mkv/master.m3u8")
	if status != http.StatusOK {
		t.Fatalf("master.m3u8 -> %d (%s)", status, body)
	}
	media := audioMediaLines(body)
	if len(media) != 2 {
		t.Fatalf("want 2 audio renditions, got %d:\n%s", len(media), body)
	}
	de := lineWith(media, `LANGUAGE="de"`)
	en := lineWith(media, `LANGUAGE="en"`)
	if de == "" || en == "" {
		t.Fatalf("missing language renditions:\n%s", body)
	}
	if !strings.Contains(de, "DEFAULT=YES") {
		t.Errorf("container flag did not make a2 default: %s", de)
	}
	if !strings.Contains(en, "DEFAULT=NO") {
		t.Errorf("container flag did not clear a1 default: %s", en)
	}

	// The da token wins over the container flag.
	status, body = fetch(t, h, "/hls/two_audio.mkv/master-da1.m3u8")
	if status != http.StatusOK {
		t.Fatalf("master-da1.m3u8 -> %d (%s)", status, body)
	}
	media = audioMediaLines(body)
	if en = lineWith(media, `LANGUAGE="en"`); !strings.Contains(en, "DEFAULT=YES") {
		t.Errorf("da1 did not override the container default: %s", en)
	}
	if de = lineWith(media, `LANGUAGE="de"`); !strings.Contains(de, "DEFAULT=NO") {
		t.Errorf("da1 left a2 default: %s", de)
	}
}
