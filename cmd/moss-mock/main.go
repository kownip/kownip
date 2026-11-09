// Command moss-mock runs a fake moss media server. It serves the same /api/v1
// contract as the real server from deterministic in-memory fixtures, for UI
// development and debugging. It never opens the real database or a library root;
// its jobs run on the real task scheduler over an in-memory database. It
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
	"strings"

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
	if err := server.ValidateScenario(cfg.fixtures.Scenario); err != nil {
		return err
	}
	state := fixtures.Generate(cfg.fixtures)
	srv := server.New(state, slog.Default())
	defer srv.Close()
	if cfg.fixtures.Scenario != "healthy" {
		if err := srv.SetScenario(cfg.fixtures.Scenario); err != nil {
			return err
		}
	}

	slog.Info("!!! MOCK SERVER — fake data only, not the real moss !!!",
		"addr", cfg.addr, "seed", cfg.fixtures.Seed, "scenario", srv.CurrentScenario())
	slog.Info("mock routes ready", "images", "/images/", "video", "/video/", "api", "/api/v1/", "controls", "/__mock/")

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

// The defaults picture a mature server: a dozen movies and a dozen shows
// libraries, each large enough that a list takes many pages to walk.
const (
	defaultLibraries       = 25
	defaultItemsPerLibrary = 300
)

// loadConfig resolves flags over environment variables. Flags win; a value
// missing from both keeps its default.
func loadConfig(args []string) (config, error) {
	addr := envString("MOSS_MOCK_ADDR", "127.0.0.1:8081")
	seed, err := envInt("MOSS_MOCK_SEED", 1)
	if err != nil {
		return config{}, err
	}
	scenario := envString("MOSS_MOCK_SCENARIO", "healthy")

	fs := flag.NewFlagSet("moss-mock", flag.ContinueOnError)
	fs.SetOutput(os.Stderr)
	fs.StringVar(&addr, "addr", addr, "listen address")
	fs.Int64Var(&seed, "seed", seed, "fixture seed")
	fs.StringVar(&scenario, "scenario", scenario, "behaviour preset: "+strings.Join(server.ScenarioNames(), ", "))
	libraries := fs.Int("libraries", defaultLibraries, "number of generated libraries")
	items := fs.Int("items-per-library", defaultItemsPerLibrary, "movies or series per library")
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
