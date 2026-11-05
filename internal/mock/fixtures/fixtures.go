// Package fixtures generates deterministic in-memory data for the mock server.
// Everything is derived from a seed, so two runs with the same seed produce the
// same ids, titles and shapes; a different seed produces different data.
//
// The types mirror the wire shapes in api/openapi.yaml. The mock server owns
// the concurrency; this package only builds and looks up data.
package fixtures

import (
	"fmt"
	"math/rand"
	"sort"
	"strings"
	"time"
)

// Config controls how much data Generate builds.
type Config struct {
	Seed            int64
	Libraries       int
	ItemsPerLibrary int
	Scenario        string
	Speed           float64
	// Empty builds a server with no libraries, items or seeded jobs. It is
	// the empty-server scenario; the other fields are ignored.
	Empty bool
	// NoUsers leaves the server with no accounts, so first-run setup is
	// needed. It is the first-run scenario.
	NoUsers bool
}

// State is the whole fake catalog. Lookups go through the maps, which are
// rebuilt when items change.
type State struct {
	Config Config

	Libraries []Library
	Movies    []Movie
	Series    []Series

	// Accounts holds the fake users, roles and library grants.
	Accounts

	Progress map[string]Progress
	Jobs     []Job
	Activity []ActivityEvent

	LibraryByID map[string]*Library
	MovieByID   map[string]*Movie
	SeriesByID  map[string]*Series
	SeasonByID  map[string]*Season
	EpisodeByID map[string]*Episode

	// episodesBySeason indexes EpisodeByID by season id so EpisodesOf does not
	// scan every episode for every season. appendEpisode and Rebuild keep it
	// current.
	episodesBySeason map[string][]*Episode
}

// Library is the wire shape of GET /api/v1/libraries.
type Library struct {
	ID            string     `json:"id"`
	Name          string     `json:"name"`
	Kind          string     `json:"kind"`
	StorageType   string     `json:"storage_type"`
	RootPath      string     `json:"root_path"`
	ScanIntervalS int        `json:"scan_interval_s"`
	LastScanAt    *time.Time `json:"last_scan_at,omitempty"`
	CreatedAt     time.Time  `json:"created_at"`
	// CanDeleteFiles is whether the server may delete the library's files from disk.
	CanDeleteFiles bool           `json:"can_delete_files"`
	Counts         *LibraryCounts `json:"counts,omitempty"`
	SizeBytes      *int64         `json:"size_bytes,omitempty"`
}

// LibraryCounts is the kind-specific count object of a library.
type LibraryCounts struct {
	Movies    *int `json:"movies,omitempty"`
	Series    *int `json:"series,omitempty"`
	Seasons   *int `json:"seasons,omitempty"`
	Episodes  *int `json:"episodes,omitempty"`
	Files     int  `json:"files"`
	Unprobed  int  `json:"unprobed"`
	Unmatched int  `json:"unmatched"`
}

// Rating is one score from a metadata provider.
type Rating struct {
	Source string  `json:"source"`
	Value  float64 `json:"value"`
	Votes  int     `json:"votes"`
}

// Track is one audio, video or subtitle track of a file.
type Track struct {
	Type      string `json:"type"`
	Number    int    `json:"number"`
	Codec     string `json:"codec,omitempty"`
	Language  string `json:"language,omitempty"`
	Title     string `json:"title,omitempty"`
	Default   bool   `json:"default"`
	Forced    bool   `json:"forced"`
	Channels  int    `json:"channels,omitempty"`
	Width     int    `json:"width,omitempty"`
	Height    int    `json:"height,omitempty"`
	HDRFormat string `json:"hdr_format,omitempty"`
	Profile   string `json:"profile,omitempty"`
}

// VideoFile is one file of a movie or episode.
type VideoFile struct {
	ID         string  `json:"id"`
	Edition    string  `json:"edition,omitempty"`
	Container  string  `json:"container,omitempty"`
	DurationMS int64   `json:"duration_ms,omitempty"`
	Size       int64   `json:"size,omitempty"`
	Playable   bool    `json:"playable"`
	Tracks     []Track `json:"tracks"`
}

