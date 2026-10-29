package app

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"log/slog"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kownip/moss/internal/admin/settings"
	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/secrets"
)

// workDirConfig is a file-backed config, so a second App sees the first one's
// stored settings.
func workDirConfig(dataDir string) config.Config {
	return config.Config{
		HTTPAddr:         ":8080",
		DataDir:          dataDir,
		DBDriver:         "sqlite",
		DBDSN:            filepath.Join(dataDir, "moss.db"),
		LogLevel:         "info",
		SigningKey:       secrets.New("signing-key"),
		TranscodeWorkDir: filepath.Join(dataDir, "transcode"),
	}
}

func newWorkDirApp(t *testing.T, cfg config.Config) *App {
	t.Helper()
	return newWorkDirAppLogged(t, cfg, slog.New(slog.NewTextHandler(io.Discard, nil)))
}

func newWorkDirAppLogged(t *testing.T, cfg config.Config, logger *slog.Logger) *App {
	t.Helper()
	a, err := New(context.Background(), cfg, Deps{
		Engine: fakeEngine{},
		Logger: logger,
	})
	if err != nil {
		t.Fatal(err)
	}
	return a
}

func TestTranscodeWorkDirPersistsAcrossRestart(t *testing.T) {
	dataDir := t.TempDir()
	cfg := workDirConfig(dataDir)
	ctx := context.Background()

	first := newWorkDirApp(t, cfg)
	work := filepath.Join(t.TempDir(), "segments")
	raw, err := json.Marshal(work)
	if err != nil {
		t.Fatal(err)
	}
	resolved, err := first.Settings.Patch(ctx, map[string]json.RawMessage{
		"MOSS_TRANSCODE_WORK_DIR": raw,
	})
	if err != nil {
		t.Fatal(err)
	}
	stored := workDirSetting(t, resolved)
	if stored.Source != config.SourceStored || !stored.RestartRequired {
		t.Fatalf("after patch: source %v, restart_required %v", stored.Source, stored.RestartRequired)
	}
	if first.Config.TranscodeWorkDir != cfg.TranscodeWorkDir {
		t.Errorf("running dir changed to %q before a restart", first.Config.TranscodeWorkDir)
	}
	if err := first.Close(); err != nil {
		t.Fatal(err)
	}

	second := newWorkDirApp(t, cfg)
	t.Cleanup(func() { _ = second.Close() })
	if second.Config.TranscodeWorkDir != stored.Value.String {
		t.Errorf("restarted with %q, want the stored %q", second.Config.TranscodeWorkDir, stored.Value.String)
	}
	current, err := second.Settings.Get(ctx)
	if err != nil {
		t.Fatal(err)
	}
	got := workDirSetting(t, current)
	if got.Source != config.SourceStored || got.RestartRequired {
		t.Errorf("after restart: source %v, restart_required %v", got.Source, got.RestartRequired)
	}
}

func TestTranscodeWorkDirRefusesLibraryRoot(t *testing.T) {
	cfg := workDirConfig(t.TempDir())
	a := newWorkDirApp(t, cfg)
	t.Cleanup(func() { _ = a.Close() })

	root := filepath.Join(t.TempDir(), "films")
	lib := catalog.Library{Name: "Films", Kind: catalog.KindMovies, RootPath: root}
	if err := a.Store.CreateLibrary(context.Background(), &lib); err != nil {
		t.Fatal(err)
	}

	raw, err := json.Marshal(filepath.Join(root, "cache"))
	if err != nil {
		t.Fatal(err)
	}
	_, err = a.Settings.Patch(context.Background(), map[string]json.RawMessage{
		"MOSS_TRANSCODE_WORK_DIR": raw,
	})
	if err == nil {
		t.Fatal("a work dir inside a library root was accepted")
	}
}

func workDirSetting(t *testing.T, resolved []config.Resolved) config.Resolved {
	t.Helper()
	for _, r := range resolved {
		if r.Key == "MOSS_TRANSCODE_WORK_DIR" {
			return r
		}
	}
	t.Fatal("MOSS_TRANSCODE_WORK_DIR missing")
	return config.Resolved{}
}

// patchWorkDir stores raw as the work dir through the settings API, which
// creates it.
func patchWorkDir(t *testing.T, a *App, raw string) {
	t.Helper()
	body, err := json.Marshal(raw)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := a.Settings.Patch(context.Background(), map[string]json.RawMessage{
		"MOSS_TRANSCODE_WORK_DIR": body,
	}); err != nil {
		t.Fatal(err)
	}
}

