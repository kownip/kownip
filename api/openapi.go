// Package openapi carries the moss API contract that ships with the binary.
// openapi.yaml is the hand-written spec; JSON converts it once, at first use,
// so the two formats cannot drift apart.
package openapi

import (
	_ "embed"
	"encoding/json"
	"fmt"
	"sync"
	"time"

	"gopkg.in/yaml.v3"
)

// YAML is api/openapi.yaml exactly as it is in the repository.
//
//go:embed openapi.yaml
var YAML []byte

var (
	jsonOnce sync.Once
	jsonDoc  []byte
	jsonErr  error
)

// JSON returns the spec as JSON. The conversion runs once; the result is shared
// and must not be modified.
func JSON() ([]byte, error) {
	jsonOnce.Do(func() {
		jsonDoc, jsonErr = yamlToJSON(YAML)
	})
	return jsonDoc, jsonErr
}

func yamlToJSON(raw []byte) ([]byte, error) {
	var doc any
	if err := yaml.Unmarshal(raw, &doc); err != nil {
		return nil, fmt.Errorf("parse openapi.yaml: %w", err)
	}
	out, err := json.MarshalIndent(normalize(doc), "", "  ")
	if err != nil {
		return nil, fmt.Errorf("encode openapi.json: %w", err)
	}
	return append(out, '\n'), nil
}

// normalize makes a decoded YAML tree encodable as JSON: YAML may use
// non-string mapping keys (a bare 200 response code, for one), and it decodes
// untagged timestamps to time.Time.
func normalize(v any) any {
	switch v := v.(type) {
	case map[string]any:
		for k, child := range v {
			v[k] = normalize(child)
		}
		return v
	case map[any]any:
		out := make(map[string]any, len(v))
		for k, child := range v {
			out[fmt.Sprint(k)] = normalize(child)
		}
		return out
	case []any:
		for i, child := range v {
			v[i] = normalize(child)
		}
		return v
	case time.Time:
		return v.Format(time.RFC3339Nano)
	default:
		return v
	}
}
