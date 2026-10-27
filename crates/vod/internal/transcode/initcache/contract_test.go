// Contract tests every tier satisfies: the memory tier, the SQL tier (SQLite,
// and Postgres when VOD_TEST_POSTGRES_DSN is set) and the tiered composition.
// Behaviour that only one tier has - schema versioning, TTL, row cap, eviction
// and fallback - lives in sql_test.go, memory_test.go and tiered_test.go.

package initcache

import (
	"bytes"
	"context"
	"encoding/hex"
	"fmt"
	"sync"
	"testing"

	"github.com/kownip/vod/internal/indexstore"
)

func contractBackends() []struct {
	name string
	open func(t *testing.T) Store
} {
	return []struct {
		name string
		open func(t *testing.T) Store
	}{
		{"Memory", func(t *testing.T) Store { return NewMemory(MemoryConfig{}) }},
		{"SQL/SQLite", func(t *testing.T) Store { return newSQLiteStore(t) }},
		{"SQL/Postgres", func(t *testing.T) Store { return newPostgresStore(t) }},
		{"Tiered/Memory+SQLite", func(t *testing.T) Store {
			st, err := NewSQL(openSQLite(t), indexstore.SQLite, testSQLConfig())
			if err != nil {
				t.Fatalf("NewSQL(SQLite): %v", err)
			}
			return NewTiered(NewMemory(MemoryConfig{}), st, discardLogger())
		}},
	}
}

func TestStoreContract(t *testing.T) {
	for _, b := range contractBackends() {
		b := b
		t.Run(b.name, func(t *testing.T) {
			st := b.open(t)
			ctx := context.Background()

			t.Run("miss", func(t *testing.T) {
				init, ok, err := st.Get(ctx, Key{Stream: "missing", FFmpeg: "8.1", Args: "a"})
				if err != nil || ok || init != nil {
					t.Fatalf("Get(missing) = %v %v %v, want nil false nil", init, ok, err)
				}
			})

			t.Run("pin then get", func(t *testing.T) {
				key := Key{Stream: "pin-get", FFmpeg: "8.1", Args: "a"}
				want := []byte{0x00, 0x00, 0x00, 0x18, 'f', 't', 'y', 'p'}
				pinned, stored, err := st.Pin(ctx, key, want)
				if err != nil {
					t.Fatalf("Pin: %v", err)
				}
				if !stored {
					t.Fatal("Pin reported stored=false on an empty key")
				}
				if !bytes.Equal(pinned, want) {
					t.Fatalf("Pin = %x, want %x", pinned, want)
				}
				got, ok, err := st.Get(ctx, key)
				if err != nil || !ok {
					t.Fatalf("Get = %v %v, want a hit", ok, err)
				}
				if !bytes.Equal(got, want) {
					t.Fatalf("Get = %x, want %x", got, want)
				}
			})

			t.Run("first pin wins", func(t *testing.T) {
				key := Key{Stream: "first-wins", FFmpeg: "8.1", Args: "a"}
				first := []byte("first init")
				if _, stored, err := st.Pin(ctx, key, first); err != nil || !stored {
					t.Fatalf("first Pin = stored %v, err %v", stored, err)
				}
				pinned, stored, err := st.Pin(ctx, key, []byte("other init"))
				if err != nil {
					t.Fatalf("second Pin: %v", err)
				}
				if stored {
					t.Fatal("second Pin reported stored=true; the first init is pinned")
				}
				if !bytes.Equal(pinned, first) {
					t.Fatalf("second Pin returned %q, want the first init %q", pinned, first)
				}
				if got, ok, err := st.Get(ctx, key); err != nil || !ok || !bytes.Equal(got, first) {
					t.Fatalf("Get = %q %v %v, want the first init", got, ok, err)
				}
			})

			t.Run("returned bytes are copies", func(t *testing.T) {
				key := Key{Stream: "copies", FFmpeg: "8.1", Args: "a"}
				init := []byte("original bytes")
				pinned, _, err := st.Pin(ctx, key, init)
				if err != nil {
					t.Fatalf("Pin: %v", err)
				}
				// The tier must not retain the caller's slice: mutating it after
				// Pin may not change what is stored.
				for i := range init {
					init[i] = 'X'
				}
				// Nor may a caller mutate the store through the returned slice.
				for i := range pinned {
					pinned[i] = 'Y'
				}
				got, ok, err := st.Get(ctx, key)
				if err != nil || !ok {
					t.Fatalf("Get = %v %v, want a hit", ok, err)
				}
				if string(got) != "original bytes" {
					t.Fatalf("Get = %q, want the pinned bytes untouched", got)
				}
				got[0] = 'Z'
				again, _, err := st.Get(ctx, key)
				if err != nil {
					t.Fatalf("Get again: %v", err)
				}
				if string(again) != "original bytes" {
					t.Fatalf("mutating a Get result changed the store: %q", again)
				}
			})

			t.Run("distinct keys are independent", func(t *testing.T) {
				a := Key{Stream: "independent-a", FFmpeg: "8.1", Args: "a"}
				b := Key{Stream: "independent-b", FFmpeg: "8.1", Args: "a"}
				if _, _, err := st.Pin(ctx, a, []byte("a")); err != nil {
					t.Fatal(err)
				}
				if _, _, err := st.Pin(ctx, b, []byte("b")); err != nil {
					t.Fatal(err)
				}
				if got, ok, err := st.Get(ctx, a); err != nil || !ok || string(got) != "a" {
					t.Fatalf("Get(a) = %q %v %v", got, ok, err)
				}
				if got, ok, err := st.Get(ctx, b); err != nil || !ok || string(got) != "b" {
					t.Fatalf("Get(b) = %q %v %v", got, ok, err)
				}
			})

			t.Run("empty and oversized inits are rejected", func(t *testing.T) {
				key := Key{Stream: "invalid", FFmpeg: "8.1", Args: "a"}
				if _, _, err := st.Pin(ctx, key, nil); err == nil {
					t.Fatal("Pin(nil) returned no error")
				}
				if _, _, err := st.Pin(ctx, key, []byte{}); err == nil {
					t.Fatal("Pin(empty) returned no error")
				}
				big := make([]byte, maxInitSize+1)
				if _, _, err := st.Pin(ctx, key, big); err == nil {
					t.Fatal("Pin(oversized) returned no error")
				}
				if _, ok, err := st.Get(ctx, key); err != nil || ok {
					t.Fatalf("a rejected Pin stored something: ok=%v err=%v", ok, err)
				}
			})

			t.Run("concurrent pins choose one winner", func(t *testing.T) {
				const workers = 8
				key := Key{Stream: "concurrent", FFmpeg: "8.1", Args: "a"}
				type result struct {
					pinned []byte
					stored bool
				}
				results := make([]result, workers)
				errs := make(chan error, workers)
				var wg sync.WaitGroup
				for w := 0; w < workers; w++ {
					w := w
					wg.Add(1)
					go func() {
						defer wg.Done()
						want := []byte(fmt.Sprintf("init-%d", w))
						pinned, stored, err := st.Pin(ctx, key, want)
						if err != nil {
							errs <- fmt.Errorf("worker %d: %w", w, err)
							return
						}
						if stored && !bytes.Equal(pinned, want) {
							errs <- fmt.Errorf("worker %d stored %q but Pin returned %q", w, want, pinned)
							return
						}
						results[w] = result{pinned: pinned, stored: stored}
					}()
				}
				wg.Wait()
				close(errs)
				for err := range errs {
					t.Fatal(err)
				}
				stored := 0
				for _, r := range results {
					if r.stored {
						stored++
					}
					if !bytes.Equal(r.pinned, results[0].pinned) {
						t.Fatalf("workers saw different pinned bytes: %q and %q",
							r.pinned, results[0].pinned)
					}
				}
				if stored != 1 {
					t.Fatalf("%d pins reported stored=true, want exactly 1", stored)
				}
				got, ok, err := st.Get(ctx, key)
				if err != nil || !ok || !bytes.Equal(got, results[0].pinned) {
					t.Fatalf("Get = %q %v %v, want the pinned bytes %q", got, ok, err, results[0].pinned)
				}
			})
		})
	}
}

