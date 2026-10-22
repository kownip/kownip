// Package scan finds movie files in a library, probes them and records the
// result in the catalog.
package scan

import (
	"path"
	"regexp"
	"strconv"
	"strings"
)

// ParsedMovie is what the default naming format yields for one file.
type ParsedMovie struct {
	Title   string
	Year    int    // 0 when the name carries none
	Edition string // "" when none, e.g. "Director's Cut", "4K"
}

// Key groups files that belong to the same movie.
func (p ParsedMovie) Key() string {
	return strings.ToLower(p.Title) + "|" + strconv.Itoa(p.Year)
}

// SortTitle lowercases title and drops a leading article.
func SortTitle(title string) string {
	t := strings.ToLower(strings.TrimSpace(title))
	for _, article := range []string{"the ", "a ", "an "} {
		if rest, ok := strings.CutPrefix(t, article); ok && rest != "" {
			return rest
		}
	}
	return t
}

var (
	editionTag = regexp.MustCompile(`\s*\{edition-([^}]+)\}`)
	// "Title (2021)" optionally followed by " - Edition".
	parenYear = regexp.MustCompile(`^(.*?)\s*\(((?:18|19|20|21)\d{2})\)\s*(?:-\s*(.+))?$`)
	// Scene style: "Title.2021.1080p..." or "Title 2021 ...".
	sceneYear = regexp.MustCompile(`^(.+?)[. _]((?:19|20)\d{2})(?:[. _]|$)`)
	spaces    = regexp.MustCompile(`\s+`)
)

// ParseMovie applies the default naming format to a path relative to the
// library root. It accepts "Title (Year).ext", "Title (Year)/Title (Year).ext"
// with an optional " - Edition" or "{edition-Edition}" suffix, and scene-style
// "Title.Year.…" names. A year missing from the file name is taken from the
// parent folder.
func ParseMovie(rel string) ParsedMovie {
	rel = strings.ReplaceAll(rel, `\`, "/")
	name := path.Base(rel)
	name = strings.TrimSuffix(name, path.Ext(name))

	p := parseName(name)
	if p.Year == 0 {
		if dir := path.Base(path.Dir(rel)); dir != "." && dir != "/" {
			if d := parseName(dir); d.Year != 0 {
				d.Edition = firstNonEmpty(p.Edition, d.Edition)
				return d
			}
		}
	}
	return p
}

func parseName(name string) ParsedMovie {
	var edition string
	if m := editionTag.FindStringSubmatch(name); m != nil {
		edition = strings.TrimSpace(m[1])
		name = editionTag.ReplaceAllString(name, "")
	}
	name = strings.TrimSpace(name)

	if m := parenYear.FindStringSubmatch(name); m != nil {
		year, _ := strconv.Atoi(m[2])
		return ParsedMovie{
			Title:   tidyTitle(m[1]),
			Year:    year,
			Edition: firstNonEmpty(edition, strings.TrimSpace(m[3])),
		}
	}
	if m := sceneYear.FindStringSubmatch(name); m != nil {
		year, _ := strconv.Atoi(m[2])
		return ParsedMovie{Title: tidyTitle(m[1]), Year: year, Edition: edition}
	}
	return ParsedMovie{Title: tidyTitle(name), Edition: edition}
}

// tidyTitle turns dot- or underscore-separated names into spaced titles and
// collapses whitespace.
func tidyTitle(s string) string {
	if !strings.Contains(s, " ") {
		s = strings.NewReplacer(".", " ", "_", " ").Replace(s)
	}
	return spaces.ReplaceAllString(strings.TrimSpace(s), " ")
}

func firstNonEmpty(a, b string) string {
	if a != "" {
		return a
	}
	return b
}

var videoExts = map[string]bool{
	".mkv": true, ".mp4": true, ".m4v": true, ".webm": true,
	".mov": true, ".avi": true, ".ts": true, ".m2ts": true,
}

// IsVideoFile reports whether name has a video extension and is not hidden.
func IsVideoFile(name string) bool {
	base := path.Base(name)
	return !strings.HasPrefix(base, ".") && videoExts[strings.ToLower(path.Ext(base))]
}
