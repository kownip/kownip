package signedlink

import (
	"encoding/base64"
	"errors"
	"math/rand"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/secrets"
)

const testKey = "test-signing-key-0123456789"

var baseTime = time.Unix(1_700_000_000, 0)

func newSigner(t *testing.T) *Signer {
	t.Helper()
	s, err := New(secrets.New(testKey))
	if err != nil {
		t.Fatalf("New: %v", err)
	}
	return s
}

func TestNewRequiresKey(t *testing.T) {
	if _, err := New(secrets.Secret{}); err == nil {
		t.Fatal("expected an error for an unset key")
	}
}

func TestRoundTrip(t *testing.T) {
	s := newSigner(t)
	token := s.Issue("file-42", time.Minute, baseTime)

	claims, err := s.Verify(token, baseTime)
	if err != nil {
		t.Fatalf("Verify: %v", err)
	}
	if claims.FileID != "file-42" {
		t.Errorf("FileID = %q, want %q", claims.FileID, "file-42")
	}
	if want := baseTime.Add(time.Minute).Unix(); claims.Expires.Unix() != want {
		t.Errorf("Expires = %d, want %d", claims.Expires.Unix(), want)
	}
}

func TestIssueHandlesOddFileIDs(t *testing.T) {
	s := newSigner(t)
	for _, id := range []string{"", "0", "a:b:c", "12:34", "/hls/../master.m3u8?x=%2F"} {
		claims, err := s.Verify(s.Issue(id, time.Minute, baseTime), baseTime)
		if err != nil {
			t.Errorf("file id %q: %v", id, err)
			continue
		}
		if claims.FileID != id {
			t.Errorf("FileID = %q, want %q", claims.FileID, id)
		}
	}
}

func TestVerifyErrors(t *testing.T) {
	s := newSigner(t)
	other := func() *Signer {
		o, err := New(secrets.New("a-different-key"))
		if err != nil {
			t.Fatal(err)
		}
		return o
	}()

	valid := s.Issue("file-1", time.Minute, baseTime)
	raw, err := base64.RawURLEncoding.DecodeString(valid)
	if err != nil {
		t.Fatal(err)
	}

	badPayload := append([]byte(nil), raw...)
	badPayload[0] ^= 0x01 // inside the length prefix, still checksum-invalid
	badMAC := append([]byte(nil), raw...)
	badMAC[len(badMAC)-1] ^= 0x01

	tests := []struct {
		name  string
		token string
		now   time.Time
		want  error
	}{
		{"empty", "", baseTime, ErrMalformed},
		{"not base64", "!!!not-base64!!!", baseTime, ErrMalformed},
		{"truncated", valid[:len(valid)/2], baseTime, ErrMalformed},
		{"too short", base64.RawURLEncoding.EncodeToString([]byte("short")), baseTime, ErrMalformed},
		{"tampered payload", base64.RawURLEncoding.EncodeToString(badPayload), baseTime, ErrBadSignature},
		{"tampered mac", base64.RawURLEncoding.EncodeToString(badMAC), baseTime, ErrBadSignature},
		{"different key", other.Issue("file-1", time.Minute, baseTime), baseTime, ErrBadSignature},
		{"expired", valid, baseTime.Add(time.Minute + time.Second), ErrExpired},
		{"exact expiry", valid, baseTime.Add(time.Minute), ErrExpired},
		{"just before expiry", valid, baseTime.Add(time.Minute - time.Second), nil},
	}

	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			_, err := s.Verify(tt.token, tt.now)
			if tt.want == nil {
				if err != nil {
					t.Fatalf("Verify: %v", err)
				}
				return
			}
			if !errors.Is(err, tt.want) {
				t.Fatalf("Verify error = %v, want %v", err, tt.want)
			}
		})
	}
}

