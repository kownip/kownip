package scan

import (
	"reflect"
	"testing"
)

func TestParseMovie(t *testing.T) {
	tests := []struct {
		rel  string
		want ParsedMovie
	}{
		{"Dune (2021).mkv", ParsedMovie{Title: "Dune", Year: 2021}},
		{"Dune (2021)/Dune (2021).mkv", ParsedMovie{Title: "Dune", Year: 2021}},
		{"Dune (2021)/movie.mkv", ParsedMovie{Title: "Dune", Year: 2021}},
		{"Movies/Dune (2021)/Dune (2021) - 4K.mkv", ParsedMovie{Title: "Dune", Year: 2021, Edition: "4K"}},
		{"Blade Runner (1982) {edition-Final Cut}.mkv", ParsedMovie{Title: "Blade Runner", Year: 1982, Edition: "Final Cut"}},
		{"Dune.2021.1080p.BluRay.x264-GRP.mkv", ParsedMovie{Title: "Dune", Year: 2021}},
		{"The.Matrix.1999.2160p.mkv", ParsedMovie{Title: "The Matrix", Year: 1999}},
		{"Dune.mkv", ParsedMovie{Title: "Dune"}},
		{"Some  Movie.mp4", ParsedMovie{Title: "Some Movie"}},
		{"2001 A Space Odyssey (1968).mkv", ParsedMovie{Title: "2001 A Space Odyssey", Year: 1968}},
		{`Dune (2021)\Dune (2021).mkv`, ParsedMovie{Title: "Dune", Year: 2021}},
		{"Dune (2021) - Director's Cut.mkv", ParsedMovie{Title: "Dune", Year: 2021, Edition: "Director's Cut"}},
	}
	for _, tc := range tests {
		t.Run(tc.rel, func(t *testing.T) {
			if got := ParseMovie(tc.rel); got != tc.want {
				t.Errorf("ParseMovie(%q) = %+v, want %+v", tc.rel, got, tc.want)
			}
		})
	}
}

