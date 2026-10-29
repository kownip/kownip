package settings

import (
	"context"
	"encoding/json"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/config"
)

type fakeLibraries struct {
	roots []string
}

func (f fakeLibraries) RootPaths(context.Context) ([]string, error) { return f.roots, nil }

// newWorkDirService builds a service whose process runs with running as its
// work dir and whose libraries are roots.
func newWorkDirService(t *testing.T, running string, roots ...string) (*Service, *fakeStore) {
	t.Helper()
	cfg := testConfig()
	cfg.TranscodeWorkDir = running
	store := newFakeStore(nil)
	opts := Options{RunningWorkDir: running}
	if roots != nil {
		opts.Libraries = fakeLibraries{roots: roots}
	}
	return NewService(cfg, store, &fakeApplier{}, opts), store
}

// realPath returns path with every symlink resolved, which is the form a stored
// work dir takes on macOS, where the temp dir sits behind a symlink.
func realPath(t *testing.T, path string) string {
	t.Helper()
	real, err := filepath.EvalSymlinks(path)
	if err != nil {
		t.Fatal(err)
	}
	return real
}

// workDirResolved returns the work dir setting from a Patch or Get result.
func workDirResolved(t *testing.T, resolved []config.Resolved) config.Resolved {
	t.Helper()
	for _, r := range resolved {
		if r.Key == workDirKey {
			return r
		}
	}
	t.Fatalf("%s missing from result", workDirKey)
	return config.Resolved{}
}

func TestWorkDirIsWritableInList(t *testing.T) {
	h, _, _ := newTestHandler(t)
	rec := httptest.NewRecorder()
	req := httptest.NewRequest("GET", "/api/v1/admin/config", nil)
	api.Handle(h.get, nil).ServeHTTP(rec, req)

	items := configResponse(t, rec.Body.Bytes(), rec.Code)
	item := findSetting(items, workDirKey)
	if item == nil {
		t.Fatalf("%s missing", workDirKey)
	}
	if item["writable"] != true {
		t.Errorf("writable = %v, want true", item["writable"])
	}
}

func TestWorkDirPatchCreatesResolvesAndStores(t *testing.T) {
	base := t.TempDir()
	svc, store := newWorkDirService(t, filepath.Join(base, "running"))
	want := filepath.Join(realPath(t, base), "cache")

	resolved, err := svc.Patch(context.Background(), map[string]json.RawMessage{
		workDirKey: rawJSON(t, filepath.Join(base, "cache")),
	})
	if err != nil {
		t.Fatal(err)
	}

	info, err := os.Stat(want)
	if err != nil {
		t.Fatalf("directory not created: %v", err)
	}
	if !info.IsDir() || info.Mode().Perm() != 0o700 {
		t.Errorf("created %v with mode %v, want a directory with 0700", info.IsDir(), info.Mode().Perm())
	}
	got := workDirResolved(t, resolved)
	if got.Source != config.SourceStored || got.Value.String != want {
		t.Errorf("work dir = %q (source %v), want %q stored", got.Value.String, got.Source, want)
	}
	if !got.RestartRequired {
		t.Error("restart_required = false, want true: the process still uses its old dir")
	}
	if store.values[workDirKey] != want {
		t.Errorf("stored %q, want the resolved path %q", store.values[workDirKey], want)
	}
}

func TestWorkDirPatchResolvesSymlinksAndDotDot(t *testing.T) {
	tests := []struct {
		name  string
		setup func(t *testing.T, base string) (input, want string)
	}{
		{
			name: "symlink to an existing directory",
			setup: func(t *testing.T, base string) (string, string) {
				target := filepath.Join(base, "real")
				if err := os.Mkdir(target, 0o700); err != nil {
					t.Fatal(err)
				}
				link := filepath.Join(base, "link")
				if err := os.Symlink(target, link); err != nil {
					t.Fatal(err)
				}
				return link, realPath(t, target)
			},
		},
		{
			name: "dot-dot through a symlink",
			setup: func(t *testing.T, base string) (string, string) {
				target := filepath.Join(base, "real", "inner")
				if err := os.MkdirAll(target, 0o700); err != nil {
					t.Fatal(err)
				}
				link := filepath.Join(base, "link")
				if err := os.Symlink(target, link); err != nil {
					t.Fatal(err)
				}
				// link/.. is real, not base, because the link is resolved first.
				// The input is built unclean on purpose: filepath.Join would
				// apply ".." lexically before the code under test sees it.
				return link + "/../cache", filepath.Join(realPath(t, base), "real", "cache")
			},
		},
		{
			name: "dot-dot in a missing path",
			setup: func(t *testing.T, base string) (string, string) {
				if err := os.Mkdir(filepath.Join(base, "real"), 0o700); err != nil {
					t.Fatal(err)
				}
				return base + "/real/../cache", filepath.Join(realPath(t, base), "cache")
			},
		},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			base := t.TempDir()
			input, want := tc.setup(t, base)
			svc, _ := newWorkDirService(t, filepath.Join(base, "running"))

			resolved, err := svc.Patch(context.Background(), map[string]json.RawMessage{
				workDirKey: rawJSON(t, input),
			})
			if err != nil {
				t.Fatal(err)
			}
			if got := workDirResolved(t, resolved).Value.String; got != want {
				t.Errorf("stored %q, want %q", got, want)
			}
		})
	}
}

