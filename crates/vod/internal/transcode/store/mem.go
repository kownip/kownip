package store

import (
	"bytes"
	"io"
)

// memBackend keeps each segment as a byte slice. Nothing touches the filesystem.
type memBackend struct{}

func (memBackend) stage(_ string, r io.Reader, limit int64) (staged, error) {
	data, err := readLimited(r, limit)
	if err != nil {
		return nil, err
	}
	return &memStaged{data: data}, nil
}

func (memBackend) open(e *entry) (io.ReadSeeker, io.Closer, error) {
	return bytes.NewReader(e.data), nil, nil
}

func (memBackend) remove(*entry) error { return nil }

func (memBackend) clear() error { return nil }

type memStaged struct {
	data []byte
}

func (s *memStaged) size() int64 { return int64(len(s.data)) }

func (s *memStaged) commit(e *entry) error {
	e.data = s.data
	return nil
}

func (s *memStaged) discard() {}
