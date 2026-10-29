// Package signedlink issues and verifies the short-lived HMAC tokens that
// guard media URLs. A token is a single path segment so it survives being
// embedded in /video/<token>/<protocol>/<fileID>/<artifact> without escaping.
package signedlink

import (
	"bytes"
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/base64"
	"errors"
	"fmt"
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/kownip/moss/internal/platform/secrets"
)

var (
	ErrMalformed    = errors.New("signedlink: malformed token")
	ErrBadSignature = errors.New("signedlink: bad signature")
	ErrExpired      = errors.New("signedlink: token expired")
)

// Claims is what a valid token asserts.
type Claims struct {
	FileID  string
	Expires time.Time
	// SessionID names the playback session the link was issued for. It is
	// empty for a token issued without one.
	SessionID string
}

// Signer signs and verifies tokens with one shared key.
type Signer struct {
	key []byte
}

// New builds a Signer from the configured signing key. The key is copied out
// of the secret once here; everything else only ever handles MACs.
func New(key secrets.Secret) (*Signer, error) {
	if !key.IsSet() {
		return nil, errors.New("signedlink: signing key is not set")
	}
	return &Signer{key: []byte(key.Reveal())}, nil
}

// Issue returns one URL-safe path segment for fileID, valid until now+ttl,
// with no session claim.
func (s *Signer) Issue(fileID string, ttl time.Duration, now time.Time) string {
	return s.IssueSession(fileID, "", ttl, now)
}

// IssueSession is Issue with a session claim. sessionID must not contain ':';
// playback session ids are hex.
//
// Payload is length-prefixed text "<len>:<fileID>:<unix-expiry>:<sessionID>" so
// file IDs containing ':' or digits still parse unambiguously.
func (s *Signer) IssueSession(fileID, sessionID string, ttl time.Duration, now time.Time) string {
	expires := now.Add(ttl).Unix()
	payload := strconv.Itoa(len(fileID)) + ":" + fileID + ":" + strconv.FormatInt(expires, 10) + ":" + sessionID
	mac := s.mac([]byte(payload))
	raw := append([]byte(payload), mac...)
	return base64.RawURLEncoding.EncodeToString(raw)
}

// Verify checks the MAC before it trusts anything inside the payload.
func (s *Signer) Verify(token string, now time.Time) (Claims, error) {
	raw, err := base64.RawURLEncoding.DecodeString(token)
	if err != nil {
		return Claims{}, fmt.Errorf("%w: %v", ErrMalformed, err)
	}
	// 32 bytes of SHA-256 MAC plus at least "0::0".
	if len(raw) <= sha256.Size {
		return Claims{}, ErrMalformed
	}
	payload, gotMAC := raw[:len(raw)-sha256.Size], raw[len(raw)-sha256.Size:]
	if !hmac.Equal(gotMAC, s.mac(payload)) {
		return Claims{}, ErrBadSignature
	}

	claims, err := parsePayload(payload)
	if err != nil {
		return Claims{}, err
	}
	if !now.Before(claims.Expires) {
		return Claims{}, ErrExpired
	}
	return claims, nil
}

func (s *Signer) mac(payload []byte) []byte {
	h := hmac.New(sha256.New, s.key)
	h.Write(payload)
	return h.Sum(nil)
}

func parsePayload(payload []byte) (Claims, error) {
	sep := bytes.IndexByte(payload, ':')
	if sep <= 0 {
		return Claims{}, ErrMalformed
	}
	n, err := strconv.Atoi(string(payload[:sep]))
	if err != nil || n < 0 || n > len(payload) || len(payload) < sep+1+n+1 {
		return Claims{}, ErrMalformed
	}
	fileID := string(payload[sep+1 : sep+1+n])
	rest := payload[sep+1+n:]
	if len(rest) < 2 || rest[0] != ':' {
		return Claims{}, ErrMalformed
	}
	expiry, sessionID, ok := strings.Cut(string(rest[1:]), ":")
	if !ok {
		return Claims{}, ErrMalformed
	}
	secs, err := strconv.ParseInt(expiry, 10, 64)
	if err != nil {
		return Claims{}, ErrMalformed
	}
	return Claims{FileID: fileID, Expires: time.Unix(secs, 0), SessionID: sessionID}, nil
}

// sessionKey carries the verified session id in a request context.
type sessionKey struct{}

// SessionID returns the session id the verified token in ctx claims, or "" when
// the request did not pass through Middleware or its token had no session.
func SessionID(ctx context.Context) string {
	id, _ := ctx.Value(sessionKey{}).(string)
	return id
}

// Middleware expects to run behind http.StripPrefix("/video", ...), so the
// path starts with the token. It removes that segment and passes the rest on,
// with the token's session claim readable through SessionID; the status code
// alone tells a client what went wrong.
func (s *Signer) Middleware(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		segments, ok := splitPath(r.URL.Path)
		if !ok || len(segments) == 0 || segments[0] == "" {
			http.NotFound(w, r)
			return
		}

		claims, err := s.Verify(segments[0], time.Now())
		if err != nil {
			http.Error(w, http.StatusText(http.StatusUnauthorized), http.StatusUnauthorized)
			return
		}

		// After the token: <protocol>/<fileID>/<artifact...>.
		if len(segments) < 3 || segments[1] == "" || segments[2] == "" || segments[2] != claims.FileID {
			http.Error(w, http.StatusText(http.StatusForbidden), http.StatusForbidden)
			return
		}

		rest := strings.Join(segments[1:], "/")
		clone := r.Clone(context.WithValue(r.Context(), sessionKey{}, claims.SessionID))
		clone.URL.Path = "/" + rest
		clone.URL.RawPath = rawPrefix(r.URL.RawPath, len(segments)-1)
		next.ServeHTTP(w, clone)
	})
}

// splitPath drops the leading slash and returns the segments. An empty path
// has no segments at all, which callers treat as "no token".
func splitPath(p string) ([]string, bool) {
	if p == "" || p == "/" {
		return nil, false
	}
	p = strings.TrimPrefix(p, "/")
	if p == "" {
		return nil, false
	}
	return strings.Split(p, "/"), true
}

// rawPrefix rebuilds RawPath from the escaped segments after the token, so a
// request that arrived percent-encoded keeps its original spelling.
func rawPrefix(rawPath string, want int) string {
	if rawPath == "" {
		return ""
	}
	parts := strings.Split(strings.TrimPrefix(rawPath, "/"), "/")
	if len(parts) < want+1 {
		return ""
	}
	return "/" + strings.Join(parts[1:], "/")
}
