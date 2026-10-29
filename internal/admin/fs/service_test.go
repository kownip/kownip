package fs

import (
	"errors"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/kownip/moss/internal/platform/api"
)

// tree builds a fixture directory and returns its symlink-resolved path, so
// expectations hold on platforms whose temp dir is itself a symlink (macOS).
//
//	root/a/nested/       directory
//	root/b/              directory
//	root/file.txt        regular file
//	root/link-dir -> a   symlink to a directory
//	root/link-file -> file.txt
//	root/broken -> gone  dangling symlink
func tree(t *testing.T) string {
	t.Helper()
	root, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	mustMkdir(t, filepath.Join(root, "a", "nested"))
	mustMkdir(t, filepath.Join(root, "b"))
	mustWrite(t, filepath.Join(root, "file.txt"))
	mustSymlink(t, filepath.Join(root, "a"), filepath.Join(root, "link-dir"))
	mustSymlink(t, filepath.Join(root, "file.txt"), filepath.Join(root, "link-file"))
	mustSymlink(t, filepath.Join(root, "gone"), filepath.Join(root, "broken"))
	return root
}

func mustMkdir(t *testing.T, p string) {
	t.Helper()
	if err := os.MkdirAll(p, 0o755); err != nil {
		t.Fatal(err)
	}
}

func mustWrite(t *testing.T, p string) {
	t.Helper()
	if err := os.WriteFile(p, []byte("x"), 0o644); err != nil {
		t.Fatal(err)
	}
}

func mustSymlink(t *testing.T, target, link string) {
	t.Helper()
	if err := os.Symlink(target, link); err != nil {
		t.Fatal(err)
	}
}

// apiCode returns the error code of err, or "" for nil or a non-API error.
func apiCode(err error) string {
	var apiErr *api.Error
	if errors.As(err, &apiErr) {
		return apiErr.Code
	}
	return ""
}

func names(entries []Entry) []string {
	out := make([]string, 0, len(entries))
	for _, e := range entries {
		out = append(out, e.Name)
	}
	return out
}

func TestListRoot(t *testing.T) {
	t.Parallel()
	listing, err := NewService(MaxEntries).List("/")
	if err != nil {
		t.Fatalf("List(/): %v", err)
	}
	if listing.Path != "/" || listing.Parent != nil {
		t.Errorf("path %q parent %v, want / and nil", listing.Path, listing.Parent)
	}
	if listing.Entries == nil {
		t.Error("entries is nil, want a non-nil slice")
	}
	for _, e := range listing.Entries {
		// Some top-level names are symlinks (/tmp on macOS), so compare with
		// the resolved form.
		want, err := filepath.EvalSymlinks("/" + e.Name)
		if err != nil {
			t.Errorf("entry %q: %v", e.Name, err)
			continue
		}
		if e.Path != want {
			t.Errorf("entry %q path %q, want %q", e.Name, e.Path, want)
		}
	}
}

func TestListNestedDirectoriesOnly(t *testing.T) {
	t.Parallel()
	root := tree(t)
	listing, err := NewService(MaxEntries).List(root)
	if err != nil {
		t.Fatal(err)
	}
	// file.txt and broken are skipped; link-file points at a file.
	want := []string{"a", "b", "link-dir"}
	if got := names(listing.Entries); !reflect.DeepEqual(got, want) {
		t.Errorf("entries = %v, want %v", got, want)
	}
	if listing.Path != root {
		t.Errorf("path = %q, want %q", listing.Path, root)
	}
	if listing.Parent == nil || *listing.Parent != filepath.Dir(root) {
		t.Errorf("parent = %v, want %q", listing.Parent, filepath.Dir(root))
	}
	if listing.Truncated {
		t.Error("truncated = true, want false")
	}

	child, err := NewService(MaxEntries).List(filepath.Join(root, "a"))
	if err != nil {
		t.Fatal(err)
	}
	if got := names(child.Entries); !reflect.DeepEqual(got, []string{"nested"}) {
		t.Errorf("a entries = %v, want [nested]", got)
	}
	if child.Entries[0].Path != filepath.Join(root, "a", "nested") {
		t.Errorf("nested path = %q", child.Entries[0].Path)
	}
}

func TestListEmptyDirectoryHasEmptySlice(t *testing.T) {
	t.Parallel()
	root := tree(t)
	listing, err := NewService(MaxEntries).List(filepath.Join(root, "b"))
	if err != nil {
		t.Fatal(err)
	}
	if listing.Entries == nil || len(listing.Entries) != 0 {
		t.Errorf("entries = %#v, want an empty non-nil slice", listing.Entries)
	}
}

func TestListRegularFile(t *testing.T) {
	t.Parallel()
	root := tree(t)
	_, err := NewService(MaxEntries).List(filepath.Join(root, "file.txt"))
	if got := apiCode(err); got != "not_a_directory" {
		t.Errorf("code = %q (%v), want not_a_directory", got, err)
	}
	// A path that runs through a file also fails with ENOTDIR.
	_, err = NewService(MaxEntries).List(filepath.Join(root, "file.txt", "x"))
	if got := apiCode(err); got != "not_a_directory" {
		t.Errorf("through a file: code = %q (%v), want not_a_directory", got, err)
	}
}

func TestListMissing(t *testing.T) {
	t.Parallel()
	root := tree(t)
	_, err := NewService(MaxEntries).List(filepath.Join(root, "nope"))
	if got := apiCode(err); got != "path_not_found" {
		t.Errorf("code = %q (%v), want path_not_found", got, err)
	}
}