func TestWorkDirPatchRejectsBadPaths(t *testing.T) {
	tests := []struct {
		name   string
		setup  func(t *testing.T, base string) (path string, roots []string)
		reason string
	}{
		{
			name: "relative path",
			setup: func(t *testing.T, base string) (string, []string) {
				return "transcode", nil
			},
			reason: "absolute path",
		},
		{
			name: "empty path",
			setup: func(t *testing.T, base string) (string, []string) {
				return "", nil
			},
			reason: "absolute path",
		},
		{
			name: "parent is a file",
			setup: func(t *testing.T, base string) (string, []string) {
				file := filepath.Join(base, "file")
				writeFile(t, file)
				return filepath.Join(file, "cache"), nil
			},
			reason: "cannot resolve the path",
		},
		{
			name: "missing under a read-only directory",
			setup: func(t *testing.T, base string) (string, []string) {
				if os.Geteuid() == 0 {
					t.Skip("root ignores directory permissions")
				}
				locked := filepath.Join(base, "locked")
				if err := os.Mkdir(locked, 0o500); err != nil {
					t.Fatal(err)
				}
				t.Cleanup(func() { _ = os.Chmod(locked, 0o700) })
				return filepath.Join(locked, "cache"), nil
			},
			reason: "cannot create the directory",
		},
		{
			name: "existing file",
			setup: func(t *testing.T, base string) (string, []string) {
				file := filepath.Join(base, "file")
				writeFile(t, file)
				return file, nil
			},
			reason: "not a directory",
		},
		{
			name: "non-empty directory",
			setup: func(t *testing.T, base string) (string, []string) {
				dir := filepath.Join(base, "full")
				if err := os.Mkdir(dir, 0o700); err != nil {
					t.Fatal(err)
				}
				writeFile(t, filepath.Join(dir, "keep.ts"))
				return dir, nil
			},
			reason: "not empty",
		},
		{
			name: "unwritable directory",
			setup: func(t *testing.T, base string) (string, []string) {
				if os.Geteuid() == 0 {
					t.Skip("root ignores directory permissions")
				}
				dir := filepath.Join(base, "locked")
				if err := os.Mkdir(dir, 0o500); err != nil {
					t.Fatal(err)
				}
				t.Cleanup(func() { _ = os.Chmod(dir, 0o700) })
				return dir, nil
			},
			reason: "not writable",
		},
		{
			name: "inside a library root",
			setup: func(t *testing.T, base string) (string, []string) {
				library := filepath.Join(base, "library")
				return filepath.Join(library, "cache"), []string{library}
			},
			reason: "inside a library root",
		},
		{
			name: "the library root itself",
			setup: func(t *testing.T, base string) (string, []string) {
				library := filepath.Join(base, "library")
				return library, []string{library}
			},
			reason: "inside a library root",
		},
		{
			name: "inside a library root reached through a symlink",
			setup: func(t *testing.T, base string) (string, []string) {
				library := filepath.Join(base, "library")
				if err := os.Mkdir(library, 0o700); err != nil {
					t.Fatal(err)
				}
				alias := filepath.Join(base, "alias")
				if err := os.Symlink(library, alias); err != nil {
					t.Fatal(err)
				}
				return filepath.Join(alias, "cache"), []string{library}
			},
			reason: "inside a library root",
		},
		{
			name: "contains a library root",
			setup: func(t *testing.T, base string) (string, []string) {
				library := filepath.Join(base, "library")
				return base, []string{library}
			},
			reason: "contain a library root",
		},
		{
			name: "library root whose spelling differs",
			setup: func(t *testing.T, base string) (string, []string) {
				library := filepath.Join(base, "library")
				return base + "/library/../library/cache", []string{library + string(filepath.Separator)}
			},
			reason: "inside a library root",
		},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			base := t.TempDir()
			path, roots := tc.setup(t, base)
			svc, store := newWorkDirService(t, filepath.Join(base, "running"), roots...)

			_, err := svc.Patch(context.Background(), map[string]json.RawMessage{
				workDirKey: rawJSON(t, path),
			})
			apiErr := wantAPIError(t, err, 400, "invalid_value")
			details, _ := apiErr.Details.(map[string]any)
			if reason, _ := details["reason"].(string); !strings.Contains(reason, tc.reason) {
				t.Errorf("reason = %q, want it to contain %q", reason, tc.reason)
			}
			if !strings.Contains(apiErr.Message, workDirKey) {
				t.Errorf("message %q does not name %s", apiErr.Message, workDirKey)
			}
			if _, stored := store.values[workDirKey]; stored {
				t.Error("a rejected path was stored")
			}
		})
	}
}

