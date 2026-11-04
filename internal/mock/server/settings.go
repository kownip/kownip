package server

import (
	"encoding/json"
	"fmt"
	"net/http"
	"path/filepath"
	"sort"
	"strconv"
	"strings"

	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/secrets"
)

// mockSettings is the fake settings state: the configuration the mock reports
// as its defaults, the environment layer above it and the values stored
// through PATCH. A scenario switch rebuilds it, like the rest of the state.
type mockSettings struct {
	cfg    config.Config
	env    map[string]string
	stored map[string]string
	// running is the work dir the mock treats as in use; a different value in
	// effect reports restart_required, as the real service does.
	running string
}

// workDirKey is the writable path setting; the mock checks it the way the real
// settings service does, minus the filesystem.
const workDirKey = "MOSS_TRANSCODE_WORK_DIR"

// newMockSettings builds the settings a mock server starts with. The
// environment supplies a few values so the screen shows more than one source.
func newMockSettings() mockSettings {
	env := map[string]string{
		"MOSS_SIGNING_KEY":              "mock-signing-key",
		"MOSS_FFMPEG_PATH":              "/usr/local/bin/ffmpeg",
		"MOSS_TRANSCODE_MAX_STREAMS":    "4",
		"MOSS_TRANSCODE_MAX_CONCURRENT": "2",
	}
	cfg := config.Config{
		HTTPAddr:                "127.0.0.1:8081",
		DataDir:                 "mock-data",
		DBDriver:                "sqlite",
		DBDSN:                   "mock-data/moss.db",
		LogLevel:                "info",
		FFmpegPath:              env["MOSS_FFMPEG_PATH"],
		TranscodeWorkDir:        "mock-data/transcode",
		TranscodeMaxConcurrent:  2,
		TranscodeMaxStreams:     4,
		JobConcurrency:          config.DefaultJobConcurrency,
		JobLogEntries:           config.DefaultJobLogEntries,
		SigningKey:              secrets.New(env["MOSS_SIGNING_KEY"]),
		PlaybackLinkTTL:         config.DefaultPlaybackLinkTTL,
		AuthSessionTTL:          config.DefaultAuthSessionTTL,
		AuthSessionMaxAge:       config.DefaultAuthSessionMaxAge,
		SubtitleDefaultLanguage: "none",
		SubtitleDefaultMode:     "off",
		AudioDefaultLanguage:    "none",
		AudioUseDefaultTrack:    true,
		ResumeMaxPercent:        90,
		LibraryScanInterval:     "manual",
		MetadataLanguage:        "en-US",
		MetadataCountry:         "US",
	}
	return mockSettings{cfg: cfg, env: env, stored: map[string]string{}, running: cfg.TranscodeWorkDir}
}

// lookupEnv returns the mock's environment layer, never the process one.
func (m mockSettings) lookupEnv(key string) (string, bool) {
	value, ok := m.env[key]
	return value, ok
}

// resolve merges the mock's layers exactly as the real settings service does.
// Callers hold s.mu.
func (m mockSettings) resolve() ([]config.Resolved, error) {
	resolved, err := config.Resolve(m.cfg, m.stored, m.lookupEnv)
	if err != nil {
		return nil, fmt.Errorf("mock: resolve settings: %w", err)
	}
	for i := range resolved {
		if resolved[i].Key == workDirKey {
			resolved[i].RestartRequired = filepath.Clean(resolved[i].Value.String) != filepath.Clean(m.running)
		}
	}
	return resolved, nil
}

// settingJSON is the wire shape of one ConfigSetting, mirroring the real
// settings handler and api/openapi.yaml.
type settingJSON struct {
	Key             string             `json:"key"`
	Name            string             `json:"name"`
	Label           string             `json:"label"`
	Page            string             `json:"page"`
	Type            config.SettingType `json:"type"`
	Value           *any               `json:"value,omitempty"`
	Set             *bool              `json:"set,omitempty"`
	Source          config.Source      `json:"source"`
	Default         *any               `json:"default,omitempty"`
	Writable        bool               `json:"writable"`
	Advanced        bool               `json:"advanced"`
	RestartRequired bool               `json:"restart_required"`
	Minimum         *int               `json:"minimum,omitempty"`
	Options         []string           `json:"options,omitempty"`
	Description     string             `json:"description"`
}

type configJSON struct {
	Items []settingJSON `json:"items"`
}

func toConfigJSON(resolved []config.Resolved) configJSON {
	items := make([]settingJSON, 0, len(resolved))
	for _, r := range resolved {
		item := settingJSON{
			Key:             r.Key,
			Name:            r.Name,
			Label:           r.Label,
			Page:            r.Page,
			Type:            r.Type,
			Source:          r.Source,
			Writable:        r.Writable,
			Advanced:        r.Advanced,
			RestartRequired: r.RestartRequired,
			Description:     r.Description,
		}
		if r.Type == config.TypeSecret {
			set := r.Set
			item.Set = &set
			items = append(items, item)
			continue
		}
		value := any(r.Value.String)
		if r.Type == config.TypeInteger {
			value = r.Value.Integer
		}
		item.Value = &value

		if r.HasDefault {
			def := any(r.Default)
			if r.Type == config.TypeInteger {
				// The registry stores defaults as text; the wire type is an
				// integer, matching value.
				n := 0
				if v, err := r.Setting.Parse(r.Default); err == nil {
					n = v.Integer
				}
				def = n
			}
			item.Default = &def
		}
		if r.Type == config.TypeInteger {
			minimum := r.Min
			item.Minimum = &minimum
		}
		if r.Type == config.TypeEnum {
			item.Options = append([]string(nil), r.Options...)
		}
		items = append(items, item)
	}
	return configJSON{Items: items}
}

