package app

import (
	"context"
	"encoding/json"
	"io"
	"log/slog"
	"path/filepath"
	"testing"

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
	a, err := New(context.Background(), cfg, Deps{
		Engine: fakeEngine{},
		Logger: slog.New(slog.NewTextHandler(io.Discard, nil)),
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
