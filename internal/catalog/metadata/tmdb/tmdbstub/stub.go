// Package tmdbstub is a small stand-in for the TMDB API (search decision Q27,
// task 13.P5). It serves the endpoints moss's TMDB client calls, with the
// same JSON shapes, from an in-memory catalogue, so tests, the mock server and
// local runs never call the real API or spend its rate limit. It also serves
// images, and counts requests so tests can check caching.
package tmdbstub

import (
	"bytes"
	"encoding/json"
	"fmt"
	"hash/fnv"
	"image"
	"image/color"
	"image/png"
	"net/http"
	"net/http/httptest"
	"sort"
	"strconv"
	"strings"
	"sync"
	"unicode"

	"golang.org/x/text/unicode/norm"
)

// Alias is an alternative title of a title, in TMDB's alternative_titles shape.
type Alias struct {
	Country string // ISO 3166-1, for example "FR"
	Title   string
	Type    string // "", "working title", ...
}

// Episode is one episode of a stub series.
type Episode struct {
	Number   int
	Name     string
	Overview string
	AirDate  string
}

// Title is one movie or series in the stub catalogue.
type Title struct {
	ID            int
	Kind          string // "movie" or "tv"
	Title         string
	OriginalTitle string
	Language      string // original language, ISO 639-1
	Date          string // release or first air date, YYYY-MM-DD
	Overview      string
	Tagline       string
	Genres        []string
	Keywords      []string
	Companies     []string
	Networks      []string
	Collection    string
	Popularity    float64
	Aliases       []Alias
	Seasons       map[int][]Episode // tv only
}

// Server is a running stub.
type Server struct {
	srv *httptest.Server

	mu       sync.Mutex
	titles   []Title
	calls    map[string]int // path -> requests
	variants map[string]string
}

// Start serves titles (Default() when nil) on a loopback port until Close.
func Start(titles []Title) *Server {
	if titles == nil {
		titles = Default()
	}
	s := &Server{titles: titles, calls: map[string]int{}}
	s.srv = httptest.NewServer(s)
	return s
}

// URL is the base URL to give the TMDB client (tmdb.Config.BaseURL).
func (s *Server) URL() string { return s.srv.URL }

func (s *Server) Close() { s.srv.Close() }

// Calls returns how many requests the path received; a prefix ending in "*"
// sums every path that starts with it.
func (s *Server) Calls(path string) int {
	s.mu.Lock()
	defer s.mu.Unlock()
	if prefix, ok := strings.CutSuffix(path, "*"); ok {
		n := 0
		for p, c := range s.calls {
			if strings.HasPrefix(p, prefix) {
				n += c
			}
		}
		return n
	}
	return s.calls[path]
}

// Add puts t in the catalogue.
func (s *Server) Add(t Title) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.titles = append(s.titles, t)
}

// Handler returns the stub's handler, for serving it on an address of one's
// own (cmd/tmdb-stub).
func Handler(titles []Title) http.Handler {
	if titles == nil {
		titles = Default()
	}
	return &Server{titles: titles, calls: map[string]int{}}
}

func (s *Server) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	s.mu.Lock()
	s.calls[r.URL.Path]++
	s.mu.Unlock()

	path := strings.TrimPrefix(r.URL.Path, "/3")
	switch {
	case strings.HasPrefix(path, "/__stub/poster/"):
		s.controlPoster(w, r, strings.TrimPrefix(path, "/__stub/poster/"))
	case strings.HasPrefix(path, "/t/p/"):
		s.image(w, path)
	case path == "/configuration":
		base := "http://" + r.Host + "/t/p/"
		writeJSON(w, map[string]any{"images": map[string]any{
			"base_url": base, "secure_base_url": base,
			"backdrop_sizes": []string{"w300", "w780", "w1280", "original"},
			"poster_sizes":   []string{"w92", "w154", "w185", "w342", "w500", "w780", "original"},
			"still_sizes":    []string{"w92", "w185", "w300", "original"},
		}})
	case path == "/search/movie":
		s.search(w, r, "movie")
	case path == "/search/tv":
		s.search(w, r, "tv")
	case strings.HasPrefix(path, "/movie/"):
		s.details(w, "movie", strings.TrimPrefix(path, "/movie/"))
	case strings.HasPrefix(path, "/tv/"):
		rest := strings.TrimPrefix(path, "/tv/")
		if id, season, ok := strings.Cut(rest, "/season/"); ok {
			if seasonNumber, episodePath, ok := strings.Cut(season, "/episode/"); ok {
				episodeNumber, suffix, ok := strings.Cut(episodePath, "/")
				t, found := s.find("tv", id)
				sn, e1 := strconv.Atoi(seasonNumber)
				en, e2 := strconv.Atoi(episodeNumber)
				if ok && suffix == "credits" && found && e1 == nil && e2 == nil {
					for _, ep := range t.Seasons[sn] {
						if ep.Number == en {
							writeJSON(w, map[string]any{"cast": []any{}, "crew": []any{}, "guest_stars": []any{}})
							return
						}
					}
				}
				notFound(w)
				return
			}
			s.season(w, id, season)
			return
		}
		s.details(w, "tv", rest)
	default:
		notFound(w)
	}
}