// Movie is the wire shape of GET /api/v1/movies/{id}.
type Movie struct {
	ID                  string            `json:"id"`
	LibraryID           string            `json:"library_id"`
	Title               string            `json:"title"`
	OriginalTitle       string            `json:"original_title"`
	OriginalLanguage    string            `json:"original_language"`
	Year                int               `json:"year"`
	ReleaseDate         string            `json:"release_date"`
	RuntimeS            int               `json:"runtime_s"`
	Status              string            `json:"status"`
	Overview            string            `json:"overview"`
	Tagline             string            `json:"tagline"`
	Homepage            string            `json:"homepage"`
	ContentRating       string            `json:"content_rating"`
	Adult               bool              `json:"adult"`
	Ratings             []Rating          `json:"ratings"`
	Genres              []string          `json:"genres"`
	Keywords            []string          `json:"keywords"`
	ProductionCompanies []string          `json:"production_companies"`
	ProductionCountries []string          `json:"production_countries"`
	SpokenLanguages     []string          `json:"spoken_languages"`
	CollectionName      string            `json:"collection_name"`
	CollectionID        *string           `json:"collection_id"`
	MatchStatus         string            `json:"match_status"`
	ExternalIDs         map[string]string `json:"external_ids"`
	PosterURL           string            `json:"poster_url,omitempty"`
	BackdropURL         string            `json:"backdrop_url,omitempty"`
	AddedAt             time.Time         `json:"added_at"`
	MetadataUpdatedAt   time.Time         `json:"metadata_updated_at,omitzero"`
	Files               []VideoFile       `json:"files"`
}

// MovieListItem is one entry of GET /api/v1/libraries/{id}/titles in a movies library.
type MovieListItem struct {
	Kind          string    `json:"kind"`
	ID            string    `json:"id"`
	LibraryID     string    `json:"library_id"`
	Title         string    `json:"title"`
	Year          int       `json:"year,omitempty"`
	RuntimeS      int       `json:"runtime_s,omitempty"`
	ContentRating string    `json:"content_rating,omitempty"`
	Genres        []string  `json:"genres"`
	PosterURL     string    `json:"poster_url,omitempty"`
	Playable      bool      `json:"playable"`
	AddedAt       time.Time `json:"added_at"`
}

// Season is one season of a series.
type Season struct {
	ID         string    `json:"id"`
	SeriesID   string    `json:"series_id"`
	Number     int       `json:"number"`
	Title      string    `json:"title"`
	Overview   string    `json:"overview"`
	AirDate    string    `json:"air_date"`
	PosterURL  string    `json:"poster_url,omitempty"`
	AddedAt    time.Time `json:"added_at"`
	UpdatedAt  time.Time `json:"updated_at"`
	SeriesName string    `json:"-"` // kept for list sorting
}

// Series is the wire shape of GET /api/v1/series/{id}.
type Series struct {
	ID                  string            `json:"id"`
	LibraryID           string            `json:"library_id"`
	Title               string            `json:"title"`
	OriginalTitle       string            `json:"original_title"`
	OriginalLanguage    string            `json:"original_language"`
	Year                int               `json:"year"`
	FirstAirDate        string            `json:"first_air_date"`
	Status              string            `json:"status"`
	Overview            string            `json:"overview"`
	Tagline             string            `json:"tagline"`
	Homepage            string            `json:"homepage"`
	ContentRating       string            `json:"content_rating"`
	Adult               bool              `json:"adult"`
	Ratings             []Rating          `json:"ratings"`
	Genres              []string          `json:"genres"`
	Keywords            []string          `json:"keywords"`
	ProductionCompanies []string          `json:"production_companies"`
	ProductionCountries []string          `json:"production_countries"`
	SpokenLanguages     []string          `json:"spoken_languages"`
	Networks            []string          `json:"networks"`
	MatchStatus         string            `json:"match_status"`
	ExternalIDs         map[string]string `json:"external_ids"`
	PosterURL           string            `json:"poster_url,omitempty"`
	BackdropURL         string            `json:"backdrop_url,omitempty"`
	AddedAt             time.Time         `json:"added_at"`
	MetadataUpdatedAt   time.Time         `json:"metadata_updated_at,omitzero"`
	Seasons             []Season          `json:"seasons"`
}

// SeriesListItem is one entry of GET /api/v1/libraries/{id}/titles in a shows library.
type SeriesListItem struct {
	Kind          string    `json:"kind"`
	ID            string    `json:"id"`
	LibraryID     string    `json:"library_id"`
	Title         string    `json:"title"`
	Year          int       `json:"year,omitempty"`
	ContentRating string    `json:"content_rating,omitempty"`
	Genres        []string  `json:"genres"`
	PosterURL     string    `json:"poster_url,omitempty"`
	Playable      bool      `json:"playable"`
	AddedAt       time.Time `json:"added_at"`
}

