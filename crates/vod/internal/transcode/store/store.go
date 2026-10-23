// Package store is the segment cache for transcoded output. ffmpeg uploads each
// segment once; the cache keeps the segments in memory or in a work directory on
// disk, evicts the least recently used ones when the byte cap is exceeded, and
// never evicts a segment that a reader holds. One Cache serves every stream.
package store

import (
	"container/list"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"path/filepath"
	"strings"
	"sync"
)

const (
	defaultMaxSegment = 64 << 20
	memoryCacheBytes  = 512 << 20
	diskCacheMax      = 4 << 30
)

var (
	// ErrClosed is returned by Put once Close has run.
	ErrClosed = errors.New("transcode store: closed")
	// ErrTooLarge is returned when an upload exceeds Config.MaxSegment.
	ErrTooLarge = errors.New("transcode store: segment exceeds the per-upload limit")
	// ErrBadName is returned for a stream name that is not one safe path element,
	// or a negative segment index.
	ErrBadName = errors.New("transcode store: invalid stream name or segment index")

	errExists = errors.New("transcode store: segment exists")
)

// Segment is one stored segment, held for reading. Close drops the reference;
// until then the segment is never evicted.
type Segment interface {
	io.ReadSeeker
	Size() int64
	Close() error
}

// Cache is the segment cache: one backend, an LRU over all streams, a byte
// cap and per-segment references. Safe for concurrent use.
type Cache struct {
	mu       sync.Mutex
	be       backend
	maxSeg   int64
	capBytes int64
	logger   *slog.Logger
	entries  map[key]*entry
	lru      *list.List // front is the most recently used
	bytes    int64
	over     bool // set while over the cap with nothing evictable, so the log fires once per crossing
	closed   bool
}

type key struct {
	stream string
	k      int
}

type entry struct {
	key  key
	size int64
	refs int
	elem *list.Element
	data []byte // memory backend only
}

type Config struct {
	Storage    string // "disk" | "memory"
	WorkDir    string // disk only
	CacheBytes int64  // 0 = default (below)
	MaxSegment int64  // per-upload limit; 0 = 64 MiB
	Logger     *slog.Logger
	statfs     func(path string) (total uint64, ramBacked bool, err error) // test hook
}

// New builds a cache. For disk storage it prepares WorkDir: a directory that
// carries the marker file is emptied of everything but the marker (a crash
// leftover), and a non-empty directory without the marker is refused, because
// vod must never delete a directory it did not create.
func New(cfg Config) (*Cache, error) {
	if cfg.CacheBytes < 0 {
		return nil, fmt.Errorf("transcode store: negative CacheBytes %d", cfg.CacheBytes)
	}
	maxSeg := cfg.MaxSegment
	if maxSeg == 0 {
		maxSeg = defaultMaxSegment
	}
	if maxSeg < 0 {
		return nil, fmt.Errorf("transcode store: negative MaxSegment %d", maxSeg)
	}
	logger := cfg.Logger
	if logger == nil {
		logger = slog.Default()
	}
	c := &Cache{
		maxSeg:  maxSeg,
		logger:  logger,
		entries: make(map[key]*entry),
		lru:     list.New(),
	}

	var dir string
	var ramBacked bool
	switch cfg.Storage {
	case "memory":
		c.be = memBackend{}
		c.capBytes = cfg.CacheBytes
		if c.capBytes == 0 {
			c.capBytes = memoryCacheBytes
		}
		ramBacked = true
	case "disk":
		if cfg.WorkDir == "" {
			return nil, errors.New("transcode store: disk storage needs WorkDir")
		}
		abs, err := filepath.Abs(cfg.WorkDir)
		if err != nil {
			return nil, fmt.Errorf("transcode store: %w", err)
		}
		dir = abs
		if err := prepareWorkDir(dir); err != nil {
			return nil, err
		}
		fsStat := cfg.statfs
		if fsStat == nil {
			fsStat = statfs
		}
		total, ram, err := fsStat(dir)
		ramBacked = ram
		c.capBytes = cfg.CacheBytes
		if c.capBytes == 0 {
			c.capBytes = diskDefaultCap(total, err)
		}
		c.be = &diskBackend{dir: dir}
	default:
		return nil, fmt.Errorf("transcode store: unknown storage %q", cfg.Storage)
	}
	logger.Info("transcode segments", "storage", cfg.Storage, "dir", dir,
		"ram_backed", ramBacked, "cap_bytes", c.capBytes)
	return c, nil
}

