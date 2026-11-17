// Command linkvectors writes signed-link and session-token-hash vectors with
// moss's own code.
//
// The signer is exported (signedlink.New/IssueSession/Verify) so it is called
// directly; hashToken is unexported and is reached through //go:linkname.
package main

import (
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"time"
	_ "unsafe"

	_ "github.com/kownip/moss/internal/accounts/users"
	"github.com/kownip/moss/internal/platform/secrets"
	"github.com/kownip/moss/internal/playback/signedlink"
)

//go:linkname hashToken github.com/kownip/moss/internal/accounts/users.hashToken
func hashToken(string) string

type link struct {
	FileID      string `json:"file_id"`
	SessionID   string `json:"session_id"`
	ExpiryUnix  int64  `json:"expires_unix"`
	Token       string `json:"token"`
}

type reject struct {
	Token  string `json:"token"`
	Reason string `json:"reason"`
}

type sessionToken struct {
	Token     string `json:"token"`
	SHA256Hex string `json:"sha256_hex"`
}

type fixture struct {
	Note           string         `json:"note"`
	SigningKey     string         `json:"signing_key"`
	Links          []link         `json:"links"`
	Rejects        []reject       `json:"rejects"`
	SessionTokens  []sessionToken `json:"session_tokens"`
}

func main() {
	if len(os.Args) != 2 {
		fmt.Fprintln(os.Stderr, "usage: linkvectors <output.json>")
		os.Exit(2)
	}
	const key = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"
	signer, err := signedlink.New(secrets.New(key))
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	out := fixture{
		Note: "signedlink.New/IssueSession and users.hashToken from the Go oracle",
		SigningKey: key,
	}
	type want struct {
		file, session string
		expiry        int64
	}
	for _, w := range []want{
		{"5f0e5c1e-6f3f-4a2e-9e0c-1234567890ab", "00112233445566778899aabbccddeeff", 1790000000},
		{"5f0e5c1e-6f3f-4a2e-9e0c-1234567890ab", "", 1790000000},
		{"123", "42", 1790000001},
		{"file:with:colons", "session:with:colons", 1890000000},
		{"", "", 2000000000},
	} {
		const ttl = time.Hour
		now := time.Unix(w.expiry-int64(ttl/time.Second), 0)
		token := signer.IssueSession(w.file, w.session, ttl, now)
		claims, err := signer.Verify(token, now)
		if err != nil || claims.FileID != w.file || claims.SessionID != w.session {
			fmt.Fprintln(os.Stderr, "signed link did not verify as issued:", err)
			os.Exit(1)
		}
		out.Links = append(out.Links, link{FileID: w.file, SessionID: w.session, ExpiryUnix: w.expiry, Token: token})
	}
	// A tampered MAC, a malformed segment, a short payload and an expired but
	// otherwise valid token.
	good := out.Links[0].Token
	raw, _ := base64.RawURLEncoding.DecodeString(good)
	tampered := append([]byte(nil), raw...)
	tampered[len(tampered)-1] ^= 0xff
	out.Rejects = append(out.Rejects,
		reject{Token: base64.RawURLEncoding.EncodeToString(tampered), Reason: "bad_signature"},
		reject{Token: "not base64 !!", Reason: "malformed"},
		reject{Token: base64.RawURLEncoding.EncodeToString([]byte("short")), Reason: "malformed"},
	)
	{
		const ttl = time.Hour
		past := time.Unix(1_000_000_000, 0)
		out.Rejects = append(out.Rejects, reject{
			Token: signer.IssueSession("expired", "s", ttl, past), Reason: "expired",
		})
	}
	for _, token := range []string{
		"jJmfPIu_YpPMePVuy7XNF_7vAfy8lcTXRGDWOBdJm5o",
		"",
		"0063f5f0c0e1b2a39485766778899aabbccddeeff00112233445566778899aabb",
		"unicode-tøken",
	} {
		out.SessionTokens = append(out.SessionTokens, sessionToken{Token: token, SHA256Hex: hashToken(token)})
	}
	_ = hex.EncodeToString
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
