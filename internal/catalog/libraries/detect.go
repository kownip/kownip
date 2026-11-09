package libraries

import (
	"path/filepath"
	"strings"

	"github.com/kownip/moss/internal/catalog/scan"
)

// Shapes of a folder, as DetectShape answers.
const (
	// ShapeLibrary is one library: a folder of films, or of shows.
	ShapeLibrary = "library"
	// ShapeCollection is a media root: folders that are each a library
	// (Movies, TV, Anime), like the root of a Plex or Sonarr setup.
	ShapeCollection = "collection"
	// ShapeEmpty is a folder with no video to go on.
	ShapeEmpty = "empty"
)

// minCollectionChildren is how many library-like folders make a media root.
const minCollectionChildren = 2

// libraryNames are folder names that say "this is a library" on their own, so
// a media root with a single such folder still reads as a root.
var libraryNames = []string{"movie", "film", "tv", "show", "series", "anime", "cartoon", "documentar"}

func nameHintsLibrary(name string) bool {
	n := strings.ToLower(name)
	for _, w := range libraryNames {
		if strings.Contains(n, w) {
			return true
		}
	}
	return false
}

// libraryLike reports whether dir holds several folders that each look like a
// film or a show, and is not itself a show or a film: a Movies or TV folder
// rather than one title.
func libraryLike(dir string) bool {
	d := readDir(dir)
	if len(d.videos) > 0 {
		return false
	}
	for _, sub := range d.dirs {
		if scan.IsSeasonDir(filepath.Base(sub)) {
			return false
		}
	}
	n := 0
	for _, sub := range evenly(d.dirs, 8) {
		if GuessKind(sub).Kind != "" {
			n++
		}
	}
	return n >= 2
}

// DetectShape says whether dir is a single library or a media root holding
// libraries, along with the guess for dir as a library. It reads a bounded
// sample and writes nothing.
func DetectShape(dir string) (string, KindGuess) {
	g := GuessKind(dir)
	if g.Kind == "" {
		return ShapeEmpty, g
	}
	top := readDir(dir)
	if len(top.videos) > 0 {
		return ShapeLibrary, g
	}
	for _, sub := range top.dirs {
		if scan.IsSeasonDir(filepath.Base(sub)) {
			return ShapeLibrary, g
		}
	}
	var withVideo, like int
	var hinted bool
	for _, sub := range evenly(top.dirs, maxSampledDirs) {
		base := filepath.Base(sub)
		if strings.HasPrefix(base, "_") || GuessKind(sub).Kind == "" {
			continue
		}
		withVideo++
		if libraryLike(sub) {
			like++
			hinted = hinted || nameHintsLibrary(base)
		}
	}
	// A strict majority is enough: one odd folder (loose files, a stray extras
	// folder) must not turn a media root into a "library". The odd one is
	// offered unselected in the import, for the admin to decide.
	if like*2 > withVideo && (like >= minCollectionChildren || hinted) {
		return ShapeCollection, g
	}
	return ShapeLibrary, g
}
