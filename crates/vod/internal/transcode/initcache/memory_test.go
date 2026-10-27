// Memory tier tests: the LRU. The shared behaviour (first writer wins, copies,
// concurrency) is covered by the contract suite in contract_test.go.

package initcache

import (
	"context"
	"testing"
)

func TestMemoryLRUEviction(t *testing.T) {
	m := NewMemory(MemoryConfig{MaxEntries: 2})
	ctx := context.Background()
	for _, name := range []string{"a", "b", "c"} {
		if _, stored, err := m.Pin(ctx, Key{Stream: name}, []byte(name)); err != nil || !stored {
			t.Fatalf("Pin(%s) = stored %v, err %v", name, stored, err)
		}
	}
	// a was the least recently used entry when c arrived.
	for name, want := range map[string]bool{"a": false, "b": true, "c": true} {
		if _, ok, err := m.Get(ctx, Key{Stream: name}); err != nil || ok != want {
			t.Fatalf("Get(%s) = ok %v, err %v, want ok %v", name, ok, err, want)
		}
	}
}

func TestMemoryGetRefreshesRecency(t *testing.T) {
	m := NewMemory(MemoryConfig{MaxEntries: 2})
	ctx := context.Background()
	a, b, c := Key{Stream: "a"}, Key{Stream: "b"}, Key{Stream: "c"}
	if _, _, err := m.Pin(ctx, a, []byte("a")); err != nil {
		t.Fatal(err)
	}
	if _, _, err := m.Pin(ctx, b, []byte("b")); err != nil {
		t.Fatal(err)
	}
	// Reading a makes b the least recently used entry, so c evicts b.
	if _, ok, err := m.Get(ctx, a); err != nil || !ok {
		t.Fatalf("Get(a) = %v %v", ok, err)
	}
	if _, _, err := m.Pin(ctx, c, []byte("c")); err != nil {
		t.Fatal(err)
	}
	if _, ok, err := m.Get(ctx, a); err != nil || !ok {
		t.Fatalf("Get(a) after eviction = %v %v, want a hit", ok, err)
	}
	if _, ok, err := m.Get(ctx, b); err != nil || ok {
		t.Fatalf("Get(b) after eviction = %v %v, want a miss", ok, err)
	}
}

func TestMemoryDefaultCapacity(t *testing.T) {
	// MaxEntries 0 means the documented default; the tier must still store.
	m := NewMemory(MemoryConfig{})
	if _, stored, err := m.Pin(context.Background(), Key{Stream: "a"}, []byte("a")); err != nil || !stored {
		t.Fatalf("Pin with the default capacity = stored %v, err %v", stored, err)
	}
}
