// Command pwcheck writes argon2id fixtures with moss's own password code.
//
// It calls internal/accounts/users.hashPassword and verifyPassword through
// //go:linkname: the functions are unexported, and this program is inside the
// module, so the fixture is produced by the exact code the port must match
// rather than by a reimplementation.
package main

import (
	"encoding/json"
	"fmt"
	"os"
	"strings"
	_ "unsafe"

	_ "github.com/kownip/moss/internal/accounts/users"
)

//go:linkname hashPassword github.com/kownip/moss/internal/accounts/users.hashPassword
func hashPassword(string) (string, error)

//go:linkname verifyPassword github.com/kownip/moss/internal/accounts/users.verifyPassword
func verifyPassword(string, string) bool

type vector struct {
	Password string `json:"password"`
	Hash     string `json:"hash"`
	Verifies bool   `json:"verifies"`
	Why      string `json:"why"`
}

type fixture struct {
	Note      string   `json:"note"`
	Vectors   []vector `json:"vectors"`
	Malformed []vector `json:"malformed"`
}

// Password is one hash to create and the candidates to try against it.
type password struct {
	Password string
	Wrong    []string
	Why      string
}

func main() {
	if len(os.Args) != 2 {
		fmt.Fprintln(os.Stderr, "usage: pwcheck <output.json>")
		os.Exit(2)
	}
	// A spread of passwords the port must hash and verify identically: plain
	// ASCII, whitespace, a long one, and scripts that exercise NFC/NFD,
	// combining marks, non-Latin letters and an emoji.
	passwords := []password{
		{"correct horse battery staple", []string{"correct horse battery stapl", "Correct horse battery staple", "correct horse battery staple "}, "plain ascii with spaces"},
		{"hunter2hunter2", []string{"hunter2", "hunter2hunter3", ""}, "short ascii"},
		{"pässwörd-ünïcode", []string{"passwort-unicode", "pässwörd-unicode", "pässwörd-ünïcode "}, "latin diacritics"},
		{"pässwörd-ünïcode", []string{"pa\u0308sswo\u0308rd-u\u0308nïcode"}, "same word in NFD, which is not the same string"},
		{"日本語のパスワード", []string{"日本語のパスワード ", "日本語のハスワード"}, "non-latin letters"},
		{"emoji-🔒-pass", []string{"emoji--pass", "emoji-🔓-pass"}, "non-BMP scalar value"},
		{"Ω≈ç√∫˜µ≤≥÷", []string{"ω≈ç√∫˜µ≤≥÷"}, "symbols and case folding"},
		{"  leading and trailing  ", []string{"leading and trailing", "  leading and trailing"}, "spaces are significant"},
		{strings.Repeat("long-password-", 8), []string{strings.Repeat("long-password-", 8) + "x"}, "long password"},
		{"line\nbreak\tand\ttab", []string{"line break and tab"}, "control characters"},
	}
	out := fixture{
		Note: "hashPassword/verifyPassword from internal/accounts/users/password.go, " +
			"called through //go:linkname by parity/gotools/pwcheck",
	}
	for _, p := range passwords {
		hash, err := hashPassword(p.Password)
		if err != nil {
			fmt.Fprintln(os.Stderr, "hashPassword:", err)
			os.Exit(1)
		}
		if !verifyPassword(hash, p.Password) {
			fmt.Fprintln(os.Stderr, "verifyPassword rejected the password it just hashed")
			os.Exit(1)
		}
		out.Vectors = append(out.Vectors, vector{Password: p.Password, Hash: hash, Verifies: true, Why: p.Why})
		for _, wrong := range p.Wrong {
			if verifyPassword(hash, wrong) {
				fmt.Fprintln(os.Stderr, "verifyPassword accepted a wrong candidate")
				os.Exit(1)
			}
			out.Vectors = append(out.Vectors, vector{Password: wrong, Hash: hash, Verifies: false, Why: "wrong candidate for " + p.Why})
		}
	}
	// Damaged and foreign hashes must verify nothing (password.go parse rules).
	good := out.Vectors[0].Hash
	for _, bad := range []string{
		"",
		"not-a-hash",
		"$argon2i$v=19$m=19456,t=2,p=1$c2FsdA$a2V5",
		"$argon2id$v=16$m=19456,t=2,p=1$c2FsdA$a2V5",
		"$argon2id$v=19$m=7,t=2,p=1$c2FsdA$a2V5",
		"$argon2id$v=19$m=19456,t=99,p=1$c2FsdA$a2V5",
		"$argon2id$v=19$m=19456,t=2,p=0$c2FsdA$a2V5",
		good[:len(good)-4] + "AAAA",
	} {
		out.Malformed = append(out.Malformed, vector{Password: "correct horse battery staple", Hash: bad, Verifies: false, Why: "damaged or foreign hash"})
	}
	blob, err := json.MarshalIndent(out, "", " ")
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	if err := os.WriteFile(os.Args[1], append(blob, '\n'), 0o644); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
