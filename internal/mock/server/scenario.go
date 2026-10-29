package server

import (
	"fmt"
	"sort"
	"strings"
	"time"

	"github.com/kownip/moss/internal/mock/fixtures"
)

// scenario is a named behaviour preset. It can change how much data the
// fixtures hold, how scripted jobs end and what the dashboard reports. The
// zero value is the healthy server.
type scenario struct {
	name        string
	description string
	// libraries and itemsPerLibrary override the fixture sizes when positive.
	libraries       int
	itemsPerLibrary int
	// empty builds a server with no libraries or items at all.
	empty bool
	// noUsers builds a server with no accounts, so the client sees first-run
	// setup.
	noUsers bool
	scripts map[string]Script
	// unavailable lists dashboard sections the scenario leaves out.
	unavailable []string
	// providers replaces the dashboard's metadata provider list. Nil keeps
	// the default single configured tmdb entry.
	providers []providerStatus
	// diskFree and diskTotal override the data directory's free and total
	// bytes when non-nil.
	diskFree  *int64
	diskTotal *int64
	// streams is the number of active playback streams the dashboard reports.
	streams int
}

// providerStatus is one entry of the dashboard's metadata_providers list.
type providerStatus struct {
	name       string
	configured bool
	lastError  string
}

func bytesPtr(n int64) *int64 { return &n }

// scenarios is every preset the mock can run, in the order the control page
// lists them.
var scenarios = []scenario{
	{
		name:        "healthy",
		description: "A fresh server with healthy scans and metadata refreshes.",
		streams:     3,
	},
	{
		name:        "slow-scan",
		description: "Scans take hours instead of minutes.",
		scripts: map[string]Script{
			"scan": {Duration: 4 * time.Hour},
		},
	},
	{
		name:        "scan-fails",
		description: "Scans finish with every item failed, so the result carries a failed list.",
		scripts: map[string]Script{
			"scan": {Outcome: OutcomeAllFailed},
		},
	},
	{
		name:        "metadata-provider-down",
		description: "The metadata providers report errors and refreshes fail per item.",
		scripts: map[string]Script{
			"metadata": {Outcome: OutcomeAllFailed},
		},
		providers: []providerStatus{
			{name: "tmdb", configured: true, lastError: "upstream returned 503"},
			{name: "tvdb", configured: false, lastError: "no credentials"},
		},
	},
	{
		name:        "disk-nearly-full",
		description: "The data directory has almost no free space left.",
		diskFree:    bytesPtr(2 << 30),
		diskTotal:   bytesPtr(500 << 30),
	},
	{
		name:            "many-streams",
		description:     "Many viewers are holding transcode slots at once.",
		libraries:       4,
		itemsPerLibrary: 80,
		streams:         12,
	},
	{
		name:        "empty-server",
		description: "A brand-new server with no libraries, items, jobs or activity.",
		empty:       true,
		unavailable: []string{"metadata_providers"},
	},
	{
		name:        "first-run",
		description: "No users exist yet, so the client shows first-run setup (code mock-setup).",
		noUsers:     true,
	},
}

// scenariosByName indexes scenarios, built once from the ordered list.
var scenariosByName = func() map[string]scenario {
	out := make(map[string]scenario, len(scenarios))
	for _, sc := range scenarios {
		out[sc.name] = sc
	}
	return out
}()

// ScenarioNames returns the valid scenario names, sorted.
func ScenarioNames() []string {
	out := make([]string, 0, len(scenarios))
	for _, sc := range scenarios {
		out = append(out, sc.name)
	}
	sort.Strings(out)
	return out
}

// ValidateScenario reports whether name is a known scenario. The empty name
// means healthy.
func ValidateScenario(name string) error {
	_, err := lookupScenario(name)
	return err
}

func lookupScenario(name string) (scenario, error) {
	if name == "" {
		name = "healthy"
	}
	sc, ok := scenariosByName[name]
	if !ok {
		return scenario{}, fmt.Errorf("server: unknown scenario %q (valid: %s)",
			name, strings.Join(ScenarioNames(), ", "))
	}
	return sc, nil
}

// configFor applies a scenario's fixture sizes to base.
func configFor(base fixtures.Config, sc scenario) fixtures.Config {
	cfg := base
	cfg.Scenario = sc.name
	cfg.Empty = sc.empty
	cfg.NoUsers = sc.noUsers
	if sc.empty {
		cfg.Libraries, cfg.ItemsPerLibrary = 0, 0
	}
	if sc.libraries > 0 {
		cfg.Libraries = sc.libraries
	}
	if sc.itemsPerLibrary > 0 {
		cfg.ItemsPerLibrary = sc.itemsPerLibrary
	}
	return cfg
}

// setScenarioLocked records the scenario's dashboard view and job scripts.
// Callers hold mu and jobMu.
func (s *Server) setScenarioLocked(sc scenario) {
	s.scenario = sc.name
	s.view = scenarioView{
		unavailable: append([]string(nil), sc.unavailable...),
		providers:   append([]providerStatus(nil), sc.providers...),
		diskFree:    sc.diskFree,
		diskTotal:   sc.diskTotal,
		streams:     sc.streams,
	}
	s.scripts = make(map[string]Script, len(sc.scripts))
	for kind, script := range sc.scripts {
		s.scripts[kind] = script
	}
	s.settings = newMockSettings()
}

// SetScenario switches the running mock to a named preset. It rebuilds the
// fixture state from the seed and the server's base configuration, cancels
// jobs left over from the previous scenario and replaces the job history.
func (s *Server) SetScenario(name string) error {
	sc, err := lookupScenario(name)
	if err != nil {
		return err
	}
	s.cancelActiveJobs()
	state := fixtures.Generate(configFor(s.base, sc))

	s.mu.Lock()
	defer s.mu.Unlock()
	s.jobMu.Lock()
	defer s.jobMu.Unlock()
	s.state = state
	s.startedAt = time.Now()
	s.stateSince = time.Now()
	s.history = append([]fixtures.Job(nil), state.Jobs...)
	s.setScenarioLocked(sc)
	return nil
}

// Reset rebuilds the in-memory state from the seed and the current scenario.
func (s *Server) Reset() {
	s.mu.RLock()
	name := s.scenario
	s.mu.RUnlock()
	// A scenario name always comes from the registry, so this cannot fail.
	_ = s.SetScenario(name)
}

// CurrentScenario returns the active scenario name.
func (s *Server) CurrentScenario() string {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return s.scenario
}

// cancelActiveJobs asks the runner to stop every queued, running or paused
// job and waits briefly until none is active, so a state swap does not race
// their final progress. A job that ignores cancellation for longer than the
// deadline is abandoned; the new state no longer references it.
func (s *Server) cancelActiveJobs() {
	for _, job := range s.runner.List() {
		if isActive(string(job.State)) {
			s.runner.Cancel(job.ID)
		}
	}
	deadline := time.Now().Add(2 * time.Second)
	for time.Now().Before(deadline) {
		active := false
		for _, job := range s.runner.List() {
			if isActive(string(job.State)) {
				active = true
				break
			}
		}
		if !active {
			return
		}
		time.Sleep(5 * time.Millisecond)
	}
}
