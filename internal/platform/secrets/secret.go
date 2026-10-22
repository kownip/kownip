// Package secrets holds values that must not leak into logs, JSON or error
// messages: API keys, signing keys.
package secrets

import (
	"fmt"
	"io"
	"log/slog"
)

const redacted = "[redacted]"

// Secret wraps a sensitive string. Every way of printing or encoding it
// (fmt, JSON, text, slog) shows "[redacted]"; the real value is only available
// through Reveal, so a stray log line or a %+v of a struct holding one cannot
// leak it.
type Secret struct{ value string }

func New(value string) Secret { return Secret{value: value} }

// Reveal returns the real value. Use it only where the secret is actually
// needed, such as building a request header.
func (s Secret) Reveal() string { return s.value }

// IsSet reports whether the secret holds a value.
func (s Secret) IsSet() bool { return s.value != "" }

// String shows whether a value is present without showing it.
func (s Secret) String() string {
	if s.value == "" {
		return ""
	}
	return redacted
}

// Format makes every fmt verb (%v, %+v, %#v, %s, %x, ...) print String().
func (s Secret) Format(f fmt.State, _ rune) { io.WriteString(f, s.String()) }

func (s Secret) MarshalText() ([]byte, error) { return []byte(s.String()), nil }

func (s Secret) MarshalJSON() ([]byte, error) { return []byte(`"` + s.String() + `"`), nil }

func (s Secret) LogValue() slog.Value { return slog.StringValue(s.String()) }
