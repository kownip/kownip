package httpx

import (
	"bytes"
	"io"
	"testing"
)

// partialReaderAt returns the first n bytes of data and then err, whatever
// the caller asked for: the shape of a flaky remote File.
type partialReaderAt struct {
	data []byte
	n    int
	err  error
}

func (p partialReaderAt) ReadAt(b []byte, off int64) (int, error) {
	end := int(off) + p.n
	if end > len(p.data) {
		end = len(p.data)
	}
	k := copy(b, p.data[off:end])
	return k, p.err
}

// test-plan #10 at the lowest layer: a ReadAt that falls short with an error
// other than io.EOF must surface as an error, never as a shorter buffer.
func TestReadAtSurfacesShortReadErrors(t *testing.T) {
	e, err := NewEngine(nil, 4000)
	if err != nil {
		t.Fatal(err)
	}
	data := bytes.Repeat([]byte{0xAB}, 4096)

	if buf, err := e.readAt(partialReaderAt{data: data, n: 40, err: io.ErrUnexpectedEOF}, 0, 100, true, 0); err == nil {
		t.Fatalf("readAt returned %d bytes and no error for a short read with ErrUnexpectedEOF", len(buf))
	}

	// A short read that ends in io.EOF is the documented end-of-file clamp.
	buf, err := e.readAt(partialReaderAt{data: data[:40], n: 40, err: io.EOF}, 0, 100, true, 0)
	if err != nil || len(buf) != 40 {
		t.Fatalf("EOF clamp: got %d bytes, err %v; want 40, nil", len(buf), err)
	}
}
