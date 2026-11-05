package openapi

import (
	"encoding/json"
	"strings"
	"testing"
)

// YAML turns a bare 200 key into an int and an untagged date into a time;
// JSON needs both as strings.
func TestYAMLToJSONHandlesNonStringKeysAndDates(t *testing.T) {
	raw := []byte("openapi: 3.1.0\ninfo:\n  version: 0.33.0\n  released: 2026-11-04\npaths:\n  /x:\n    get:\n      responses:\n        200:\n          description: ok\n")
	out, err := yamlToJSON(raw)
	if err != nil {
		t.Fatal(err)
	}
	var doc map[string]any
	if err := json.Unmarshal(out, &doc); err != nil {
		t.Fatalf("output is not JSON: %v", err)
	}
	info := doc["info"].(map[string]any)
	if info["version"] != "0.33.0" {
		t.Errorf("info.version = %v", info["version"])
	}
	if !strings.HasPrefix(info["released"].(string), "2026-11-04") {
		t.Errorf("released = %v", info["released"])
	}
	responses := doc["paths"].(map[string]any)["/x"].(map[string]any)["get"].(map[string]any)["responses"].(map[string]any)
	if _, ok := responses["200"]; !ok {
		t.Errorf("responses = %v, want key \"200\"", responses)
	}
}

func TestEmbeddedJSONParsesAndKeepsVersion(t *testing.T) {
	out, err := JSON()
	if err != nil {
		t.Fatal(err)
	}
	var doc map[string]any
	if err := json.Unmarshal(out, &doc); err != nil {
		t.Fatalf("embedded JSON does not parse: %v", err)
	}
	if doc["info"].(map[string]any)["version"] == nil {
		t.Error("embedded JSON has no info.version")
	}
}
