package vod_test

// Handler snapshot suite (Phase T, work item T1).
//
// It records, for every corpus fixture x protocol x request shape, exactly what
// the current handler answers: status, content type, body length and body
// SHA-256, plus the full body for text artifacts (playlists and subtitles).
// Any later change therefore shows up as a reviewable diff in index.json and
// bodies/ instead of as a silent behaviour change.
//
// The matrix is copied from tests/parity/probe_matrix.py (SHAPES and FIXTURES).
// It is deliberately not imported: the Python harness is being retired, and the
// shape list must stay reviewable in one place.
//
// Unlike the older helpers in vod_test.go, a missing corpus FAILS this suite:
// a skipped safety net is not a safety net. VOD_ALLOW_NO_CORPUS=1 opts out (for
// environments that cannot build the corpus); VOD_CORPUS_DIR points at another
// copy of it.

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"flag"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"testing"

	"github.com/kownip/vod"
)

// The shared golden convention (internal/testutil) registers -update-goldens,
// which is not part of this package's test binary. This suite therefore defines
// its own plain -update flag, as the test plan allows.
var updateSnapshots = flag.Bool("update", false, "rewrite testdata/snapshots from the current handler")

// snapshotProto is one protocol and the artifacts the parity harness probes for
// it. Shapes are copied from tests/parity/probe_matrix.py; keep them in sync by
// copy.
type snapshotProto struct {
	name   string
	shapes []string
}

var snapshotMatrix = []snapshotProto{
	{
		name: "hls",
		shapes: []string{
			"master.m3u8",
			"index.m3u8",
			"index-v1.m3u8",
			"index-a1.m3u8",
			"index-v1-a1.m3u8",
			"iframes.m3u8",
			"iframes-v1-a1.m3u8",
			"seg-1-v1-a1.ts",
			"seg-2-v1-a1.ts",
			"encryption.key",
			"thumb-1.jpg",
			"index-c1.m3u8",
			"seg-0-v1-a1.ts",
			"seg-1-s2-v1-a1.ts",
			"index-s2-v1-a1.m3u8",
			"index-v9.m3u8",
			"unknown.m3u8",
		},
	},
	{
		name: "hlsfmp4",
		shapes: []string{
			"master.m3u8",
			"index.m3u8",
			"init-v1-a1.mp4",
			"init-v1.mp4",
			"seg-1-v1-a1.m4s",
			"iframes.m3u8",
			"seg-1-s2-v1-a1.m4s",
			"init-s2-v1-a1.mp4",
			"encryption.key",
		},
	},
	{
		name: "dash",
		shapes: []string{
			"manifest.mpd",
			"manifest-v1.mpd",
			"manifest-a1.mpd",
			"init-v1.mp4",
			"init-a1.mp4",
			"init-v1-x3.mp4",
			"fragment-1-v1-x3.m4s",
			"fragment-1-a1-x3.m4s",
			"fragment-0-v1-x3.m4s",
			"fragment-1-f2-v1-x3.m4s",
			"fragment-1-s2-v1-x3.m4s",
			"fragment-1-f0-v1-x3.m4s",
			"fragment-1-i1-v1-x3.m4s",
			"fragment-1-i0-v1-x3.m4s",
			"init-s2-v1-x3.mp4",
			"encryption.key",
		},
	},
}

var snapshotFixtures = []string{
	"avc_aac.mp4",
	"avc_aac_2audio.mp4",
	"avc_aac_allkey.mp4",
	"avc_aac_faststart.mp4",
	"avc_aac_movtext.mp4",
	"avc_aac_negcts.mp4",
	"avc_aac_vfr.mp4",
	"avc_ac3.mp4",
	"hevc_aac.mp4",
	"tiny_3s.mp4",
	"vp9_opus.mp4",
	"bunny_qt.mov",
	"avc_aac.mkv",
	"avc_aac_nocues.mkv",
	"avc_aac_subs.mkv",
	"avc_flac.mkv",
	"vp9_opus.mkv",
	"subs_en.vtt",
}

