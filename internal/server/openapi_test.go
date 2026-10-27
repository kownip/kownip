package server

import (
	"fmt"
	"os"
	"slices"
	"sort"
	"strings"
	"testing"

	"gopkg.in/yaml.v3"
)

// specPath is the hand-written OpenAPI contract, see docs/api.md.
const specPath = "../../api/openapi.yaml"

// specRoutes maps the prefix routes that have no method to the spec path that
// documents them. "/api/" is the JSON 404 fallback and has no operation.
var specRoutes = map[string]string{
	"/video/": "GET /video/{token}/{path}",
}

var httpMethods = []string{"get", "put", "post", "delete", "options", "head", "patch", "trace"}

type specOperation struct {
	Tags     []string         `yaml:"tags"`
	Status   string           `yaml:"x-status"`
	Security []map[string]any `yaml:"security"`
}

func loadSpec(t *testing.T) (doc map[string]any, ops map[string]specOperation) {
	t.Helper()
	raw, err := os.ReadFile(specPath)
	if err != nil {
		t.Fatal(err)
	}
	var paths struct {
		Paths map[string]map[string]yaml.Node `yaml:"paths"`
	}
	if err := yaml.Unmarshal(raw, &paths); err != nil {
		t.Fatalf("parse %s: %v", specPath, err)
	}
	if err := yaml.Unmarshal(raw, &doc); err != nil {
		t.Fatalf("parse %s: %v", specPath, err)
	}
	ops = map[string]specOperation{}
	for path, item := range paths.Paths {
		for method, node := range item {
			if !slices.Contains(httpMethods, method) {
				continue
			}
			var op specOperation
			if err := node.Decode(&op); err != nil {
				t.Fatalf("%s %s: %v", method, path, err)
			}
			ops[strings.ToUpper(method)+" "+path] = op
		}
	}
	return doc, ops
}

func TestSpecVersionMatchesConst(t *testing.T) {
	doc, _ := loadSpec(t)
	info, ok := doc["info"].(map[string]any)
	if !ok {
		t.Fatal("spec has no info object")
	}
	if got := info["version"]; got != SpecVersion {
		t.Errorf("api/openapi.yaml info.version = %v, server.SpecVersion = %q", got, SpecVersion)
	}
}

func TestSpecMatchesRoutes(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	_, ops := loadSpec(t)

	registered := map[string]bool{}
	for _, route := range New(e.app).Routes() {
		if route == "/api/" {
			continue
		}
		if mapped, ok := specRoutes[route]; ok {
			route = mapped
		}
		registered[route] = true
		op, ok := ops[route]
		switch {
		case !ok:
			t.Errorf("route %q is not in %s", route, specPath)
		case op.Status == "proposed":
			t.Errorf("route %q is registered but the spec still marks it x-status: proposed", route)
		}
	}
	for key, op := range ops {
		if !registered[key] && op.Status != "proposed" {
			t.Errorf("spec lists %q but no such route is registered (mark it x-status: proposed if it is not built)", key)
		}
	}
}

func TestSpecOperationsAreTaggedAndSecured(t *testing.T) {
	_, ops := loadSpec(t)
	keys := make([]string, 0, len(ops))
	for k := range ops {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	for _, key := range keys {
		op := ops[key]
		admin, user := slices.Contains(op.Tags, "admin"), slices.Contains(op.Tags, "user")
		if !admin && !user {
			t.Errorf("%s: needs the tag admin, user or both (tags %v)", key, op.Tags)
		}
		if op.Security == nil {
			t.Errorf("%s: needs an explicit security entry (use [] for none)", key)
		}
		for _, req := range op.Security {
			for scheme := range req {
				if scheme == "userToken" && !user {
					t.Errorf("%s: admin-only operation accepts userToken", key)
				}
				if scheme == "adminToken" && !admin {
					t.Errorf("%s: user-only operation lists adminToken", key)
				}
			}
		}
	}
}

func TestSpecRefsResolve(t *testing.T) {
	doc, _ := loadSpec(t)
	var walk func(v any)
	walk = func(v any) {
		switch v := v.(type) {
		case map[string]any:
			for k, child := range v {
				if ref, ok := child.(string); ok && k == "$ref" {
					if err := resolveRef(doc, ref); err != nil {
						t.Error(err)
					}
					continue
				}
				walk(child)
			}
		case []any:
			for _, child := range v {
				walk(child)
			}
		}
	}
	walk(doc)
}

func resolveRef(doc map[string]any, ref string) error {
	rest, ok := strings.CutPrefix(ref, "#/")
	if !ok {
		return fmt.Errorf("$ref %q: only local references are supported", ref)
	}
	var cur any = doc
	for _, part := range strings.Split(rest, "/") {
		m, ok := cur.(map[string]any)
		if !ok {
			return fmt.Errorf("$ref %q does not resolve", ref)
		}
		if cur, ok = m[part]; !ok {
			return fmt.Errorf("$ref %q does not resolve", ref)
		}
	}
	return nil
}