// Episode is the wire shape of GET /api/v1/episodes/{id}.
type Episode struct {
	ID                string            `json:"id"`
	LibraryID         string            `json:"library_id"`
	SeasonID          string            `json:"season_id"`
	SeriesID          string            `json:"series_id"`
	Number            int               `json:"number"`
	AbsoluteNumber    int               `json:"absolute_number"`
	Title             string            `json:"title"`
	Overview          string            `json:"overview"`
	AirDate           string            `json:"air_date"`
	RuntimeS          int               `json:"runtime_s"`
	MatchStatus       string            `json:"match_status"`
	ExternalIDs       map[string]string `json:"external_ids"`
	ThumbURL          string            `json:"thumb_url,omitempty"`
	AddedAt           time.Time         `json:"added_at"`
	MetadataUpdatedAt time.Time         `json:"metadata_updated_at,omitzero"`
	Files             []VideoFile       `json:"files"`

	SeasonNumber int `json:"-"`
}

// EpisodeListItem is one entry of GET /api/v1/seasons/{id}/episodes.
type EpisodeListItem struct {
	ID             string    `json:"id"`
	SeasonID       string    `json:"season_id"`
	SeriesID       string    `json:"series_id"`
	Number         int       `json:"number"`
	AbsoluteNumber int       `json:"absolute_number,omitempty"`
	Title          string    `json:"title"`
	Overview       string    `json:"overview,omitempty"`
	AirDate        string    `json:"air_date,omitempty"`
	RuntimeS       int       `json:"runtime_s,omitempty"`
	MatchStatus    string    `json:"match_status"`
	ThumbURL       string    `json:"thumb_url,omitempty"`
	Playable       bool      `json:"playable"`
	AddedAt        time.Time `json:"added_at"`
}

// Progress is stored watch progress for one item.
type Progress struct {
	ItemID     string    `json:"item_id"`
	PositionMS int64     `json:"position_ms"`
	DurationMS int64     `json:"duration_ms"`
	Watched    bool      `json:"watched"`
	UpdatedAt  time.Time `json:"updated_at"`
}

// NextEpisode is the episode following the current one.
type NextEpisode struct {
	ID           string `json:"id"`
	SeriesID     string `json:"series_id"`
	SeasonID     string `json:"season_id"`
	SeasonNumber int    `json:"season_number"`
	Number       int    `json:"number"`
	Title        string `json:"title"`
}

// ContinueItem is one entry of GET /api/v1/continue-watching.
type ContinueItem struct {
	ItemID      string       `json:"item_id"`
	Title       string       `json:"title"`
	Year        int          `json:"year"`
	PositionMS  int64        `json:"position_ms"`
	DurationMS  int64        `json:"duration_ms"`
	UpdatedAt   time.Time    `json:"updated_at"`
	NextEpisode *NextEpisode `json:"next_episode"`
}

// Job is one in-memory background job.
type Job struct {
	ID         string     `json:"id"`
	Kind       string     `json:"kind"`
	Key        string     `json:"key"`
	State      string     `json:"state"`
	CreatedAt  time.Time  `json:"created_at"`
	StartedAt  *time.Time `json:"started_at,omitempty"`
	FinishedAt *time.Time `json:"finished_at,omitempty"`
	Progress   any        `json:"progress,omitempty"`
	Result     any        `json:"result,omitempty"`
	Error      string     `json:"error,omitempty"`
}

// JobLogEntry is one line of a job's log.
type JobLogEntry struct {
	Seq     int64     `json:"seq"`
	Time    time.Time `json:"time"`
	Level   string    `json:"level"`
	Message string    `json:"message"`
	Fields  any       `json:"fields,omitempty"`
}

// JobLogs is a page of a job's log.
type JobLogs struct {
	Items   []JobLogEntry `json:"items"`
	Next    int64         `json:"next"`
	Dropped int64         `json:"dropped"`
}

// ActivityEvent is one recent media-engine event.
type ActivityEvent struct {
	Time       time.Time `json:"time"`
	Type       string    `json:"type"`
	FileID     string    `json:"file_id"`
	Kind       string    `json:"kind,omitempty"`
	Segment    int       `json:"segment,omitempty"`
	Status     int       `json:"status,omitempty"`
	Bytes      int64     `json:"bytes,omitempty"`
	Range      bool      `json:"range,omitempty"`
	DurationMS int64     `json:"duration_ms"`
}

// Job states.
const (
	StateQueued    = "queued"
	StateRunning   = "running"
	StatePaused    = "paused"
	StateCompleted = "completed"
	StateFailed    = "failed"
	StateCanceled  = "canceled"
)

