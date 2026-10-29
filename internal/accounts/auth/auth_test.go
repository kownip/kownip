package auth_test

import (
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"io"
	"math"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/accounts/auth"
	"github.com/kownip/moss/internal/accounts/users"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/db/dbtest"
	"github.com/kownip/moss/internal/playback"
)

const testPassword = "correct horse battery"

// clock is a fake clock the tests advance by hand.
type clock struct {
	mu sync.Mutex
	t  time.Time
}

func (c *clock) Now() time.Time {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.t
}

func (c *clock) Advance(d time.Duration) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.t = c.t.Add(d)
}

// harness is one auth service over a fresh database, served over HTTP.
type harness struct {
	t     *testing.T
	clock *clock
	users *users.Service
	svc   *auth.Service
	db    *sql.DB
	srv   *httptest.Server
}

func newHarness(t *testing.T, cfg auth.Config) *harness {
	t.Helper()
	database := dbtest.Open(t)
	clk := &clock{t: time.Now().UTC()}
	userSvc := users.NewServiceWithClock(users.NewStore(database), clk.Now)
	if cfg.TTL == 0 {
		cfg.TTL = 10 * time.Hour
	}
	if cfg.MaxAge == 0 {
		cfg.MaxAge = 30 * time.Hour
	}
	cfg.Now = clk.Now
	svc := auth.New(userSvc, cfg, nil)
	handler := auth.NewHandler(svc, nil)

	mux := api.NewMux()
	handler.Routes(mux)
	mux.Handle("GET /whoami", api.Handle(func(w http.ResponseWriter, r *http.Request) error {
		api.WriteJSON(w, http.StatusOK, map[string]string{"user_id": playback.UserID(r.Context())})
		return nil
	}, nil))

	srv := httptest.NewServer(handler.Authenticate(mux))
	t.Cleanup(srv.Close)
	return &harness{t: t, clock: clk, users: userSvc, svc: svc, db: database, srv: srv}
}

func (h *harness) createUser(username string, admin bool) users.User {
	h.t.Helper()
	user, err := h.users.Create(context.Background(), username, "", testPassword, admin)
	if err != nil {
		h.t.Fatalf("create %s: %v", username, err)
	}
	return user
}

// response is one completed HTTP response.
type response struct {
	status  int
	header  http.Header
	body    []byte
	cookies []*http.Cookie
}

