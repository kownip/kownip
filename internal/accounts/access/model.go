// Package access stores roles and the library grants given to roles and users,
// and answers which libraries a user may see. A user sees a library when they
// are an administrator, when any of their roles is granted it, or when it is
// granted to them directly. The default is deny. Nothing here enforces it yet.
package access

import (
	"errors"
	"fmt"
	"regexp"
	"time"
)

// Role is a named group of users.
type Role struct {
	ID        string
	Name      string
	CreatedAt time.Time
}

var (
	// ErrNotFound reports a role, user or library that does not exist.
	ErrNotFound = errors.New("access: not found")
	// ErrNameTaken reports a role name another role uses.
	ErrNameTaken = errors.New("access: role name taken")
	// ErrInvalidName reports a role name outside the allowed shape.
	ErrInvalidName = errors.New("access: invalid role name")
)

// namePattern is the role name shape: the username character set, 1-32 long.
var namePattern = regexp.MustCompile(`^[a-z0-9._-]{1,32}$`)

// ValidateName reports whether s is 1-32 characters of [a-z0-9._-].
func ValidateName(s string) error {
	if namePattern.MatchString(s) {
		return nil
	}
	return fmt.Errorf("%w: 1-32 characters of a-z, 0-9, dot, underscore or dash", ErrInvalidName)
}