// snapshotExtraShapes adds artifacts that only make sense for one fixture.
// The shared shapes above stay identical for every other fixture; the two
// embedded-subtitle fixtures (Matroska text and MP4 mov_text) are the only
// corpus items with t<N>/dt<N> URL tokens, so their subtitle renditions and
// text sets are recorded here.
var snapshotExtraShapes = map[string][]snapshotProto{
	"avc_aac_subs.mkv": {
		{
			name: "hls",
			shapes: []string{
				"master-t1.m3u8",
				"master-dt2.m3u8",
				"index-t1.m3u8",
				"index-t2.m3u8",
				"seg-1-t1.vtt",
				"seg-2-t2.vtt",
			},
		},
		{
			name: "hlsfmp4",
			shapes: []string{
				"master-t1.m3u8",
				"master-dt2.m3u8",
				"index-t1.m3u8",
				"index-t2.m3u8",
				"seg-1-t1.vtt",
				"seg-2-t2.vtt",
			},
		},
		{
			name: "dash",
			shapes: []string{
				"manifest-t2.mpd",
				"manifest-dt2.mpd",
				"sub-t1.vtt",
				"sub-t2.vtt",
				"sub-t3.vtt",
			},
		},
	},
	// Task B1c: the MP4 mov_text fixture has two subtitle tracks. The shape
	// list mirrors the Matroska fixture (there is no t3, so sub-t3.vtt is the
	// pinned 404), and master-t1.m3u8 is the pinned 400 a subtitle-only
	// master gets for either container.
	"avc_aac_movtext.mp4": {
		{
			name: "hls",
			shapes: []string{
				"master-t1.m3u8",
				"master-dt2.m3u8",
				"index-t1.m3u8",
				"index-t2.m3u8",
				"seg-1-t1.vtt",
				"seg-2-t2.vtt",
			},
		},
		{
			name: "hlsfmp4",
			shapes: []string{
				"master-t1.m3u8",
				"master-dt2.m3u8",
				"index-t1.m3u8",
				"index-t2.m3u8",
				"seg-1-t1.vtt",
				"seg-2-t2.vtt",
			},
		},
		{
			name: "dash",
			shapes: []string{
				"manifest-t2.mpd",
				"manifest-dt2.mpd",
				"sub-t1.vtt",
				"sub-t2.vtt",
				"sub-t3.vtt",
			},
		},
	},
}

// snapshotShapes returns the shared shapes of proto plus the fixture's own.
func snapshotShapes(proto snapshotProto, fixture string) []string {
	for _, extra := range snapshotExtraShapes[fixture] {
		if extra.name == proto.name {
			shapes := make([]string, 0, len(proto.shapes)+len(extra.shapes))
			shapes = append(shapes, proto.shapes...)
			return append(shapes, extra.shapes...)
		}
	}
	return proto.shapes
}

// snapshotCell is one recorded cell: the unit of comparison.
type snapshotCell struct {
	Proto         string `json:"proto"`
	Fixture       string `json:"fixture"`
	Artifact      string `json:"artifact"`
	Status        int    `json:"status"`
	ContentType   string `json:"content_type"`
	ContentLength int64  `json:"content_length"`
	SHA256        string `json:"sha256"`
}

// snapshotResult is a live response: the cell plus the bytes needed to write a
// stored body or to compare cold against warm.
type snapshotResult struct {
	snapshotCell
	body []byte
}

func snapshotIndexPath() string {
	return filepath.Join("..", "..", "testdata", "snapshots", "index.json")
}

func snapshotBodiesDir() string {
	return filepath.Join("..", "..", "testdata", "snapshots", "bodies")
}

func snapshotBodyPath(proto, fixture, artifact string) string {
	return filepath.Join(snapshotBodiesDir(), proto, fixture, artifact)
}

func snapshotKey(proto, fixture, artifact string) string {
	return proto + "/" + fixture + "/" + artifact
}

// snapshotURL is the stage-2b grammar: exactly three path segments.
func snapshotURL(proto, fixture, artifact string) string {
	return "/" + proto + "/" + fixture + "/" + artifact
}

