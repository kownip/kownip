package main

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"syscall"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/secrets"
)

func TestIsLoopback(t *testing.T) {
	tests := map[string]bool{
		"127.0.0.1:8080":   true,
		"127.1.2.3:8080":   true,
		"[::1]:8080":       true,
		"localhost:8080":   true,
		"0.0.0.0:8080":     false,
		"[::]:8080":        false,
		":8080":            false,
		"192.168.1.5:8080": false,
		"example.com:80":   false,
		"not an address":   false,
	}
	for addr, want := range tests {
		if got := isLoopback(addr); got != want {
			t.Errorf("isLoopback(%q) = %v, want %v", addr, got, want)
		}
	}
}

func TestNewLoggerLevels(t *testing.T) {
	for level, wantDebug := range map[string]bool{"debug": true, "info": false, "warn": false, "error": false, "bogus": false} {
		var buf bytes.Buffer
		newLogger(level, &buf).Debug("d")
		if got := buf.Len() > 0; got != wantDebug {
			t.Errorf("level %q logs debug = %v, want %v", level, got, wantDebug)
		}
	}
	var buf bytes.Buffer
	newLogger("error", &buf).Warn("w")
	if buf.Len() != 0 {
		t.Error("level error logged a warning")
	}
}

type syncBuf struct {
	mu sync.Mutex
	b  bytes.Buffer
}

func (s *syncBuf) Write(p []byte) (int, error) { s.mu.Lock(); defer s.mu.Unlock(); return s.b.Write(p) }
func (s *syncBuf) String() string              { s.mu.Lock(); defer s.mu.Unlock(); return s.b.String() }

func testConfig(t *testing.T) config.Config {
	dir := t.TempDir()
	return config.Config{
		HTTPAddr: "127.0.0.1:0", DataDir: dir, DBDriver: "sqlite", DBDSN: filepath.Join(dir, "moss.db"),
		LogLevel: "info", SigningKey: secrets.New("k"),
	}
}

func TestServeWarnsOnNonLoopbackAndStopsOnCancel(t *testing.T) {
	ln, err := net.Listen("tcp", "0.0.0.0:0")
	if err != nil {
		t.Skipf("cannot listen on a wildcard address: %v", err)
	}
	logs := &syncBuf{}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() { done <- serve(ctx, testConfig(t), newLogger("info", logs), ln) }()

	waitFor(t, "the listening log line", func() bool { return strings.Contains(logs.String(), "moss listening") })
	if !strings.Contains(logs.String(), "no authentication") {
		t.Errorf("no warning for a non-loopback listener:\n%s", logs)
	}
	cancel()
	select {
	case err := <-done:
		if err != nil {
			t.Errorf("serve returned %v after cancel", err)
		}
	case <-time.After(10 * time.Second):
		t.Fatal("serve did not return after cancel")
	}
	if _, err := net.DialTimeout("tcp", ln.Addr().String(), 200*time.Millisecond); err == nil {
		t.Error("the port is still accepting connections after shutdown")
	}
}

func TestServeStaysQuietOnLoopback(t *testing.T) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	logs := &syncBuf{}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() { done <- serve(ctx, testConfig(t), newLogger("info", logs), ln) }()
	waitFor(t, "the listening log line", func() bool { return strings.Contains(logs.String(), "moss listening") })
	cancel()
	<-done
	if strings.Contains(logs.String(), "no authentication") {
		t.Errorf("warned about a loopback listener:\n%s", logs)
	}
}

func waitFor(t *testing.T, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(10 * time.Second)
	for !cond() {
		if time.Now().After(deadline) {
			t.Fatalf("timed out waiting for %s", what)
		}
		time.Sleep(10 * time.Millisecond)
	}
}

func freeAddr(t *testing.T) string {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	return ln.Addr().String()
}