// Generate builds a deterministic state from cfg. A zero or negative
// ItemsPerLibrary falls back to 50, and Libraries falls back to 3, unless
// cfg.Empty asks for a server with nothing in it.
func Generate(cfg Config) *State {
	if cfg.Empty {
		cfg.Libraries = 0
		cfg.ItemsPerLibrary = 0
	} else {
		if cfg.ItemsPerLibrary <= 0 {
			cfg.ItemsPerLibrary = 50
		}
		if cfg.Libraries <= 0 {
			cfg.Libraries = 3
		}
	}
	r := rand.New(rand.NewSource(cfg.Seed))
	s := &State{Config: cfg, Progress: map[string]Progress{}}
	base := time.Date(2024, time.January, 1, 12, 0, 0, 0, time.UTC)
	for i := 0; i < cfg.Libraries; i++ {
		kind := "movies"
		if i%2 == 1 {
			kind = "shows"
		}
		// A single-library mock is still useful as a shows library when the
		// caller asked for that by number, but alternate by default.
		name := libraryName(kind, i/2)
		lib := Library{
			ID:            newUUID(r),
			Name:          name,
			Kind:          kind,
			StorageType:   "local",
			RootPath:      "/mock/" + kind + "/" + slug(name),
			ScanIntervalS: 0,
			CreatedAt:     base.Add(time.Duration(i) * time.Hour),
			// The third library plays a read-only mount, so the UI has a disabled case to show.
			CanDeleteFiles: i != 2,
		}
		s.Libraries = append(s.Libraries, lib)
	}
	// A single generated library is always a movies library, so the browse
	// routes have something to show without a second library.
	if cfg.Libraries == 1 {
		s.Libraries[0].Kind = "movies"
	}
	for i := range s.Libraries {
		lib := &s.Libraries[i]
		if lib.Kind == "movies" {
			s.addMovies(r, lib, cfg.ItemsPerLibrary)
		} else {
			s.addSeries(r, lib, cfg.ItemsPerLibrary)
		}
	}
	s.seedProgress(r, base)
	s.seedJobs(base)
	s.seedActivity(base)
	if cfg.Empty {
		// A fresh server has no history to show.
		s.Progress = map[string]Progress{}
		s.Jobs = nil
		s.Activity = nil
	}
	s.seedAccounts()
	if cfg.NoUsers {
		s.Accounts = Accounts{
			UserRoles: map[string][]string{}, LibraryRoles: map[string][]string{}, LibraryUsers: map[string][]string{},
		}
	}
	s.Rebuild()
	s.RefreshCounts()
	return s
}

// Rebuild refreshes the id lookup maps after the slices change.
func (s *State) Rebuild() {
	s.LibraryByID = make(map[string]*Library, len(s.Libraries))
	for i := range s.Libraries {
		s.LibraryByID[s.Libraries[i].ID] = &s.Libraries[i]
	}
	s.MovieByID = make(map[string]*Movie, len(s.Movies))
	for i := range s.Movies {
		s.MovieByID[s.Movies[i].ID] = &s.Movies[i]
	}
	s.SeriesByID = make(map[string]*Series, len(s.Series))
	s.SeasonByID = make(map[string]*Season)
	// Episodes are owned by the map, not by the series slice, so keep them.
	episodes := s.EpisodeByID
	s.EpisodeByID = make(map[string]*Episode, len(episodes))
	s.episodesBySeason = make(map[string][]*Episode)
	for id, ep := range episodes {
		s.EpisodeByID[id] = ep
		s.episodesBySeason[ep.SeasonID] = append(s.episodesBySeason[ep.SeasonID], ep)
	}
	for i := range s.Series {
		ser := &s.Series[i]
		s.SeriesByID[ser.ID] = ser
		for j := range ser.Seasons {
			season := &ser.Seasons[j]
			s.SeasonByID[season.ID] = season
		}
	}
}

