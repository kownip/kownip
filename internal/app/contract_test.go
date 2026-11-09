package app

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/scan"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/secrets"
	"github.com/kownip/moss/internal/platform/tasks"
	"github.com/kownip/moss/internal/vodengine"
	"github.com/kownip/moss/internal/vodengine/stub"
)

// corpusDir is vod's set of small real media files. It is generated, not
// committed: make -C ../vod/tests corpus
var corpusDir = filepath.Join("..", "..", "..", "vod", "tests", "corpus", "files")

// targets are tried in order; the first one vod says it can serve is used.
var targets = []vodengine.Target{
	{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerFMP4},
	{Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerMPEGTS},
	{Protocol: vodengine.ProtocolDASH, Packager: vodengine.PackagerFMP4},
	{Protocol: vodengine.ProtocolDASH, Packager: vodengine.PackagerWebM},
}

// realApp builds an App over a file database with the real vod engine, and a
// movies library whose root holds the corpus file, copied in under a name the
// scanner can parse. It returns the path of the copy.
func realApp(t *testing.T, corpusFile string) (*App, catalog.Library, string) {
	return realAppWith(t, corpusFile, nil)
}

// realAppWith is realApp with a hook to change the configuration before the
// app, and so the real vod engine, is built.
func realAppWith(t *testing.T, corpusFile string, mutate func(*config.Config)) (*App, catalog.Library, string) {
	t.Helper()
	src, err := os.ReadFile(filepath.Join(corpusDir, corpusFile))
	if err != nil {
		t.Skipf("corpus file missing (%v); generate it with: make -C ../vod/tests corpus", err)
	}
	root := t.TempDir()
	path := filepath.Join(root, "Tiny Film (2020)"+filepath.Ext(corpusFile))
	if err := os.WriteFile(path, src, 0o644); err != nil {
		t.Fatal(err)
	}

	cfg := testConfig(t)
	if mutate != nil {
		mutate(&cfg)
	}
	a, err := New(context.Background(), cfg, Deps{}) // no Engine: the real vod engine
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { a.Close() })

	lib := catalog.Library{Name: "Films", Kind: catalog.KindMovies, RootPath: root}
	if err := a.Store.CreateLibrary(context.Background(), &lib); err != nil {
		t.Fatal(err)
	}
	return a, lib, path
}

// scanOnce scans the library through the app's scheduler and waits for the job
// (the walk and every probe) to finish.
func scanOnce(t *testing.T, a *App, libraryID string) scan.Result {
	t.Helper()
	ctx := context.Background()
	job, _, err := a.Scans.Start(ctx, libraryID, "")
	if err != nil {
		t.Fatal(err)
	}
	deadline := time.Now().Add(30 * time.Second)
	for {
		job, err = a.Tasks.Store().GetJob(ctx, job.ID)
		if err != nil {
			t.Fatal(err)
		}
		if !job.State.Active() {
			break
		}
		if time.Now().After(deadline) {
			t.Fatalf("scan job still %s after 30s", job.State)
		}
		time.Sleep(5 * time.Millisecond)
	}
	if job.State != tasks.JobCompleted {
		t.Fatalf("scan job %s: %s", job.State, job.Error)
	}
	res, err := scan.JobResult(ctx, a.Tasks.Store(), job)
	if err != nil {
		t.Fatal(err)
	}
	return res
}

func httpGet(t *testing.T, u string) (int, []byte) {
	t.Helper()
	resp, err := http.Get(u)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(resp.Body)
	if err != nil {
		t.Fatal(err)
	}
	return resp.StatusCode, body
}

// firstURI returns the first non-comment, non-blank line of an HLS playlist.
func firstURI(playlist []byte) string {
	for _, line := range strings.Split(string(playlist), "\n") {
		if line = strings.TrimSpace(line); line != "" && !strings.HasPrefix(line, "#") {
			return line
		}
	}
	return ""
}

var mapURI = regexp.MustCompile(`#EXT-X-MAP:[^\n]*URI="([^"]+)"`)

