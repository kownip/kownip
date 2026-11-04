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

// EpisodeRef identifies one episode of a series.
type EpisodeRef struct {
	Season int
	Number int
}

// ParsedShow is what the default show naming format yields for one file. A
// file with an episode marker maps to at least one episode; a multi-episode
// file lists them in the order the name names them. Episodes is empty when
// the name carries no episode marker, so a scanner can skip the file.
type ParsedShow struct {
	Title    string
	Year     int          // 0 when neither the name nor its folders carry one
	Episodes []EpisodeRef // ordered; empty when the name carries none
}

// Key groups files that belong to the same series.
func (p ParsedShow) Key() string {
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

	// "S01E02", optionally followed by more episodes: "E03", "-E03".
	seasonEpisodes = regexp.MustCompile(`(?i)\bS(\d{1,2})E(\d{1,4})((?:-?E\d{1,4})*)`)
	extraEpisode   = regexp.MustCompile(`(?i)-?E(\d{1,4})`)
	// "1x02".
	crossEpisode = regexp.MustCompile(`(?i)\b(\d{1,2})x(\d{1,4})\b`)
	// Trailing year in a dot- or space-separated name: "Show.Name.2020".
	trailingYear = regexp.MustCompile(`^(.+?)[. _]((?:19|20)\d{2})$`)
	// Folder names that carry a season but no series title.
	seasonDir = regexp.MustCompile(`(?i)^(?:season[ ._-]*\d{1,2}|s\d{1,2}|specials?|series[ ._-]*\d{1,2})$`)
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

// ParseShow applies the default show naming format to a path relative to the
// library root. It accepts "Show Name (Year)/Season 01/Show Name - S01E02 -
// Title.ext", "Show Name/Season 1/Show.Name.1x02.ext", scene-style
// "Show.Name.S01E02.1080p.ext", and multi-episode names such as "S01E01E02"
// or "S01E01-E02". The series year, and the series title when the file name
// carries none, are taken from the parent folders.
func ParseShow(rel string) ParsedShow {
	rel = strings.ReplaceAll(rel, `\`, "/")
	name := path.Base(rel)
	name = strings.TrimSuffix(name, path.Ext(name))

	var (
		title    string
		year     int
		episodes []EpisodeRef
	)
	if m := seasonEpisodes.FindStringSubmatchIndex(name); m != nil {
		title, year = splitTitleYear(name[:m[0]])
		season, _ := strconv.Atoi(name[m[2]:m[3]])
		number, _ := strconv.Atoi(name[m[4]:m[5]])
		episodes = append(episodes, EpisodeRef{Season: season, Number: number})
		for _, tail := range extraEpisode.FindAllStringSubmatch(name[m[6]:m[7]], -1) {
			n, _ := strconv.Atoi(tail[1])
			episodes = append(episodes, EpisodeRef{Season: season, Number: n})
		}
	} else if m := crossEpisode.FindStringSubmatchIndex(name); m != nil {
		title, year = splitTitleYear(name[:m[0]])
		season, _ := strconv.Atoi(name[m[2]:m[3]])
		number, _ := strconv.Atoi(name[m[4]:m[5]])
		episodes = []EpisodeRef{{Season: season, Number: number}}
	} else {
		// No episode marker: keep the title and year the movie parser would
		// find, leaving Episodes empty for the caller to skip.
		movie := parseName(name)
		title, year = movie.Title, movie.Year
	}

	dirTitle, dirYear := showDirHints(rel)
	if title == "" {
		title = dirTitle
	}
	if year == 0 {
		year = dirYear
	}
	return ParsedShow{Title: tidyTitle(title), Year: year, Episodes: episodes}
}

// splitTitleYear separates a title from a trailing "(2020)" or ".2020" and
// drops the separators that introduce an episode marker.
func splitTitleYear(s string) (string, int) {
	s = strings.Trim(strings.TrimSpace(s), " -._")
	if s == "" {
		return "", 0
	}
	if m := parenYear.FindStringSubmatch(s); m != nil {
		year, _ := strconv.Atoi(m[2])
		return strings.TrimSpace(m[1]), year
	}
	if m := trailingYear.FindStringSubmatch(s); m != nil {
		year, _ := strconv.Atoi(m[2])
		return strings.TrimSpace(m[1]), year
	}
	return s, 0
}

// showDirHints takes the series title and year from the folders above the
// file, skipping season folders. The nearest folder wins.
func showDirHints(rel string) (string, int) {
	var title string
	var year int
	dir := path.Dir(rel)
	for i := 0; i < 3; i++ {
		base := path.Base(dir)
		if base == "." || base == "/" || base == "" {
			break
		}
		if !seasonDir.MatchString(base) {
			t, y := splitTitleYear(base)
			if title == "" {
				title = t
			}
			if year == 0 {
				year = y
			}
		}
		parent := path.Dir(dir)
		if parent == dir {
			break
		}
		dir = parent
	}
	return title, year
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

// IsSeasonDir reports whether name is a season folder ("Season 1", "S02",
// "Specials").
func IsSeasonDir(name string) bool { return seasonDir.MatchString(name) }

// HasEpisodeMarker reports whether name carries an episode number the show
// parser reads: S01E02 or 1x02.
func HasEpisodeMarker(name string) bool {
	return seasonEpisodes.MatchString(name) || crossEpisode.MatchString(name)
}