// CountsFor computes the live counts of one library.
func (s *State) CountsFor(libraryID string) LibraryCounts {
	lib := s.LibraryByID[libraryID]
	c := LibraryCounts{}
	if lib == nil {
		return c
	}
	if lib.Kind == "movies" {
		movies := 0
		for i := range s.Movies {
			if s.Movies[i].LibraryID != libraryID {
				continue
			}
			movies++
			c.Files += len(s.Movies[i].Files)
			if s.Movies[i].MatchStatus == "unmatched" {
				c.Unmatched++
			}
		}
		c.Movies = &movies
	} else {
		series, seasons, episodes := 0, 0, 0
		for i := range s.Series {
			if s.Series[i].LibraryID != libraryID {
				continue
			}
			series++
			if s.Series[i].MatchStatus == "unmatched" {
				c.Unmatched++
			}
			for j := range s.Series[i].Seasons {
				seasons++
				for _, ep := range s.EpisodesOf(&s.Series[i].Seasons[j]) {
					episodes++
					c.Files += len(ep.Files)
				}
			}
		}
		c.Series, c.Seasons, c.Episodes = &series, &seasons, &episodes
	}
	return c
}

// EpisodesOf returns the episodes of one season, in order. Episodes are kept
// in the sibling map keyed by id and are appended in generation order.
func (s *State) EpisodesOf(season *Season) []*Episode {
	out := append([]*Episode(nil), s.episodesBySeason[season.ID]...)
	sort.Slice(out, func(i, j int) bool { return out[i].Number < out[j].Number })
	return out
}

// EpisodesOfSeason is the exported, ordered episode list for a season id.
func (s *State) EpisodesOfSeason(seasonID string) []*Episode {
	season := s.SeasonByID[seasonID]
	if season == nil {
		return nil
	}
	return s.EpisodesOf(season)
}

// ItemTitle returns a display title for a movie or episode id.
func (s *State) ItemTitle(id string) (string, int, bool) {
	if m := s.MovieByID[id]; m != nil {
		return m.Title, m.Year, true
	}
	if ep := s.EpisodeByID[id]; ep != nil {
		return ep.Title, yearOf(ep.AirDate), true
	}
	return "", 0, false
}

// NextEpisodeOf returns the episode after ep, or nil at the end of the series.
func (s *State) NextEpisodeOf(ep *Episode) *NextEpisode {
	var best *Episode
	for _, candidate := range s.EpisodeByID {
		if candidate.SeriesID != ep.SeriesID || candidate.ID == ep.ID {
			continue
		}
		if candidate.SeasonNumber > ep.SeasonNumber ||
			(candidate.SeasonNumber == ep.SeasonNumber && candidate.Number > ep.Number) {
			if best == nil || candidate.SeasonNumber < best.SeasonNumber ||
				(candidate.SeasonNumber == best.SeasonNumber && candidate.Number < best.Number) {
				best = candidate
			}
		}
	}
	if best == nil {
		return nil
	}
	return &NextEpisode{
		ID: best.ID, SeriesID: best.SeriesID, SeasonID: best.SeasonID,
		SeasonNumber: best.SeasonNumber, Number: best.Number, Title: best.Title,
	}
}

// FirstPlayableFile returns the first file of a movie or episode.
func (s *State) FirstPlayableFile(itemID string) (*VideoFile, bool) {
	if m := s.MovieByID[itemID]; m != nil && len(m.Files) > 0 {
		return &m.Files[0], true
	}
	if ep := s.EpisodeByID[itemID]; ep != nil && len(ep.Files) > 0 {
		return &ep.Files[0], true
	}
	return nil, false
}

// RefreshCounts recomputes the per-library counts and sizes after a change.
func (s *State) RefreshCounts() {
	for i := range s.Libraries {
		lib := &s.Libraries[i]
		c := s.CountsFor(lib.ID)
		size := s.sizeOf(lib.ID)
		lib.Counts, lib.SizeBytes = &c, &size
	}
}

func (s *State) sizeOf(libraryID string) int64 {
	var total int64
	for i := range s.Movies {
		if s.Movies[i].LibraryID != libraryID {
			continue
		}
		for _, f := range s.Movies[i].Files {
			total += f.Size
		}
	}
	for i := range s.Series {
		if s.Series[i].LibraryID != libraryID {
			continue
		}
		for j := range s.Series[i].Seasons {
			for _, ep := range s.episodesBySeason[s.Series[i].Seasons[j].ID] {
				for _, f := range ep.Files {
					total += f.Size
				}
			}
		}
	}
	return total
}

// --- generation --------------------------------------------------------