// TestKeyString pins the row key: every field changes it, and the quoted fields
// keep one field's tail from running into the next one's head.
func TestKeyString(t *testing.T) {
	base := Key{Stream: "s", FFmpeg: "8.1", Args: "a"}
	if got := base.String(); got != (Key{Stream: "s", FFmpeg: "8.1", Args: "a"}).String() {
		t.Fatalf("Key.String is not deterministic: %q", got)
	}
	if len(base.String()) != 64 {
		t.Fatalf("Key.String = %q, want 64 hex characters", base.String())
	}
	if _, err := hex.DecodeString(base.String()); err != nil {
		t.Fatalf("Key.String is not hex: %v", err)
	}
	variants := []struct {
		name string
		key  Key
	}{
		{"stream", Key{Stream: "s2", FFmpeg: "8.1", Args: "a"}},
		{"ffmpeg", Key{Stream: "s", FFmpeg: "8.2", Args: "a"}},
		{"args", Key{Stream: "s", FFmpeg: "8.1", Args: "b"}},
	}
	for _, v := range variants {
		if v.key.String() == base.String() {
			t.Errorf("changing %s did not change Key.String", v.name)
		}
	}
	// The fields are adjacent in the hash input: without quoting, ("a","bc")
	// and ("ab","c") would hash the same bytes.
	if (Key{Stream: "a", FFmpeg: "bc", Args: "d"}).String() ==
		(Key{Stream: "ab", FFmpeg: "c", Args: "d"}).String() {
		t.Error("Key.String collides when a character moves across a field boundary")
	}
}
