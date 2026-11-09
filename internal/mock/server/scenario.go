package server

import (
	"fmt"
	"sort"
	"strings"
	"time"

	"github.com/kownip/moss/internal/mock/fixtures"
)

// scenario is a named behaviour preset. It can change how much data the
// fixtures hold and what the dashboard reports. The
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

	// The task scheduler's side of the scenario (see tasks.go).
	//
	// probesFail makes every probe task fail for good; providerDown makes
	// every metadata task find its provider unavailable; diskLimit caps the
	// disk lane, as the governor does while streams read the disk (0 for no
	// cap). pace replaces the default fake durations when set.
	probesFail   bool
	providerDown bool
	diskLimit    int
	pace         *pace
	// seedHistory runs quick scans of every other library at start, so the
	// job list has history. backlog also queues work at mixed priorities.
	seedHistory bool
	backlog     bool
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
		seedHistory: true,
	},
	{
		name:        "slow-scan",
		description: "Scans and their probes take minutes per step, so jobs stay running and queued.",
		pace:        &pace{walk: time.Minute, task: 8 * time.Second, reindex: 90 * time.Second},
		seedHistory: true,
	},
	{
		name:        "scan-fails",
		description: "Every probe fails for good, so scans end with every file failed and a failed list to retry.",
		probesFail:  true,
		seedHistory: true,
	},
	{
		name:        "metadata-provider-down",
		description: "The provider is down: metadata tasks wait and pause the tmdb lane instead of finishing.",
		providers: []providerStatus{
			{name: "tmdb", configured: true, lastError: "upstream returned 503"},
			{name: "tvdb", configured: false, lastError: "no credentials"},
		},
		providerDown: true,
		seedHistory:  true,
	},
	{
		name:        "disk-nearly-full",
		description: "The data directory has almost no free space left.",
		diskFree:    bytesPtr(2 << 30),
		diskTotal:   bytesPtr(500 << 30),
		seedHistory: true,
	},
	{
		name:            "many-streams",
		description:     "Many viewers hold the disk: its lane is capped at one, and work waits in the queue.",
		libraries:       4,
		itemsPerLibrary: 80,
		streams:         12,
		diskLimit:       1,
		seedHistory:     true,
		backlog:         true,
	},
	{
		name:        "empty-server",
		description: "A brand-new server with no libraries, items, jobs or activity: the queue is idle.",
		empty:       true,
		unavailable: []string{"metadata_providers"},
	},
	{
		name:        "first-run",
		description: "No users exist yet, so the client shows first-run setup (code mock-setup); nothing has run yet, so there are no jobs.",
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

// setScenarioLocked records the scenario's dashboard view and resets its
// settings. Callers hold mu, or own the server before it is shared.
func (s *Server) setScenarioLocked(sc scenario) {
	s.scenario = sc.name
	s.view = scenarioView{
		unavailable: append([]string(nil), sc.unavailable...),
		providers:   append([]providerStatus(nil), sc.providers...),
		diskFree:    sc.diskFree,
		diskTotal:   sc.diskTotal,
		streams:     sc.streams,
	}
	s.settings = newMockSettings()
}

// SetScenario switches the running mock to a named preset. It rebuilds the
// fixture state from the seed and the server's base configuration.
func (s *Server) SetScenario(name string) error {
	sc, err := lookupScenario(name)
	if err != nil {
		return err
	}
	state := fixtures.Generate(configFor(s.base, sc))
	be, err := newBackend(s, state, sc)
	if err != nil {
		return err
	}

	s.mu.Lock()
	old := s.be
	s.state = state
	s.be = be
	s.startedAt = time.Now()
	s.setScenarioLocked(sc)
	s.mu.Unlock()
	// The old scheduler stops after the swap: its running tasks may still need
	// the lock to finish.
	if old != nil {
		old.stop()
	}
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