// diskDefaultCap is a quarter of the filesystem, at most 4 GiB. When the
// filesystem cannot be measured (Windows, or a failed Statfs) it is 4 GiB: the
// cap is a ceiling for a rare case, not a promise about free space.
func diskDefaultCap(total uint64, err error) int64 {
	if err != nil || total/4 >= diskCacheMax {
		return diskCacheMax
	}
	return int64(total / 4)
}

// Put reads one segment from r and stores it as (stream, k). If (stream, k)
// already exists, Put reads r to the end, discards it and returns stored=false:
// the first copy wins and is never replaced (it may be in use). A read error
// (an upload cut off) stores nothing and is returned.
func (c *Cache) Put(stream string, k int, r io.Reader) (stored bool, n int64, err error) {
	if err := checkName(stream, k); err != nil {
		return false, 0, err
	}
	if c.isClosed() {
		return false, 0, ErrClosed
	}
	if c.Has(stream, k) {
		n, err := io.Copy(io.Discard, io.LimitReader(r, c.maxSeg+1))
		if err == nil && n > c.maxSeg {
			err = ErrTooLarge
		}
		return false, n, err
	}

	// The body is read outside the lock: an upload can take seconds, and the
	// staged copy is invisible to every reader until commit.
	st, err := c.be.stage(stream, r, c.maxSeg)
	if err != nil {
		return false, 0, err
	}

	c.mu.Lock()
	defer c.mu.Unlock()
	if c.closed {
		st.discard()
		return false, 0, ErrClosed
	}
	k2 := key{stream, k}
	if _, ok := c.entries[k2]; ok {
		st.discard()
		return false, st.size(), nil
	}
	e := &entry{key: k2, size: st.size()}
	if err := st.commit(e); err != nil {
		st.discard()
		if errors.Is(err, errExists) {
			return false, e.size, nil
		}
		return false, 0, err
	}
	c.insertLocked(e)
	// The new segment is held while evicting, so stored=true means Open succeeds
	// right away: the manager's waiters Open it as soon as Put returns. If the
	// cache is still over its cap it is trimmed by the next Put or release.
	e.refs++
	c.evictLocked()
	e.refs--
	return true, e.size, nil
}

// Has reports whether (stream, k) is stored.
func (c *Cache) Has(stream string, k int) bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	_, ok := c.entries[key{stream, k}]
	return ok
}

// Open takes a reference on (stream, k) and touches it in the LRU. The caller
// must Close the segment to release the reference.
func (c *Cache) Open(stream string, k int) (Segment, bool) {
	if checkName(stream, k) != nil {
		return nil, false
	}
	c.mu.Lock()
	e, ok := c.entries[key{stream, k}]
	if !ok {
		c.mu.Unlock()
		return nil, false
	}
	e.refs++
	c.lru.MoveToFront(e.elem)
	c.mu.Unlock()

	// The reference keeps the entry alive, so the backend can be read without
	// the lock.
	rs, closer, err := c.be.open(e)
	if err != nil {
		c.release(e)
		c.logger.Warn("transcode segment open", "stream", stream, "k", k, "err", err)
		return nil, false
	}
	return &segment{c: c, e: e, rs: rs, closer: closer}, true
}

// DropStream deletes the stream's unreferenced segments. Referenced ones stay
// until their readers close them.
func (c *Cache) DropStream(stream string) {
	c.mu.Lock()
	defer c.mu.Unlock()
	for el := c.lru.Back(); el != nil; {
		prev := el.Prev()
		if e := el.Value.(*entry); e.key.stream == stream && e.refs == 0 {
			c.removeLocked(e)
		}
		el = prev
	}
}