func TestWorkDirRejectedCreationLeavesNoDirectory(t *testing.T) {
	base := t.TempDir()
	library := filepath.Join(base, "library")
	svc, _ := newWorkDirService(t, filepath.Join(base, "running"), library)

	// The library check runs before anything is created.
	_, err := svc.Patch(context.Background(), map[string]json.RawMessage{
		workDirKey: rawJSON(t, filepath.Join(library, "a", "b")),
	})
	wantAPIError(t, err, 400, "invalid_value")
	if _, statErr := os.Stat(filepath.Join(library, "a")); statErr == nil {
		t.Error("a rejected path created directories")
	}
}

func TestWorkDirRestartRequiredFollowsRunningDir(t *testing.T) {
	base := t.TempDir()
	running := filepath.Join(base, "running")
	if err := os.Mkdir(running, 0o700); err != nil {
		t.Fatal(err)
	}
	svc, _ := newWorkDirService(t, running)
	ctx := context.Background()

	// The running dir is non-empty after a real run, yet naming it again is
	// accepted and needs no restart.
	writeFile(t, filepath.Join(running, "seg-1.ts"))
	resolved, err := svc.Patch(ctx, map[string]json.RawMessage{workDirKey: rawJSON(t, running)})
	if err != nil {
		t.Fatal(err)
	}
	if got := workDirResolved(t, resolved); got.RestartRequired || got.Source != config.SourceStored {
		t.Errorf("same dir: restart_required = %v, source = %v", got.RestartRequired, got.Source)
	}

	other := filepath.Join(base, "other")
	resolved, err = svc.Patch(ctx, map[string]json.RawMessage{workDirKey: rawJSON(t, other)})
	if err != nil {
		t.Fatal(err)
	}
	if got := workDirResolved(t, resolved); !got.RestartRequired {
		t.Error("new dir: restart_required = false, want true")
	}
}

func TestWorkDirResetFallsBackToEnvThenDefault(t *testing.T) {
	base := t.TempDir()
	running := filepath.Join(base, "running")
	ctx := context.Background()

	t.Run("default", func(t *testing.T) {
		svc, _ := newWorkDirService(t, running)
		if _, err := svc.Patch(ctx, map[string]json.RawMessage{workDirKey: rawJSON(t, filepath.Join(base, "x"))}); err != nil {
			t.Fatal(err)
		}
		resolved, err := svc.Patch(ctx, map[string]json.RawMessage{workDirKey: json.RawMessage("null")})
		if err != nil {
			t.Fatal(err)
		}
		got := workDirResolved(t, resolved)
		if got.Source != config.SourceDefault || got.Value.String != running || got.RestartRequired {
			t.Errorf("reset = %+v, want the default %q with no restart", got, running)
		}
	})

	t.Run("env", func(t *testing.T) {
		// The process was started with the env value, so it is the configuration.
		svc, _ := newWorkDirService(t, "/env/moss-transcode")
		svc.withEnvLookup(func(key string) (string, bool) {
			if key == workDirKey {
				return "/env/moss-transcode", true
			}
			return "", false
		})
		if _, err := svc.Patch(ctx, map[string]json.RawMessage{workDirKey: rawJSON(t, filepath.Join(base, "x"))}); err != nil {
			t.Fatal(err)
		}
		resolved, err := svc.Patch(ctx, map[string]json.RawMessage{workDirKey: json.RawMessage("null")})
		if err != nil {
			t.Fatal(err)
		}
		got := workDirResolved(t, resolved)
		if got.Source != config.SourceEnv || got.Value.String != "/env/moss-transcode" {
			t.Errorf("reset = %+v, want the env value", got)
		}
	})
}