var (
	adjectives = []string{
		"Silent", "Crimson", "Last", "Hidden", "Golden", "Broken", "Northern",
		"Electric", "Quiet", "Burning", "Distant", "Endless", "Frozen", "Paper",
		"Velvet", "Hollow", "Restless", "Midnight", "Scarlet", "Wandering",
	}
	nouns = []string{
		"River", "Garden", "Signal", "Horizon", "Empire", "Letter", "Machine",
		"City", "Season", "Orbit", "Harbor", "Bridge", "Wilderness", "Code",
		"Summer", "Wake", "Station", "Kingdom", "Tide", "Room",
	}
	genres         = []string{"Drama", "Comedy", "Thriller", "Sci-Fi", "Documentary", "Mystery", "Adventure", "Romance"}
	languages      = []string{"en", "fr", "de", "ja", "es"}
	ratingsSources = []string{"tmdb", "imdb"}
	episodeTitles  = []string{"Pilot", "The Long Way", "Homecoming", "Static", "Afterglow", "Crossing", "Undertow", "Small Hours"}
)

// MockSagaName is the collection the first movies of each library belong to,
// so the collections endpoints have something to list. It takes no random
// numbers, so it does not move the seeded catalog.
const MockSagaName = "Mock Saga"

// MockSagaID is the id of a library's "Mock Saga" collection.
func MockSagaID(libraryID string) string { return "mock-collection-" + libraryID + "-saga" }

func (s *State) addMovies(r *rand.Rand, lib *Library, count int) {
	for i := 0; i < count; i++ {
		title := s.title(r)
		year := 1950 + r.Intn(75)
		duration := int64((85 + r.Intn(70)) * 60 * 1000)
		added := lib.CreatedAt.Add(time.Duration(i) * time.Hour)
		m := Movie{
			ID:                  newUUID(r),
			LibraryID:           lib.ID,
			Title:               title,
			OriginalTitle:       title,
			OriginalLanguage:    pick(r, languages),
			Year:                year,
			ReleaseDate:         fmt.Sprintf("%04d-%02d-%02d", year, 1+r.Intn(12), 1+r.Intn(28)),
			RuntimeS:            int(duration / 1000),
			Status:              "Released",
			Overview:            fmt.Sprintf("Mock synopsis for %s.", title),
			Tagline:             "A mock tagline.",
			ContentRating:       pick(r, []string{"PG", "PG-13", "R", "G"}),
			Ratings:             []Rating{{Source: "tmdb", Value: float64(50+r.Intn(50)) / 10, Votes: 100 + r.Intn(5000)}},
			Genres:              someGenres(r),
			Keywords:            []string{"mock", "fixture"},
			ProductionCompanies: []string{"Mock Studios"},
			ProductionCountries: []string{"US"},
			SpokenLanguages:     []string{pick(r, languages)},
			CollectionName:      "",
			MatchStatus:         "matched",
			ExternalIDs:         map[string]string{"tmdb": fmt.Sprintf("%d", 1000+i)},
			AddedAt:             added,
			MetadataUpdatedAt:   added,
		}
		if i < 6 {
			m.CollectionName = MockSagaName
			id := MockSagaID(lib.ID)
			m.CollectionID = &id
		}
		file := s.newFile(r, duration, "movies")
		m.Files = []VideoFile{file}
		s.Movies = append(s.Movies, m)
	}
}

