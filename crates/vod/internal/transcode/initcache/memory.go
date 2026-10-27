package initcache

import (
	"container/list"
	"context"
	"sync"
)

// defaultMemoryEntries bounds the memory tier when MemoryConfig leaves it at
// zero: 4096 inits of 1 to 2 KB are a few megabytes, enough for the streams of
// a busy server and small enough to stay out of the way.
const defaultMemoryEntries = 4096

// MemoryConfig bounds the memory tier. MaxEntries counts entries, not bytes: an
// init is 1 to 2 KB and never larger than maxInitSize, so a byte budget would
// only complicate the bookkeeping. 0 means 4096; a negative value is treated as
// 0 because NewMemory has no error return.
type MemoryConfig struct {
	MaxEntries int
}

// Memory is the first tier: a bounded LRU of pinned inits. Every entry is
// pinned (Pin never overwrites), so the only way out is the LRU when the entry
// count passes MaxEntries. Safe for concurrent use.
type Memory struct {
	mu      sync.Mutex
	max     int
	entries map[Key]*list.Element
	lru     *list.List // front is the most recently used
}

type memoryEntry struct {
	key  Key
	init []byte
}

// NewMemory builds an empty memory tier.
func NewMemory(cfg MemoryConfig) *Memory {
	max := cfg.MaxEntries
	if max <= 0 {
		max = defaultMemoryEntries
	}
	return &Memory{
		max:     max,
		entries: make(map[Key]*list.Element),
		lru:     list.New(),
	}
}

// Get returns a copy of the init pinned for k and touches it in the LRU. A miss
// is ok == false; the memory tier cannot fail.
func (m *Memory) Get(_ context.Context, k Key) ([]byte, bool, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	el, ok := m.entries[k]
	if !ok {
		return nil, false, nil
	}
	m.lru.MoveToFront(el)
	return clone(el.Value.(*memoryEntry).init), true, nil
}

// Pin stores a copy of init for k unless k already has an init, and returns the
// bytes pinned afterwards. The copy is both directions: the caller may reuse or
// mutate its slice, and a caller may mutate the returned one.
func (m *Memory) Pin(_ context.Context, k Key, init []byte) ([]byte, bool, error) {
	if err := validateInit(init); err != nil {
		return nil, false, err
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	if el, ok := m.entries[k]; ok {
		return clone(el.Value.(*memoryEntry).init), false, nil
	}
	e := &memoryEntry{key: k, init: clone(init)}
	m.entries[k] = m.lru.PushFront(e)
	for m.lru.Len() > m.max {
		back := m.lru.Back()
		m.lru.Remove(back)
		delete(m.entries, back.Value.(*memoryEntry).key)
	}
	return clone(e.init), true, nil
}