func (h *harness) do(method, path, body string, options ...func(*http.Request)) response {
	h.t.Helper()
	var reader io.Reader
	if body != "" {
		reader = strings.NewReader(body)
	}
	req, err := http.NewRequest(method, h.srv.URL+path, reader)
	if err != nil {
		h.t.Fatal(err)
	}
	if body != "" {
		req.Header.Set("Content-Type", "application/json")
	}
	for _, option := range options {
		option(req)
	}
	resp, err := h.srv.Client().Do(req)
	if err != nil {
		h.t.Fatal(err)
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(resp.Body)
	return response{status: resp.StatusCode, header: resp.Header, body: raw, cookies: resp.Cookies()}
}

func withBearer(token string) func(*http.Request) {
	return func(r *http.Request) { r.Header.Set("Authorization", "Bearer "+token) }
}

func withRawAuthorization(value string) func(*http.Request) {
	return func(r *http.Request) { r.Header.Set("Authorization", value) }
}

func withCookie(token string) func(*http.Request) {
	return func(r *http.Request) {
		r.AddCookie(&http.Cookie{Name: auth.CookieName, Value: token})
	}
}

func (h *harness) login(username, password string) response {
	h.t.Helper()
	return h.do("POST", "/api/v1/auth/login",
		fmt.Sprintf(`{"username":%q,"password":%q}`, username, password))
}

type loginBody struct {
	Token     string    `json:"token"`
	ExpiresAt time.Time `json:"expires_at"`
	User      struct {
		ID          string `json:"id"`
		Username    string `json:"username"`
		DisplayName string `json:"display_name"`
		IsAdmin     bool   `json:"is_admin"`
	} `json:"user"`
}

func decodeLogin(t *testing.T, res response) loginBody {
	t.Helper()
	var body loginBody
	if err := json.Unmarshal(res.body, &body); err != nil {
		t.Fatalf("decode login %q: %v", res.body, err)
	}
	return body
}

func errorCode(t *testing.T, res response) string {
	t.Helper()
	var body struct {
		Error struct {
			Code    string `json:"code"`
			Message string `json:"message"`
		} `json:"error"`
	}
	if err := json.Unmarshal(res.body, &body); err != nil {
		t.Fatalf("decode error %q: %v", res.body, err)
	}
	return body.Error.Code
}

func sessionCookie(res response) *http.Cookie {
	for _, cookie := range res.cookies {
		if cookie.Name == auth.CookieName {
			return cookie
		}
	}
	return nil
}

func mustLogin(t *testing.T, h *harness, username string) string {
	t.Helper()
	res := h.login(username, testPassword)
	if res.status != http.StatusOK {
		t.Fatalf("login %s = %d: %s", username, res.status, res.body)
	}
	token := decodeLogin(t, res).Token
	if token == "" {
		t.Fatal("login returned an empty token")
	}
	return token
}

func TestLoginOK(t *testing.T) {
	h := newHarness(t, auth.Config{TTL: 10 * time.Hour, MaxAge: 30 * time.Hour})
	alice := h.createUser("alice", true)
	t0 := h.clock.Now()

	res := h.login("alice", testPassword)
	if res.status != http.StatusOK {
		t.Fatalf("login = %d: %s", res.status, res.body)
	}
	body := decodeLogin(t, res)
	if body.Token == "" {
		t.Error("token is empty")
	}
	if got, want := body.ExpiresAt.Unix(), t0.Add(10*time.Hour).Unix(); got != want {
		t.Errorf("expires_at = %v, want %v", got, want)
	}
	if body.User.Username != "alice" || !body.User.IsAdmin || body.User.ID != alice.ID {
		t.Errorf("user = %+v, want alice as admin", body.User)
	}

	cookie := sessionCookie(res)
	if cookie == nil {
		t.Fatal("no session cookie")
	}
	if cookie.Value != body.Token || !cookie.HttpOnly || cookie.SameSite != http.SameSiteLaxMode ||
		cookie.Path != "/" || cookie.Secure {
		t.Errorf("cookie = %+v", cookie)
	}
}

func TestLoginCookieSecure(t *testing.T) {
	h := newHarness(t, auth.Config{TTL: 10 * time.Hour, MaxAge: 30 * time.Hour, CookieSecure: true})
	h.createUser("alice", false)

	res := h.login("alice", testPassword)
	if res.status != http.StatusOK {
		t.Fatalf("login = %d: %s", res.status, res.body)
	}
	cookie := sessionCookie(res)
	if cookie == nil || !cookie.Secure {
		t.Errorf("cookie = %+v, want Secure", cookie)
	}
}

func TestLoginFailuresAreIdentical(t *testing.T) {
	h := newHarness(t, auth.Config{})
	h.createUser("alice", false)
	bob := h.createUser("bob", false)
	if err := h.users.SetDisabled(context.Background(), bob.ID, true); err != nil {
		t.Fatal(err)
	}

	responses := []response{
		h.login("alice", "wrong password"),
		h.login("ghost", testPassword),
		h.login("bob", testPassword),
	}
	for i, res := range responses {
		if res.status != http.StatusUnauthorized {
			t.Fatalf("failure %d = %d: %s", i, res.status, res.body)
		}
		if code := errorCode(t, res); code != "invalid_credentials" {
			t.Errorf("failure %d code = %s", i, code)
		}
		if len(res.cookies) != 0 {
			t.Errorf("failure %d set a cookie: %+v", i, res.cookies)
		}
	}
	for i := 1; i < len(responses); i++ {
		if string(responses[i].body) != string(responses[0].body) {
			t.Errorf("failure %d body %q differs from %q", i, responses[i].body, responses[0].body)
		}
	}
}

func TestLogoutRevokes(t *testing.T) {
	h := newHarness(t, auth.Config{})
	h.createUser("alice", false)
	token := mustLogin(t, h, "alice")

	res := h.do("POST", "/api/v1/auth/logout", "", withBearer(token))
	if res.status != http.StatusNoContent {
		t.Fatalf("logout = %d: %s", res.status, res.body)
	}
	cookie := sessionCookie(res)
	if cookie == nil || cookie.MaxAge >= 0 {
		t.Errorf("logout cookie = %+v, want a cleared one", cookie)
	}

	me := h.do("GET", "/api/v1/auth/me", "", withBearer(token))
	if me.status != http.StatusUnauthorized || errorCode(t, me) != "unauthenticated" {
		t.Errorf("me after logout = %d %s", me.status, me.body)
	}
	if anonymous := h.do("POST", "/api/v1/auth/logout", ""); anonymous.status != http.StatusNoContent {
		t.Errorf("logout without credentials = %d, want 204", anonymous.status)
	}
}

func TestExpiredAndRevokedRejected(t *testing.T) {
	h := newHarness(t, auth.Config{TTL: 10 * time.Hour, MaxAge: 30 * time.Hour})
	h.createUser("alice", false)
	token := mustLogin(t, h, "alice")

	h.clock.Advance(10*time.Hour + time.Second)
	if res := h.do("GET", "/api/v1/auth/me", "", withBearer(token)); res.status != http.StatusUnauthorized {
		t.Errorf("me after expiry = %d, want 401", res.status)
	}

	revoked := mustLogin(t, h, "alice")
	session, _, err := h.users.LookupSession(context.Background(), revoked)
	if err != nil {
		t.Fatal(err)
	}
	if err := h.users.RevokeSession(context.Background(), session.ID); err != nil {
		t.Fatal(err)
	}
	if res := h.do("GET", "/api/v1/auth/me", "", withBearer(revoked)); res.status != http.StatusUnauthorized {
		t.Errorf("me after revoke = %d, want 401", res.status)
	}
}

func TestBearerAndCookieBothWork(t *testing.T) {
	h := newHarness(t, auth.Config{})
	alice := h.createUser("alice", false)
	token := mustLogin(t, h, "alice")

	for name, option := range map[string]func(*http.Request){
		"bearer":    withBearer(token),
		"cookie":    withCookie(token),
		"lowercase": withRawAuthorization("bearer " + token),
	} {
		res := h.do("GET", "/api/v1/auth/me", "", option)
		if res.status != http.StatusOK {
			t.Fatalf("me with %s = %d: %s", name, res.status, res.body)
		}
		if !strings.Contains(string(res.body), `"username":"alice"`) {
			t.Errorf("me with %s = %s", name, res.body)
		}
	}

	bad := h.do("GET", "/api/v1/auth/me", "", withRawAuthorization("Bearer not-a-token"), withCookie(token))
	if bad.status != http.StatusUnauthorized {
		t.Errorf("bad bearer with a valid cookie = %d, want 401", bad.status)
	}

	whoami := h.do("GET", "/whoami", "", withBearer(token))
	var body struct {
		UserID string `json:"user_id"`
	}
	if err := json.Unmarshal(whoami.body, &body); err != nil {
		t.Fatal(err)
	}
	if body.UserID != alice.ID {
		t.Errorf("whoami = %q, want %q", body.UserID, alice.ID)
	}
	anonymous := h.do("GET", "/whoami", "")
	if err := json.Unmarshal(anonymous.body, &body); err != nil {
		t.Fatal(err)
	}
	if body.UserID != playback.LocalUser {
		t.Errorf("anonymous whoami = %q, want %q", body.UserID, playback.LocalUser)
	}
}

func TestMeWithoutSession(t *testing.T) {
	h := newHarness(t, auth.Config{})
	res := h.do("GET", "/api/v1/auth/me", "")
	if res.status != http.StatusUnauthorized || errorCode(t, res) != "unauthenticated" {
		t.Errorf("me = %d %s", res.status, res.body)
	}
}

func TestSessionRenewal(t *testing.T) {
	h := newHarness(t, auth.Config{TTL: 10 * time.Hour, MaxAge: 30 * time.Hour})
	h.createUser("alice", false)
	t0 := h.clock.Now()
	token := mustLogin(t, h, "alice")

	h.clock.Advance(4 * time.Hour)
	res := h.do("GET", "/api/v1/auth/me", "", withCookie(token))
	if res.status != http.StatusOK {
		t.Fatalf("me at 4h = %d: %s", res.status, res.body)
	}
	if cookie := sessionCookie(res); cookie != nil {
		t.Errorf("early request renewed the cookie: %+v", cookie)
	}

	h.clock.Advance(2 * time.Hour)
	res = h.do("GET", "/api/v1/auth/me", "", withCookie(token))
	if res.status != http.StatusOK {
		t.Fatalf("me at 6h = %d: %s", res.status, res.body)
	}
	cookie := sessionCookie(res)
	if cookie == nil {
		t.Fatal("past half of the TTL no new cookie was sent")
	}
	want := t0.Add(16 * time.Hour)
	if math.Abs(cookie.Expires.Sub(want).Seconds()) > 1 {
		t.Errorf("renewed cookie expires at %v, want %v", cookie.Expires, want)
	}

	h.clock.Advance(6 * time.Hour)
	res = h.do("GET", "/api/v1/auth/me", "", withBearer(token))
	if res.status != http.StatusOK {
		t.Fatalf("bearer me = %d: %s", res.status, res.body)
	}
	if cookie := sessionCookie(res); cookie != nil {
		t.Errorf("bearer request sent a cookie: %+v", cookie)
	}

	for i := 0; i < 6; i++ {
		h.clock.Advance(6 * time.Hour)
		_ = h.do("GET", "/api/v1/auth/me", "", withCookie(token))
		session, _, err := h.users.LookupSession(context.Background(), token)
		if err != nil {
			continue
		}
		if session.ExpiresAt.After(t0.Add(30 * time.Hour)) {
			t.Fatalf("expiry %v passes the maximum age %v", session.ExpiresAt, t0.Add(30*time.Hour))
		}
	}

	h.clock.Advance(6 * time.Hour)
	if res := h.do("GET", "/api/v1/auth/me", "", withCookie(token)); res.status != http.StatusUnauthorized {
		t.Errorf("me at %v = %d, want 401", h.clock.Now().Sub(t0), res.status)
	}
}

func TestLastSeenAtThrottled(t *testing.T) {
	h := newHarness(t, auth.Config{})
	h.createUser("alice", false)
	t0 := h.clock.Now()
	token := mustLogin(t, h, "alice")

	session, _, err := h.users.LookupSession(context.Background(), token)
	if err != nil {
		t.Fatal(err)
	}
	if session.LastSeenAt.UnixMilli() != t0.UnixMilli() {
		t.Fatalf("last seen at login = %v, want %v", session.LastSeenAt, t0)
	}

	h.clock.Advance(30 * time.Second)
	h.do("GET", "/api/v1/auth/me", "", withCookie(token))
	session, _, err = h.users.LookupSession(context.Background(), token)
	if err != nil {
		t.Fatal(err)
	}
	if session.LastSeenAt.UnixMilli() != t0.UnixMilli() {
		t.Errorf("last seen after 30s = %v, want the login time %v", session.LastSeenAt, t0)
	}

	h.clock.Advance(31 * time.Second)
	h.do("GET", "/api/v1/auth/me", "", withCookie(token))
	session, _, err = h.users.LookupSession(context.Background(), token)
	if err != nil {
		t.Fatal(err)
	}
	if session.LastSeenAt.UnixMilli() != h.clock.Now().UnixMilli() {
		t.Errorf("last seen after 61s = %v, want %v", session.LastSeenAt, h.clock.Now())
	}
}

func TestTokenNeverStored(t *testing.T) {
	h := newHarness(t, auth.Config{})
	h.createUser("alice", false)
	token := mustLogin(t, h, "alice")

	rows, err := h.db.Query("SELECT * FROM auth_sessions")
	if err != nil {
		t.Fatal(err)
	}
	defer rows.Close()
	columns, err := rows.Columns()
	if err != nil {
		t.Fatal(err)
	}
	seen := 0
	for rows.Next() {
		seen++
		values := make([]any, len(columns))
		targets := make([]any, len(columns))
		for i := range values {
			targets[i] = &values[i]
		}
		if err := rows.Scan(targets...); err != nil {
			t.Fatal(err)
		}
		for _, value := range values {
			var column string
			switch v := value.(type) {
			case nil:
			case []byte:
				column = string(v)
			case string:
				column = v
			default:
				column = fmt.Sprint(v)
			}
			if strings.Contains(column, token) {
				t.Fatalf("the raw token appears in auth_sessions: %q", column)
			}
		}
	}
	if err := rows.Err(); err != nil {
		t.Fatal(err)
	}
	if seen == 0 {
		t.Fatal("no session row was stored")
	}
}

func TestDisabledUserSessionRejected(t *testing.T) {
	h := newHarness(t, auth.Config{})
	alice := h.createUser("alice", false)
	token := mustLogin(t, h, "alice")

	if err := h.users.SetDisabled(context.Background(), alice.ID, true); err != nil {
		t.Fatal(err)
	}
	if res := h.do("GET", "/api/v1/auth/me", "", withBearer(token)); res.status != http.StatusUnauthorized {
		t.Errorf("me for a disabled user = %d, want 401", res.status)
	}
}

func TestLoginRateLimit(t *testing.T) {
	h := newHarness(t, auth.Config{})
	h.createUser("alice", false)

	attempt := func(username string) response {
		return h.login(username, "wrong password")
	}
	for i := 0; i < 10; i++ {
		username := "alice"
		if i == 0 {
			username = "Alice"
		}
		if res := attempt(username); res.status != http.StatusUnauthorized {
			t.Fatalf("failure %d = %d: %s", i, res.status, res.body)
		}
	}

	res := attempt("alice")
	if res.status != http.StatusTooManyRequests || res.header.Get("Retry-After") != "60" ||
		errorCode(t, res) != "too_many_attempts" {
		t.Fatalf("11th attempt = %d %q: %s", res.status, res.header.Get("Retry-After"), res.body)
	}
	if res := h.login("alice", testPassword); res.status != http.StatusTooManyRequests {
		t.Errorf("correct password while locked = %d, want 429", res.status)
	}

	h.clock.Advance(time.Minute)
	if res := attempt("alice"); res.status != http.StatusUnauthorized {
		t.Fatalf("failure after the lock = %d: %s", res.status, res.body)
	}
	res = attempt("alice")
	if res.status != http.StatusTooManyRequests || res.header.Get("Retry-After") != "120" {
		t.Fatalf("second lock = %d %q: %s", res.status, res.header.Get("Retry-After"), res.body)
	}

	h.clock.Advance(2 * time.Minute)
	if res := h.login("alice", testPassword); res.status != http.StatusOK {
		t.Fatalf("login after the lock = %d: %s", res.status, res.body)
	}
	for i := 0; i < 10; i++ {
		if res := attempt("alice"); res.status != http.StatusUnauthorized {
			t.Fatalf("failure after reset %d = %d: %s", i, res.status, res.body)
		}
	}
	if res := attempt("alice"); res.status != http.StatusTooManyRequests {
		t.Errorf("attempt after a fresh ten failures = %d, want 429", res.status)
	}
}

func TestLoginRateLimitUnknownUser(t *testing.T) {
	h := newHarness(t, auth.Config{})
	h.createUser("alice", false)

	for i := 0; i < 10; i++ {
		if res := h.login("ghost", "wrong password"); res.status != http.StatusUnauthorized {
			t.Fatalf("ghost failure %d = %d: %s", i, res.status, res.body)
		}
	}
	if res := h.login("ghost", "wrong password"); res.status != http.StatusTooManyRequests {
		t.Errorf("ghost attempt = %d, want 429", res.status)
	}
	if res := h.login("alice", testPassword); res.status != http.StatusOK {
		t.Errorf("another username = %d, want 200", res.status)
	}
}

func TestLoginBadJSON(t *testing.T) {
	h := newHarness(t, auth.Config{})
	h.createUser("alice", false)

	for _, body := range []string{`{`, `{"username":"alice","password":"x","colour":"red"}`} {
		res := h.do("POST", "/api/v1/auth/login", body)
		if res.status != http.StatusBadRequest || errorCode(t, res) != "invalid_json" {
			t.Errorf("body %q = %d %s", body, res.status, res.body)
		}
	}
}
