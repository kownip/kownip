package main

import (
	"strings"
	"testing"
)

func TestLoadConfigFlagsWinOverEnv(t *testing.T) {
	t.Setenv("MOSS_MOCK_ADDR", "127.0.0.1:9999")
	t.Setenv("MOSS_MOCK_SEED", "42")
	t.Setenv("MOSS_MOCK_SPEED", "2.5")
	t.Setenv("MOSS_MOCK_SCENARIO", "degraded")

	cfg, err := loadConfig(nil)
	if err != nil {
		t.Fatal(err)
	}
	if cfg.addr != "127.0.0.1:9999" || cfg.fixtures.Seed != 42 || cfg.fixtures.Speed != 2.5 || cfg.fixtures.Scenario != "degraded" {
		t.Fatalf("env config = %+v", cfg)
	}
	if cfg.fixtures.Libraries != defaultLibraries || cfg.fixtures.ItemsPerLibrary != defaultItemsPerLibrary {
		t.Fatalf("defaults = %+v", cfg.fixtures)
	}

	cfg, err = loadConfig([]string{"--addr", ":1234", "--seed", "9", "--libraries", "1", "--items-per-library", "4"})
	if err != nil {
		t.Fatal(err)
	}
	if cfg.addr != ":1234" || cfg.fixtures.Seed != 9 || cfg.fixtures.Libraries != 1 || cfg.fixtures.ItemsPerLibrary != 4 {
		t.Fatalf("flag config = %+v", cfg)
	}
}

func TestLoadConfigRejectsBadEnv(t *testing.T) {
	t.Setenv("MOSS_MOCK_SEED", "not-a-number")
	if _, err := loadConfig(nil); err == nil {
		t.Fatal("bad MOSS_MOCK_SEED was accepted")
	}
}

func TestRunRejectsUnknownScenario(t *testing.T) {
	err := run([]string{"--scenario", "degraded"})
	if err == nil {
		t.Fatal("unknown scenario was accepted")
	}
	if !strings.Contains(err.Error(), "healthy") || !strings.Contains(err.Error(), "empty-server") {
		t.Fatalf("error does not list the valid scenarios: %v", err)
	}
}
