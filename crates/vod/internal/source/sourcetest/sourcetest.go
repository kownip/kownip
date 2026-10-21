// Package sourcetest provides Source and File test doubles for exercising vod
// without touching the filesystem.
package sourcetest

import (
	"context"
	"io"
	"sync/atomic"
	"time"

	"github.com/kownip/vod/internal/source"
)

// CountingSource wraps a Source and counts Open calls plus ReadAt calls and
// bytes on every File it returns. The counters are safe for concurrent use.
type CountingSource struct {
	source.Source
	opens   atomic.Int64
	readAts atomic.Int64
	bytes   atomic.Int64
}

func NewCountingSource(src source.Source) *CountingSource {
	return &CountingSource{Source: src}
}

func (c *CountingSource) Open(ctx context.Context, id string) (source.File, error) {
	c.opens.Add(1)
	f, err := c.Source.Open(ctx, id)
	if err != nil {
		return nil, err
	}
	return &countingFile{File: f, src: c}, nil
}

func (c *CountingSource) OpenCalls() int64   { return c.opens.Load() }
func (c *CountingSource) ReadAtCalls() int64 { return c.readAts.Load() }
func (c *CountingSource) BytesRead() int64   { return c.bytes.Load() }

// Reset zeroes the counters and leaves the wrapped Source untouched.
func (c *CountingSource) Reset() {
	c.opens.Store(0)
	c.readAts.Store(0)
	c.bytes.Store(0)
}

type countingFile struct {
	source.File
	src *CountingSource
}

func (f *countingFile) ReadAt(p []byte, off int64) (int, error) {
	n, err := f.File.ReadAt(p, off)
	f.src.readAts.Add(1)
	f.src.bytes.Add(int64(n))
	return n, err
}

// CloseTracker wraps a Source and counts Close calls on every File it returns.
// Lease/lifecycle tests use it to prove a cache entry's handle is closed only
// when its last lease is released, never under a reader.
type CloseTracker struct {
	source.Source
	opens  atomic.Int64
	closes atomic.Int64
}

func NewCloseTracker(src source.Source) *CloseTracker {
	return &CloseTracker{Source: src}
}

func (c *CloseTracker) Open(ctx context.Context, id string) (source.File, error) {
	f, err := c.Source.Open(ctx, id)
	if err != nil {
		return nil, err
	}
	c.opens.Add(1)
	return &closeTrackFile{File: f, src: c}, nil
}

func (c *CloseTracker) Opens() int64  { return c.opens.Load() }
func (c *CloseTracker) Closes() int64 { return c.closes.Load() }

type closeTrackFile struct {
	source.File
	src *CloseTracker
}

func (f *closeTrackFile) Close() error {
	f.src.closes.Add(1)
	return f.File.Close()
}

// ShortReadFile simulates a truncated source: a read that reaches or crosses
// Limit returns only the bytes below Limit plus an error. Err defaults to
// io.ErrUnexpectedEOF, never io.EOF, so a short read cannot be mistaken for a
// normal end of file.
type ShortReadFile struct {
	source.File
	Limit int64
	Err   error
}

func (f *ShortReadFile) ReadAt(p []byte, off int64) (int, error) {
	if off >= f.Limit {
		return 0, f.err()
	}
	if off+int64(len(p)) <= f.Limit {
		return f.File.ReadAt(p, off)
	}
	n := int(f.Limit - off)
	if n > len(p) {
		n = len(p)
	}
	rn, _ := f.File.ReadAt(p[:n], off)
	if rn < n {
		return rn, f.err()
	}
	return rn, f.err()
}

func (f *ShortReadFile) err() error {
	if f.Err != nil {
		return f.Err
	}
	return io.ErrUnexpectedEOF
}

// ShortReadSource wraps every File it opens in a ShortReadFile.
type ShortReadSource struct {
	source.Source
	Limit int64
	Err   error
}

func (s ShortReadSource) Open(ctx context.Context, id string) (source.File, error) {
	f, err := s.Source.Open(ctx, id)
	if err != nil {
		return nil, err
	}
	return &ShortReadFile{File: f, Limit: s.Limit, Err: s.Err}, nil
}

// BlockingFile calls Hook before every ReadAt. Tests use it to hold a read
// open while another goroutine exercises the surrounding code.
type BlockingFile struct {
	source.File
	Hook func()
}

func (f *BlockingFile) ReadAt(p []byte, off int64) (int, error) {
	if f.Hook != nil {
		f.Hook()
	}
	return f.File.ReadAt(p, off)
}

// SlowSource sleeps Delay before every ReadAt, simulating a high-latency
// remote source.
type SlowSource struct {
	source.Source
	Delay time.Duration
}

func (s SlowSource) Open(ctx context.Context, id string) (source.File, error) {
	f, err := s.Source.Open(ctx, id)
	if err != nil {
		return nil, err
	}
	return &slowFile{File: f, delay: s.Delay}, nil
}

type slowFile struct {
	source.File
	delay time.Duration
}

func (f *slowFile) ReadAt(p []byte, off int64) (int, error) {
	time.Sleep(f.delay)
	return f.File.ReadAt(p, off)
}
