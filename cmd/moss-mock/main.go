// Command moss-mock runs a fake moss media server. It serves the same /api/v1
// contract as the real server from deterministic in-memory fixtures, for UI
// development and debugging. It never opens a database or a library root and
// is not linked into cmd/moss.
package main

import (
	"errors"
	"flag"
	"fmt"
	"log/slog"
	"net/http"
	"os"
	"strconv"

	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/mock/server"
)

func main() {
	if err := run(os.Args[1:]); err != nil {
		fmt.Fprintln(os.Stderr, "moss-mock:", err)
		os.Exit(1)
	}
}

func run(args []string) error {
	cfg, err := loadConfig(args)
	if err != nil {
		return err
	}
	state := fixtures.Generate(cfg.fixtures)
	srv := server.New(state, slog.Default())

	slog.Info("!!! MOCK SERVER — fake data only, not the real moss !!!",
		"addr", cfg.addr, "seed", cfg.fixtures.Seed, "scenario", cfg.fixtures.Scenario,
		"libraries", cfg.fixtures.Libraries, "items_per_library", cfg.fixtures.ItemsPerLibrary,
		"speed", cfg.fixtures.Speed)
	slog.Info("mock routes ready", "images", "/images/", "video", "/video/", "api", "/api/v1/")

	mux := http.NewServeMux()
	mux.Handle("/", srv)
	if err := http.ListenAndServe(cfg.addr, mux); err != nil && !errors.Is(err, http.ErrServerClosed) {
		return fmt.Errorf("moss-mock: serve: %w", err)
	}
	return nil
}

type config struct {
	addr     string
	fixtures fixtures.Config
}

// loadConfig resolves flags over environment variables. Flags win; a value
// missing from both keeps its default.
func loadConfig(args []string) (config, error) {
	addr := envString("MOSS_MOCK_ADDR", "127.0.0.1:8081")
	seed, err := envInt("MOSS_MOCK_SEED", 1)
	if err != nil {
		return config{}, err
	}
	speed, err := envFloat("MOSS_MOCK_SPEED", 1)
	if err != nil {
		return config{}, err
	}
	scenario := envString("MOSS_MOCK_SCENARIO", "healthy")

	fs := flag.NewFlagSet("moss-mock", flag.ContinueOnError)
	fs.SetOutput(os.Stderr)
	fs.StringVar(&addr, "addr", addr, "listen address")
	fs.Int64Var(&seed, "seed", seed, "fixture seed")
	fs.Float64Var(&speed, "speed", speed, "multiplier for fake durations")
	fs.StringVar(&scenario, "scenario", scenario, "named behaviour preset (stored; used from 11.3)")
	libraries := fs.Int("libraries", 3, "number of generated libraries")
	items := fs.Int("items-per-library", 50, "movies or series per library")
	if err := fs.Parse(args); err != nil {
		return config{}, err
	}
	return config{
		addr: addr,
		fixtures: fixtures.Config{
			Seed:            seed,
			Libraries:       *libraries,
			ItemsPerLibrary: *items,
			Scenario:        scenario,
			Speed:           speed,
		},
	}, nil
}

func envString(name, fallback string) string {
	if v := os.Getenv(name); v != "" {
		return v
	}
	return fallback
}

func envInt(name string, fallback int64) (int64, error) {
	v := os.Getenv(name)
	if v == "" {
		return fallback, nil
	}
	n, err := strconv.ParseInt(v, 10, 64)
	if err != nil {
		return 0, fmt.Errorf("moss-mock: %s: %w", name, err)
	}
	return n, nil
}

func envFloat(name string, fallback float64) (float64, error) {
	v := os.Getenv(name)
	if v == "" {
		return fallback, nil
	}
	n, err := strconv.ParseFloat(v, 64)
	if err != nil {
		return 0, fmt.Errorf("moss-mock: %s: %w", name, err)
	}
	return n, nil
}