// TestBinary builds the real program and runs it: configuration from the
// environment, HTTP over a real socket, and a clean exit on SIGTERM.
func TestBinary(t *testing.T) {
	if testing.Short() {
		t.Skip("builds the binary")
	}
	bin := filepath.Join(t.TempDir(), "moss")
	if out, err := exec.Command("go", "build", "-o", bin, ".").CombinedOutput(); err != nil {
		t.Fatalf("go build: %v\n%s", err, out)
	}

	t.Run("refuses to start without a signing key", func(t *testing.T) {
		cmd := exec.Command(bin)
		cmd.Env = []string{"MOSS_DATA_DIR=" + t.TempDir(), "PATH=" + os.Getenv("PATH")}
		out, err := cmd.CombinedOutput()
		var exit *exec.ExitError
		if err == nil || !errorsAs(err, &exit) || exit.ExitCode() == 0 {
			t.Fatalf("exited with %v, want a non-zero exit", err)
		}
		if !strings.Contains(string(out), "MOSS_SIGNING_KEY") {
			t.Errorf("the error does not name the missing setting:\n%s", out)
		}
	})

	t.Run("serves and shuts down cleanly", func(t *testing.T) {
		addr := freeAddr(t)
		root, dataDir := t.TempDir(), t.TempDir()
		stderr := &syncBuf{}
		cmd := exec.Command(bin)
		cmd.Env = []string{
			"MOSS_HTTP_ADDR=" + addr, "MOSS_DATA_DIR=" + dataDir, "MOSS_SIGNING_KEY=k",
			"MOSS_SETUP_CODE=binary-test-setup",
			"PATH=" + os.Getenv("PATH"),
		}
		cmd.Stderr = stderr
		if err := cmd.Start(); err != nil {
			t.Fatal(err)
		}
		exited := make(chan error, 1)
		go func() { exited <- cmd.Wait() }()
		t.Cleanup(func() { cmd.Process.Kill() })

		base := "http://" + addr
		waitFor(t, "the server to answer /healthz", func() bool {
			resp, err := http.Get(base + "/healthz")
			if err != nil {
				return false
			}
			resp.Body.Close()
			return resp.StatusCode == 200
		})

		resp, err := http.Post(base+"/api/v1/auth/setup", "application/json",
			strings.NewReader(`{"setup_code":"binary-test-setup","username":"admin","display_name":"Binary test","password":"correct horse battery"}`))
		if err != nil {
			t.Fatal(err)
		}
		body, _ := io.ReadAll(resp.Body)
		resp.Body.Close()
		var session struct {
			Token string `json:"token"`
		}
		if err := json.Unmarshal(body, &session); err != nil || resp.StatusCode != http.StatusOK || session.Token == "" {
			t.Fatalf("setup = %d %s (decode: %v)", resp.StatusCode, body, err)
		}
		req, err := http.NewRequest(http.MethodPost, base+"/api/v1/libraries",
			strings.NewReader(fmt.Sprintf(`{"name":"Films","kind":"movies","root_path":%q}`, root)))
		if err != nil {
			t.Fatal(err)
		}
		req.Header.Set("Content-Type", "application/json")
		req.Header.Set("Authorization", "Bearer "+session.Token)
		resp, err = http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		body, _ = io.ReadAll(resp.Body)
		resp.Body.Close()
		var lib map[string]any
		if json.Unmarshal(body, &lib); resp.StatusCode != 201 || lib["id"] == "" {
			t.Fatalf("create library = %d %s", resp.StatusCode, body)
		}
		if _, err := os.Stat(filepath.Join(dataDir, "moss.db")); err != nil {
			t.Errorf("the default database file was not created in the data dir: %v", err)
		}

		if err := cmd.Process.Signal(syscall.SIGTERM); err != nil {
			t.Fatal(err)
		}
		select {
		case err := <-exited:
			if err != nil {
				t.Errorf("exit after SIGTERM: %v\nstderr:\n%s", err, stderr)
			}
		case <-time.After(15 * time.Second):
			t.Fatalf("still running 15s after SIGTERM\nstderr:\n%s", stderr)
		}
		if !strings.Contains(stderr.String(), "shutting down") {
			t.Errorf("no shutdown log line:\n%s", stderr)
		}
	})
}

func errorsAs(err error, target **exec.ExitError) bool {
	e, ok := err.(*exec.ExitError)
	if ok {
		*target = e
	}
	return ok
}

func TestUseTempDataDir(t *testing.T) {
	t.Setenv("MOSS_DB_DRIVER", "")
	t.Setenv("MOSS_DB_DSN", "")
	dir, err := useTempDataDir()
	if err != nil {
		t.Fatal(err)
	}
	defer os.RemoveAll(dir)
	if got := os.Getenv("MOSS_DATA_DIR"); got != dir {
		t.Errorf("MOSS_DATA_DIR = %q, want %q", got, dir)
	}
	if _, err := os.Stat(dir); err != nil {
		t.Errorf("temporary directory: %v", err)
	}
}

func TestUseTempDataDirSigningKey(t *testing.T) {
	t.Setenv("MOSS_DB_DRIVER", "")
	t.Setenv("MOSS_DB_DSN", "")
	t.Setenv("MOSS_SIGNING_KEY_FILE", "")

	t.Setenv("MOSS_SIGNING_KEY", "")
	dir, err := useTempDataDir()
	if err != nil {
		t.Fatal(err)
	}
	os.RemoveAll(dir)
	if got := os.Getenv("MOSS_SIGNING_KEY"); len(got) != 64 {
		t.Errorf("generated key = %q, want 64 hex characters", got)
	}

	t.Setenv("MOSS_SIGNING_KEY", "mine")
	if dir, err = useTempDataDir(); err != nil {
		t.Fatal(err)
	}
	os.RemoveAll(dir)
	if got := os.Getenv("MOSS_SIGNING_KEY"); got != "mine" {
		t.Errorf("configured key replaced with %q", got)
	}
}

func TestUseTempDataDirRefusesOtherStorage(t *testing.T) {
	for _, env := range [][2]string{{"MOSS_DB_DRIVER", "postgres"}, {"MOSS_DB_DSN", "/var/lib/moss.db"}} {
		t.Run(env[0], func(t *testing.T) {
			t.Setenv(env[0], env[1])
			if dir, err := useTempDataDir(); err == nil {
				os.RemoveAll(dir)
				t.Fatal("accepted settings that keep data outside the temporary directory")
			}
		})
	}
}

func TestRunRejectsUnknownArguments(t *testing.T) {
	if err := run([]string{"serve"}); err == nil {
		t.Error("accepted a positional argument")
	}
	if err := run([]string{"--nope"}); err == nil {
		t.Error("accepted an unknown flag")
	}
}