func writeJSON(w http.ResponseWriter, v any) {
	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(v)
}

func notFound(w http.ResponseWriter) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(http.StatusNotFound)
	_, _ = w.Write([]byte(`{"success":false,"status_code":34,"status_message":"The resource you requested could not be found."}`))
}

// fold lowercases and strips accents, for the stub's loose search.
func fold(s string) string {
	var b strings.Builder
	for _, r := range norm.NFD.String(s) {
		if unicode.Is(unicode.Mn, r) {
			continue
		}
		if unicode.IsLetter(r) || unicode.IsDigit(r) {
			b.WriteRune(unicode.ToLower(r))
		} else {
			b.WriteByte(' ')
		}
	}
	return strings.Join(strings.Fields(b.String()), " ")
}

func (t Title) year() string {
	if len(t.Date) >= 4 {
		return t.Date[:4]
	}
	return ""
}

func (s *Server) find(kind, rawID string) (Title, bool) {
	id, err := strconv.Atoi(rawID)
	if err != nil {
		return Title{}, false
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	for _, t := range s.titles {
		if t.Kind == kind && t.ID == id {
			return t, true
		}
	}
	return Title{}, false
}

// search matches every word of query against the title, original title and
// aliases, like TMDB's own loose search.
func (s *Server) search(w http.ResponseWriter, r *http.Request, kind string) {
	q := strings.Fields(fold(r.URL.Query().Get("query")))
	year := r.URL.Query().Get("year")
	if year == "" {
		year = r.URL.Query().Get("first_air_date_year")
	}
	s.mu.Lock()
	var hits []Title
	for _, t := range s.titles {
		if t.Kind != kind || len(q) == 0 || (year != "" && t.year() != year) {
			continue
		}
		hay := []string{fold(t.Title), fold(t.OriginalTitle)}
		for _, a := range t.Aliases {
			hay = append(hay, fold(a.Title))
		}
		text := " " + strings.Join(hay, " ") + " "
		ok := true
		for _, word := range q {
			if !strings.Contains(text, " "+word) {
				ok = false
				break
			}
		}
		if ok {
			hits = append(hits, t)
		}
	}
	s.mu.Unlock()
	sort.SliceStable(hits, func(i, j int) bool { return hits[i].Popularity > hits[j].Popularity })
	results := make([]map[string]any, 0, len(hits))
	for _, t := range hits {
		m := map[string]any{"id": t.ID, "popularity": t.Popularity, "overview": t.Overview,
			"original_language": t.Language, "poster_path": s.posterPath(t)}
		if kind == "movie" {
			m["title"], m["original_title"], m["release_date"] = t.Title, t.OriginalTitle, t.Date
		} else {
			m["name"], m["original_name"], m["first_air_date"] = t.Title, t.OriginalTitle, t.Date
		}
		results = append(results, m)
	}
	writeJSON(w, map[string]any{"page": 1, "results": results, "total_pages": 1, "total_results": len(results)})
}

func named(names []string) []map[string]any {
	out := make([]map[string]any, 0, len(names))
	for i, n := range names {
		out = append(out, map[string]any{"id": i + 1, "name": n})
	}
	return out
}

func (s *Server) posterPath(t Title) string {
	s.mu.Lock()
	variant := s.variants[fmt.Sprintf("%s/%d", t.Kind, t.ID)]
	s.mu.Unlock()
	if variant == "" {
		variant = "a"
	}
	return fmt.Sprintf("/poster-%s-%d-%s.png", t.Kind, t.ID, variant)
}

func (s *Server) controlPoster(w http.ResponseWriter, r *http.Request, key string) {
	if r.Method != http.MethodPut {
		w.WriteHeader(http.StatusMethodNotAllowed)
		return
	}
	kind, id, ok := strings.Cut(key, "/")
	if !ok || (kind != "movie" && kind != "tv") {
		notFound(w)
		return
	}
	if _, ok := s.find(kind, id); !ok {
		notFound(w)
		return
	}
	var body struct {
		Variant string `json:"variant"`
	}
	if json.NewDecoder(http.MaxBytesReader(w, r.Body, 1024)).Decode(&body) != nil || (body.Variant != "a" && body.Variant != "b") {
		http.Error(w, "variant must be a or b", http.StatusBadRequest)
		return
	}
	s.mu.Lock()
	if s.variants == nil {
		s.variants = make(map[string]string)
	}
	s.variants[key] = body.Variant
	s.mu.Unlock()
	w.WriteHeader(http.StatusNoContent)
}

func (s *Server) details(w http.ResponseWriter, kind, rawID string) {
	t, ok := s.find(kind, rawID)
	if !ok {
		notFound(w)
		return
	}
	aliases := make([]map[string]any, 0, len(t.Aliases))
	for _, a := range t.Aliases {
		aliases = append(aliases, map[string]any{"iso_3166_1": a.Country, "title": a.Title, "type": a.Type})
	}
	images := map[string]any{
		"posters":   []map[string]any{{"file_path": s.posterPath(t), "width": 500, "height": 750, "iso_639_1": "en", "vote_average": 5}},
		"backdrops": []map[string]any{{"file_path": fmt.Sprintf("/backdrop-%s-%d.png", kind, t.ID), "width": 1280, "height": 720, "iso_639_1": nil, "vote_average": 5}},
	}
	m := map[string]any{
		"id": t.ID, "original_language": t.Language, "overview": t.Overview, "tagline": t.Tagline,
		"status": "Released", "genres": named(t.Genres), "production_companies": named(t.Companies),
		"production_countries": []any{}, "spoken_languages": []any{}, "vote_average": 7.5, "vote_count": 100,
		"images": images, "external_ids": map[string]any{"imdb_id": fmt.Sprintf("tt%07d", t.ID)},
	}
	if kind == "movie" {
		m["title"], m["original_title"], m["release_date"], m["runtime"] = t.Title, t.OriginalTitle, t.Date, 120
		m["keywords"] = map[string]any{"keywords": named(t.Keywords)}
		m["release_dates"] = map[string]any{"results": []any{}}
		m["alternative_titles"] = map[string]any{"titles": aliases}
		if t.Collection != "" {
			m["belongs_to_collection"] = map[string]any{"id": 1, "name": t.Collection}
		}
	} else {
		m["name"], m["original_name"], m["first_air_date"] = t.Title, t.OriginalTitle, t.Date
		m["networks"] = named(t.Networks)
		m["keywords"] = map[string]any{"results": named(t.Keywords)}
		m["content_ratings"] = map[string]any{"results": []any{}}
		m["alternative_titles"] = map[string]any{"results": aliases}
		var seasons []map[string]any
		for _, n := range sortedSeasons(t) {
			seasons = append(seasons, map[string]any{"season_number": n, "episode_count": len(t.Seasons[n]),
				"name": fmt.Sprintf("Season %d", n), "air_date": t.Date})
		}
		m["seasons"] = seasons
	}
	writeJSON(w, m)
}

func sortedSeasons(t Title) []int {
	var out []int
	for n := range t.Seasons {
		out = append(out, n)
	}
	sort.Ints(out)
	return out
}

func (s *Server) season(w http.ResponseWriter, rawID, rawSeason string) {
	t, ok := s.find("tv", rawID)
	n, err := strconv.Atoi(rawSeason)
	if !ok || err != nil || t.Seasons[n] == nil {
		notFound(w)
		return
	}
	eps := make([]map[string]any, 0, len(t.Seasons[n]))
	for _, e := range t.Seasons[n] {
		eps = append(eps, map[string]any{"id": t.ID*1000 + n*100 + e.Number, "name": e.Name, "overview": e.Overview,
			"air_date": e.AirDate, "episode_number": e.Number, "season_number": n, "runtime": 45,
			"still_path": fmt.Sprintf("/still-%d-%d-%d.png", t.ID, n, e.Number)})
	}
	writeJSON(w, map[string]any{"id": t.ID*10 + n, "name": fmt.Sprintf("Season %d", n), "season_number": n,
		"air_date": t.Date, "episodes": eps})
}

// image answers any image path with a small PNG whose colour follows the path.
func (s *Server) image(w http.ResponseWriter, path string) {
	h := fnv.New32a()
	h.Write([]byte(path))
	v := h.Sum32()
	img := image.NewRGBA(image.Rect(0, 0, 20, 30))
	c := color.RGBA{uint8(v), uint8(v >> 8), uint8(v >> 16), 255}
	for y := 0; y < 30; y++ {
		for x := 0; x < 20; x++ {
			img.Set(x, y, c)
		}
	}
	var buf bytes.Buffer
	_ = png.Encode(&buf, img)
	w.Header().Set("Content-Type", "image/png")
	_, _ = w.Write(buf.Bytes())
}

// Default is a small catalogue that covers the search tests and local runs:
// accents, hyphens, aliases, two titles of the same name and a series.
func Default() []Title {
	return []Title{
		{ID: 268, Kind: "movie", Title: "Batman", Date: "1989-06-23", Language: "en", Popularity: 40,
			Overview: "The Dark Knight of Gotham City begins his war on crime.", Genres: []string{"Fantasy", "Action"},
			Keywords: []string{"superhero", "dc comics"}, Companies: []string{"Warner Bros."}, Collection: "Batman Collection"},
		{ID: 364, Kind: "movie", Title: "Batman Returns", Date: "1992-06-19", Language: "en", Popularity: 30,
			Overview: "The Penguin and Catwoman haunt Gotham.", Genres: []string{"Action"}, Collection: "Batman Collection"},
		{ID: 1001, Kind: "movie", Title: "The Bat Whisperer", Date: "2001-03-01", Language: "en", Popularity: 2,
			Overview: "A naturalist learns the language of bats."},
		{ID: 194, Kind: "movie", Title: "Amélie", OriginalTitle: "Le Fabuleux Destin d'Amélie Poulain", Date: "2001-04-25",
			Language: "fr", Popularity: 25, Overview: "A shy waitress decides to change the lives of those around her.",
			Genres: []string{"Comedy", "Romance"}, Aliases: []Alias{{Country: "US", Title: "Amelie from Montmartre"}}},
		{ID: 429617, Kind: "movie", Title: "Spider-Man: Far From Home", Date: "2019-06-28", Language: "en", Popularity: 50,
			Overview: "Peter Parker goes on a school trip to Europe.", Genres: []string{"Action", "Adventure"}},
		{ID: 161, Kind: "movie", Title: "Ocean's Eleven", Date: "2001-12-07", Language: "en", Popularity: 28,
			Overview: "Danny Ocean plans the heist of three casinos.", Genres: []string{"Thriller", "Crime"}},
		{ID: 841, Kind: "movie", Title: "Dune", Date: "1984-12-14", Language: "en", Popularity: 15,
			Overview: "A duke's son leads desert warriors.", Genres: []string{"Science Fiction"}},
		{ID: 438631, Kind: "movie", Title: "Dune", Date: "2021-09-15", Language: "en", Popularity: 60,
			Overview: "Paul Atreides travels to the most dangerous planet in the universe.", Genres: []string{"Science Fiction"},
			Aliases: []Alias{{Country: "US", Title: "Dune: Part One"}}},
		{ID: 693134, Kind: "movie", Title: "Dune: Part Two", Date: "2024-02-27", Language: "en", Popularity: 70,
			Overview: "Paul Atreides unites with the Fremen.", Genres: []string{"Science Fiction"}},
		{ID: 1396, Kind: "tv", Title: "Breaking Bad", Date: "2008-01-20", Language: "en", Popularity: 80,
			Overview: "A chemistry teacher turns to making methamphetamine.", Genres: []string{"Drama", "Crime"},
			Networks: []string{"AMC"}, Seasons: map[int][]Episode{1: {
				{Number: 1, Name: "Pilot", Overview: "Walter White learns he has cancer.", AirDate: "2008-01-20"},
				{Number: 2, Name: "Cat's in the Bag...", Overview: "Walt and Jesse clean up.", AirDate: "2008-01-27"},
				{Number: 3, Name: "...And the Bag's in the River", Overview: "Walt faces a choice.", AirDate: "2008-02-10"},
			}}},
		{ID: 1399, Kind: "tv", Title: "Game of Thrones", Date: "2011-04-17", Language: "en", Popularity: 90,
			Overview: "Nine noble families fight for the Iron Throne.", Genres: []string{"Drama", "Fantasy"},
			Networks: []string{"HBO"}, Seasons: map[int][]Episode{1: {{Number: 1, Name: "Winter Is Coming", AirDate: "2011-04-17"}}}},
	}
}
