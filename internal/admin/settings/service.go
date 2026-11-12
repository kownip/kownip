package settings

import (
	"context"
	"encoding/json"
	"fmt"
	"log/slog"
	"os"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/config"
)

// Stored is the persistence the service needs. Store implements it.
type Stored interface {
	All(ctx context.Context) (map[string]string, error)
	Apply(ctx context.Context, set map[string]string, remove []string) error
}

// Applier receives a change that has already been validated and stored. Each
// method applies the new value without interrupting work started under the old
// one. internal/app implements it over the admission limiter, the log level and
// the playback link TTL.
type Applier interface {
	SetLogLevel(slog.Level)
	SetTranscodeMaxStreams(int)
	SetTranscodeMaxConcurrent(int)
	SetPlaybackLinkTTL(time.Duration)
}

// Options are the process facts the service needs beyond the configuration.
type Options struct {
	// RunningWorkDir is the transcode work dir the process started with, after
	// stored values. A different value in effect means a restart is required.
	RunningWorkDir string
	// IgnoredWorkDir is the stored work dir that boot found unusable and
	// ignored. Until it is changed, the settings report the environment or
	// default value in its place.
	IgnoredWorkDir string
	// Libraries lists the library roots the work dir must stay out of. Nil means
	// there are no libraries to check against.
	Libraries LibraryRoots
}

// Service merges stored values, the environment and defaults, and applies
// changes live.
type Service struct {
	cfg       config.Config
	store     Stored
	applier   Applier
	lookupEnv func(string) (string, bool)

	runningWorkDir string
	ignoredWorkDir string
	libraries      LibraryRoots

	mu sync.Mutex // serializes patches so a later one sees the earlier one
}

// NewService builds the service over cfg, the configuration Load built from
// the environment and defaults (before any stored values), and store.
func NewService(cfg config.Config, store Stored, applier Applier, opts Options) *Service {
	return &Service{
		cfg:            cfg,
		store:          store,
		applier:        applier,
		lookupEnv:      os.LookupEnv,
		runningWorkDir: opts.RunningWorkDir,
		ignoredWorkDir: opts.IgnoredWorkDir,
		libraries:      opts.Libraries,
	}
}

// withEnvLookup replaces the environment lookup; tests use it to pin a layer
// without touching the process environment.
func (s *Service) withEnvLookup(fn func(string) (string, bool)) {
	if fn != nil {
		s.lookupEnv = fn
	}
}

// Get returns every setting with the value in effect and its source.
func (s *Service) Get(ctx context.Context) ([]config.Resolved, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.get(ctx)
}

func (s *Service) get(ctx context.Context) ([]config.Resolved, error) {
	stored, err := s.store.All(ctx)
	if err != nil {
		return nil, err
	}
	if raw, ok := stored[workDirKey]; ok && raw == s.ignoredWorkDir {
		delete(stored, workDirKey)
	}
	resolved, err := config.Resolve(s.cfg, stored, s.lookupEnv)
	if err != nil {
		return nil, fmt.Errorf("settings: resolve: %w", err)
	}
	for i := range resolved {
		if resolved[i].Key == workDirKey {
			resolved[i].RestartRequired = !samePath(resolved[i].Value.String, s.runningWorkDir)
		}
	}
	return resolved, nil
}

