package metadata

import "testing"

func TestSortTitle(t *testing.T) {
	tests := map[string]string{
		"The Matrix":    "matrix",
		"A Quiet Place": "quiet place",
		"An Education":  "education",
		"Dune":          "dune",
		"The":           "the",
	}
	for in, want := range tests {
		if got := sortTitle(in); got != want {
			t.Errorf("sortTitle(%q) = %q, want %q", in, got, want)
		}
	}
}

func TestChooseCandidate(t *testing.T) {
	tests := []struct {
		name   string
		q      Query
		cands  []Candidate
		wantID string // "" = no match
	}{
		{"exact", Query{"Dune", 2021}, []Candidate{{ExternalID: "1", Title: "Dune", Year: 2021, Popularity: 1}}, "1"},
		{"year off by one", Query{"Dune", 2021}, []Candidate{{ExternalID: "1", Title: "Dune", Year: 2022, Popularity: 1}}, "1"},
		{"year off by two", Query{"Dune", 2021}, []Candidate{{ExternalID: "1", Title: "Dune", Year: 2023, Popularity: 1}}, ""},
		{"no query year", Query{"Dune", 0}, []Candidate{{ExternalID: "1", Title: "Dune", Year: 1984, Popularity: 1}}, "1"},
		{"no candidate year", Query{"Dune", 2021}, []Candidate{{ExternalID: "1", Title: "Dune", Year: 0, Popularity: 1}}, "1"},
		{"punctuation", Query{"Spider-Man: Homecoming", 2017}, []Candidate{{ExternalID: "1", Title: "Spider Man Homecoming", Year: 2017, Popularity: 1}}, "1"},
		{"apostrophe", Query{"Ocean's Eleven", 2001}, []Candidate{{ExternalID: "1", Title: "Oceans Eleven", Year: 2001, Popularity: 1}}, "1"},
		{"diacritics", Query{"Amelie", 2001}, []Candidate{{ExternalID: "1", Title: "Amélie", Year: 2001, Popularity: 1}}, "1"},
		{"diacritics other side", Query{"Pokémon", 1998}, []Candidate{{ExternalID: "1", Title: "Pokemon", Year: 1998, Popularity: 1}}, "1"},
		{"ampersand", Query{"Pete & Pete", 0}, []Candidate{{ExternalID: "1", Title: "Pete and Pete", Year: 0, Popularity: 1}}, "1"},
		{"case and spaces", Query{"  the   MATRIX ", 1999}, []Candidate{{ExternalID: "1", Title: "The Matrix", Year: 1999, Popularity: 1}}, "1"},
		{"popularity tie-break", Query{"Dune", 2021}, []Candidate{{ExternalID: "1", Title: "Dune", Year: 2021, Popularity: 5}, {ExternalID: "2", Title: "Dune", Year: 2021, Popularity: 50}}, "2"},
		{"exact year beats popularity", Query{"Dune", 2021}, []Candidate{{ExternalID: "1", Title: "Dune", Year: 2022, Popularity: 99}, {ExternalID: "2", Title: "Dune", Year: 2021, Popularity: 1}}, "2"},
		{"provider order on full tie", Query{"Dune", 2021}, []Candidate{{ExternalID: "1", Title: "Dune", Year: 2021, Popularity: 5}, {ExternalID: "2", Title: "Dune", Year: 2021, Popularity: 5}}, "1"},
		{"non-equal title rejected", Query{"Dune", 2021}, []Candidate{{ExternalID: "1", Title: "Dune: Part Two", Year: 2021, Popularity: 99}}, ""},
		{"first result not taken blindly", Query{"Dune", 2021}, []Candidate{{ExternalID: "1", Title: "Dunkirk", Year: 2021, Popularity: 99}, {ExternalID: "2", Title: "Dune", Year: 2021, Popularity: 1}}, "2"},
		{"empty results", Query{"Dune", 2021}, nil, ""},
		{"empty query title", Query{"", 2021}, []Candidate{{ExternalID: "1", Title: "", Year: 2021, Popularity: 1}}, ""},
		{"punctuation-only titles", Query{"!!!", 0}, []Candidate{{ExternalID: "1", Title: "???", Year: 0, Popularity: 1}}, ""},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			got, ok := chooseCandidate(tt.q, tt.cands)
			if tt.wantID == "" {
				if ok {
					t.Fatalf("matched %+v, want none", got)
				}
				return
			}
			if !ok || got.ExternalID != tt.wantID {
				t.Fatalf("got %+v ok=%v, want id %s", got, ok, tt.wantID)
			}
		})
	}
}
