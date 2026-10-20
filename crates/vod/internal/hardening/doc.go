// Package hardening holds the W10/T10 cross-cutting tests: concurrent
// ranged requests under -race, and the parse memory ceiling.
//
// It owns no production code. It exercises the engine (internal/httpx) and
// both demuxers (internal/mp4, internal/mkv) exactly the way the server
// does — parse once into the metadata cache, then serve overlapping and
// duplicate segment requests concurrently — without editing any of those
// packages.
package hardening
