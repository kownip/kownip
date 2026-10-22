package secrets

import (
	"bytes"
	"encoding/json"
	"fmt"
	"log/slog"
	"strings"
	"testing"
)

const real = "tmdb-super-secret-key"

type holder struct {
	Name string
	Key  Secret
}

func TestSecretNeverPrintsItsValue(t *testing.T) {
	s := New(real)
	h := holder{Name: "tmdb", Key: s}

	outputs := map[string]string{
		"%v":            fmt.Sprintf("%v", s),
		"%s":            fmt.Sprintf("%s", s),
		"%+v":           fmt.Sprintf("%+v", s),
		"%#v":           fmt.Sprintf("%#v", s),
		"%x":            fmt.Sprintf("%x", s),
		"%q":            fmt.Sprintf("%q", s),
		"struct %v":     fmt.Sprintf("%v", h),
		"struct %+v":    fmt.Sprintf("%+v", h),
		"struct %#v":    fmt.Sprintf("%#v", h),
		"pointer %+v":   fmt.Sprintf("%+v", &h),
		"Sprint":        fmt.Sprint(s),
		"String":        s.String(),
		"error wrapped": fmt.Errorf("bad key %v: %w", s, fmt.Errorf("x")).Error(),
	}
	for name, got := range outputs {
		if strings.Contains(got, real) || strings.Contains(got, fmt.Sprintf("%x", real)) {
			t.Errorf("%s leaked the secret: %q", name, got)
		}
	}
	if got := fmt.Sprintf("%v", s); got != "[redacted]" {
		t.Errorf("%%v = %q, want [redacted]", got)
	}
}

func TestSecretEncodings(t *testing.T) {
	h := holder{Name: "tmdb", Key: New(real)}

	asJSON, err := json.Marshal(h)
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(asJSON), real) || !strings.Contains(string(asJSON), `"[redacted]"`) {
		t.Errorf("JSON = %s", asJSON)
	}

	var buf bytes.Buffer
	logger := slog.New(slog.NewJSONHandler(&buf, nil))
	logger.Info("config", "key", h.Key, "holder", h)
	if strings.Contains(buf.String(), real) {
		t.Errorf("slog leaked the secret: %s", buf.String())
	}
	if !strings.Contains(buf.String(), "[redacted]") {
		t.Errorf("slog output = %s", buf.String())
	}
}

func TestSecretSetAndReveal(t *testing.T) {
	var zero Secret
	if zero.IsSet() || zero.Reveal() != "" || zero.String() != "" {
		t.Errorf("zero Secret = set %v, value %q, string %q", zero.IsSet(), zero.Reveal(), zero.String())
	}
	s := New(real)
	if !s.IsSet() || s.Reveal() != real {
		t.Errorf("Secret = set %v, value %q", s.IsSet(), s.Reveal())
	}
}
