package server

import (
	"context"
	"errors"
	"fmt"
	"net/http"
	"net/url"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"unicode"
	"unicode/utf8"

	"golang.org/x/text/unicode/norm"

	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/jobs"
)

// The mock search is good enough to drive every search feature in a client
// (decision Q25): the response shape, filters, cursors and access filtering
// match moss; the ranking is an approximation of moss's tiers over the
// fixtures. Episodes count only when their series is not hidden.

const (
	searchDefaultLimit = 20
	searchMaxLimit     = 50
)

type searchParent struct {
	ID    string `json:"id"`
	Title string `json:"title"`
}

type searchSegment struct {
	Text  string `json:"text"`
	Match bool   `json:"match"`
}

type searchHit struct {
	Kind          string          `json:"kind"`
	ID            string          `json:"id"`
	Title         string          `json:"title"`
	Subtitle      string          `json:"subtitle"`
	Year          int             `json:"year,omitempty"`
	SeasonNumber  int             `json:"season_number,omitempty"`
	EpisodeNumber int             `json:"episode_number,omitempty"`
	LibraryID     string          `json:"library_id,omitempty"`
	LibraryName   string          `json:"library_name,omitempty"`
	Parent        *searchParent   `json:"parent,omitempty"`
	PosterURL     string          `json:"poster_url,omitempty"`
	Discovery     bool            `json:"discovery,omitempty"`
	Provider      string          `json:"provider,omitempty"`
	ProviderID    string          `json:"provider_id,omitempty"`
	Tier          string          `json:"tier"`
	Matched       string          `json:"matched"`
	Snippet       []searchSegment `json:"snippet,omitempty"`

	group, tier, kindRank int
}

var mockSxE = regexp.MustCompile(`(?i)\bs(\d{1,2})\s?e(\d{1,4})\b`)

// mockFold lowercases, strips accents and apostrophes, and turns other
// separators into spaces, like moss's indexer.
func mockFold(s string) string {
	var b strings.Builder
	space := true
	for _, r := range norm.NFD.String(s) {
		switch {
		case unicode.Is(unicode.Mn, r), r == '\'', r == '’':
		case unicode.IsLetter(r) || unicode.IsDigit(r):
			b.WriteRune(unicode.ToLower(r))
			space = false
		default:
			if !space {
				b.WriteByte(' ')
				space = true
			}
		}
	}
	return strings.TrimSpace(b.String())
}

// wordsMatch reports whether every token starts a word of text.
func wordsMatch(text string, tokens []string) bool {
	words := strings.Fields(mockFold(text))
	words = append(words, strings.ReplaceAll(mockFold(text), " ", ""))
	for _, t := range tokens {
		ok := false
		for _, w := range words {
			if strings.HasPrefix(w, t) {
				ok = true
				break
			}
		}
		if !ok {
			return false
		}
	}
	return true
}

func titleTier(title, folded string, tokens []string) (int, bool) {
	f := mockFold(title)
	c, qc := strings.ReplaceAll(f, " ", ""), strings.ReplaceAll(folded, " ", "")
	switch {
	case f == folded || c == qc:
		return 0, true
	case strings.HasPrefix(f, folded) || strings.HasPrefix(c, qc):
		return 1, true
	case wordsMatch(title, tokens):
		return 2, true
	}
	return 3, false
}