// libraryScanIntervalDefault returns the scan interval, in seconds, that a new
// library gets when its create request names none: the effective
// MOSS_LIBRARY_SCAN_INTERVAL, read the way the real app reads it. Callers hold
// s.mu.
func (s *Server) libraryScanIntervalDefault() (int, error) {
	resolved, err := s.settings.resolve()
	if err != nil {
		return 0, err
	}
	for _, r := range resolved {
		if r.Key == "MOSS_LIBRARY_SCAN_INTERVAL" {
			return config.ScanIntervalSeconds(r.Value.String), nil
		}
	}
	return 0, nil
}

func (s *Server) getConfig(w http.ResponseWriter, _ *http.Request) error {
	s.mu.RLock()
	defer s.mu.RUnlock()
	resolved, err := s.settings.resolve()
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, toConfigJSON(resolved))
	return nil
}

func (s *Server) patchConfig(w http.ResponseWriter, r *http.Request) error {
	var patch map[string]json.RawMessage
	if err := api.DecodeJSON(w, r, &patch); err != nil {
		return err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	resolved, err := s.patchSettings(patch)
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, toConfigJSON(resolved))
	return nil
}

// patchSettings validates every entry before storing any of them, so a
// rejected key or value changes nothing. Callers hold s.mu.
func (s *Server) patchSettings(patch map[string]json.RawMessage) ([]config.Resolved, error) {
	if len(patch) == 0 {
		return nil, api.BadRequest("invalid_setting", "at least one setting is required").
			WithDetails(map[string]any{"keys": []string{}})
	}

	keys := make([]string, 0, len(patch))
	for key := range patch {
		keys = append(keys, key)
	}
	sort.Strings(keys)

	changes := make([]settingChange, 0, len(keys))
	for _, key := range keys {
		setting, ok := config.LookupSetting(key)
		if !ok || !setting.Writable {
			return nil, api.BadRequest("invalid_setting", "%s is not a writable setting", key).
				WithDetails(map[string]any{"key": key})
		}
		c, err := parseSettingChange(setting, patch[key])
		if err != nil {
			return nil, err
		}
		if key == workDirKey && !c.remove {
			dir, err := s.mockWorkDir(c.value.String)
			if err != nil {
				return nil, err
			}
			c.value.String = dir
		}
		changes = append(changes, c)
	}

	for _, c := range changes {
		if c.remove {
			delete(s.settings.stored, c.key)
			continue
		}
		s.settings.stored[c.key] = c.setting.Format(c.value)
	}
	return s.settings.resolve()
}

// mockWorkDir applies the work dir rules the real service enforces that need no
// filesystem: an absolute path, cleaned, and outside every library root. The
// mock creates nothing and probes nothing.
func (s *Server) mockWorkDir(raw string) (string, error) {
	if !filepath.IsAbs(raw) {
		return "", invalidSettingValue(workDirKey, "must be an absolute path")
	}
	dir := filepath.Clean(raw)
	for _, library := range s.state.Libraries {
		root := filepath.Clean(library.RootPath)
		if mockContains(root, dir) {
			return "", invalidSettingValue(workDirKey, "must not be inside a library root")
		}
		if mockContains(dir, root) {
			return "", invalidSettingValue(workDirKey, "must not contain a library root")
		}
	}
	return dir, nil
}

// mockContains reports whether path is root or lies below it.
func mockContains(root, path string) bool {
	rel, err := filepath.Rel(root, path)
	return err == nil && rel != ".." && !strings.HasPrefix(rel, ".."+string(filepath.Separator))
}

type settingChange struct {
	key     string
	setting config.Setting
	value   config.SettingValue
	remove  bool
}

// parseSettingChange validates one patch entry. A JSON null resets the key.
func parseSettingChange(s config.Setting, raw json.RawMessage) (settingChange, error) {
	if string(raw) == "null" {
		return settingChange{key: s.Key, setting: s, remove: true}, nil
	}

	var (
		value config.SettingValue
		err   error
	)
	switch s.Type {
	case config.TypeInteger:
		var n int
		if jsonErr := json.Unmarshal(raw, &n); jsonErr != nil {
			return settingChange{}, invalidSettingValue(s.Key, "must be an integer")
		}
		value, err = s.Parse(strconv.Itoa(n))
	default:
		var text string
		if jsonErr := json.Unmarshal(raw, &text); jsonErr != nil {
			return settingChange{}, invalidSettingValue(s.Key, "must be a string")
		}
		value, err = s.Parse(text)
	}
	if err != nil {
		return settingChange{}, invalidSettingValue(s.Key, err.Error())
	}
	return settingChange{key: s.Key, setting: s, value: value}, nil
}

func invalidSettingValue(key, reason string) *api.Error {
	return api.BadRequest("invalid_value", "%s: %s", key, reason).
		WithDetails(map[string]any{"key": key, "reason": reason})
}