func TestMiddleware(t *testing.T) {
	s := newSigner(t)
	now := time.Now()
	valid := s.Issue("file-1", time.Minute, now)
	expired := s.Issue("file-1", -time.Minute, now)
	otherFile := s.Issue("file-2", time.Minute, now)

	tests := []struct {
		name     string
		path     string
		wantCode int
		wantPath string // what next should see on success
	}{
		{"missing token", "/", http.StatusNotFound, ""},
		{"empty token segment", "//hls/file-1/master.m3u8", http.StatusNotFound, ""},
		{"bad token", "/garbage/hls/file-1/master.m3u8", http.StatusUnauthorized, ""},
		{"expired", "/" + expired + "/hls/file-1/master.m3u8", http.StatusUnauthorized, ""},
		{"other file", "/" + otherFile + "/hls/file-1/master.m3u8", http.StatusForbidden, ""},
		{"no protocol", "/" + valid, http.StatusForbidden, ""},
		{"success", "/" + valid + "/hls/file-1/master.m3u8", http.StatusOK, "/hls/file-1/master.m3u8"},
	}

	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			var gotPath, gotQuery string
			next := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				gotPath, gotQuery = r.URL.Path, r.URL.RawQuery
				w.WriteHeader(http.StatusOK)
			})

			req := httptest.NewRequest(http.MethodGet, "http://example.test"+tt.path+"?token=abc&part=1", nil)
			rec := httptest.NewRecorder()
			s.Middleware(next).ServeHTTP(rec, req)

			if rec.Code != tt.wantCode {
				t.Fatalf("status = %d, want %d", rec.Code, tt.wantCode)
			}
			if tt.wantPath != "" {
				if gotPath != tt.wantPath {
					t.Errorf("next path = %q, want %q", gotPath, tt.wantPath)
				}
				if gotQuery != "token=abc&part=1" {
					t.Errorf("next query = %q, want it preserved", gotQuery)
				}
			}
		})
	}
}

func TestTokenCharset(t *testing.T) {
	s := newSigner(t)
	rng := rand.New(rand.NewSource(1))
	const alphabet = "abcdefghijklmnopqrstuvwxyz0123456789:/._%-+= "
	for i := 0; i < 1000; i++ {
		id := make([]byte, rng.Intn(40))
		for j := range id {
			id[j] = alphabet[rng.Intn(len(alphabet))]
		}
		token := s.Issue(string(id), time.Minute, baseTime.Add(time.Duration(i)*time.Second))
		if strings.ContainsAny(token, "./%") {
			t.Fatalf("token %q contains a reserved character", token)
		}
	}
}

func FuzzVerify(f *testing.F) {
	s, err := New(secrets.New(testKey))
	if err != nil {
		f.Fatal(err)
	}
	f.Add("")
	f.Add("garbage")
	f.Add(s.Issue("file-1", time.Minute, baseTime))
	f.Add(s.Issue("", time.Hour, baseTime)[:10])

	f.Fuzz(func(t *testing.T, token string) {
		// Only the absence of a panic matters here.
		_, _ = s.Verify(token, baseTime)
	})
}

func TestSessionClaimRoundTrip(t *testing.T) {
	s := newSigner(t)
	tests := []struct {
		name      string
		fileID    string
		sessionID string
	}{
		{"with session", "file-42", "0123456789abcdef0123456789abcdef"},
		{"without session", "file-42", ""},
		{"file id with colons", "a:12:b", "fedcba98"},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			token := s.IssueSession(tt.fileID, tt.sessionID, time.Minute, baseTime)
			claims, err := s.Verify(token, baseTime)
			if err != nil {
				t.Fatalf("Verify: %v", err)
			}
			if claims.FileID != tt.fileID || claims.SessionID != tt.sessionID {
				t.Errorf("claims = %+v, want file %q session %q", claims, tt.fileID, tt.sessionID)
			}
		})
	}
}

func TestMiddlewareExposesSessionID(t *testing.T) {
	s := newSigner(t)
	token := s.IssueSession("file-1", "sess-9", time.Minute, time.Now())
	var got string
	next := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		got = SessionID(r.Context())
		w.WriteHeader(http.StatusOK)
	})

	req := httptest.NewRequest(http.MethodGet, "http://example.test/"+token+"/hls/file-1/master.m3u8", nil)
	s.Middleware(next).ServeHTTP(httptest.NewRecorder(), req)
	if got != "sess-9" {
		t.Errorf("SessionID in next = %q, want sess-9", got)
	}
	if SessionID(req.Context()) != "" {
		t.Error("SessionID leaked into the caller's context")
	}
}