func (s *Server) search(w http.ResponseWriter, r *http.Request) error {
	values, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	text := values.Get("q")
	if strings.TrimSpace(text) == "" {
		return api.BadRequest("invalid_query", "q is required")
	}
	if utf8.RuneCountInString(text) > maxQueryLen {
		return api.BadRequest("invalid_query", "q must be at most %d characters", maxQueryLen)
	}
	limit := searchDefaultLimit
	if raw := values.Get("limit"); raw != "" {
		n, err := strconv.Atoi(raw)
		if err != nil || n < 1 || n > searchMaxLimit {
			return api.BadRequest("invalid_limit", "limit must be between 1 and %d", searchMaxLimit)
		}
		limit = n
	}
	offset := 0
	if raw := values.Get("cursor"); raw != "" {
		if offset, err = decodeCursor(raw); err != nil {
			return api.BadRequest("invalid_cursor", "cursor is malformed")
		}
	}
	kinds := map[string]bool{"movie": true, "series": true, "episode": true, "library": true}
	if raw, ok := values["kind"]; ok {
		kinds = map[string]bool{}
		for _, v := range raw {
			for _, k := range strings.Split(v, ",") {
				kinds[strings.TrimSpace(k)] = true
			}
		}
	}
	libraryFilter := values.Get("library_id")

	season, episode, hasSxE := 0, 0, false
	if m := mockSxE.FindStringSubmatchIndex(text); m != nil {
		season, _ = strconv.Atoi(text[m[2]:m[3]])
		episode, _ = strconv.Atoi(text[m[4]:m[5]])
		hasSxE = true
		text = text[:m[0]] + " " + text[m[1]:]
	}
	folded := mockFold(text)
	tokens := strings.Fields(folded)
	if len(tokens) == 0 && !hasSxE {
		api.WriteJSON(w, http.StatusOK, map[string]any{"items": []searchHit{}, "next_cursor": nil})
		return nil
	}

	s.mu.RLock()
	defer s.mu.RUnlock()
	visible := func(libraryID string) bool {
		return s.canSeeLocked(r, libraryID) && (libraryFilter == "" || libraryFilter == libraryID)
	}
	libName := func(id string) string {
		if l := s.state.LibraryByID[id]; l != nil {
			return l.Name
		}
		return ""
	}
	// rank fills tier and matched from the title and the other fields.
	rank := func(h *searchHit, others map[string]string) bool {
		if len(tokens) == 0 {
			h.tier, h.Matched = 3, "title"
			return true
		}
		if t, ok := titleTier(h.Title, folded, tokens); ok {
			h.tier, h.Matched = t, "title"
			return true
		}
		for _, name := range []string{"original_title", "series", "tagline", "overview", "genres"} {
			if v := others[name]; v != "" && wordsMatch(v, tokens) {
				h.tier, h.Matched = 3, name
				if name != "series" || hasSxE {
					h.Snippet = mockSnippet(v, tokens)
				}
				return true
			}
		}
		return false
	}

	var hits []searchHit
	if !hasSxE && kinds["movie"] {
		for _, m := range s.state.Movies {
			if !visible(m.LibraryID) || len(m.Files) == 0 {
				continue
			}
			h := searchHit{Kind: "movie", ID: m.ID, Title: m.Title, Year: m.Year, LibraryID: m.LibraryID,
				LibraryName: libName(m.LibraryID), PosterURL: "/images/movies/" + m.ID + "/poster"}
			if rank(&h, map[string]string{"original_title": m.OriginalTitle, "tagline": m.Tagline,
				"overview": m.Overview, "genres": strings.Join(m.Genres, ", ")}) {
				h.Subtitle = joinParts(yearString(m.Year), h.LibraryName)
				hits = append(hits, h)
			}
		}
	}
	if !hasSxE && kinds["series"] {
		for _, ser := range s.state.Series {
			if !visible(ser.LibraryID) {
				continue
			}
			h := searchHit{Kind: "series", ID: ser.ID, Title: ser.Title, Year: ser.Year, LibraryID: ser.LibraryID,
				LibraryName: libName(ser.LibraryID), PosterURL: "/images/series/" + ser.ID + "/poster"}
			if rank(&h, map[string]string{"overview": ser.Overview, "genres": strings.Join(ser.Genres, ", ")}) {
				h.Subtitle = joinParts(yearString(ser.Year), h.LibraryName)
				hits = append(hits, h)
			}
		}
	}
	if kinds["episode"] {
		for _, ep := range s.state.EpisodeByID {
			ser := s.state.SeriesByID[ep.SeriesID]
			if ser == nil || !visible(ser.LibraryID) {
				continue
			}
			if hasSxE && (ep.SeasonNumber != season || ep.Number != episode) {
				continue
			}
			h := searchHit{Kind: "episode", ID: ep.ID, Title: ep.Title, SeasonNumber: ep.SeasonNumber,
				EpisodeNumber: ep.Number, LibraryID: ser.LibraryID, LibraryName: libName(ser.LibraryID),
				Parent: &searchParent{ID: ser.ID, Title: ser.Title}, PosterURL: "/images/episodes/" + ep.ID + "/thumb",
				kindRank: 1}
			if len(ep.AirDate) >= 4 {
				h.Year, _ = strconv.Atoi(ep.AirDate[:4])
			}
			others := map[string]string{"overview": ep.Overview}
			if hasSxE {
				others["series"] = ser.Title
			}
			if h.Title == "" {
				h.Title = fmt.Sprintf("Episode %d", ep.Number)
			}
			if rank(&h, others) {
				h.Subtitle = joinParts(ser.Title, fmt.Sprintf("S%02dE%02d", ep.SeasonNumber, ep.Number))
				hits = append(hits, h)
			}
		}
	}
	if !hasSxE && kinds["library"] {
		for _, l := range s.state.Libraries {
			if !visible(l.ID) {
				continue
			}
			h := searchHit{Kind: "library", ID: l.ID, Title: l.Name, Subtitle: "Library", LibraryID: l.ID,
				LibraryName: l.Name, group: 1}
			if t, ok := titleTier(l.Name, folded, tokens); ok {
				h.tier, h.Matched = t, "title"
				hits = append(hits, h)
			}
		}
	}
	tierNames := []string{"exact", "title_prefix", "word_prefix", "other"}
	sort.SliceStable(hits, func(i, j int) bool {
		a, b := hits[i], hits[j]
		if a.group != b.group {
			return a.group < b.group
		}
		if a.tier != b.tier {
			return a.tier < b.tier
		}
		if a.kindRank != b.kindRank {
			return a.kindRank < b.kindRank
		}
		if la, lb := len(a.Title), len(b.Title); a.tier <= 1 && la != lb {
			return la < lb
		}
		if fa, fb := mockFold(a.Title), mockFold(b.Title); fa != fb {
			return fa < fb
		}
		return a.Kind+a.ID < b.Kind+b.ID
	})
	for i := range hits {
		hits[i].Tier = tierNames[hits[i].tier]
	}
	page, next := paginate(hits, offset, limit)
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": nonNil(page), "next_cursor": next})
	return nil
}