// snapshotStoresBody implements the plan's storage rule: full body only for 2xx
// text artifacts. Segments and init fragments are covered by their hash.
func snapshotStoresBody(c snapshotCell) bool {
	if c.Status < http.StatusOK || c.Status >= http.StatusMultipleChoices {
		return false
	}
	switch strings.ToLower(filepath.Ext(c.Artifact)) {
	case ".m3u8", ".mpd", ".vtt":
		return true
	}
	return false
}

// snapshotCorpusDir resolves the corpus and verifies every fixture exists.
// Missing corpus is a failure, not a skip, unless VOD_ALLOW_NO_CORPUS=1.
func snapshotCorpusDir(t *testing.T) string {
	t.Helper()
	dir := os.Getenv("VOD_CORPUS_DIR")
	if dir == "" {
		dir = filepath.Join("..", "corpus", "files")
	}

	var missing []string
	if _, err := os.Stat(dir); err != nil {
		missing = append(missing, err.Error())
	} else {
		for _, fixture := range snapshotFixtures {
			if _, err := os.Stat(filepath.Join(dir, fixture)); err != nil {
				missing = append(missing, fixture)
			}
		}
	}
	if len(missing) > 0 {
		if os.Getenv("VOD_ALLOW_NO_CORPUS") == "1" {
			t.Skipf("test corpus not built (%s); VOD_ALLOW_NO_CORPUS=1, so skipping; run: make -C tests corpus",
				strings.Join(missing, "; "))
		}
		t.Fatalf("test corpus not built (%s); run: make -C tests corpus (or point VOD_CORPUS_DIR at a complete corpus)",
			strings.Join(missing, "; "))
	}
	return dir
}

func snapshotHandler(t *testing.T, root string) http.Handler {
	t.Helper()
	e, err := vod.New(vod.Options{Root: root})
	if err != nil {
		t.Fatalf("vod.New(%q): %v", root, err)
	}
	return e.Handler()
}

// snapshotFetch performs one request against h. The absolute target is fixed so
// URLs embedded in manifests are stable ("http://vod.test/..."); they are NOT
// normalised, because the relative-URL change must show up as a diff.
func snapshotFetch(t *testing.T, h http.Handler, proto, fixture, artifact string) snapshotResult {
	t.Helper()
	url := "http://vod.test" + snapshotURL(proto, fixture, artifact)
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, url, nil))

	body := rec.Body.Bytes()
	sum := sha256.Sum256(body)
	cell := snapshotCell{
		Proto:         proto,
		Fixture:       fixture,
		Artifact:      artifact,
		Status:        rec.Code,
		ContentType:   rec.Header().Get("Content-Type"),
		ContentLength: int64(len(body)),
		SHA256:        hex.EncodeToString(sum[:]),
	}
	res := snapshotResult{snapshotCell: cell}
	if snapshotStoresBody(cell) {
		res.body = body
	}
	return res
}

// snapshotRunCells issues the whole matrix on one handler, in fixed order, so
// the handler's cache is exercised between cells.
func snapshotRunCells(t *testing.T, h http.Handler) []snapshotResult {
	t.Helper()
	var results []snapshotResult
	for _, proto := range snapshotMatrix {
		for _, fixture := range snapshotFixtures {
			for _, artifact := range snapshotShapes(proto, fixture) {
				results = append(results, snapshotFetch(t, h, proto.name, fixture, artifact))
			}
		}
	}
	t.Logf("snapshot matrix: %d cells over %d fixtures and %d protocols",
		len(results), len(snapshotFixtures), len(snapshotMatrix))
	return results
}