func (s *State) addSeries(r *rand.Rand, lib *Library, count int) {
	for i := 0; i < count; i++ {
		title := s.title(r)
		year := 1960 + r.Intn(65)
		added := lib.CreatedAt.Add(time.Duration(i) * time.Hour)
		ser := Series{
			ID:                  newUUID(r),
			LibraryID:           lib.ID,
			Title:               title,
			OriginalTitle:       title,
			OriginalLanguage:    pick(r, languages),
			Year:                year,
			FirstAirDate:        fmt.Sprintf("%04d-%02d-%02d", year, 1+r.Intn(12), 1+r.Intn(28)),
			Status:              "Ended",
			Overview:            fmt.Sprintf("Mock synopsis for %s.", title),
			Tagline:             "A mock tagline.",
			ContentRating:       pick(r, []string{"TV-PG", "TV-14", "TV-MA"}),
			Ratings:             []Rating{{Source: "tmdb", Value: float64(50+r.Intn(50)) / 10, Votes: 50 + r.Intn(3000)}},
			Genres:              someGenres(r),
			Keywords:            []string{"mock", "fixture"},
			ProductionCompanies: []string{"Mock Television"},
			ProductionCountries: []string{"US"},
			SpokenLanguages:     []string{pick(r, languages)},
			Networks:            []string{"Mock Network"},
			MatchStatus:         "matched",
			ExternalIDs:         map[string]string{"tmdb": fmt.Sprintf("%d", 2000+i)},
			AddedAt:             added,
			MetadataUpdatedAt:   added,
		}
		seasonCount := 2 + r.Intn(2)
		episodeNumber := 0
		for sn := 1; sn <= seasonCount; sn++ {
			season := Season{
				ID:         newUUID(r),
				SeriesID:   ser.ID,
				Number:     sn,
				Title:      fmt.Sprintf("Season %d", sn),
				Overview:   fmt.Sprintf("Mock season %d of %s.", sn, title),
				AirDate:    fmt.Sprintf("%04d-%02d-01", year+sn-1, 1+r.Intn(12)),
				AddedAt:    added.Add(time.Duration(sn) * time.Hour),
				UpdatedAt:  added.Add(time.Duration(sn) * time.Hour),
				SeriesName: title,
			}
			ser.Seasons = append(ser.Seasons, season)
			for en := 1; en <= 6; en++ {
				episodeNumber++
				duration := int64((22 + r.Intn(20)) * 60 * 1000)
				ep := Episode{
					ID:             newUUID(r),
					LibraryID:      lib.ID,
					SeasonID:       season.ID,
					SeriesID:       ser.ID,
					Number:         en,
					AbsoluteNumber: episodeNumber,
					Title:          pick(r, episodeTitles),
					Overview:       fmt.Sprintf("Mock episode %d of season %d.", en, sn),
					AirDate:        fmt.Sprintf("%04d-%02d-%02d", year+sn-1, 1+r.Intn(12), 1+r.Intn(28)),
					RuntimeS:       int(duration / 1000),
					MatchStatus:    "matched",
					ExternalIDs:    map[string]string{"tmdb": fmt.Sprintf("%d", 3000+episodeNumber)},
					AddedAt:        added.Add(time.Duration(episodeNumber) * time.Minute),
					SeasonNumber:   sn,
				}
				ep.Files = []VideoFile{s.newFile(r, duration, "shows")}
				appendEpisode(s, ep)
			}
		}
		s.Series = append(s.Series, ser)
	}
}

// appendEpisode is a small helper so addSeries can index episodes before the
// maps are rebuilt.
func appendEpisode(s *State, ep Episode) *Episode {
	if s.EpisodeByID == nil {
		s.EpisodeByID = map[string]*Episode{}
	}
	p := new(Episode)
	*p = ep
	s.EpisodeByID[p.ID] = p
	if s.episodesBySeason == nil {
		s.episodesBySeason = map[string][]*Episode{}
	}
	s.episodesBySeason[p.SeasonID] = append(s.episodesBySeason[p.SeasonID], p)
	return p
}

func (s *State) title(r *rand.Rand) string {
	return pick(r, adjectives) + " " + pick(r, nouns)
}

func (s *State) newFile(r *rand.Rand, durationMS int64, collection string) VideoFile {
	height := pickInt(r, []int{720, 1080, 2160})
	codec := pick(r, []string{"h264", "hevc"})
	return VideoFile{
		ID:         newUUID(r),
		Container:  "mkv",
		DurationMS: durationMS,
		Size:       durationMS/1000*250000 + int64(r.Intn(1_000_000)),
		Playable:   true,
		Tracks: []Track{
			{Type: "video", Number: 1, Codec: codec, Width: height * 16 / 9, Height: height, Default: true},
			{Type: "audio", Number: 1, Codec: "aac", Language: "en", Channels: 2, Default: true},
			{Type: "audio", Number: 2, Codec: "ac3", Language: "fr", Channels: 6},
			{Type: "subtitle", Number: 1, Codec: "subrip", Language: "en", Default: false, Forced: false, Title: "English"},
			{Type: "subtitle", Number: 2, Codec: "ass", Language: "en", Title: "Signs", Forced: true},
		},
	}
}

func (s *State) seedProgress(r *rand.Rand, base time.Time) {
	// A couple of half-watched movies and episodes so continue-watching is
	// not empty on a fresh server.
	for i := 0; i < len(s.Movies) && i < 2; i++ {
		m := &s.Movies[i]
		duration := m.Files[0].DurationMS
		s.Progress[m.ID] = Progress{
			ItemID:     m.ID,
			PositionMS: duration / 4,
			DurationMS: duration,
			UpdatedAt:  base.Add(time.Duration(i+1) * time.Minute),
		}
	}
	count := 0
	for i := range s.Series {
		if count >= 2 {
			break
		}
		for j := range s.Series[i].Seasons {
			episodes := s.EpisodesOf(&s.Series[i].Seasons[j])
			if len(episodes) == 0 {
				continue
			}
			ep := episodes[0]
			duration := ep.Files[0].DurationMS
			s.Progress[ep.ID] = Progress{
				ItemID:     ep.ID,
				PositionMS: duration / 3,
				DurationMS: duration,
				UpdatedAt:  base.Add(time.Duration(count+10) * time.Minute),
			}
			count++
			break
		}
	}
}

