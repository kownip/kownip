package libraries

import (
	"os"
	"path/filepath"
	"testing"

	"github.com/kownip/moss/internal/catalog"
)

// tree makes files under root; a path ending in "/" is an empty folder. size
// is the length of every file.
func tree(t *testing.T, root string, size int64, paths ...string) {
	t.Helper()
	for _, p := range paths {
		full := filepath.Join(root, p)
		if p[len(p)-1] == '/' {
			if err := os.MkdirAll(full, 0o755); err != nil {
				t.Fatal(err)
			}
			continue
		}
		if err := os.MkdirAll(filepath.Dir(full), 0o755); err != nil {
			t.Fatal(err)
		}
		f, err := os.Create(full)
		if err != nil {
			t.Fatal(err)
		}
		if err := f.Truncate(size); err != nil {
			t.Fatal(err)
		}
		f.Close()
	}
}

func TestGuessKind(t *testing.T) {
	cases := []struct {
		name  string
		size  int64
		paths []string
		kind  string
		conf  string
	}{
		{"radarr layout", 1, []string{
			"12 Angry Men (1957)/12 Angry Men (1957).mkv",
			"2012 (2009)/2012 (2009).mkv",
			"Heat (1995)/Heat (1995).mkv",
		}, catalog.KindMovies, ConfidenceHigh},
		{"movie folder with extras", 1, []string{
			"Alien (1979)/Alien (1979).mkv", "Alien (1979)/Extras/making-of.mkv",
			"Heat (1995)/Heat (1995).mkv", "Se7en (1995)/Se7en (1995).mkv",
		}, catalog.KindMovies, ConfidenceHigh},
		{"sonarr layout", 1, []string{
			"Lupin/Season 1/Lupin - S01E01.mkv", "Lupin/Season 2/Lupin - S02E01.mkv",
			"30 Rock/Season 1/30 Rock - S01E01.mkv", "Dandivine/Season 1/Dandivine - 01.mkv",
		}, catalog.KindShows, ConfidenceHigh},
		{"shows without season folders", 1, []string{
			"Show A/Arc One/a.mkv", "Show B/Arc One/b.mkv", "Show C/Arc One/c.mkv",
		}, catalog.KindShows, ConfidenceHigh},
		{"flat anime episodes", 1, []string{
			"Show A/a1.mkv", "Show A/a2.mkv", "Show A/a3.mkv", "Show A/a4.mkv",
			"Show B/b1.mkv", "Show B/b2.mkv", "Show B/b3.mkv", "Show B/b4.mkv",
			"Show C/c1.mkv", "Show C/c2.mkv", "Show C/c3.mkv", "Show C/c4.mkv",
		}, catalog.KindShows, ConfidenceHigh},
		{"a single show folder", 1, []string{"Season 1/e.mkv", "Season 2/e.mkv"}, catalog.KindShows, ConfidenceHigh},
		{"loose large files", largeFile, []string{"a.mkv", "b.mkv", "c.mp4"}, catalog.KindMovies, ConfidenceHigh},
		{"loose episodes", 1, []string{"x.S01E01.mkv", "x.S01E02.mkv", "x.S01E03.mkv"}, catalog.KindShows, ConfidenceHigh},
		{"mixed", 1, []string{
			"Alien (1979)/a.mkv", "Heat (1995)/h.mkv", "Lupin/Season 1/l.mkv", "Rome/Season 1/r.mkv",
		}, catalog.KindMovies, ConfidenceLow}, // a tie leans to movies, and says so
		{"hidden and non-video ignored", 1, []string{".trash/x.mkv", "notes.txt", "docs/readme.md"}, "", ""},
		{"empty", 1, []string{"empty/"}, "", ""},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			root := t.TempDir()
			tree(t, root, tc.size, tc.paths...)
			g := GuessKind(root)
			if g.Kind != tc.kind {
				t.Fatalf("kind = %q (%s), want %q", g.Kind, g.Reason, tc.kind)
			}
			if tc.conf != "" && g.Confidence != tc.conf {
				t.Errorf("confidence = %q (%s), want %q", g.Confidence, g.Reason, tc.conf)
			}
			if g.Reason == "" {
				t.Error("reason is empty")
			}
		})
	}
}

func TestGuessKindUnreadable(t *testing.T) {
	if g := GuessKind(filepath.Join(t.TempDir(), "missing")); g.Kind != "" {
		t.Errorf("kind = %q, want none", g.Kind)
	}
}
