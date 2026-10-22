// Package catalog stores libraries, movies, video files and tracks.
package catalog

import (
	"encoding/json"
	"errors"
	"time"
)

// ErrNotFound is returned when a row does not exist.
var ErrNotFound = errors.New("catalog: not found")

const (
	KindMovies = "movies"
	KindShows  = "shows"

	OwnerMovie = "movie"
)

type Library struct {
	ID            string
	Name          string
	Kind          string // KindMovies or KindShows
	StorageType   string // "local"
	RootPath      string
	ScanIntervalS int       // 0 = manual scans only
	LastScanAt    time.Time // zero if never scanned
	CreatedAt     time.Time
}

type Movie struct {
	ID          string
	LibraryID   string
	Title       string
	SortTitle   string
	Year        int // 0 = unknown
	MatchStatus string
	AddedAt     time.Time
	UpdatedAt   time.Time
}

// VideoFile is one file on disk. Its ID is the id handed to vod.
type VideoFile struct {
	ID         string
	OwnerKind  string
	OwnerID    string
	LibraryID  string
	RelPath    string
	Size       int64
	MTime      time.Time
	Version    string
	Edition    string
	Container  string
	DurationMS int64
	MediaInfo  json.RawMessage // vodengine.MediaInfo as JSON
	ProbedAt   time.Time       // zero if never probed
	AddedAt    time.Time
	RemovedAt  time.Time // zero while the file is present
}

func (f VideoFile) Removed() bool { return !f.RemovedAt.IsZero() }

// Track is the queryable copy of one vodengine.Track.
type Track struct {
	ID          string
	VideoFileID string
	Type        string // video, audio or subtitle
	Number      int    // per-type, 1-based
	Codec       string
	Language    string
	Title       string
	Default     bool
	Forced      bool
	Channels    int
	Width       int
	Height      int
}
