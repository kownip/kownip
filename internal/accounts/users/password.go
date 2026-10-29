package users

import (
	"crypto/rand"
	"crypto/subtle"
	"encoding/base64"
	"fmt"
	"strconv"
	"strings"

	"golang.org/x/crypto/argon2"
)

// Argon2id settings for new hashes. A stored hash carries its own parameters,
// so these can change without invalidating old ones.
const (
	argonMemory  = 19456 // KiB
	argonTime    = 2
	argonThreads = 1
	argonKeyLen  = 32
	argonSaltLen = 16
)

// Bounds on parameters read back from a stored hash, so a damaged row cannot
// make a sign-in attempt expensive.
const (
	maxParsedMemory  = 1 << 20 // KiB
	maxParsedTime    = 16
	maxParsedThreads = 16
	maxParsedKeyLen  = 256
)

// hashPassword returns a PHC-formatted argon2id hash of password.
func hashPassword(password string) (string, error) {
	salt := make([]byte, argonSaltLen)
	if _, err := rand.Read(salt); err != nil {
		return "", fmt.Errorf("users: read salt: %w", err)
	}
	key := argon2.IDKey([]byte(password), salt, argonTime, argonMemory, argonThreads, argonKeyLen)
	return fmt.Sprintf("$argon2id$v=%d$m=%d,t=%d,p=%d$%s$%s",
		argon2.Version, argonMemory, argonTime, argonThreads,
		base64.RawStdEncoding.EncodeToString(salt),
		base64.RawStdEncoding.EncodeToString(key),
	), nil
}

// verifyPassword reports whether password matches hash. The parameters come
// from hash, so hashes written with other settings still verify; a malformed
// hash verifies nothing.
func verifyPassword(hash, password string) bool {
	params, ok := parsePasswordHash(hash)
	if !ok {
		return false
	}
	got := argon2.IDKey([]byte(password), params.salt, params.time, params.memory, params.threads, uint32(len(params.key)))
	return subtle.ConstantTimeCompare(got, params.key) == 1
}

// argonParams are the settings a stored hash was written with.
type argonParams struct {
	memory  uint32
	time    uint32
	threads uint8
	salt    []byte
	key     []byte
}

// parsePasswordHash splits a PHC argon2id hash and rejects settings outside
// the bounds above.
func parsePasswordHash(hash string) (argonParams, bool) {
	parts := strings.Split(hash, "$")
	if len(parts) != 6 || parts[0] != "" || parts[1] != "argon2id" {
		return argonParams{}, false
	}
	if parts[2] != "v="+strconv.Itoa(argon2.Version) {
		return argonParams{}, false
	}

	params := argonParams{}
	fields := strings.Split(parts[3], ",")
	if len(fields) != 3 {
		return argonParams{}, false
	}
	for _, field := range fields {
		name, value, ok := strings.Cut(field, "=")
		if !ok {
			return argonParams{}, false
		}
		bits := 32
		if name == "p" {
			bits = 8
		}
		n, err := strconv.ParseUint(value, 10, bits)
		if err != nil {
			return argonParams{}, false
		}
		switch name {
		case "m":
			params.memory = uint32(n)
		case "t":
			params.time = uint32(n)
		case "p":
			params.threads = uint8(n)
		default:
			return argonParams{}, false
		}
	}
	if params.memory < 8 || params.memory > maxParsedMemory {
		return argonParams{}, false
	}
	if params.time < 1 || params.time > maxParsedTime {
		return argonParams{}, false
	}
	if params.threads < 1 || params.threads > maxParsedThreads {
		return argonParams{}, false
	}

	var err error
	if params.salt, err = base64.RawStdEncoding.DecodeString(parts[4]); err != nil {
		return argonParams{}, false
	}
	if params.key, err = base64.RawStdEncoding.DecodeString(parts[5]); err != nil {
		return argonParams{}, false
	}
	if len(params.salt) == 0 || len(params.key) == 0 || len(params.key) > maxParsedKeyLen {
		return argonParams{}, false
	}
	return params, true
}