// Bytes is the total size of the stored segments.
func (c *Cache) Bytes() int64 {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.bytes
}

// Close deletes everything this Cache stored. Segments that are still open stay
// readable on Unix until they are closed.
func (c *Cache) Close() error {
	c.mu.Lock()
	if c.closed {
		c.mu.Unlock()
		return nil
	}
	c.closed = true
	c.entries = make(map[key]*entry)
	c.lru.Init()
	c.bytes = 0
	c.mu.Unlock()
	return c.be.clear()
}

func (c *Cache) isClosed() bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.closed
}

func (c *Cache) release(e *entry) {
	c.mu.Lock()
	defer c.mu.Unlock()
	e.refs--
	c.evictLocked()
}

func (c *Cache) insertLocked(e *entry) {
	c.entries[e.key] = e
	e.elem = c.lru.PushFront(e)
	c.bytes += e.size
}

func (c *Cache) removeLocked(e *entry) {
	c.lru.Remove(e.elem)
	delete(c.entries, e.key)
	c.bytes -= e.size
	if err := c.be.remove(e); err != nil {
		c.logger.Warn("transcode segment remove", "stream", e.key.stream, "k", e.key.k, "err", err)
	}
}

// evictLocked removes unreferenced segments from the LRU tail while the cache is
// over its cap. When every segment is referenced it stays over the cap and logs
// once for the crossing: a reader must not lose a segment it is using.
func (c *Cache) evictLocked() {
	for c.bytes > c.capBytes {
		el := c.lru.Back()
		for el != nil && el.Value.(*entry).refs > 0 {
			el = el.Prev()
		}
		if el == nil {
			if !c.over {
				c.over = true
				c.logger.Warn("transcode segments over cap, every segment is in use",
					"bytes", c.bytes, "cap_bytes", c.capBytes)
			}
			return
		}
		c.removeLocked(el.Value.(*entry))
	}
	c.over = false
}

// segment is the reader handed out by Open. closer is the file for disk and nil
// for memory.
type segment struct {
	c      *Cache
	e      *entry
	rs     io.ReadSeeker
	closer io.Closer
	once   sync.Once
}

func (s *segment) Read(p []byte) (int, error)                   { return s.rs.Read(p) }
func (s *segment) Seek(offset int64, whence int) (int64, error) { return s.rs.Seek(offset, whence) }
func (s *segment) Size() int64                                  { return s.e.size }

func (s *segment) Close() error {
	var err error
	s.once.Do(func() {
		// The file is closed before the reference is dropped, so eviction never
		// deletes a file that is still open (Windows refuses that).
		if s.closer != nil {
			err = s.closer.Close()
		}
		s.c.release(s.e)
	})
	return err
}

// checkName keeps a stream name to one safe path element, so a disk stream can
// never reach outside WorkDir and cannot collide with the marker file.
func checkName(stream string, k int) error {
	if k < 0 || stream == "" || stream[0] == '.' || strings.ContainsAny(stream, `/\:`+"\x00") {
		return ErrBadName
	}
	return nil
}

// readLimited reads all of r and fails once it passes limit bytes.
func readLimited(r io.Reader, limit int64) ([]byte, error) {
	data, err := io.ReadAll(io.LimitReader(r, limit+1))
	if err != nil {
		return nil, err
	}
	if int64(len(data)) > limit {
		return nil, ErrTooLarge
	}
	return data, nil
}

// backend is where segment bytes live. stage reads an upload into storage no key
// can see yet; commit makes it the segment for one key.
type backend interface {
	stage(stream string, r io.Reader, limit int64) (staged, error)
	open(e *entry) (io.ReadSeeker, io.Closer, error)
	remove(e *entry) error
	clear() error
}

type staged interface {
	size() int64
	// commit makes the staged bytes the content of e's key. It returns errExists
	// when the key already has a segment on disk.
	commit(e *entry) error
	discard()
}
