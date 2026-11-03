package search

import (
	"reflect"
	"testing"
)

func TestFold(t *testing.T) {
	tests := []struct{ in, want string }{
		{"Amélie", "amelie"},
		{"  Spider-Man: Far From Home ", "spider man far from home"},
		{"Ocean's Eleven", "oceans eleven"},
		{"Ocean’s Eleven", "oceans eleven"},
		{"WALL·E", "wall e"},
		{"Pokémon: Mewtwo Strikes Back", "pokemon mewtwo strikes back"},
		{"ÆON FLUX", "æon flux"}, // no transliteration in v1
		{"S.H.I.E.L.D.", "s h i e l d"},
		{"千と千尋の神隠し", "千と千尋の神隠し"},
		{"!!!", ""},
		{"", ""},
	}
	for _, tc := range tests {
		if got := fold(tc.in); got != tc.want {
			t.Errorf("fold(%q) = %q, want %q", tc.in, got, tc.want)
		}
	}
}

func TestTitleText(t *testing.T) {
	tests := []struct{ in, want string }{
		{"Spider-Man: Far From Home", "spider man far from home spiderman"},
		{"WALL·E", "wall e walle"},
		{"Agents of S.H.I.E.L.D.", "agents of s h i e l d shield"},
		{"Dune", "dune"},
	}
	for _, tc := range tests {
		if got := titleText(tc.in); got != tc.want {
			t.Errorf("titleText(%q) = %q, want %q", tc.in, got, tc.want)
		}
	}
}

func TestParseQuery(t *testing.T) {
	tests := []struct {
		in   string
		want parsedQuery
	}{
		{"Bat", parsedQuery{Folded: "bat", Compact: "bat", Tokens: []string{"bat"}}},
		{"spider man", parsedQuery{Folded: "spider man", Compact: "spiderman", Tokens: []string{"spider", "man"}}},
		{"dune 2021", parsedQuery{Folded: "dune 2021", Compact: "dune2021", Tokens: []string{"dune", "2021"}, Year: 2021}},
		{"1917", parsedQuery{Folded: "1917", Compact: "1917", Tokens: []string{"1917"}, Year: 1917}},
		{"Breaking Bad S01E02", parsedQuery{Folded: "breaking bad", Compact: "breakingbad",
			Tokens: []string{"breaking", "bad"}, Season: 1, Episode: 2, HasSxE: true}},
		{"s1 e10", parsedQuery{Season: 1, Episode: 10, HasSxE: true}},
		{`"bat" OR * {title}: NEAR(`, parsedQuery{Folded: "bat or title near", Compact: "batortitlenear",
			Tokens: []string{"bat", "or", "title", "near"}}},
	}
	for _, tc := range tests {
		got := parseQuery(tc.in)
		if len(got.Tokens) == 0 && len(tc.want.Tokens) == 0 {
			got.Tokens, tc.want.Tokens = nil, nil
		}
		if !reflect.DeepEqual(got, tc.want) {
			t.Errorf("parseQuery(%q) = %+v, want %+v", tc.in, got, tc.want)
		}
	}
}

func TestSnippet(t *testing.T) {
	got := snippet("A caped crusader fights crime in Gotham City.", []string{"goth"})
	want := []Segment{{Text: "A caped crusader fights crime in "}, {Text: "Gotham", Match: true}, {Text: " City."}}
	if !reflect.DeepEqual(got, want) {
		t.Errorf("snippet = %+v, want %+v", got, want)
	}

	long := "one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen " +
		"sixteen seventeen eighteen nineteen twenty twentyone twentytwo twentythree twentyfour " +
		"twentyfive twentysix target twentyseven twentyeight twentynine thirty thirtyone thirtytwo " +
		"thirtythree thirtyfour thirtyfive thirtysix thirtyseven thirtyeight thirtynine forty fortyone " +
		"fortytwo fortythree fortyfour fortyfive fortysix fortyseven fortyeight fortynine fifty end"
	segs := snippet(long, []string{"target"})
	if segs[0].Text[:len("…")] != "…" || segs[len(segs)-1].Text[len(segs[len(segs)-1].Text)-len("…"):] != "…" {
		t.Errorf("long snippet is not cut on both sides: %+v", segs)
	}
	found := false
	for _, s := range segs {
		if s.Match && s.Text == "target" {
			found = true
		}
	}
	if !found {
		t.Errorf("long snippet lost the match: %+v", segs)
	}
}