// writeSnapshots replaces testdata/snapshots atomically from the live results.
// Bodies are removed first so a shape that stops producing a text body cannot
// leave a stale file behind.
func writeSnapshots(t *testing.T, results []snapshotResult) {
	t.Helper()
	if err := os.RemoveAll(snapshotBodiesDir()); err != nil {
		t.Fatalf("snapshots: clear %s: %v", snapshotBodiesDir(), err)
	}
	if err := os.MkdirAll(snapshotBodiesDir(), 0o755); err != nil {
		t.Fatalf("snapshots: create %s: %v", snapshotBodiesDir(), err)
	}

	cells := make([]snapshotCell, 0, len(results))
	for _, res := range results {
		cells = append(cells, res.snapshotCell)
		if !snapshotStoresBody(res.snapshotCell) {
			continue
		}
		path := snapshotBodyPath(res.Proto, res.Fixture, res.Artifact)
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			t.Fatalf("snapshots: create %s: %v", filepath.Dir(path), err)
		}
		if err := os.WriteFile(path, res.body, 0o644); err != nil {
			t.Fatalf("snapshots: write %s: %v", path, err)
		}
	}

	sort.SliceStable(cells, func(i, j int) bool {
		if cells[i].Proto != cells[j].Proto {
			return cells[i].Proto < cells[j].Proto
		}
		if cells[i].Fixture != cells[j].Fixture {
			return cells[i].Fixture < cells[j].Fixture
		}
		return cells[i].Artifact < cells[j].Artifact
	})

	raw, err := json.MarshalIndent(cells, "", "  ")
	if err != nil {
		t.Fatalf("snapshots: marshal index: %v", err)
	}
	raw = append(raw, '\n')
	if err := os.WriteFile(snapshotIndexPath(), raw, 0o644); err != nil {
		t.Fatalf("snapshots: write %s: %v", snapshotIndexPath(), err)
	}
	t.Logf("snapshots: recorded %d cells -> %s", len(cells), snapshotIndexPath())
}

func loadSnapshots(t *testing.T) []snapshotCell {
	t.Helper()
	raw, err := os.ReadFile(snapshotIndexPath())
	if err != nil {
		t.Fatalf("snapshots: read %s: %v (record them with: go test ./vod -run TestHandlerSnapshots -update)",
			snapshotIndexPath(), err)
	}
	var cells []snapshotCell
	if err := json.Unmarshal(raw, &cells); err != nil {
		t.Fatalf("snapshots: parse %s: %v", snapshotIndexPath(), err)
	}
	return cells
}

// snapshotDiffs describes every difference between the recording and a live
// response. It also checks the stored body: index.json and bodies/ must agree,
// otherwise a hand-edited playlist could hide behind a matching hash.
func snapshotDiffs(want snapshotCell, got snapshotResult) []string {
	var diffs []string
	if got.Status != want.Status {
		diffs = append(diffs, fmt.Sprintf("status %d -> %d", want.Status, got.Status))
	}
	if got.ContentType != want.ContentType {
		diffs = append(diffs, fmt.Sprintf("content_type %q -> %q", want.ContentType, got.ContentType))
	}
	if got.ContentLength != want.ContentLength {
		diffs = append(diffs, fmt.Sprintf("content_length %d -> %d", want.ContentLength, got.ContentLength))
	}
	if got.SHA256 != want.SHA256 {
		diffs = append(diffs, fmt.Sprintf("sha256 %s -> %s", want.SHA256, got.SHA256))
	}
	if snapshotStoresBody(want) {
		path := snapshotBodyPath(want.Proto, want.Fixture, want.Artifact)
		body, err := os.ReadFile(path)
		if err != nil {
			diffs = append(diffs, fmt.Sprintf("stored body: %v", err))
		} else {
			sum := sha256.Sum256(body)
			if stored := hex.EncodeToString(sum[:]); stored != want.SHA256 {
				diffs = append(diffs, fmt.Sprintf("stored body sha256 %s does not match index %s", stored, want.SHA256))
			}
		}
	}
	return diffs
}

const snapshotDiffBudget = 50