func resolve(t *testing.T, base, ref string) string {
	t.Helper()
	b, err := url.Parse(base)
	if err != nil {
		t.Fatal(err)
	}
	r, err := url.Parse(ref)
	if err != nil {
		t.Fatal(err)
	}
	return b.ResolveReference(r).String()
}

// TestRealEngineServesScannedFiles is the contract test from
// the vod integration rules (kownip docs/vod-integration.md): scan -> probe -> choose a target -> fetch the manifest
// -> fetch the first segment, with the real vod engine over real files.
func TestRealEngineServesScannedFiles(t *testing.T) {
	for _, file := range []string{"avc_aac.mp4", "avc_aac_2audio.mp4", "tiny_3s.mp4", "avc_aac.mkv", "vp9_opus.mkv"} {
		t.Run(file, func(t *testing.T) {
			ctx := context.Background()
			a, lib, path := realApp(t, file)

			// Scan: the file is probed by the real engine and stored.
			res := scanOnce(t, a, lib.ID)
			if res.Added != 1 || len(res.Failed) != 0 {
				t.Fatalf("scan result = %+v", res)
			}
			files, err := a.Store.ListVideoFiles(ctx, lib.ID)
			if err != nil || len(files) != 1 {
				t.Fatalf("video files = %+v, %v", files, err)
			}
			vf := files[0]
			if vf.ProbedAt.IsZero() || vf.Container == "" || vf.DurationMS <= 0 {
				t.Errorf("probe result not stored: %+v", vf)
			}
			var info vodengine.MediaInfo
			if err := json.Unmarshal(vf.MediaInfo, &info); err != nil || info.ID != vf.ID {
				t.Fatalf("stored MediaInfo: id %q (want %q), %v", info.ID, vf.ID, err)
			}
			tracks, err := a.Store.ListTracks(ctx, vf.ID)
			if err != nil || len(tracks) != len(info.Tracks) || len(tracks) == 0 {
				t.Fatalf("tracks = %d, MediaInfo has %d, %v", len(tracks), len(info.Tracks), err)
			}

			// Choose a target the engine says it can serve.
			var target vodengine.Target
			for _, tg := range targets {
				if v, err := a.Engine.CanServe(&info, tg); err == nil && v.OK {
					target = tg
					break
				}
			}
			if target.Protocol == "" {
				t.Fatalf("no candidate target can serve %s", file)
			}
			loc, err := a.Engine.Location(vf.ID, target)
			if err != nil {
				t.Fatal(err)
			}
			t.Logf("%s served as %s/%s: %s", file, target.Protocol, target.Packager, loc)

			// Mount the engine's handler the way the server will.
			mux := http.NewServeMux()
			mux.Handle("/video/", http.StripPrefix("/video", a.Engine.Handler()))
			srv := httptest.NewServer(mux)
			defer srv.Close()
			manifest := srv.URL + "/video/" + loc

			status, body := httpGet(t, manifest)
			if status != http.StatusOK || len(body) == 0 {
				t.Fatalf("GET %s = %d, %d bytes", loc, status, len(body))
			}
			switch target.Protocol {
			case vodengine.ProtocolHLS:
				if !strings.HasPrefix(string(body), "#EXTM3U") {
					t.Fatalf("master is not an HLS playlist: %.60q", body)
				}
				variant := resolve(t, manifest, firstURI(body))
				status, media := httpGet(t, variant)
				if status != http.StatusOK || !strings.HasPrefix(string(media), "#EXTM3U") {
					t.Fatalf("variant playlist = %d %.60q", status, media)
				}
				if m := mapURI.FindSubmatch(media); m != nil {
					if status, init := httpGet(t, resolve(t, variant, string(m[1]))); status != http.StatusOK || len(init) == 0 {
						t.Errorf("init segment = %d, %d bytes", status, len(init))
					}
				}
				seg := firstURI(media)
				if seg == "" {
					t.Fatal("media playlist lists no segments")
				}
				if status, data := httpGet(t, resolve(t, variant, seg)); status != http.StatusOK || len(data) == 0 {
					t.Errorf("first segment = %d, %d bytes", status, len(data))
				}
			case vodengine.ProtocolDASH:
				if !strings.Contains(string(body), "<MPD") {
					t.Fatalf("manifest is not a DASH MPD: %.60q", body)
				}
			}

			// Unchanged on disk: a rescan does nothing.
			if again := scanOnce(t, a, lib.ID); again.Unchanged != 1 {
				t.Errorf("rescan result = %+v, want 1 unchanged", again)
			}

			// Removed from disk: the rescan flags it and invalidates vod's
			// cache, so the stream stops being served at once, not after
			// vod's revalidation window.
			if err := os.Remove(path); err != nil {
				t.Fatal(err)
			}
			if gone := scanOnce(t, a, lib.ID); gone.Removed != 1 {
				t.Fatalf("rescan after removal = %+v, want 1 removed", gone)
			}
			if status, _ := httpGet(t, manifest); status != http.StatusNotFound {
				t.Errorf("GET after removal = %d, want 404", status)
			}
		})
	}
}

