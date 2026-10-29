// Package auth issues and checks sign-in sessions over the users store. It
// reads a bearer token or the session cookie and carries the signed-in user
// through the request context.
package auth

import (
	"context"
	"errors"
	"log/slog"
	"sync"
	"time"

	"github.com/kownip/moss/internal/accounts/users"
	"github.com/kownip/moss/internal/platform/config"
)

// Config is the sign-in behaviour the service applies.
type Config struct {
	// TTL is how long a session lasts without activity. Zero means
	// config.DefaultAuthSessionTTL.
	TTL time.Duration
	// MaxAge is the hard cap from sign-in. Zero means
	// config.DefaultAuthSessionMaxAge.
	MaxAge time.Duration
	// CookieSecure marks the session cookie Secure.
	CookieSecure bool
	// SetupCode presets the first-run setup code. Empty means a random code
	// is generated while no user exists.
	SetupCode string
	// Now reads the clock. Nil means time.Now.
	Now func() time.Time
}

// Service signs users in, resolves tokens and renews sessions.
type Service struct {
	users   *users.Service
	cfg     Config
	limiter *Limiter
	log     *slog.Logger

	setupMu   sync.Mutex
	setupCode string
}

// New returns a Service over u. log may be nil, which suppresses logging.
func New(u *users.Service, cfg Config, log *slog.Logger) *Service {
	if cfg.TTL == 0 {
		cfg.TTL = config.DefaultAuthSessionTTL
	}
	if cfg.MaxAge == 0 {
		cfg.MaxAge = config.DefaultAuthSessionMaxAge
	}
	if cfg.Now == nil {
		cfg.Now = time.Now
	}
	return &Service{users: u, cfg: cfg, limiter: NewLimiter(cfg.Now), log: log, setupCode: cfg.SetupCode}
}

// TooManyAttemptsError reports a username locked out by the limiter.
type TooManyAttemptsError struct {
	RetryAfter time.Duration
}

func (e *TooManyAttemptsError) Error() string {
	return "auth: too many failed sign-in attempts; retry after " + e.RetryAfter.String()
}

// LoginResult is a successful sign-in: the token to hand the client and the
// user it belongs to.
type LoginResult struct {
	Token     string
	ExpiresAt time.Time
	User      users.User
}

// Login checks a username and password and issues a session. A locked
// username is refused before the password is checked, so the wait applies even
// to the right password.
func (s *Service) Login(ctx context.Context, username, password string) (LoginResult, error) {
	if retryAfter, blocked := s.limiter.Blocked(username); blocked {
		return LoginResult{}, &TooManyAttemptsError{RetryAfter: retryAfter}
	}
	user, err := s.users.Verify(ctx, username, password)
	if err != nil {
		if errors.Is(err, users.ErrInvalidCredentials) {
			s.limiter.Fail(username)
		}
		return LoginResult{}, err
	}
	s.limiter.Reset(username)
	return s.issue(ctx, user)
}

// issue starts a session for user.
func (s *Service) issue(ctx context.Context, user users.User) (LoginResult, error) {
	ttl := s.cfg.TTL
	if s.cfg.MaxAge < ttl {
		ttl = s.cfg.MaxAge
	}
	issued, err := s.users.CreateSession(ctx, user.ID, ttl)
	if err != nil {
		return LoginResult{}, err
	}
	return LoginResult{Token: issued.Token, ExpiresAt: issued.Session.ExpiresAt, User: user}, nil
}

// Authenticated is a resolved session: the user, the session row and whether
// this request renewed its expiry.
type Authenticated struct {
	User    users.User
	Session users.AuthSession
	Renewed bool
}

// Authenticate resolves token to an enabled user and records activity. An
// unknown, revoked, expired or disabled session reports users.ErrNotFound.
func (s *Service) Authenticate(ctx context.Context, token string) (Authenticated, error) {
	session, user, err := s.users.LookupSession(ctx, token)
	if err != nil {
		return Authenticated{}, err
	}

	now := s.cfg.Now()
	touch := now.Sub(session.LastSeenAt) >= time.Minute
	renewTo := now.Add(s.cfg.TTL)
	if maxExpiry := session.CreatedAt.Add(s.cfg.MaxAge); maxExpiry.Before(renewTo) {
		renewTo = maxExpiry
	}
	renew := session.ExpiresAt.Sub(now) < s.cfg.TTL/2 && renewTo.After(session.ExpiresAt)

	if touch || renew {
		lastSeen := session.LastSeenAt
		if touch {
			lastSeen = now
		}
		expires := session.ExpiresAt
		if renew {
			expires = renewTo
		}
		if err := s.users.UpdateSession(ctx, session.ID, lastSeen, expires); err != nil {
			if s.log != nil {
				s.log.Warn("auth: update session", "session", session.ID, "error", err)
			}
		} else {
			session.LastSeenAt = lastSeen
			session.ExpiresAt = expires
			return Authenticated{User: user, Session: session, Renewed: renew}, nil
		}
	}
	return Authenticated{User: user, Session: session}, nil
}

// ChangePassword replaces the password of the user token belongs to, after
// checking current. It revokes the user's other sessions and keeps this one.
// A wrong current password counts toward the same limiter as login.
func (s *Service) ChangePassword(ctx context.Context, token, current, password string) error {
	session, user, err := s.users.LookupSession(ctx, token)
	if err != nil {
		return err
	}
	if retryAfter, blocked := s.limiter.Blocked(user.Username); blocked {
		return &TooManyAttemptsError{RetryAfter: retryAfter}
	}
	if _, err := s.users.Verify(ctx, user.Username, current); err != nil {
		if errors.Is(err, users.ErrInvalidCredentials) {
			s.limiter.Fail(user.Username)
		}
		return err
	}
	s.limiter.Reset(user.Username)
	return s.users.ChangePassword(ctx, user.ID, password, session.ID)
}

// Logout revokes the session token belongs to. An unknown or invalid token is
// not an error.
func (s *Service) Logout(ctx context.Context, token string) error {
	session, _, err := s.users.LookupSession(ctx, token)
	if err != nil {
		if errors.Is(err, users.ErrNotFound) {
			return nil
		}
		return err
	}
	return s.users.RevokeSession(ctx, session.ID)
}