func TestUnusableStoredWorkDirFallsBack(t *testing.T) {
	tests := []struct {
		name   string
		mutate func(t *testing.T, a *App, work string)
		reason string
	}{
		{
			name: "relative path",
			mutate: func(t *testing.T, a *App, work string) {
				if err := settings.NewStore(a.DB).Apply(context.Background(),
					map[string]string{"MOSS_TRANSCODE_WORK_DIR": "transcode"}, nil); err != nil {
					t.Fatal(err)
				}
			},
			reason: "absolute path",
		},
		{
			name: "file in place of the directory",
			mutate: func(t *testing.T, a *App, work string) {
				if err := os.RemoveAll(work); err != nil {
					t.Fatal(err)
				}
				if err := os.WriteFile(work, []byte("x"), 0o600); err != nil {
					t.Fatal(err)
				}
			},
			reason: "is not a directory",
		},
		{
			name: "non-empty directory vod did not create",
			mutate: func(t *testing.T, a *App, work string) {
				if err := os.WriteFile(filepath.Join(work, "notes.txt"), []byte("x"), 0o600); err != nil {
					t.Fatal(err)
				}
			},
			reason: "not empty",
		},
		{
			name: "directory inside a library root",
			mutate: func(t *testing.T, a *App, work string) {
				lib := catalog.Library{Name: "Films", Kind: catalog.KindMovies, RootPath: filepath.Dir(work)}
				if err := a.Store.CreateLibrary(context.Background(), &lib); err != nil {
					t.Fatal(err)
				}
			},
			reason: "inside a library root",
		},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			ctx := context.Background()
			cfg := workDirConfig(t.TempDir())
			work := filepath.Join(t.TempDir(), "segments")

			first := newWorkDirApp(t, cfg)
			patchWorkDir(t, first, work)
			tt.mutate(t, first, work)
			if err := first.Close(); err != nil {
				t.Fatal(err)
			}

			var logs bytes.Buffer
			second := newWorkDirAppLogged(t, cfg, slog.New(slog.NewTextHandler(&logs, nil)))
			t.Cleanup(func() { _ = second.Close() })

			if second.Config.TranscodeWorkDir != cfg.TranscodeWorkDir {
				t.Errorf("restarted with %q, want the environment default %q", second.Config.TranscodeWorkDir, cfg.TranscodeWorkDir)
			}
			if out := logs.String(); !strings.Contains(out, "MOSS_TRANSCODE_WORK_DIR") || !strings.Contains(out, tt.reason) {
				t.Errorf("warning does not name the key and reason %q: %s", tt.reason, out)
			}
			current, err := second.Settings.Get(ctx)
			if err != nil {
				t.Fatal(err)
			}
			got := workDirSetting(t, current)
			if got.Source == config.SourceStored || got.RestartRequired {
				t.Errorf("after restart: source %v, restart_required %v", got.Source, got.RestartRequired)
			}
			stored, err := settings.NewStore(second.DB).All(ctx)
			if err != nil {
				t.Fatal(err)
			}
			if _, ok := stored["MOSS_TRANSCODE_WORK_DIR"]; !ok {
				t.Error("the stored row was deleted")
			}
		})
	}
}

func TestStoredWorkDirWithVodMarkerIsAdopted(t *testing.T) {
	cfg := workDirConfig(t.TempDir())
	work := filepath.Join(t.TempDir(), "segments")

	first := newWorkDirApp(t, cfg)
	patchWorkDir(t, first, work)
	// The stored path is resolved, which on macOS differs from the temp dir.
	resolved, err := filepath.EvalSymlinks(work)
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(work, ".vod-transcode"), []byte("x"), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(work, "segment"), []byte("x"), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := first.Close(); err != nil {
		t.Fatal(err)
	}

	var logs bytes.Buffer
	second := newWorkDirAppLogged(t, cfg, slog.New(slog.NewTextHandler(&logs, nil)))
	t.Cleanup(func() { _ = second.Close() })

	if second.Config.TranscodeWorkDir != resolved {
		t.Errorf("restarted with %q, want the stored %q", second.Config.TranscodeWorkDir, resolved)
	}
	if strings.Contains(logs.String(), "MOSS_TRANSCODE_WORK_DIR") {
		t.Errorf("a marked directory was reported: %s", logs.String())
	}
}
