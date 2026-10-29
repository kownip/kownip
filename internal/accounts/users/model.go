package users

import (
	"errors"
	"fmt"
	"regexp"
	"time"
	"unicode/utf8"
)

// User is an account that can sign in to MOSS.
type User struct {
	ID          string
	Username    string
	DisplayName string
	IsAdmin     bool
	Disabled    bool
	CreatedAt   time.Time
	UpdatedAt   time.Time
}

// AuthSession is one login token issued to a user. The token itself is never
// stored, only its hash.
type AuthSession struct {
	ID         string
	UserID     string
	CreatedAt  time.Time
	LastSeenAt time.Time
	ExpiresAt  time.Time
	RevokedAt  *time.Time
}

var (
	// ErrNotFound reports a user or session that does not exist.
	ErrNotFound = errors.New("users: not found")
	// ErrUsernameTaken reports a username another account already uses.
	ErrUsernameTaken = errors.New("users: username taken")
	// ErrInvalidUsername reports a username outside the allowed shape.
	ErrInvalidUsername = errors.New("users: invalid username")
	// ErrInvalidPassword reports a password too short or too long.
	ErrInvalidPassword = errors.New("users: invalid password")
	// ErrInvalidCredentials reports a failed sign-in. It covers an unknown
	// user, a wrong password and a disabled account alike, so a caller cannot
	// tell them apart.
	ErrInvalidCredentials = errors.New("users: invalid credentials")
)

const (
	minUsernameChars = 3
	maxUsernameChars = 32
	minPasswordRunes = 12
	maxPasswordBytes = 1024
)

// usernamePattern is the allowed username shape: lowercase letters, digits,
// dot, underscore and dash.
var usernamePattern = regexp.MustCompile(`^[a-z0-9._-]{3,32}$`)

// ValidateUsername reports whether s is 3-32 characters of [a-z0-9._-]. It
// does not normalise: an uppercase letter is rejected, not folded.
func ValidateUsername(s string) error {
	if usernamePattern.MatchString(s) {
		return nil
	}
	return fmt.Errorf("%w: %d-%d characters of a-z, 0-9, dot, underscore or dash",
		ErrInvalidUsername, minUsernameChars, maxUsernameChars)
}

// ValidatePassword reports whether s has at least 12 characters. The upper
// bound counts bytes, so an absurd input cannot be handed to the hash.
func ValidatePassword(s string) error {
	if utf8.RuneCountInString(s) < minPasswordRunes {
		return fmt.Errorf("%w: at least %d characters", ErrInvalidPassword, minPasswordRunes)
	}
	if len(s) > maxPasswordBytes {
		return fmt.Errorf("%w: at most %d bytes", ErrInvalidPassword, maxPasswordBytes)
	}
	return nil
}