// Patch validates every key and value, stores the whole patch in one
// transaction, then applies each changed setting live. Nothing is stored or
// applied when any part is rejected.
func (s *Service) Patch(ctx context.Context, patch map[string]json.RawMessage) ([]config.Resolved, error) {
	s.mu.Lock()
	defer s.mu.Unlock()

	if len(patch) == 0 {
		return nil, api.BadRequest("invalid_setting", "at least one setting is required").
			WithDetails(map[string]any{"keys": []string{}})
	}

	keys := make([]string, 0, len(patch))
	for key := range patch {
		keys = append(keys, key)
	}
	sort.Strings(keys)

	changes := make([]change, 0, len(keys))
	for _, key := range keys {
		setting, ok := config.LookupSetting(key)
		if !ok || !setting.Writable {
			return nil, api.BadRequest("invalid_setting", "%s is not a writable setting", key).
				WithDetails(map[string]any{"key": key})
		}
		if _, dup := patch[setting.Key]; dup && key != setting.Key {
			return nil, api.BadRequest("invalid_setting", "%s and %s name the same setting", key, setting.Key).
				WithDetails(map[string]any{"key": key})
		}
		c, err := parseChange(setting, patch[key])
		if err != nil {
			return nil, err
		}
		if setting.Key == workDirKey && !c.remove {
			resolved, err := s.checkWorkDir(ctx, c.value.String)
			if err != nil {
				return nil, err
			}
			c.value.String = resolved
		}
		changes = append(changes, c)
	}

	set := map[string]string{}
	var remove []string
	for _, c := range changes {
		if c.remove {
			remove = append(remove, c.key)
			continue
		}
		set[c.key] = c.setting.Format(c.value)
	}
	if err := s.store.Apply(ctx, set, remove); err != nil {
		return nil, fmt.Errorf("settings: patch: %w", err)
	}

	// Read the result back so a reset reports the environment or default it
	// fell back to, and each change applies the value in effect.
	resolved, err := s.get(ctx)
	if err != nil {
		return nil, err
	}
	byKey := make(map[string]config.Resolved, len(resolved))
	for _, r := range resolved {
		byKey[r.Key] = r
	}
	hardware := false
	for _, c := range changes {
		if r, ok := byKey[c.key]; ok {
			s.apply(r)
			hardware = hardware || strings.HasPrefix(c.key, "MOSS_HWACCEL")
		}
	}
	// The hardware settings go to vod together: a new device re-probes, and one
	// call per patch means one probe whatever the number of keys.
	if a, ok := s.applier.(HardwareApplier); ok && hardware {
		a.SetHardware(HardwareSettings{
			Mode:        byKey["MOSS_HWACCEL"].Value.String,
			Device:      byKey["MOSS_HWACCEL_DEVICE"].Value.String,
			Decode:      byKey["MOSS_HWACCEL_DECODE"].Value.String,
			MaxSessions: byKey["MOSS_HWACCEL_MAX_SESSIONS"].Value.Integer,
			Prefer:      byKey["MOSS_HWACCEL_PREFER"].Value.String,
		})
	}
	return resolved, nil
}

type change struct {
	key     string
	setting config.Setting
	value   config.SettingValue
	remove  bool
}

// parseChange validates one patch entry. A JSON null resets the key.
func parseChange(s config.Setting, raw json.RawMessage) (change, error) {
	if string(raw) == "null" {
		return change{key: s.Key, setting: s, remove: true}, nil
	}

	var (
		value config.SettingValue
		err   error
	)
	switch s.Type {
	case config.TypeInteger:
		var n int
		if jsonErr := json.Unmarshal(raw, &n); jsonErr != nil {
			return change{}, invalidValue(s.Key, "must be an integer")
		}
		value, err = s.Parse(strconv.Itoa(n))
	default:
		var text string
		if jsonErr := json.Unmarshal(raw, &text); jsonErr != nil {
			return change{}, invalidValue(s.Key, "must be a string")
		}
		value, err = s.Parse(text)
	}
	if err != nil {
		return change{}, invalidValue(s.Key, err.Error())
	}
	return change{key: s.Key, setting: s, value: value}, nil
}

func invalidValue(key, reason string) *api.Error {
	return api.BadRequest("invalid_value", "%s: %s", key, reason).
		WithDetails(map[string]any{"key": key, "reason": reason})
}