func (s *State) seedJobs(base time.Time) {
	for i := range s.Libraries {
		lib := &s.Libraries[i]
		if i%2 != 0 {
			continue
		}
		created := base.Add(-time.Duration(i) * time.Hour)
		started := created.Add(time.Second)
		finished := started.Add(time.Minute)
		lib.LastScanAt = &finished
		s.Jobs = append(s.Jobs, Job{
			ID:         newUUID(rand.New(rand.NewSource(s.Config.Seed + int64(i)))),
			Kind:       "scan",
			Key:        lib.ID,
			State:      StateCompleted,
			CreatedAt:  created,
			StartedAt:  &started,
			FinishedAt: &finished,
			Progress:   map[string]any{"phase": "cleaning", "found": 10, "to_probe": 10, "probed": 10},
			Result: map[string]any{
				"found": 10, "added": 10, "updated": 0, "unchanged": 0,
				"restored": 0, "removed": 0, "purged": 0,
				"failed": []any{}, "failed_total": 0,
			},
		})
	}
}

func (s *State) seedActivity(base time.Time) {
	for i := 0; i < 5; i++ {
		s.Activity = append(s.Activity, ActivityEvent{
			Time:       base.Add(time.Duration(i) * time.Minute),
			Type:       "request",
			FileID:     newUUID(rand.New(rand.NewSource(s.Config.Seed + 100 + int64(i)))),
			Kind:       "video",
			Status:     200,
			Bytes:      int64(1000 + i*100),
			DurationMS: int64(5 + i),
		})
	}
}

// --- helpers -----------------------------------------------------------

func newUUID(r *rand.Rand) string {
	var b [16]byte
	if _, err := r.Read(b[:]); err != nil {
		panic(err) // a math/rand source never fails
	}
	b[6] = (b[6] & 0x0f) | 0x40 // version 4
	b[8] = (b[8] & 0x3f) | 0x80 // RFC 4122 variant
	return fmt.Sprintf("%x-%x-%x-%x-%x", b[0:4], b[4:6], b[6:8], b[8:10], b[10:16])
}

func pick(r *rand.Rand, values []string) string { return values[r.Intn(len(values))] }

func pickInt(r *rand.Rand, values []int) int { return values[r.Intn(len(values))] }

func someGenres(r *rand.Rand) []string {
	n := 1 + r.Intn(3)
	out := make([]string, 0, n)
	used := map[string]bool{}
	for len(out) < n {
		g := pick(r, genres)
		if used[g] {
			continue
		}
		used[g] = true
		out = append(out, g)
	}
	sort.Strings(out)
	return out
}

var (
	movieLibraryNames = []string{"Movies", "Documentaries", "Classics", "Kids & Family", "Foreign Films", "Horror", "Stand-up Comedy", "Short Films", "Sci-Fi & Fantasy", "Westerns", "Film Noir", "Concerts", "Silent Era", "Award Winners"}
	showLibraryNames  = []string{"TV Shows", "Anime", "Kids Shows", "Reality TV", "Docuseries", "Miniseries", "Talk Shows", "Cartoons", "Sitcoms", "Crime Dramas", "Cooking Shows", "Nature Series", "Game Shows", "Sketch Comedy"}
)

// libraryName names the n-th library of a kind. Past the end of the list the
// names repeat with a number, so they stay unique.
func libraryName(kind string, n int) string {
	names := movieLibraryNames
	if kind == "shows" {
		names = showLibraryNames
	}
	name := names[n%len(names)]
	if round := n / len(names); round > 0 {
		name = fmt.Sprintf("%s %d", name, round+1)
	}
	return name
}

// slug turns a library name into a path segment: "Kids & Family" becomes
// "kids-family".
func slug(name string) string {
	var b strings.Builder
	dash := false
	for _, c := range strings.ToLower(name) {
		if c >= 'a' && c <= 'z' || c >= '0' && c <= '9' {
			if dash && b.Len() > 0 {
				b.WriteByte('-')
			}
			b.WriteRune(c)
			dash = false
		} else {
			dash = true
		}
	}
	return b.String()
}

func yearOf(date string) int {
	if len(date) < 4 {
		return 0
	}
	var y int
	if _, err := fmt.Sscanf(date[:4], "%d", &y); err != nil {
		return 0
	}
	return y
}
