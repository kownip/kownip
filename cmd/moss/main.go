// Command moss runs the media server.
package main

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"flag"
	"fmt"
	"io"
	"log/slog"
	"net"
	"net/http"
	"os"
	"os/signal"
	"strings"
	"syscall"
	"time"

	"github.com/kownip/moss/internal/app"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/server"
)

func main() {
	if err := run(os.Args[1:]); err != nil {
		fmt.Fprintln(os.Stderr, "moss:", err)
		os.Exit(1)
	}
}

func run(args []string) error {
	fs := flag.NewFlagSet("moss", flag.ContinueOnError)
	ephemeral := fs.Bool("ephemeral", false,
		"keep the database and all data in a fresh temporary directory and delete it on exit")
	if err := fs.Parse(args); err != nil {
		return err
	}
	if fs.NArg() > 0 {
		return fmt.Errorf("unexpected argument %q", fs.Arg(0))
	}
	if *ephemeral {
		dir, err := useTempDataDir()
		if err != nil {
			return err
		}
		defer os.RemoveAll(dir)
	}
	cfg, err := config.Load()
	if err != nil {
		return err
	}
	if err := cfg.Validate(); err != nil {
		return err
	}
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	return serve(ctx, cfg, newLogger(cfg.LogLevel, os.Stderr), nil)
}

// useTempDataDir points the data directory (and so the database and the
// transcode work folder) at a new temporary directory by setting MOSS_DATA_DIR,
// and returns it for the caller to delete. It refuses settings that would keep
// data elsewhere, since an ephemeral run must leave nothing behind. Unless a
// signing key is configured it also sets a random one: links signed by a run
// that leaves no data behind need not outlive it.
func useTempDataDir() (string, error) {
	if os.Getenv("MOSS_DB_DRIVER") == "postgres" {
		return "", errors.New("--ephemeral needs the sqlite database, but MOSS_DB_DRIVER is postgres")
	}
	if os.Getenv("MOSS_DB_DSN") != "" {
		return "", errors.New("--ephemeral stores the database in a temporary directory, so MOSS_DB_DSN must be unset")
	}
	dir, err := os.MkdirTemp("", "moss-ephemeral-")
	if err != nil {
		return "", err
	}
	setup := func() error {
		if err := os.Setenv("MOSS_DATA_DIR", dir); err != nil {
			return err
		}
		if os.Getenv("MOSS_SIGNING_KEY") != "" || os.Getenv("MOSS_SIGNING_KEY_FILE") != "" {
			return nil
		}
		key := make([]byte, 32)
		if _, err := rand.Read(key); err != nil {
			return err
		}
		return os.Setenv("MOSS_SIGNING_KEY", hex.EncodeToString(key))
	}
	if err := setup(); err != nil {
		os.RemoveAll(dir)
		return "", err
	}
	return dir, nil
}

// serve builds the app and serves HTTP until ctx ends, then shuts down in
// order: stop taking requests, then stop jobs, the engine and the database. If
// ln is nil it listens on cfg.HTTPAddr.
func serve(ctx context.Context, cfg config.Config, logger *slog.Logger, ln net.Listener) error {
	a, err := app.New(ctx, cfg, app.Deps{Logger: logger})
	if err != nil {
		return err
	}
	defer a.Close()

	if ln == nil {
		if ln, err = net.Listen("tcp", cfg.HTTPAddr); err != nil {
			return err
		}
	}
	if !isLoopback(ln.Addr().String()) {
		logger.Warn("listening on a non-loopback address, but moss has no authentication yet: "+
			"anyone who can reach it can read and add libraries and stream their files", "addr", ln.Addr().String())
	}

	srv := &http.Server{
		Handler: server.New(a),
		// No write timeout: media responses are long-lived.
		ReadHeaderTimeout: 10 * time.Second,
		IdleTimeout:       2 * time.Minute,
	}
	serveErr := make(chan error, 1)
	go func() { serveErr <- srv.Serve(ln) }()
	logger.Info("moss listening", "addr", ln.Addr().String(), "data_dir", cfg.DataDir)

	select {
	case err := <-serveErr:
		return err
	case <-ctx.Done():
	}

	logger.Info("shutting down")
	shutdownCtx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	if err := srv.Shutdown(shutdownCtx); err != nil {
		_ = srv.Close() // long streams outlived the grace period
	}
	if err := <-serveErr; err != nil && !errors.Is(err, http.ErrServerClosed) {
		return err
	}
	return nil
}

// isLoopback reports whether a host:port address only accepts local clients.
func isLoopback(addr string) bool {
	host, _, err := net.SplitHostPort(addr)
	if err != nil {
		return false
	}
	if host == "localhost" {
		return true
	}
	ip := net.ParseIP(host)
	return ip != nil && ip.IsLoopback()
}

func newLogger(level string, w io.Writer) *slog.Logger {
	var l slog.Level
	switch strings.ToLower(level) {
	case "debug":
		l = slog.LevelDebug
	case "warn":
		l = slog.LevelWarn
	case "error":
		l = slog.LevelError
	default:
		l = slog.LevelInfo
	}
	return slog.New(slog.NewTextHandler(w, &slog.HandlerOptions{Level: l}))
}