// testConfig is a valid configuration over a fresh data directory.
func testConfig(t *testing.T) config.Config {
	t.Helper()
	dataDir := t.TempDir()
	return config.Config{
		HTTPAddr: ":8080", DataDir: dataDir, DBDriver: "sqlite",
		DBDSN:    filepath.Join(dataDir, "moss.db"),
		LogLevel: "info", SigningKey: secrets.New("k"),
	}
}

// probeInfo reads one of the canned MediaInfo fixtures the stub tests use.
func probeInfo(t *testing.T, id string) *vodengine.MediaInfo {
	t.Helper()
	probes, err := stub.LoadProbeDir("../../testdata/probe")
	if err != nil {
		t.Fatal(err)
	}
	info, ok := probes[id]
	if !ok {
		t.Fatalf("no probe fixture %q", id)
	}
	return info
}

func TestTranscodingOffByDefault(t *testing.T) {
	a, err := New(context.Background(), testConfig(t), Deps{})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { a.Close() })

	if a.Config.FFmpegPath != "" {
		t.Errorf("FFmpegPath = %q, want empty", a.Config.FFmpegPath)
	}
	if caps := a.Engine.Capabilities(); caps.Transcode != nil {
		t.Errorf("Capabilities().Transcode = %+v without ffmpeg, want nil", caps.Transcode)
	}

	info := probeInfo(t, "avc_aac.mp4")
	transcode := vodengine.Target{
		Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerMPEGTS,
		Video: 1, Audio: 1,
		Transcode: &vodengine.TranscodeSpec{VideoCodec: "h264", MaxHeight: 720},
	}
	verdict, err := a.Engine.CanServe(info, transcode)
	if err != nil {
		t.Fatal(err)
	}
	if verdict.OK {
		t.Errorf("transcode verdict = %+v without ffmpeg, want refused", verdict)
	}
	for _, tv := range verdict.Tracks {
		if tv.Reason != vodengine.ReasonTranscodeUnavailable {
			t.Errorf("track %d reason = %q, want %q", tv.Index, tv.Reason, vodengine.ReasonTranscodeUnavailable)
		}
	}

	remux, err := a.Engine.CanServe(info, vodengine.Target{
		Protocol: vodengine.ProtocolHLS, Packager: vodengine.PackagerMPEGTS,
	})
	if err != nil {
		t.Fatal(err)
	}
	if !remux.OK || remux.Mode != vodengine.ModeRemux {
		t.Errorf("remux verdict = %+v, want OK in remux mode", remux)
	}
}

func TestNewFailsOnMissingFFmpeg(t *testing.T) {
	cfg := testConfig(t)
	cfg.FFmpegPath = filepath.Join(t.TempDir(), "no-such-ffmpeg")
	_, err := New(context.Background(), cfg, Deps{})
	if err == nil {
		t.Fatal("New accepted a missing ffmpeg binary")
	}
	if !strings.Contains(err.Error(), "ffmpeg") {
		t.Errorf("error = %v, want it to name ffmpeg", err)
	}
}

