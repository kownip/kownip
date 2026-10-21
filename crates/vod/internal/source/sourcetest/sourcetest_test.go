package sourcetest_test

import (
	"bytes"
	"context"
	"errors"
	"io"
	"os"
	"path/filepath"
	"sync"
	"testing"
	"time"

	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/source/sourcetest"
)

func writeMedia(t *testing.T) (string, []byte) {
	t.Helper()
	dir := t.TempDir()
	data := make([]byte, 1024)
	for i := range data {
		data[i] = byte(i*7 + 1)
	}
	if err := os.WriteFile(filepath.Join(dir, "a.bin"), data, 0o644); err != nil {
		t.Fatal(err)
	}
	return dir, data
}

func openBase(t *testing.T, dir string) source.File {
	t.Helper()
	f, err := (source.DirSource{Root: dir}).Open(context.Background(), "a.bin")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = f.Close() })
	return f
}

func TestCountingSource(t *testing.T) {
	dir, data := writeMedia(t)
	base := openBase(t, dir)
	cs := sourcetest.NewCountingSource(source.DirSource{Root: dir})

	f, err := cs.Open(context.Background(), "a.bin")
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()

	if got := cs.OpenCalls(); got != 1 {
		t.Errorf("OpenCalls = %d, want 1", got)
	}
	if got := cs.ReadAtCalls(); got != 0 {
		t.Errorf("ReadAtCalls = %d, want 0", got)
	}
	if got := cs.BytesRead(); got != 0 {
		t.Errorf("BytesRead = %d, want 0", got)
	}
	if f.Size() != base.Size() || !f.ModTime().Equal(base.ModTime()) || f.Version() != base.Version() {
		t.Error("counting source changed File metadata")
	}

	buf := make([]byte, 10)
	if n, err := f.ReadAt(buf, 0); err != nil || n != 10 || !bytes.Equal(buf, data[:10]) {
		t.Fatalf("ReadAt(10, 0) = %d, %v; want 10, nil", n, err)
	}
	buf = make([]byte, 20)
	if n, err := f.ReadAt(buf, 5); err != nil || n != 20 || !bytes.Equal(buf, data[5:25]) {
		t.Fatalf("ReadAt(20, 5) = %d, %v; want 20, nil", n, err)
	}
	if got := cs.ReadAtCalls(); got != 2 {
		t.Errorf("ReadAtCalls = %d, want 2", got)
	}
	if got := cs.BytesRead(); got != 30 {
		t.Errorf("BytesRead = %d, want 30", got)
	}

	const (
		goroutines = 8
		readsEach  = 50
		readSize   = 16
	)
	var wg sync.WaitGroup
	for g := 0; g < goroutines; g++ {
		wg.Add(1)
		go func(g int) {
			defer wg.Done()
			b := make([]byte, readSize)
			for i := 0; i < readsEach; i++ {
				off := int64((g*37 + i*53) % (len(data) - readSize))
				if _, err := f.ReadAt(b, off); err != nil {
					t.Errorf("concurrent ReadAt: %v", err)
					return
				}
			}
		}(g)
	}
	wg.Wait()
	if got, want := cs.ReadAtCalls(), int64(2+goroutines*readsEach); got != want {
		t.Errorf("ReadAtCalls = %d, want %d", got, want)
	}
	if got, want := cs.BytesRead(), int64(30+goroutines*readsEach*readSize); got != want {
		t.Errorf("BytesRead = %d, want %d", got, want)
	}

	if _, err := cs.Open(context.Background(), "missing.bin"); !errors.Is(err, source.ErrNotFound) {
		t.Fatalf("Open(missing) error = %v, want ErrNotFound", err)
	}
	if got := cs.OpenCalls(); got != 2 {
		t.Errorf("OpenCalls after failed open = %d, want 2", got)
	}

	cs.Reset()
	if cs.OpenCalls() != 0 || cs.ReadAtCalls() != 0 || cs.BytesRead() != 0 {
		t.Error("Reset did not zero the counters")
	}
}

func TestShortReadFile(t *testing.T) {
	dir, data := writeMedia(t)
	base := openBase(t, dir)
	f := &sourcetest.ShortReadFile{File: base, Limit: 100}

	buf := make([]byte, 20)
	n, err := f.ReadAt(buf, 90)
	if n != 10 || err == nil || !errors.Is(err, io.ErrUnexpectedEOF) {
		t.Fatalf("ReadAt(20, 90) across limit = %d, %v; want 10, io.ErrUnexpectedEOF", n, err)
	}
	if !bytes.Equal(buf[:n], data[90:100]) {
		t.Errorf("across-limit bytes = %q, want %q", buf[:n], data[90:100])
	}

	n, err = f.ReadAt(buf, 100)
	if n != 0 || err == nil {
		t.Fatalf("ReadAt at limit = %d, %v; want 0, non-nil error", n, err)
	}
	n, err = f.ReadAt(buf, 80)
	if n != 20 || err != nil || !bytes.Equal(buf, data[80:100]) {
		t.Fatalf("ReadAt below limit = %d, %v; want 20, nil", n, err)
	}

	boom := errors.New("boom")
	f.Err = boom
	n, err = f.ReadAt(buf, 95)
	if n != 5 || !errors.Is(err, boom) {
		t.Fatalf("custom error read = %d, %v; want 5, boom", n, err)
	}
}

func TestShortReadSource(t *testing.T) {
	dir, data := writeMedia(t)
	ss := sourcetest.ShortReadSource{
		Source: source.DirSource{Root: dir},
		Limit:  100,
	}
	f, err := ss.Open(context.Background(), "a.bin")
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()

	buf := make([]byte, 20)
	n, err := f.ReadAt(buf, 90)
	if n != 10 || err == nil || !bytes.Equal(buf[:n], data[90:100]) {
		t.Fatalf("wrapped read = %d, %v; want 10 and a non-nil error", n, err)
	}
}

func TestBlockingFile(t *testing.T) {
	dir, data := writeMedia(t)
	base := openBase(t, dir)
	calls := 0
	f := &sourcetest.BlockingFile{
		File: base,
		Hook: func() { calls++ },
	}

	buf := make([]byte, 4)
	n, err := f.ReadAt(buf, 2)
	if n != 4 || err != nil || !bytes.Equal(buf, data[2:6]) {
		t.Fatalf("ReadAt = %d, %v, %q; want 4, nil, %q", n, err, buf, data[2:6])
	}
	if calls != 1 {
		t.Errorf("Hook called %d times, want 1", calls)
	}

	plain := &sourcetest.BlockingFile{File: base}
	if n, err := plain.ReadAt(buf, 0); n != 4 || err != nil {
		t.Fatalf("nil-Hook ReadAt = %d, %v; want 4, nil", n, err)
	}
}

func TestSlowSource(t *testing.T) {
	dir, data := writeMedia(t)
	const delay = 5 * time.Millisecond
	ss := sourcetest.SlowSource{
		Source: source.DirSource{Root: dir},
		Delay:  delay,
	}
	f, err := ss.Open(context.Background(), "a.bin")
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()

	buf := make([]byte, 8)
	start := time.Now()
	n, err := f.ReadAt(buf, 16)
	elapsed := time.Since(start)
	if n != 8 || err != nil || !bytes.Equal(buf, data[16:24]) {
		t.Fatalf("ReadAt = %d, %v; want 8, nil", n, err)
	}
	if elapsed < delay {
		t.Errorf("ReadAt took %v, want at least %v", elapsed, delay)
	}
}
