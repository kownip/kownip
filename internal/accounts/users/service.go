package users

import (
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"errors"
	"fmt"
	"strings"
	"sync"
	"time"
)

// sessionCacheTTL bounds how long a session lookup is reused. Every write
// that changes what a lookup returns evicts the entry at once, so on this
// instance the bound only covers writes made by another process.
const sessionCacheTTL = 30 * time.Second

const (
	userIDBytes    = 16
	sessionIDBytes = 16
	tokenBytes     = 32
)

// Service applies the account rules over a Store: it validates input, hashes
// passwords, issues session tokens and checks a sign-in.
type Service struct {
	store *Store
	now   func() time.Time
	// dummyHash is verified against when there is no real hash to check, so an
	// unknown user costs the same time as a wrong password.
	dummyHash string

	// adminMu serialises changes that can remove an administrator, so the
	// last-admin check and the write cannot interleave.
	adminMu sync.Mutex

	cacheMu sync.Mutex
	cache   map[string]cachedSession // by token hash
}

type cachedSession struct {
	session  AuthSession
	user     User
	cachedAt time.Time
}

// NewService returns a Service over store that reads the system clock.
func NewService(store *Store) *Service { return NewServiceWithClock(store, time.Now) }

// NewServiceWithClock returns a Service that reads the clock through now.
// Tests use it to control expiry without sleeping.
func NewServiceWithClock(store *Store, now func() time.Time) *Service {
	if now == nil {
		now = time.Now
	}
	service := &Service{store: store, now: now, cache: map[string]cachedSession{}}
	if hash, err := hashPassword("dummy-password-for-timing"); err == nil {
		service.dummyHash = hash
	}
	return service
}

// Create validates username and password, hashes the password and inserts the
// user. An empty displayName falls back to the username.
func (s *Service) Create(ctx context.Context, username, displayName, password string, isAdmin bool) (User, error) {
	if err := ValidateUsername(username); err != nil {
		return User{}, err
	}
	if err := ValidatePassword(password); err != nil {
		return User{}, err
	}
	if displayName != "" {
		if err := ValidateDisplayName(displayName); err != nil {
			return User{}, err
		}
	}
	hash, err := hashPassword(password)
	if err != nil {
		return User{}, err
	}
	id, err := newID(userIDBytes)
	if err != nil {
		return User{}, err
	}
	if displayName == "" {
		displayName = username
	}
	now := s.now().UTC()
	user := User{
		ID:          id,
		Username:    username,
		DisplayName: displayName,
		IsAdmin:     isAdmin,
		CreatedAt:   now,
		UpdatedAt:   now,
	}
	if err := s.store.CreateUser(ctx, user, hash); err != nil {
		return User{}, err
	}
	return user, nil
}

// ByID returns the user with the given id, or ErrNotFound.
func (s *Service) ByID(ctx context.Context, id string) (User, error) {
	return s.store.UserByID(ctx, id)
}

// ByUsername returns the user with the given username, or ErrNotFound.
func (s *Service) ByUsername(ctx context.Context, username string) (User, error) {
	return s.store.UserByUsername(ctx, username)
}

// List returns every user, ordered by username.
func (s *Service) List(ctx context.Context) ([]User, error) { return s.store.ListUsers(ctx) }

// Count returns how many users exist.
func (s *Service) Count(ctx context.Context) (int, error) { return s.store.CountUsers(ctx) }

// LastSeen returns, per user id, when that user last used a session. A user
// who never signed in has no entry.
func (s *Service) LastSeen(ctx context.Context) (map[string]time.Time, error) {
	return s.store.LastSeenByUser(ctx)
}

// ListPage returns up to limit users after afterUsername ("" for the first
// page), ordered by username.
func (s *Service) ListPage(ctx context.Context, afterUsername string, limit int) ([]User, error) {
	return s.store.ListUsersPage(ctx, afterUsername, limit)
}

// Update is a partial change to a user; nil fields are left alone.
type Update struct {
	DisplayName *string
	IsAdmin     *bool
	Disabled    *bool
	// Password resets the password.
	Password *string
}