// compareSnapshots reports per-cell differences with one subtest per
// proto/fixture (so failures localise) and a global cap on printed diffs.
func compareSnapshots(t *testing.T, results []snapshotResult) {
	t.Helper()
	recorded := loadSnapshots(t)
	byKey := make(map[string]snapshotCell, len(recorded))
	for _, cell := range recorded {
		byKey[snapshotKey(cell.Proto, cell.Fixture, cell.Artifact)] = cell
	}
	live := make(map[string]snapshotResult, len(results))
	for _, res := range results {
		live[snapshotKey(res.Proto, res.Fixture, res.Artifact)] = res
	}

	budget := snapshotDiffBudget
	var cellDiffs int
	report := func(t *testing.T, key string, diffs []string) {
		cellDiffs++
		if budget > 0 {
			budget--
			t.Errorf("%s: %s", key, strings.Join(diffs, "; "))
			return
		}
		t.Logf("%s: %s (diff not shown: %d-line budget reached)", key, strings.Join(diffs, "; "), snapshotDiffBudget)
	}

	seen := make(map[string]bool, len(results))
	for _, proto := range snapshotMatrix {
		for _, fixture := range snapshotFixtures {
			protoName, fixtureName := proto.name, fixture
			t.Run(protoName+"/"+fixtureName, func(t *testing.T) {
				for _, artifact := range snapshotShapes(proto, fixtureName) {
					key := snapshotKey(protoName, fixtureName, artifact)
					seen[key] = true
					got, ok := live[key]
					if !ok {
						report(t, key, []string{"produced by the matrix but missing from the live run"})
						continue
					}
					want, ok := byKey[key]
					if !ok {
						report(t, key, []string{"missing from index.json (re-record with -update)"})
						continue
					}
					if diffs := snapshotDiffs(want, got); len(diffs) > 0 {
						report(t, key, diffs)
					}
				}
			})
		}
	}

	var extra []string
	for key := range byKey {
		if !seen[key] {
			extra = append(extra, key)
		}
	}
	sort.Strings(extra)
	for _, key := range extra {
		report(t, key, []string{"recorded in index.json but not produced by this matrix (re-record with -update)"})
	}

	if cellDiffs > 0 {
		t.Errorf("%d of %d cells differ from %s (at most %d diffs shown)",
			cellDiffs, len(results), snapshotIndexPath(), snapshotDiffBudget)
	}
}

// snapshotSample picks up to n stored-body cells evenly across the matrix.
// These are the artifacts whose bytes embed the request origin, so cold == warm
// here is the determinism property that matters most.
func snapshotSample(results []snapshotResult, n int) []snapshotResult {
	var stored []snapshotResult
	for _, res := range results {
		if res.body != nil {
			stored = append(stored, res)
		}
	}
	if len(stored) <= n {
		return stored
	}
	out := make([]snapshotResult, 0, n)
	for i := 0; i < n; i++ {
		out = append(out, stored[i*len(stored)/n])
	}
	return out
}

// checkColdEqualsWarm proves a freshly built handler returns the same bytes as
// the one that has been serving the whole matrix (i.e. nothing depends on the
// cache's history).
func checkColdEqualsWarm(t *testing.T, root string, warm []snapshotResult) {
	t.Helper()
	sample := snapshotSample(warm, 10)
	if len(sample) < 10 {
		t.Fatalf("cold/warm sample: only %d text cells available, need 10", len(sample))
	}
	cold := snapshotHandler(t, root)
	for _, want := range sample {
		key := snapshotKey(want.Proto, want.Fixture, want.Artifact)
		got := snapshotFetch(t, cold, want.Proto, want.Fixture, want.Artifact)
		if got.Status != want.Status {
			t.Errorf("%s: cold status %d, warm %d", key, got.Status, want.Status)
			continue
		}
		if got.ContentType != want.ContentType {
			t.Errorf("%s: cold content_type %q, warm %q", key, got.ContentType, want.ContentType)
			continue
		}
		if !bytes.Equal(got.body, want.body) {
			t.Errorf("%s: cold and warm bodies differ (cold sha256 %s, warm %s)", key, got.SHA256, want.SHA256)
		}
	}
}

// TestHandlerSnapshots is the Phase T safety net for the request grammar,
// manifest bytes, capability statuses, selector routing and duration rules.
func TestHandlerSnapshots(t *testing.T) {
	root := snapshotCorpusDir(t)
	h := snapshotHandler(t, root)
	results := snapshotRunCells(t, h)

	if *updateSnapshots {
		writeSnapshots(t, results)
	} else {
		compareSnapshots(t, results)
	}

	t.Run("cold equals warm", func(t *testing.T) {
		checkColdEqualsWarm(t, root, results)
	})
}
