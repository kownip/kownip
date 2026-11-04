package libraries

import (
	"fmt"
	"os"
	"path/filepath"
	"sort"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/scan"
)

// Confidence of a KindGuess.
const (
	ConfidenceHigh   = "high"
	ConfidenceMedium = "medium"
	ConfidenceLow    = "low"
)

const (
	// maxSampledDirs caps how many child folders of a folder are looked into.
	maxSampledDirs = 40
	// maxSampledFiles caps how many loose video files of a folder are sized.
	maxSampledFiles = 12
	// largeFile is the size from which a lone video file reads as a film
	// rather than an episode.
	largeFile = 400 << 20
	// manyFiles is how many videos a folder holds before it reads as a show
	// whose episodes carry no markers, not a film in parts.
	manyFiles = 4
)

// KindGuess is what GuessKind makes of a folder.
type KindGuess struct {
	// Kind is catalog.KindMovies or catalog.KindShows, or empty when the
	// folder holds nothing to go on.
	Kind       string
	Confidence string
	// Reason says what the guess rests on, for an admin to judge it.
	Reason string
}

// dirInfo is one folder's direct contents, hidden entries left out.
type dirInfo struct {
	dirs   []string // full paths
	videos []string // full paths
}

func readDir(dir string) dirInfo {
	var d dirInfo
	entries, err := os.ReadDir(dir)
	if err != nil {
		return d
	}
	for _, e := range entries {
		name := e.Name()
		if name == "" || name[0] == '.' {
			continue
		}
		full := filepath.Join(dir, name)
		isDir := e.IsDir()
		if e.Type()&os.ModeSymlink != 0 {
			if st, err := os.Stat(full); err == nil {
				isDir = st.IsDir()
			}
		}
		switch {
		case isDir:
			d.dirs = append(d.dirs, full)
		case scan.IsVideoFile(name):
			d.videos = append(d.videos, full)
		}
	}
	sort.Strings(d.dirs)
	sort.Strings(d.videos)
	return d
}

// evenly picks at most n items spread across all of items.
func evenly(items []string, n int) []string {
	if len(items) <= n {
		return items
	}
	out := make([]string, 0, n)
	for i := 0; i < n; i++ {
		out = append(out, items[i*len(items)/n])
	}
	return out
}

func anyEpisodeMarker(paths []string) bool {
	for _, p := range paths {
		if scan.HasEpisodeMarker(filepath.Base(p)) {
			return true
		}
	}
	return false
}

// childVote classifies one child folder of the folder being guessed:
// "shows", "movies" or "" when it holds no video within two levels.
func childVote(dir string) string {
	d := readDir(dir)
	for _, sub := range d.dirs {
		if scan.IsSeasonDir(filepath.Base(sub)) {
			return catalog.KindShows
		}
	}
	if anyEpisodeMarker(d.videos) {
		return catalog.KindShows
	}
	if n := len(d.videos); n >= manyFiles {
		return catalog.KindShows
	} else if n > 0 {
		return catalog.KindMovies
	}
	// No video here: folders within folders holding video is a show laid out
	// by something other than "Season N".
	for _, sub := range evenly(d.dirs, 5) {
		g := readDir(sub)
		if len(g.videos) > 0 {
			return catalog.KindShows
		}
	}
	return ""
}

// GuessKind says whether dir looks like a folder of movies or of shows. It
// reads a bounded sample of the tree (child folders, and a level below them),
// never file contents, and writes nothing.
//
// What it looks for, in order of strength: Season folders or episode-numbered
// file names (S01E02, 1x02) mean shows; a child folder with a few video files
// and nothing nested means a film; child folders only holding more folders
// with video mean shows. Loose video files in dir itself count too: large
// ones with no episode numbers are films.
func GuessKind(dir string) KindGuess {
	top := readDir(dir)
	var shows, movies, strongShows float64
	var showN, movieN, sampled int

	for _, sub := range top.dirs {
		if scan.IsSeasonDir(filepath.Base(sub)) {
			return KindGuess{catalog.KindShows, ConfidenceHigh, "contains Season folders, so it is a single show"}
		}
	}

	files := evenly(top.videos, maxSampledFiles)
	for _, f := range files {
		sampled++
		switch {
		case scan.HasEpisodeMarker(filepath.Base(f)):
			shows++
			strongShows++
			showN++
		default:
			if st, err := os.Stat(f); err == nil && st.Size() >= largeFile {
				movies++
			} else {
				movies += 0.5
			}
			movieN++
		}
	}
	fileVotes := sampled

	for _, sub := range evenly(top.dirs, maxSampledDirs) {
		switch childVote(sub) {
		case catalog.KindShows:
			shows++
			showN++
			sampled++
			if hasStrongShowSign(sub) {
				strongShows++
			}
		case catalog.KindMovies:
			movies++
			movieN++
			sampled++
		}
	}

	total := shows + movies
	if total == 0 {
		return KindGuess{Reason: "no video files found"}
	}
	g := KindGuess{Kind: catalog.KindMovies}
	win, n := movies, movieN
	if shows > movies {
		g.Kind, win, n = catalog.KindShows, shows, showN
	}
	share := win / total
	switch {
	case share >= 0.9 && (sampled >= 3 || (g.Kind == catalog.KindShows && strongShows > 0)):
		g.Confidence = ConfidenceHigh
	case share >= 0.7:
		g.Confidence = ConfidenceMedium
	default:
		g.Confidence = ConfidenceLow
	}
	g.Reason = reasonFor(g.Kind, n, sampled, fileVotes, share)
	return g
}

// hasStrongShowSign reports whether a child folder shows shows by its names
// (a Season folder or an episode marker) and not only by its shape.
func hasStrongShowSign(dir string) bool {
	d := readDir(dir)
	for _, sub := range d.dirs {
		if scan.IsSeasonDir(filepath.Base(sub)) {
			return true
		}
	}
	return anyEpisodeMarker(d.videos)
}

func reasonFor(kind string, n, sampled, fileVotes int, share float64) string {
	if fileVotes > 0 && fileVotes == sampled {
		if kind == catalog.KindShows {
			return fmt.Sprintf("%d of %d video files here are named like episodes (S01E02)", n, sampled)
		}
		return fmt.Sprintf("%d loose video files, mostly large, none named like episodes", n)
	}
	what := "hold Season folders, episode numbers or nested folders of video"
	if kind == catalog.KindMovies {
		what = "hold only a few video files each (one folder per film)"
	}
	if share < 0.7 {
		return fmt.Sprintf("mixed: %d of %d sampled folders look like %s, but the rest do not", n, sampled, kind)
	}
	return fmt.Sprintf("%d of %d sampled folders %s", n, sampled, what)
}