func TestListInvalidPath(t *testing.T) {
	t.Parallel()
	cases := map[string]string{
		"relative":    "srv/media",
		"dot":         ".",
		"empty":       "",
		"NUL":         "/tmp\x00/x",
		"NUL at root": "\x00",
	}
	for name, p := range cases {
		_, err := NewService(MaxEntries).List(p)
		if got := apiCode(err); got != "invalid_path" {
			t.Errorf("%s (%q): code = %q (%v), want invalid_path", name, p, got, err)
		}
	}
}

func TestListPermissionDenied(t *testing.T) {
	t.Parallel()
	if os.Geteuid() == 0 {
		t.Skip("root reads any directory")
	}
	root := tree(t)
	locked := filepath.Join(root, "locked")
	mustMkdir(t, locked)
	if err := os.Chmod(locked, 0o000); err != nil {
		t.Fatal(err)
	}
	// Restore before TempDir cleanup, which cannot remove an unreadable dir.
	t.Cleanup(func() { _ = os.Chmod(locked, 0o755) })

	_, err := NewService(MaxEntries).List(locked)
	if got := apiCode(err); got != "permission_denied" {
		t.Errorf("code = %q (%v), want permission_denied", got, err)
	}
}

func TestListResolvesSymlinkAndDotDot(t *testing.T) {
	t.Parallel()
	root := tree(t)
	svc := NewService(MaxEntries)

	// The link is followed to its target.
	viaLink, err := svc.List(filepath.Join(root, "link-dir"))
	if err != nil {
		t.Fatal(err)
	}
	if viaLink.Path != filepath.Join(root, "a") {
		t.Errorf("link-dir resolved to %q, want %q", viaLink.Path, filepath.Join(root, "a"))
	}

	// .. after a symlink goes to the real parent (root), not the lexical one.
	up, err := svc.List(filepath.Join(root, "link-dir", ".."))
	if err != nil {
		t.Fatal(err)
	}
	if up.Path != root {
		t.Errorf("link-dir/.. resolved to %q, want %q", up.Path, root)
	}

	// Plain .. resolves too.
	plain, err := svc.List(filepath.Join(root, "a", "nested", ".."))
	if err != nil {
		t.Fatal(err)
	}
	if plain.Path != filepath.Join(root, "a") {
		t.Errorf("a/nested/.. resolved to %q", plain.Path)
	}
}

func TestListSymlinkEntryCarriesResolvedPath(t *testing.T) {
	t.Parallel()
	root := tree(t)
	listing, err := NewService(MaxEntries).List(root)
	if err != nil {
		t.Fatal(err)
	}
	for _, e := range listing.Entries {
		if e.Name == "link-dir" && e.Path != filepath.Join(root, "a") {
			t.Errorf("link-dir path = %q, want the resolved %q", e.Path, filepath.Join(root, "a"))
		}
	}
}

func TestListSortedByName(t *testing.T) {
	t.Parallel()
	root, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{"charlie", "alpha", "bravo"} {
		mustMkdir(t, filepath.Join(root, name))
	}
	listing, err := NewService(MaxEntries).List(root)
	if err != nil {
		t.Fatal(err)
	}
	want := []string{"alpha", "bravo", "charlie"}
	if got := names(listing.Entries); !reflect.DeepEqual(got, want) {
		t.Errorf("entries = %v, want %v", got, want)
	}
}

func TestListEntryCap(t *testing.T) {
	t.Parallel()
	root, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{"a", "b", "c", "d"} {
		mustMkdir(t, filepath.Join(root, name))
	}
	// Files and broken links do not count toward the cap.
	mustWrite(t, filepath.Join(root, "0-file"))
	mustSymlink(t, filepath.Join(root, "gone"), filepath.Join(root, "0-broken"))

	cases := []struct {
		limit     int
		want      []string
		truncated bool
	}{
		{limit: 2, want: []string{"a", "b"}, truncated: true},
		{limit: 3, want: []string{"a", "b", "c"}, truncated: true},
		{limit: 4, want: []string{"a", "b", "c", "d"}, truncated: false},
		{limit: 10, want: []string{"a", "b", "c", "d"}, truncated: false},
	}
	for _, tc := range cases {
		listing, err := NewService(tc.limit).List(root)
		if err != nil {
			t.Fatalf("limit %d: %v", tc.limit, err)
		}
		if got := names(listing.Entries); !reflect.DeepEqual(got, tc.want) {
			t.Errorf("limit %d: entries = %v, want %v", tc.limit, got, tc.want)
		}
		if listing.Truncated != tc.truncated {
			t.Errorf("limit %d: truncated = %v, want %v", tc.limit, listing.Truncated, tc.truncated)
		}
	}
}

func TestParentOf(t *testing.T) {
	t.Parallel()
	if parentOf("/") != nil {
		t.Error("parent of / is not nil")
	}
	if got := parentOf("/srv/media"); got == nil || *got != "/srv" {
		t.Errorf("parent of /srv/media = %v, want /srv", got)
	}
	if got := parentOf("/srv"); got == nil || *got != "/" {
		t.Errorf("parent of /srv = %v, want /", got)
	}
}

func TestPathErrorInternal(t *testing.T) {
	t.Parallel()
	err := pathError("/x", errors.New("disk on fire"))
	if got := apiCode(err); got != "" {
		t.Errorf("unknown error became API code %q, want internal", got)
	}
	if !strings.Contains(err.Error(), "disk on fire") {
		t.Errorf("internal error lost its cause: %v", err)
	}
}
