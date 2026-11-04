package server

import (
	"encoding/json"
	"io"
	"net/http"
	"os"
	"strings"
	"testing"

	"gopkg.in/yaml.v3"
)

// fetchRaw is a signed-in GET that returns the body as text, for the spec
// documents, which are not JSON objects.
func (e *env) fetchRaw(token, path string) (int, string, http.Header) {
	e.t.Helper()
	req, err := http.NewRequest(http.MethodGet, e.ts.URL+path, nil)
	if err != nil {
		e.t.Fatal(err)
	}
	if token != "" {
		req.Header.Set("Authorization", "Bearer "+token)
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		e.t.Fatal(err)
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(resp.Body)
	return resp.StatusCode, string(raw), resp.Header
}

func TestSpecDocumentsAgreeAndMatchTheBuild(t *testing.T) {
	e := newEnv(t, &fakeEngine{})

	status, yamlBody, header := e.fetchRaw(e.token, "/openapi.yaml")
	if status != http.StatusOK {
		t.Fatalf("GET /openapi.yaml = %d", status)
	}
	if ct := header.Get("Content-Type"); !strings.HasPrefix(ct, "application/yaml") {
		t.Errorf("/openapi.yaml content type = %q", ct)
	}
	if header.Get("Cache-Control") != "no-cache" {
		t.Errorf("/openapi.yaml Cache-Control = %q", header.Get("Cache-Control"))
	}
	disk, err := os.ReadFile(specPath)
	if err != nil {
		t.Fatal(err)
	}
	if yamlBody != string(disk) {
		t.Error("/openapi.yaml is not the repository's api/openapi.yaml byte for byte")
	}

	status, jsonBody, header := e.fetchRaw(e.token, "/openapi.json")
	if status != http.StatusOK {
		t.Fatalf("GET /openapi.json = %d", status)
	}
	if ct := header.Get("Content-Type"); !strings.HasPrefix(ct, "application/json") {
		t.Errorf("/openapi.json content type = %q", ct)
	}

	var fromYAML, fromJSON map[string]any
	if err := yaml.Unmarshal([]byte(yamlBody), &fromYAML); err != nil {
		t.Fatalf("served YAML does not parse: %v", err)
	}
	if err := json.Unmarshal([]byte(jsonBody), &fromJSON); err != nil {
		t.Fatalf("served JSON does not parse: %v", err)
	}
	yamlInfo, _ := fromYAML["info"].(map[string]any)
	jsonInfo, _ := fromJSON["info"].(map[string]any)
	if yamlInfo["version"] != SpecVersion || jsonInfo["version"] != SpecVersion {
		t.Errorf("info.version: yaml %v, json %v, build %q", yamlInfo["version"], jsonInfo["version"], SpecVersion)
	}
	if len(fromJSON["paths"].(map[string]any)) != len(fromYAML["paths"].(map[string]any)) {
		t.Error("the JSON and YAML documents list different paths")
	}
}

func TestSpecDocumentsAreAdminOnly(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	member := e.signIn("member", false)

	for _, path := range []string{"/openapi.yaml", "/openapi.json"} {
		if status, body, _ := e.callWith("", http.MethodGet, path, nil); status != http.StatusUnauthorized || str(body, "error", "code") != "unauthenticated" {
			t.Errorf("anonymous GET %s = %d %v, want 401 unauthenticated", path, status, body)
		}
		if status, body, _ := e.callWith(member, http.MethodGet, path, nil); status != http.StatusForbidden || str(body, "error", "code") != "forbidden" {
			t.Errorf("member GET %s = %d %v, want 403 forbidden", path, status, body)
		}
	}
}