// Update validates and applies u to user id and returns the result. Input is
// validated before anything is written. Disabling the user or resetting the
// password, or demoting an administrator, revokes all of the user's sessions. A change that would leave no
// enabled administrator reports ErrLastAdmin.
func (s *Service) Update(ctx context.Context, id string, u Update) (User, error) {
	if u.DisplayName != nil {
		if err := ValidateDisplayName(*u.DisplayName); err != nil {
			return User{}, err
		}
	}
	if u.Password != nil {
		if err := ValidatePassword(*u.Password); err != nil {
			return User{}, err
		}
	}
	s.adminMu.Lock()
	defer s.adminMu.Unlock()

	user, err := s.store.UserByID(ctx, id)
	if err != nil {
		return User{}, err
	}
	wasEnabledAdmin := user.IsAdmin && !user.Disabled
	willBeEnabledAdmin := wasEnabledAdmin
	if u.IsAdmin != nil || u.Disabled != nil {
		isAdmin, disabled := user.IsAdmin, user.Disabled
		if u.IsAdmin != nil {
			isAdmin = *u.IsAdmin
		}
		if u.Disabled != nil {
			disabled = *u.Disabled
		}
		willBeEnabledAdmin = isAdmin && !disabled
	}
	if wasEnabledAdmin && !willBeEnabledAdmin {
		n, err := s.store.CountEnabledAdmins(ctx)
		if err != nil {
			return User{}, err
		}
		if n <= 1 {
			return User{}, ErrLastAdmin
		}
	}

	if u.DisplayName != nil {
		if err := s.store.SetDisplayName(ctx, id, strings.TrimSpace(*u.DisplayName)); err != nil {
			return User{}, err
		}
	}
	if u.IsAdmin != nil {
		if err := s.store.SetAdmin(ctx, id, *u.IsAdmin); err != nil {
			return User{}, err
		}
	}
	if u.Disabled != nil {
		if err := s.store.SetDisabled(ctx, id, *u.Disabled); err != nil {
			return User{}, err
		}
	}
	// Demoting an administrator signs them out everywhere, so no session keeps
	// the admin flag it was opened with (search decision Q9).
	revoke := u.Disabled != nil && *u.Disabled || u.IsAdmin != nil && !*u.IsAdmin && user.IsAdmin
	if u.Password != nil {
		hash, err := hashPassword(*u.Password)
		if err != nil {
			return User{}, err
		}
		if err := s.store.SetPasswordHash(ctx, id, hash); err != nil {
			return User{}, err
		}
		revoke = true
	}
	if revoke {
		if err := s.store.RevokeUserSessions(ctx, id, s.now()); err != nil {
			return User{}, err
		}
	}
	s.evictUser(id)
	return s.store.UserByID(ctx, id)
}

// ChangePassword replaces the password of user id and revokes every session
// except keepSessionID. The caller has already checked the old password.
func (s *Service) ChangePassword(ctx context.Context, id, password, keepSessionID string) error {
	if err := ValidatePassword(password); err != nil {
		return err
	}
	hash, err := hashPassword(password)
	if err != nil {
		return err
	}
	if err := s.store.SetPasswordHash(ctx, id, hash); err != nil {
		return err
	}
	err = s.store.RevokeOtherSessions(ctx, id, keepSessionID, s.now())
	s.evictUser(id)
	return err
}

// SetPassword validates password and replaces the stored hash of user id.
func (s *Service) SetPassword(ctx context.Context, id, password string) error {
	if err := ValidatePassword(password); err != nil {
		return err
	}
	hash, err := hashPassword(password)
	if err != nil {
		return err
	}
	err = s.store.SetPasswordHash(ctx, id, hash)
	s.evictUser(id)
	return err
}

// SetAdmin sets the admin flag of user id.
func (s *Service) SetAdmin(ctx context.Context, id string, admin bool) error {
	err := s.store.SetAdmin(ctx, id, admin)
	s.evictUser(id)
	return err
}

// SetDisabled sets the disabled flag of user id.
func (s *Service) SetDisabled(ctx context.Context, id string, disabled bool) error {
	err := s.store.SetDisabled(ctx, id, disabled)
	s.evictUser(id)
	return err
}

// Verify checks a username and password. An unknown user, a wrong password and
// a disabled account all report ErrInvalidCredentials, and all spend one hash
// verification so the answer does not reveal which case it was.
func (s *Service) Verify(ctx context.Context, username, password string) (User, error) {
	user, err := s.store.UserByUsername(ctx, username)
	if err != nil && !errors.Is(err, ErrNotFound) {
		return User{}, err
	}
	if err != nil {
		s.spendDummyHash(password)
		return User{}, ErrInvalidCredentials
	}

	hash, err := s.store.PasswordHash(ctx, user.ID)
	if err != nil && !errors.Is(err, ErrNotFound) {
		return User{}, err
	}
	if err != nil || len(password) > maxPasswordBytes {
		s.spendDummyHash(password)
		return User{}, ErrInvalidCredentials
	}
	if !verifyPassword(hash, password) || user.Disabled {
		return User{}, ErrInvalidCredentials
	}
	return user, nil
}

// spendDummyHash runs one hash verification that decides nothing, so a caller
// cannot time an unknown user against a known one.
func (s *Service) spendDummyHash(password string) { verifyPassword(s.dummyHash, password) }