func TestWorkDirRelativeDefaultIsNotARestart(t *testing.T) {
	// The default is <data dir>/transcode, which is relative when the data dir
	// is. The running dir and the same value must still compare equal.
	t.Chdir(t.TempDir())
	cwd, err := os.Getwd()
	if err != nil {
		t.Fatal(err)
	}
	svc, store := newWorkDirService(t, filepath.Join("data", "transcode"))
	// The same directory stored under its absolute spelling.
	store.values[workDirKey] = filepath.Join(cwd, "data", "transcode")
	resolved, err := svc.Get(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if got := workDirResolved(t, resolved); got.RestartRequired {
		t.Errorf("restart_required = true for the running relative dir: %+v", got)
	}
}

func TestWorkDirSourceWithoutStoredValue(t *testing.T) {
	running := filepath.Join(t.TempDir(), "transcode")
	svc, _ := newWorkDirService(t, running)
	resolved, err := svc.Get(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	got := workDirResolved(t, resolved)
	if got.Source != config.SourceDefault || got.Value.String != running || got.RestartRequired {
		t.Errorf("get = %+v, want the default with no restart", got)
	}
}

func writeFile(t *testing.T, path string) {
	t.Helper()
	if err := os.WriteFile(path, []byte("x"), 0o600); err != nil {
		t.Fatal(err)
	}
}

func TestCheckStoredWorkDir(t *testing.T) {
	tests := []struct {
		name   string
		setup  func(t *testing.T, base string) (path string, roots []string)
		reason string // substring of the refusal; empty means accepted
	}{
		{
			name: "empty directory",
			setup: func(t *testing.T, base string) (string, []string) {
				dir := filepath.Join(base, "empty")
				mkdir(t, dir)
				return dir, nil
			},
		},
		{
			name: "missing directory",
			setup: func(t *testing.T, base string) (string, []string) {
				return filepath.Join(base, "new", "segments"), nil
			},
		},
		{
			name: "relative path",
			setup: func(t *testing.T, base string) (string, []string) {
				return "transcode", nil
			},
			reason: "absolute path",
		},
		{
			name: "file",
			setup: func(t *testing.T, base string) (string, []string) {
				file := filepath.Join(base, "file")
				writeFile(t, file)
				return file, nil
			},
			reason: "is not a directory",
		},
		{
			name: "non-empty directory vod did not create",
			setup: func(t *testing.T, base string) (string, []string) {
				dir := filepath.Join(base, "other")
				mkdir(t, dir)
				writeFile(t, filepath.Join(dir, "notes.txt"))
				return dir, nil
			},
			reason: "not empty",
		},
		{
			name: "non-empty directory carrying the vod marker",
			setup: func(t *testing.T, base string) (string, []string) {
				dir := filepath.Join(base, "used")
				mkdir(t, dir)
				writeFile(t, filepath.Join(dir, ".vod-transcode"))
				writeFile(t, filepath.Join(dir, "segment"))
				return dir, nil
			},
		},
		{
			name: "inside a library root",
			setup: func(t *testing.T, base string) (string, []string) {
				root := filepath.Join(base, "films")
				return filepath.Join(root, "cache"), []string{root}
			},
			reason: "inside a library root",
		},
		{
			name: "containing a library root",
			setup: func(t *testing.T, base string) (string, []string) {
				return base, []string{filepath.Join(base, "films")}
			},
			reason: "contain a library root",
		},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			base := realPath(t, t.TempDir())
			path, roots := tt.setup(t, base)
			err := CheckStoredWorkDir(path, roots)
			if tt.reason == "" {
				if err != nil {
					t.Fatalf("refused: %v", err)
				}
				return
			}
			if err == nil || !strings.Contains(err.Error(), tt.reason) {
				t.Fatalf("err = %v, want one containing %q", err, tt.reason)
			}
		})
	}
}

func TestCheckStoredWorkDirLeavesNothingBehind(t *testing.T) {
	base := realPath(t, t.TempDir())
	dir := filepath.Join(base, "new", "segments")
	if err := CheckStoredWorkDir(dir, nil); err != nil {
		t.Fatalf("refused: %v", err)
	}
	if _, err := os.Stat(filepath.Join(base, "new")); !os.IsNotExist(err) {
		t.Errorf("check left %s behind: %v", filepath.Join(base, "new"), err)
	}
}

func mkdir(t *testing.T, path string) {
	t.Helper()
	if err := os.MkdirAll(path, 0o700); err != nil {
		t.Fatal(err)
	}
}