func yearString(y int) string {
	if y == 0 {
		return ""
	}
	return strconv.Itoa(y)
}

func joinParts(parts ...string) string {
	var keep []string
	for _, p := range parts {
		if p != "" {
			keep = append(keep, p)
		}
	}
	return strings.Join(keep, " · ")
}

// mockSnippet marks the words of text that start with a token. Long text is
// cut around the first match.
func mockSnippet(text string, tokens []string) []searchSegment {
	fields := strings.Fields(text)
	first := -1
	marked := make([]bool, len(fields))
	for i, f := range fields {
		ff := strings.ReplaceAll(mockFold(f), " ", "")
		for _, t := range tokens {
			if strings.HasPrefix(ff, t) {
				marked[i] = true
				if first < 0 {
					first = i
				}
			}
		}
	}
	from := max(0, first-6)
	to := min(len(fields), from+24)
	var out []searchSegment
	push := func(s string, m bool) {
		if n := len(out); n > 0 && out[n-1].Match == m {
			out[n-1].Text += s
			return
		}
		out = append(out, searchSegment{Text: s, Match: m})
	}
	if from > 0 {
		push("… ", false)
	}
	for i := from; i < to; i++ {
		if i > from {
			push(" ", false)
		}
		push(fields[i], marked[i])
	}
	if to < len(fields) {
		push(" …", false)
	}
	return out
}

// reindexSearch starts a short fake rebuild job, so a client can show its
// progress.
func (s *Server) reindexSearch(w http.ResponseWriter, _ *http.Request) error {
	s.mu.RLock()
	total := len(s.state.Libraries) + len(s.state.Movies) + len(s.state.Series) + len(s.state.EpisodeByID)
	s.mu.RUnlock()
	type progress struct {
		Done  int `json:"done"`
		Total int `json:"total"`
	}
	job, err := s.runner.Start("reindex", "search", func(ctx context.Context, report func(any)) (any, error) {
		duration := s.scaledDuration(scanBaseDuration, total)
		last := progress{Total: total}
		ok := phaseProgress(ctx, total, duration, nil, func(done int) {
			last.Done = done
			report(last)
		})
		if !ok {
			return last, ctx.Err()
		}
		return progress{Done: total, Total: total}, nil
	})
	if errors.Is(err, jobs.ErrAlreadyRunning) {
		return api.Conflict("already_running", "a search index rebuild is already queued, running or paused").
			WithDetails(jobSnapshot(job))
	}
	if err != nil {
		return err
	}
	w.Header().Set("Location", "/api/v1/jobs/"+job.ID)
	api.WriteJSON(w, http.StatusAccepted, jobSnapshot(job))
	return nil
}
