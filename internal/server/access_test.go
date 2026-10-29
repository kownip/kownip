package server

import (
	"net/http"
	"slices"
	"strings"
	"testing"
)

// concretePath turns a route pattern into a request path.
func concretePath(pattern string) (method, path string) {
	method, path, _ = strings.Cut(pattern, " ")
	for _, name := range []string{"{id}", "{token}", "{path...}", "{path}"} {
		path = strings.ReplaceAll(path, name, "x")
	}
	return method, path
}

func gatedRoutes(e *env) []string {
	var out []string
	for _, route := range New(e.app).Routes() {
		if route == "/api/" || route == "/video/" || publicRoutes[route] {
			continue
		}
		out = append(out, route)
	}
	return out
}

func TestRoutesRequireSignIn(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	user := e.signIn("viewer", false)
	routes := gatedRoutes(e)
	if len(routes) < 30 {
		t.Fatalf("only %d gated routes found", len(routes))
	}
	for _, route := range routes {
		method, path := concretePath(route)

		status, body, _ := e.callWith("", method, path, nil)
		if status != http.StatusUnauthorized || str(body, "error", "code") != "unauthenticated" {
			t.Errorf("%s without credentials = %d %v, want 401 unauthenticated", route, status, body)
		}
		status, body, _ = e.callWith("not-a-token", method, path, nil)
		if status != http.StatusUnauthorized {
			t.Errorf("%s with a bad token = %d %v, want 401", route, status, body)
		}

		status, body, _ = e.callWith(user, method, path, nil)
		forbidden := status == http.StatusForbidden && str(body, "error", "code") == "forbidden"
		if adminRoutes[route] && !forbidden {
			t.Errorf("%s as a non-admin = %d %v, want 403 forbidden", route, status, body)
		}
		if !adminRoutes[route] && (forbidden || status == http.StatusUnauthorized) {
			t.Errorf("%s as a non-admin = %d %v, want it allowed", route, status, body)
		}

		status, body, _ = e.callWith(e.token, method, path, nil)
		if status == http.StatusUnauthorized || (status == http.StatusForbidden && str(body, "error", "code") == "forbidden") {
			t.Errorf("%s as an admin = %d %v, want it allowed", route, status, body)
		}
	}
}

func TestPublicRoutesNeedNoSession(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	if resp, err := http.Get(e.ts.URL + "/metrics"); err != nil || resp.StatusCode != http.StatusOK {
		t.Errorf("GET /metrics = %v, %v, want 200", resp, err)
	}
	for _, route := range []string{"GET /healthz", "GET /api/v1/auth/setup", "POST /api/v1/auth/logout"} {
		method, path := concretePath(route)
		if status, body, _ := e.callWith("", method, path, nil); status == http.StatusUnauthorized {
			t.Errorf("%s = %d %v, want it public", route, status, body)
		}
	}
	// A bad login is 401 invalid_credentials, not unauthenticated.
	status, body, _ := e.callWith("", "POST", "/api/v1/auth/login", obj{"username": "x", "password": "y"})
	if status != http.StatusUnauthorized || str(body, "error", "code") != "invalid_credentials" {
		t.Errorf("login = %d %v", status, body)
	}
}

func TestMeNeedsSession(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	if status, body, _ := e.callWith("", "GET", "/api/v1/auth/me", nil); status != http.StatusUnauthorized ||
		str(body, "error", "code") != "unauthenticated" {
		t.Errorf("me without a session = %d %v", status, body)
	}
}

// 401 comes second to routing: an unknown /api/ path is a JSON 404 for
// everyone, signed in or not.
func TestUnknownAPIPathIsNotFoundWithoutSession(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	status, body, _ := e.callWith("", "GET", "/api/v1/nope", nil)
	if status != http.StatusNotFound || str(body, "error", "code") != "not_found" {
		t.Errorf("unknown path = %d %v", status, body)
	}
}

func TestDisabledUserLosesAccessAtOnce(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	token := e.signIn("viewer", false)
	if status, _, _ := e.callWith(token, "GET", "/api/v1/continue-watching", nil); status != http.StatusOK {
		t.Fatalf("before disable = %d", status)
	}
	user, err := e.app.Users.ByUsername(t.Context(), "viewer")
	if err != nil {
		t.Fatal(err)
	}
	if err := e.app.Users.SetDisabled(t.Context(), user.ID, true); err != nil {
		t.Fatal(err)
	}
	if status, _, _ := e.callWith(token, "GET", "/api/v1/continue-watching", nil); status != http.StatusUnauthorized {
		t.Errorf("after disable = %d, want 401 despite the lookup cache", status)
	}
}

func TestLogoutRevokesAtOnce(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	token := e.signIn("viewer", false)
	if status, _, _ := e.callWith(token, "GET", "/api/v1/continue-watching", nil); status != http.StatusOK {
		t.Fatalf("before logout = %d", status)
	}
	if status, _, _ := e.callWith(token, "POST", "/api/v1/auth/logout", nil); status != http.StatusNoContent {
		t.Fatalf("logout = %d", status)
	}
	if status, _, _ := e.callWith(token, "GET", "/api/v1/continue-watching", nil); status != http.StatusUnauthorized {
		t.Errorf("after logout = %d, want 401", status)
	}
}

// The server's public and admin lists must match what the spec promises.
func TestSpecAccessMatchesServer(t *testing.T) {
	_, ops := loadSpec(t)
	for key, op := range ops {
		if op.Status == "proposed" {
			continue
		}
		public := op.Security != nil && len(op.Security) == 0
		if key == "GET /video/{token}/{path}" {
			if !public {
				t.Errorf("%s should be security: []", key)
			}
			continue
		}
		withSession := false
		for _, req := range op.Security {
			for scheme := range req {
				if scheme == "bearerAuth" || scheme == "cookieAuth" {
					withSession = true
				}
			}
		}
		switch {
		case key == "GET /metrics":
			if !publicRoutes[key] || withSession {
				t.Errorf("%s: public on the server, adminToken in the spec", key)
			}
		case key == "POST /api/v1/auth/logout":
			if !publicRoutes[key] {
				t.Errorf("%s should be public on the server", key)
			}
		case public != publicRoutes[key]:
			t.Errorf("%s: spec public=%v, server public=%v", key, public, publicRoutes[key])
		case !public && !withSession:
			t.Errorf("%s: gated by the server but the spec lists no session scheme", key)
		}
		adminOnly := slices.Contains(op.Tags, "admin") && !slices.Contains(op.Tags, "user") && !slices.Contains(op.Tags, "ops")
		if adminOnly != adminRoutes[key] {
			t.Errorf("%s: spec admin-only=%v, server admin=%v", key, adminOnly, adminRoutes[key])
		}
	}
	for route := range adminRoutes {
		if _, ok := ops[route]; !ok {
			t.Errorf("adminRoutes lists %q which the spec lacks", route)
		}
	}
}