// TestTranscodeContract runs the same transcode checks against the stub and
// the real vod engine. The real half skips when ffmpeg is not installed; it
// needs no corpus because Capabilities, CanServe and Location are pure.
func TestTranscodeContract(t *testing.T) {
	info := probeInfo(t, "avc_aac.mp4")

	t.Run("stub", func(t *testing.T) {
		checkTranscodeContract(t, stub.New(nil), info)
	})

	t.Run("real engine", func(t *testing.T) {
		ffmpeg, err := exec.LookPath("ffmpeg")
		if err != nil {
			t.Skip("ffmpeg is not installed; transcode capabilities need it")
		}
		cfg := testConfig(t)
		cfg.FFmpegPath = ffmpeg
		cfg.TranscodeWorkDir = filepath.Join(t.TempDir(), "transcode")
		cfg.TranscodeMaxConcurrent = 2
		a, err := New(context.Background(), cfg, Deps{})
		if err != nil {
			t.Skipf("ffmpeg %s cannot run vod transcoding: %v", ffmpeg, err)
		}
		t.Cleanup(func() { a.Close() })
		checkTranscodeContract(t, a.Engine, info)
	})
}

func checkTranscodeContract(t *testing.T, engine vodengine.Engine, info *vodengine.MediaInfo) {
	t.Helper()
	caps := engine.Capabilities()
	if caps.Transcode == nil {
		t.Fatal("Capabilities().Transcode is nil")
	}
	if len(caps.Transcode.Targets) == 0 {
		t.Fatal("Capabilities().Transcode advertises no targets")
	}
	if !contains(caps.Transcode.VideoCodecs, "h264") {
		t.Errorf("VideoCodecs = %v, want h264", caps.Transcode.VideoCodecs)
	}
	rows := 0
	for _, entry := range caps.Entries {
		if entry.Mode == vodengine.ModeTranscode {
			rows++
		}
	}
	if rows == 0 {
		t.Error("Capabilities().Entries has no transcode rows")
	}

	video, audio := firstTrackNumber(info, vodengine.TrackVideo), firstTrackNumber(info, vodengine.TrackAudio)
	for _, advertised := range caps.Transcode.Targets {
		target := advertised
		target.Video, target.Audio = video, audio
		target.Transcode = &vodengine.TranscodeSpec{VideoCodec: "h264", MaxHeight: 720}

		verdict, err := engine.CanServe(info, target)
		if err != nil {
			t.Errorf("%s/%s: CanServe: %v", target.Protocol, target.Packager, err)
			continue
		}
		if !verdict.OK || verdict.Mode != vodengine.ModeTranscode {
			t.Errorf("%s/%s: verdict = %+v, want OK in transcode mode", target.Protocol, target.Packager, verdict)
			continue
		}
		transcoded := 0
		for _, tv := range verdict.Tracks {
			if tv.Served && tv.Mode == vodengine.ModeTranscode {
				transcoded++
			}
		}
		if transcoded == 0 {
			t.Errorf("%s/%s: no track verdict is a transcode", target.Protocol, target.Packager)
		}

		loc, err := engine.Location(info.ID, target)
		if err != nil {
			t.Errorf("%s/%s: Location: %v", target.Protocol, target.Packager, err)
			continue
		}
		if !strings.Contains(loc, "-q") || !strings.HasSuffix(loc, ".m3u8") {
			t.Errorf("%s/%s: Location = %q, want an HLS path with a -q token", target.Protocol, target.Packager, loc)
		}
	}
}

func firstTrackNumber(info *vodengine.MediaInfo, typ vodengine.TrackType) int {
	for _, track := range info.Tracks {
		if track.Type == typ {
			return track.Number
		}
	}
	return 0
}

func contains(values []string, want string) bool {
	for _, value := range values {
		if value == want {
			return true
		}
	}
	return false
}

func TestNewBuildsAndClosesTheRealEngine(t *testing.T) {
	a, _, _ := realApp(t, "avc_aac.mp4")
	if a.Engine == nil || !a.ownsEngine {
		t.Fatalf("Engine = %v, owned = %v; want a real engine owned by the App", a.Engine, a.ownsEngine)
	}
	if len(a.Engine.Capabilities().Entries) == 0 {
		t.Error("the real engine advertises no capabilities")
	}
	if err := a.Close(); err != nil {
		t.Errorf("Close: %v", err)
	}
}
