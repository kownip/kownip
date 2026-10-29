package auth

import (
	"context"
	"crypto/rand"
	"crypto/subtle"
	"encoding/base32"
	"errors"
	"fmt"
)

var (
	// ErrInvalidSetupCode reports a setup code that does not match.
	ErrInvalidSetupCode = errors.New("auth: invalid setup code")
	// ErrAlreadySetUp reports a setup attempt after a user exists.
	ErrAlreadySetUp = errors.New("auth: already set up")
)

// setupCodeBytes is the entropy of a generated setup code (160 bits).
const setupCodeBytes = 20

// NeedsSetup reports whether no user exists yet.
func (s *Service) NeedsSetup(ctx context.Context) (bool, error) {
	n, err := s.users.Count(ctx)
	if err != nil {
		return false, err
	}
	return n == 0, nil
}

// SetupCode returns the code the first admin must present, creating a random
// one if none was preset. It reports ok=false when users already exist, so
// nothing is logged or accepted then.
func (s *Service) SetupCode(ctx context.Context) (code string, ok bool, err error) {
	s.setupMu.Lock()
	defer s.setupMu.Unlock()
	needs, err := s.NeedsSetup(ctx)
	if err != nil || !needs {
		return "", false, err
	}
	if s.setupCode == "" {
		raw := make([]byte, setupCodeBytes)
		if _, err := rand.Read(raw); err != nil {
			return "", false, fmt.Errorf("auth: generate setup code: %w", err)
		}
		s.setupCode = base32.StdEncoding.WithPadding(base32.NoPadding).EncodeToString(raw)
	}
	return s.setupCode, true, nil
}

// AnnounceSetup logs the setup code once when no user exists. When users
// exist it logs nothing.
func (s *Service) AnnounceSetup(ctx context.Context) error {
	code, ok, err := s.SetupCode(ctx)
	if err != nil || !ok {
		return err
	}
	if s.log != nil {
		s.log.Warn("no users yet: create the first admin with this setup code", "setup_code", code)
	}
	return nil
}

// Setup creates the first admin and signs them in. The check and the insert
// run under one lock, so concurrent attempts create at most one admin.
func (s *Service) Setup(ctx context.Context, code, username, displayName, password string) (LoginResult, error) {
	s.setupMu.Lock()
	defer s.setupMu.Unlock()
	needs, err := s.NeedsSetup(ctx)
	if err != nil {
		return LoginResult{}, err
	}
	if !needs {
		return LoginResult{}, ErrAlreadySetUp
	}
	if s.setupCode == "" || subtle.ConstantTimeCompare([]byte(code), []byte(s.setupCode)) != 1 {
		return LoginResult{}, ErrInvalidSetupCode
	}
	user, err := s.users.Create(ctx, username, displayName, password, true)
	if err != nil {
		return LoginResult{}, err
	}
	s.setupCode = ""
	return s.issue(ctx, user)
}