func TestParseShow(t *testing.T) {
	tests := []struct {
		rel  string
		want ParsedShow
	}{
		{
			rel:  "Show Name (2019)/Season 01/Show Name - S01E02 - The Pilot.mkv",
			want: ParsedShow{Title: "Show Name", Year: 2019, Episodes: []EpisodeRef{{Season: 1, Number: 2}}},
		},
		{
			rel:  "Show Name (2019)/Season 01/Show Name - 1x02 - The Pilot.mkv",
			want: ParsedShow{Title: "Show Name", Year: 2019, Episodes: []EpisodeRef{{Season: 1, Number: 2}}},
		},
		{
			rel:  "Show.Name.S01E02.1080p.WEB-DL.x264-GRP.mkv",
			want: ParsedShow{Title: "Show Name", Episodes: []EpisodeRef{{Season: 1, Number: 2}}},
		},
		{
			rel:  "Show.Name.2020.S01E02.720p.mkv",
			want: ParsedShow{Title: "Show Name", Year: 2020, Episodes: []EpisodeRef{{Season: 1, Number: 2}}},
		},
		{
			rel:  "Show.Name.S01E01E02.1080p.mkv",
			want: ParsedShow{Title: "Show Name", Episodes: []EpisodeRef{{Season: 1, Number: 1}, {Season: 1, Number: 2}}},
		},
		{
			rel:  "Show.Name.S01E01-E02.1080p.mkv",
			want: ParsedShow{Title: "Show Name", Episodes: []EpisodeRef{{Season: 1, Number: 1}, {Season: 1, Number: 2}}},
		},
		{
			rel:  "Show.Name.S01E01E02E03.mkv",
			want: ParsedShow{Title: "Show Name", Episodes: []EpisodeRef{{Season: 1, Number: 1}, {Season: 1, Number: 2}, {Season: 1, Number: 3}}},
		},
		{
			rel:  "show.name.s01e02.mkv",
			want: ParsedShow{Title: "show name", Episodes: []EpisodeRef{{Season: 1, Number: 2}}},
		},
		{
			rel:  "Show Name/Season 1/Show.Name.1x02.HDTV.mkv",
			want: ParsedShow{Title: "Show Name", Episodes: []EpisodeRef{{Season: 1, Number: 2}}},
		},
		{
			rel:  `Show Name (2020)\Season 01\Show Name - S01E02.mkv`,
			want: ParsedShow{Title: "Show Name", Year: 2020, Episodes: []EpisodeRef{{Season: 1, Number: 2}}},
		},
		{
			rel:  "Show Name (2020)/Season 01/S01E02 - The Pilot.mkv",
			want: ParsedShow{Title: "Show Name", Year: 2020, Episodes: []EpisodeRef{{Season: 1, Number: 2}}},
		},
		{
			rel:  "Show Name - S01E02 - The Pilot.mkv",
			want: ParsedShow{Title: "Show Name", Episodes: []EpisodeRef{{Season: 1, Number: 2}}},
		},
		{
			rel:  "Show.Name.S00E05.1080p.mkv",
			want: ParsedShow{Title: "Show Name", Episodes: []EpisodeRef{{Season: 0, Number: 5}}},
		},
		{
			rel:  "Show.Name.S01E100.mkv",
			want: ParsedShow{Title: "Show Name", Episodes: []EpisodeRef{{Season: 1, Number: 100}}},
		},
		{
			rel:  "S01E02.mkv",
			want: ParsedShow{Episodes: []EpisodeRef{{Season: 1, Number: 2}}},
		},
		{
			rel:  "Dune (2021).mkv",
			want: ParsedShow{Title: "Dune", Year: 2021},
		},
		{
			rel:  "Show.Name.2020.1080p.mkv",
			want: ParsedShow{Title: "Show Name", Year: 2020},
		},
	}
	for _, tc := range tests {
		t.Run(tc.rel, func(t *testing.T) {
			if got := ParseShow(tc.rel); !reflect.DeepEqual(got, tc.want) {
				t.Errorf("ParseShow(%q) = %+v, want %+v", tc.rel, got, tc.want)
			}
		})
	}
}

func TestParsedShowKey(t *testing.T) {
	a := ParseShow("Show.Name.S01E02.mkv")
	b := ParseShow("Show Name/Season 02/Show Name - S02E05.mkv")
	if a.Key() != b.Key() {
		t.Errorf("same series got different keys: %q vs %q", a.Key(), b.Key())
	}
	if c := ParseShow("Show.Name.2020.S01E02.mkv"); c.Key() == a.Key() {
		t.Error("different years share a key")
	}
}

func TestParsedMovieKey(t *testing.T) {
	a := ParseMovie("Dune (2021)/Dune (2021).mkv")
	b := ParseMovie("dune (2021) - 4K.mkv")
	if a.Key() != b.Key() {
		t.Errorf("same movie got different keys: %q vs %q", a.Key(), b.Key())
	}
	if c := ParseMovie("Dune (1984).mkv"); c.Key() == a.Key() {
		t.Error("different years share a key")
	}
}

func TestSortTitle(t *testing.T) {
	tests := map[string]string{
		"The Matrix":    "matrix",
		"A Quiet Place": "quiet place",
		"An Education":  "education",
		"Dune":          "dune",
		"The":           "the",
	}
	for in, want := range tests {
		if got := SortTitle(in); got != want {
			t.Errorf("SortTitle(%q) = %q, want %q", in, got, want)
		}
	}
}

func TestIsVideoFile(t *testing.T) {
	tests := map[string]bool{
		"a.mkv": true, "dir/a.MP4": true, "a.srt": false,
		"a.nfo": false, ".hidden.mkv": false, "dir/._a.mkv": false, "noext": false,
	}
	for name, want := range tests {
		if got := IsVideoFile(name); got != want {
			t.Errorf("IsVideoFile(%q) = %v, want %v", name, got, want)
		}
	}
}