// apply sends one effective value to the live components. It runs after the
// store committed, so the API and the process agree. The transcode work dir has
// no case: vod takes it when its engine is built, so it applies at restart.
func (s *Service) apply(r config.Resolved) {
	if s.applier == nil {
		return
	}
	switch r.Key {
	case "MOSS_LOG_LEVEL":
		s.applier.SetLogLevel(slogLevel(r.Value.String))
	case "MOSS_TRANSCODE_MAX_STREAMS":
		s.applier.SetTranscodeMaxStreams(r.Value.Integer)
	case "MOSS_TRANSCODE_MAX_CONCURRENT":
		s.applier.SetTranscodeMaxConcurrent(r.Value.Integer)
	case "MOSS_PLAYBACK_LINK_TTL":
		d, err := time.ParseDuration(r.Value.String)
		if err == nil {
			s.applier.SetPlaybackLinkTTL(d)
		}
	case "MOSS_SUBTITLE_DEFAULT_LANGUAGE", "MOSS_SUBTITLE_DEFAULT_MODE", "MOSS_AUDIO_DEFAULT_LANGUAGE",
		"MOSS_AUDIO_USE_DEFAULT_TRACK", "MOSS_RESUME_MIN_PERCENT", "MOSS_RESUME_MAX_PERCENT":
		if a, ok := s.applier.(PlaybackApplier); ok {
			a.SetPlaybackSetting(r.Key, r.Value)
		}
	case "MOSS_SERVER_NAME", "MOSS_LIBRARY_SCAN_INTERVAL":
		if a, ok := s.applier.(ServerApplier); ok {
			a.SetServerSetting(r.Key, r.Value)
		}
	case "MOSS_TASK_WORKERS", "MOSS_TASK_DISK_SLOTS", "MOSS_TASK_CPU_SLOTS", "MOSS_TASK_TMDB_SLOTS", "MOSS_TASK_AGE_AFTER",
		"MOSS_JOB_KEEP", "MOSS_JOB_MAX_AGE", "MOSS_JOB_LOG_MAX_AGE",
		"MOSS_TMDB_RATE", "MOSS_TMDB_BURST", "MOSS_TMDB_TASK_SHARE":
		if a, ok := s.applier.(TaskApplier); ok {
			a.SetTaskSetting(r.Key, r.Value)
		}
	default:
		if a, ok := s.applier.(SearchApplier); ok && strings.HasPrefix(r.Key, "MOSS_SEARCH_") {
			a.SetSearchSetting(r.Key, r.Value)
		}
	}
}

// HardwareSettings are the five hardware acceleration settings in effect.
type HardwareSettings struct {
	Mode, Device, Decode, Prefer string
	MaxSessions                  int
}

// HardwareApplier receives the hardware settings after a patch changed any of
// them. Streams that start afterwards use them; a stream keeps its encoder. An
// Applier that implements it gets them; others ignore them.
type HardwareApplier interface {
	SetHardware(HardwareSettings)
}

// TaskApplier receives a changed task scheduler setting: the lane sizes, the
// aging threshold, the job and log retention and the TMDB limiter. The lane
// sizes and the limiter apply at the next dispatch round; the retention applies
// at the next prune. An Applier that implements it gets them; others ignore them.
type TaskApplier interface {
	SetTaskSetting(key string, value config.SettingValue)
}

// SearchApplier receives a changed search setting (MOSS_SEARCH_*). An Applier
// that implements it gets them; others ignore them.
type SearchApplier interface {
	SetSearchSetting(key string, value config.SettingValue)
}

// ServerApplier receives a changed server or library default: the dashboard
// name and the scan interval new libraries get.
type ServerApplier interface {
	SetServerSetting(key string, value config.SettingValue)
}

// PlaybackApplier receives a changed playback default (the track and resume
// settings of the playback section). An Applier that implements it gets them;
// others ignore them.
type PlaybackApplier interface {
	SetPlaybackSetting(key string, value config.SettingValue)
}

func slogLevel(level string) slog.Level {
	switch strings.ToLower(level) {
	case "debug":
		return slog.LevelDebug
	case "warn":
		return slog.LevelWarn
	case "error":
		return slog.LevelError
	default:
		return slog.LevelInfo
	}
}