// NewSession is a freshly issued login: the token handed to the client and the
// session row that was stored for it.
type NewSession struct {
	Token   string
	Session AuthSession
}

// CreateSession issues a token for userID that expires after ttl. Only the
// token's hash is stored.
func (s *Service) CreateSession(ctx context.Context, userID string, ttl time.Duration) (NewSession, error) {
	raw := make([]byte, tokenBytes)
	if _, err := rand.Read(raw); err != nil {
		return NewSession{}, fmt.Errorf("users: read session token: %w", err)
	}
	token := base64.RawURLEncoding.EncodeToString(raw)

	id, err := newID(sessionIDBytes)
	if err != nil {
		return NewSession{}, err
	}
	now := s.now().UTC()
	session := AuthSession{
		ID:         id,
		UserID:     userID,
		CreatedAt:  now,
		LastSeenAt: now,
		ExpiresAt:  now.Add(ttl),
	}
	if err := s.store.CreateSession(ctx, session, hashToken(token)); err != nil {
		return NewSession{}, err
	}
	return NewSession{Token: token, Session: session}, nil
}

// LookupSession returns the session and user a token belongs to. An unknown,
// revoked or expired token, and a disabled or missing user, all report
// ErrNotFound. It does not touch last_seen_at.
func (s *Service) LookupSession(ctx context.Context, token string) (AuthSession, User, error) {
	hash := hashToken(token)
	now := s.now()
	s.cacheMu.Lock()
	hit, ok := s.cache[hash]
	s.cacheMu.Unlock()
	if ok && now.Sub(hit.cachedAt) < sessionCacheTTL && hit.session.ExpiresAt.After(now) {
		return hit.session, hit.user, nil
	}

	session, err := s.store.SessionByTokenHash(ctx, hash)
	if err != nil {
		return AuthSession{}, User{}, err
	}
	if session.RevokedAt != nil || !session.ExpiresAt.After(now) {
		s.evictToken(hash)
		return AuthSession{}, User{}, ErrNotFound
	}

	user, err := s.store.UserByID(ctx, session.UserID)
	if err != nil {
		if errors.Is(err, ErrNotFound) {
			return AuthSession{}, User{}, ErrNotFound
		}
		return AuthSession{}, User{}, err
	}
	if user.Disabled {
		s.evictToken(hash)
		return AuthSession{}, User{}, ErrNotFound
	}
	s.cacheMu.Lock()
	s.cache[hash] = cachedSession{session: session, user: user, cachedAt: now}
	s.cacheMu.Unlock()
	return session, user, nil
}

func (s *Service) evictToken(hash string) {
	s.cacheMu.Lock()
	delete(s.cache, hash)
	s.cacheMu.Unlock()
}

func (s *Service) evictSession(id string) {
	s.cacheMu.Lock()
	defer s.cacheMu.Unlock()
	for hash, c := range s.cache {
		if c.session.ID == id {
			delete(s.cache, hash)
		}
	}
}

func (s *Service) evictUser(id string) {
	s.cacheMu.Lock()
	defer s.cacheMu.Unlock()
	for hash, c := range s.cache {
		if c.user.ID == id {
			delete(s.cache, hash)
		}
	}
}

// RevokeSession revokes one session. Revoking it again is not an error; an
// unknown id reports ErrNotFound.
func (s *Service) RevokeSession(ctx context.Context, id string) error {
	err := s.store.RevokeSession(ctx, id, s.now())
	s.evictSession(id)
	return err
}

// RevokeUserSessions revokes every session of userID that is still open.
func (s *Service) RevokeUserSessions(ctx context.Context, userID string) error {
	err := s.store.RevokeUserSessions(ctx, userID, s.now())
	s.evictUser(userID)
	return err
}

// UpdateSession records activity on session id. lastSeen and expires are
// stored as given.
func (s *Service) UpdateSession(ctx context.Context, id string, lastSeen, expires time.Time) error {
	if err := s.store.UpdateSession(ctx, id, lastSeen, expires); err != nil {
		s.evictSession(id)
		return err
	}
	s.cacheMu.Lock()
	for hash, c := range s.cache {
		if c.session.ID == id {
			c.session.LastSeenAt, c.session.ExpiresAt = lastSeen, expires
			s.cache[hash] = c
		}
	}
	s.cacheMu.Unlock()
	return nil
}

// hashToken returns the stored form of a session token.
func hashToken(token string) string {
	sum := sha256.Sum256([]byte(token))
	return hex.EncodeToString(sum[:])
}

// newID returns n random bytes as hex.
func newID(n int) (string, error) {
	b := make([]byte, n)
	if _, err := rand.Read(b); err != nil {
		return "", fmt.Errorf("users: read id: %w", err)
	}
	return hex.EncodeToString(b), nil
}
