package fixtures

import (
	"crypto/rand"
	"fmt"
)

// NewID returns a fresh random UUID for objects created while the mock runs.
// Generated fixtures use a seeded source instead; only requests that mutate
// state need an id that was not part of the seed.
func NewID() string {
	var b [16]byte
	if _, err := rand.Read(b[:]); err != nil {
		panic(err) // crypto/rand never fails on supported platforms
	}
	b[6] = (b[6] & 0x0f) | 0x40
	b[8] = (b[8] & 0x3f) | 0x80
	return fmt.Sprintf("%x-%x-%x-%x-%x", b[0:4], b[4:6], b[6:8], b[8:10], b[10:16])
}
