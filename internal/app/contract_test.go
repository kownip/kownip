package app

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/scan"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/jobs"
	"github.com/kownip/moss/internal/platform/secrets"
	"github.com/kownip/moss/internal/vodengine"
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
	t.Helper()
	src, err := os.ReadFile(filepath.Join(corpusDir, corpusFile))
	if err != nil {
		t.Skipf("corpus file missing (%v); generate it with: make -C ../vod/tests corpus", err)
	}
	root, dataDir := t.TempDir(), t.TempDir()
	path := filepath.Join(root, "Tiny Film (2020)"+filepath.Ext(corpusFile))
	if err := os.WriteFile(path, src, 0o644); err != nil {
		t.Fatal(err)
	}

	a, err := New(context.Background(), config.Config{
		HTTPAddr: ":8080", DataDir: dataDir, DBDriver: "sqlite",
		DBDSN:    filepath.Join(dataDir, "moss.db"),
		LogLevel: "info", SigningKey: secrets.New("k"),
	}, Deps{}) // no Engine: the real vod engine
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

func scanOnce(t *testing.T, a *App, libraryID string) scan.Job {
	t.Helper()
	j, err := a.Scans.Start(context.Background(), libraryID)
	if err != nil {
		t.Fatal(err)
	}
	waitUntil(t, "scan", func() bool { g, _ := a.Scans.Get(j.ID); return g.State != jobs.StateRunning })
	done, _ := a.Scans.Get(j.ID)
	if done.State != jobs.StateSucceeded {
		t.Fatalf("scan job = %+v", done)
	}
	return done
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
// docs/vod-contract.md: scan -> probe -> choose a target -> fetch the manifest
// -> fetch the first segment, with the real vod engine over real files.
func TestRealEngineServesScannedFiles(t *testing.T) {
	for _, file := range []string{"avc_aac.mp4", "avc_aac_2audio.mp4", "tiny_3s.mp4", "avc_aac.mkv", "vp9_opus.mkv"} {
		t.Run(file, func(t *testing.T) {
			ctx := context.Background()
			a, lib, path := realApp(t, file)

			// Scan: the file is probed by the real engine and stored.
			job := scanOnce(t, a, lib.ID)
			if job.Result.Added != 1 || len(job.Result.Failed) != 0 {
				t.Fatalf("scan result = %+v", job.Result)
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
			if again := scanOnce(t, a, lib.ID); again.Result.Unchanged != 1 {
				t.Errorf("rescan result = %+v, want 1 unchanged", again.Result)
			}

			// Removed from disk: the rescan flags it and invalidates vod's
			// cache, so the stream stops being served at once, not after
			// vod's revalidation window.
			if err := os.Remove(path); err != nil {
				t.Fatal(err)
			}
			if gone := scanOnce(t, a, lib.ID); gone.Result.Removed != 1 {
				t.Fatalf("rescan after removal = %+v, want 1 removed", gone.Result)
			}
			if status, _ := httpGet(t, manifest); status != http.StatusNotFound {
				t.Errorf("GET after removal = %d, want 404", status)
			}
		})
	}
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
