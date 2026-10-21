package vod_test

import (
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"io"
	"log"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/kownip/vod"
)

// replaceURLs is request set R from the test plan: manifests and one media
// artifact per protocol. All five answer 200 for both fixtures, so a non-2xx
// in the race test is an anomaly rather than an expected shape.
var replaceURLs = []string{
	"/local/hls/content/media.mp4/master.m3u8",
	"/local/hls/content/media.mp4/index.m3u8",
	"/local/hls/content/media.mp4/seg-1-v1-a1.ts",
	"/local/dash/content/media.mp4/manifest.mpd",
	"/local/dash/content/media.mp4/fragment-1-v1-x3.m4s",
}

type replaceReply struct {
	status int
	sha256 string
}

// newTestHandler is the single seam between these tests and the public API:
// every handler in this file is built here, so the planned Source/Engine
// migration is a one-function change.
func newTestHandler(t *testing.T, root string, validate bool) http.Handler {
	t.Helper()
	h, err := vod.New(vod.Options{
		Root:            root,
		CacheValidation: validate,
		Logger:          log.New(io.Discard, "", 0),
	})
	if err != nil {
		t.Fatalf("vod.New(root=%q, CacheValidation=%v): %v", root, validate, err)
	}
	return h
}

// replaceCorpusDir locates the generated corpus. Unlike the older helpers in
// vod_test.go it fails when the corpus is missing: a skipped safety net is
// not a safety net. VOD_CORPUS_DIR points it at another tree;
// VOD_ALLOW_NO_CORPUS=1 restores the skip for environments without ffmpeg.
func replaceCorpusDir(t *testing.T) string {
	t.Helper()
	dir := os.Getenv("VOD_CORPUS_DIR")
	if dir == "" {
		dir = filepath.Join("tests", "corpus", "files")
	}
	st, err := os.Stat(dir)
	if err == nil && !st.IsDir() {
		err = &os.PathError{Op: "stat", Path: dir, Err: os.ErrInvalid}
	}
	if err != nil {
		if os.Getenv("VOD_ALLOW_NO_CORPUS") == "1" {
			t.Skipf("test corpus not built at %s (%v); run: make -C tests corpus", dir, err)
		}
		t.Fatalf("test corpus missing at %s (%v); run: make -C tests corpus, or set VOD_ALLOW_NO_CORPUS=1 to skip", dir, err)
	}
	return dir
}

func replaceFixture(t *testing.T, corpusDir, name string) []byte {
	t.Helper()
	data, err := os.ReadFile(filepath.Join(corpusDir, name))
	if err != nil {
		if os.Getenv("VOD_ALLOW_NO_CORPUS") == "1" {
			t.Skipf("fixture %s unavailable (%v); run: make -C tests corpus", name, err)
		}
		t.Fatalf("fixture %s unavailable (%v); run: make -C tests corpus", name, err)
	}
	return data
}

func replaceDigest(body []byte) string {
	sum := sha256.Sum256(body)
	return hex.EncodeToString(sum[:])
}

func replaceWrite(t *testing.T, path string, data []byte) {
	t.Helper()
	if err := os.WriteFile(path, data, 0o644); err != nil {
		t.Fatalf("write %s: %v", path, err)
	}
}

// replaceSwap publishes data at path the way an operator would: write a
// sibling temp file, rename it into place (atomic on one filesystem), then
// stamp the mtime. Readers therefore see either the old inode or the new one.
func replaceSwap(t *testing.T, path string, data []byte, mtime time.Time) {
	t.Helper()
	tmp := path + ".tmp"
	if err := os.WriteFile(tmp, data, 0o644); err != nil {
		t.Fatalf("write %s: %v", tmp, err)
	}
	if err := os.Rename(tmp, path); err != nil {
		t.Fatalf("rename %s -> %s: %v", tmp, path, err)
	}
	if err := os.Chtimes(path, mtime, mtime); err != nil {
		t.Fatalf("chtimes %s: %v", path, err)
	}
}

// replaceServe records (status, sha256(body)) for every URL on one handler.
// The absolute URL is fixed so manifests that embed absolute URLs are stable
// across handlers built over different roots.
func replaceServe(t *testing.T, h http.Handler, urls []string) map[string]replaceReply {
	t.Helper()
	out := make(map[string]replaceReply, len(urls))
	for _, u := range urls {
		rec := httptest.NewRecorder()
		h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "http://vod.test"+u, nil))
		out[u] = replaceReply{status: rec.Code, sha256: replaceDigest(rec.Body.Bytes())}
	}
	return out
}

// replaceMutateMDAT flips one byte of sample payload inside the first mdat
// box, keeping the file the same length. Box tables live in moov, so the
// parsed metadata is untouched while served sample bytes change.
func replaceMutateMDAT(t *testing.T, data []byte) []byte {
	t.Helper()
	out := append([]byte(nil), data...)
	for off := 0; off+8 <= len(out); {
		size := int(binary.BigEndian.Uint32(out[off:]))
		typ := string(out[off+4 : off+8])
		hdr := 8
		switch size {
		case 0:
			size = len(out) - off
		case 1:
			if off+16 > len(out) {
				t.Fatalf("truncated 64-bit box header at offset %d", off)
			}
			n := binary.BigEndian.Uint64(out[off+8:])
			if n > uint64(len(out)-off) {
				t.Fatalf("box %q at offset %d claims %d bytes, file has %d", typ, off, n, len(out)-off)
			}
			size = int(n)
			hdr = 16
		}
		if size < hdr || off+size > len(out) {
			break
		}
		if typ == "mdat" {
			if payload := size - hdr; payload >= 2 {
				out[off+hdr+payload/2] ^= 0xff
				return out
			}
		}
		off += size
	}
	t.Fatalf("fixture has no usable mdat box to mutate")
	return nil
}

// TestReplace_ValidationOn_ServesFreshBytes is the oracle test: after an
// atomic replacement under a running handler that opted into validation, every
// response must equal what a cold parse of the NEW file produces.
func TestReplace_ValidationOn_ServesFreshBytes(t *testing.T) {
	corpus := replaceCorpusDir(t)
	a := replaceFixture(t, corpus, "tiny_3s.mp4")
	b := replaceFixture(t, corpus, "avc_ac3.mp4")
	if len(a) == len(b) {
		t.Fatalf("fixtures must differ in size for this test to be meaningful (%d bytes each)", len(a))
	}

	dir1 := t.TempDir()
	path1 := filepath.Join(dir1, "media.mp4")
	replaceWrite(t, path1, a)
	h1 := newTestHandler(t, dir1, true)

	old := replaceServe(t, h1, replaceURLs)
	replaceSwap(t, path1, b, time.Now().Add(2*time.Second))
	got := replaceServe(t, h1, replaceURLs)

	dir2 := t.TempDir()
	replaceWrite(t, filepath.Join(dir2, "media.mp4"), b)
	h2 := newTestHandler(t, dir2, true)
	want := replaceServe(t, h2, replaceURLs)

	// If A and B were indistinguishable the equality below would be vacuous.
	observable := false
	for _, u := range replaceURLs {
		if old[u] != want[u] {
			observable = true
			break
		}
	}
	if !observable {
		t.Fatalf("A and B produced identical responses for every URL; the replacement cannot be observed")
	}

	for _, u := range replaceURLs {
		if got[u] != want[u] {
			t.Errorf("%s after replace: got status=%d sha256=%s, want cold-B status=%d sha256=%s",
				u, got[u].status, got[u].sha256, want[u].status, want[u].sha256)
		}
	}
}

// replaceKnownGap skips a test that encodes a KNOWN, measured bug until the fix
// lands, so the default suite stays green as a refactor safety net. Run the
// gated tests with VOD_KNOWN_GAPS=1 to see them fail; the implementation plan
// unskips each one in the stage that fixes it.
func replaceKnownGap(t *testing.T, reason string) {
	t.Helper()
	if os.Getenv("VOD_KNOWN_GAPS") != "1" {
		t.Skipf("known gap (run with VOD_KNOWN_GAPS=1 to see it fail): %s", reason)
	}
}

// TestReplace_ValidationOff_NeverServesAMixture. With validation off, a replaced
// file keeps its OLD parsed metadata (manifests are stale, as in the reference),
// but since C1 stages 1-2 the sample bytes are re-read from the path live, so a
// segment is the old frame table applied to the NEW file: a response that is
// neither A's nor B's. Measured 2026-10-21: seg-1 and fragment-1 differ from
// both. The invariant we want is "each response equals the old OR the cold-new
// bytes, never a hybrid"; the implementation plan fixes it by making the cache
// version-aware and reading through the handle that was validated (stage 3).
func TestReplace_ValidationOff_NeverServesAMixture(t *testing.T) {
	replaceKnownGap(t, "risk #1: stale metadata + live sample reads yield hybrid segments (implementation plan stage 3)")
	corpus := replaceCorpusDir(t)
	a := replaceFixture(t, corpus, "tiny_3s.mp4")
	b := replaceFixture(t, corpus, "avc_ac3.mp4")
	if len(a) == len(b) {
		t.Fatalf("fixtures must differ in size for this test to be meaningful (%d bytes each)", len(a))
	}

	dir := t.TempDir()
	path := filepath.Join(dir, "media.mp4")
	replaceWrite(t, path, a)
	h := newTestHandler(t, dir, false)

	old := replaceServe(t, h, replaceURLs)
	replaceSwap(t, path, b, time.Now().Add(2*time.Second))
	got := replaceServe(t, h, replaceURLs)

	dir2 := t.TempDir()
	replaceWrite(t, filepath.Join(dir2, "media.mp4"), b)
	want := replaceServe(t, newTestHandler(t, dir2, true), replaceURLs)

	for _, u := range replaceURLs {
		if got[u] != old[u] && got[u] != want[u] {
			t.Errorf("%s with validation off after replace: got status=%d sha256=%s, which is neither the old (%s) nor the cold-new (%s) response: a hybrid",
				u, got[u].status, got[u].sha256, old[u].sha256, want[u].sha256)
		}
	}
}

// TestReplace_SameSizeSameMtime_KnownGap documents the one replacement the
// size+mtime validator cannot see. The assertion is written but unreachable
// behind the skip: unskip it when File.Version lands (implementation plan
// stage 2).
func TestReplace_SameSizeSameMtime_KnownGap(t *testing.T) {
	corpus := replaceCorpusDir(t)
	a := replaceFixture(t, corpus, "tiny_3s.mp4")
	bPrime := replaceMutateMDAT(t, a)
	if len(bPrime) != len(a) {
		t.Fatalf("mutated file is %d bytes, want the original %d", len(bPrime), len(a))
	}
	if replaceDigest(bPrime) == replaceDigest(a) {
		t.Fatalf("mutation did not change the file")
	}

	dir1 := t.TempDir()
	path1 := filepath.Join(dir1, "media.mp4")
	replaceWrite(t, path1, a)
	st, err := os.Stat(path1)
	if err != nil {
		t.Fatalf("stat %s: %v", path1, err)
	}
	originalMtime := st.ModTime()
	h1 := newTestHandler(t, dir1, true)
	_ = replaceServe(t, h1, replaceURLs)

	// Same length, same mtime: assetMatchesFile cannot tell these apart.
	replaceSwap(t, path1, bPrime, originalMtime)
	got := replaceServe(t, h1, replaceURLs)

	dir2 := t.TempDir()
	replaceWrite(t, filepath.Join(dir2, "media.mp4"), bPrime)
	h2 := newTestHandler(t, dir2, true)
	want := replaceServe(t, h2, replaceURLs)

	t.Skip("known gap: size+mtime cannot see this; unskip when File.Version lands (implementation plan stage 2)")
	for _, u := range replaceURLs {
		if got[u] != want[u] {
			t.Errorf("%s after same-size same-mtime replace: got status=%d sha256=%s, want fresh status=%d sha256=%s",
				u, got[u].status, got[u].sha256, want[u].status, want[u].sha256)
		}
	}
}

// TestReplace_DuringRequests_Race hammers the handler while the source file
// alternates A/B under it: every 2xx body must be exactly one of the two
// known files, never a mixture of A's metadata with B's sample bytes.
func TestReplace_DuringRequests_Race(t *testing.T) {
	replaceKnownGap(t, "risk #1: validation happens at load, bytes are read later, so a swap in between yields a hybrid body (implementation plan stage 3)")
	corpus := replaceCorpusDir(t)
	a := replaceFixture(t, corpus, "tiny_3s.mp4")
	b := replaceFixture(t, corpus, "avc_ac3.mp4")
	if len(a) == len(b) {
		t.Fatalf("fixtures must differ in size for this test to be meaningful (%d bytes each)", len(a))
	}

	dirA := t.TempDir()
	replaceWrite(t, filepath.Join(dirA, "media.mp4"), a)
	hashA := replaceServe(t, newTestHandler(t, dirA, true), replaceURLs)
	dirB := t.TempDir()
	replaceWrite(t, filepath.Join(dirB, "media.mp4"), b)
	hashB := replaceServe(t, newTestHandler(t, dirB, true), replaceURLs)
	for _, u := range replaceURLs {
		if hashA[u].status != http.StatusOK || hashB[u].status != http.StatusOK {
			t.Fatalf("%s must be 200 under both fixtures (A=%d, B=%d); the race assertions would be vacuous",
				u, hashA[u].status, hashB[u].status)
		}
	}

	dir := t.TempDir()
	path := filepath.Join(dir, "media.mp4")
	replaceWrite(t, path, a)
	h := newTestHandler(t, dir, true)

	const workers = 8
	var (
		total     atomic.Int64
		nonOK     atomic.Int64
		serverErr atomic.Int64
		mixed     atomic.Int64
		stop      atomic.Bool
		wg        sync.WaitGroup
	)
	wg.Add(workers)
	for i := 0; i < workers; i++ {
		go func() {
			defer wg.Done()
			for !stop.Load() {
				for _, u := range replaceURLs {
					rec := httptest.NewRecorder()
					h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "http://vod.test"+u, nil))
					total.Add(1)
					if rec.Code >= 500 {
						serverErr.Add(1)
					}
					if rec.Code < 200 || rec.Code >= 300 {
						nonOK.Add(1)
						continue
					}
					got := replaceDigest(rec.Body.Bytes())
					if got == hashA[u].sha256 || got == hashB[u].sha256 {
						continue
					}
					if n := mixed.Add(1); n <= 5 {
						t.Errorf("%s: body sha256 %s is neither the A (%s) nor the B (%s) body",
							u, got, hashA[u].sha256, hashB[u].sha256)
					}
				}
			}
		}()
	}
	// A t.Fatalf in the switcher below must not leave workers running.
	defer func() {
		stop.Store(true)
		wg.Wait()
	}()

	swaps := 0
	for end := time.Now().Add(1500 * time.Millisecond); time.Now().Before(end); swaps++ {
		data := a
		if swaps%2 == 1 {
			data = b
		}
		replaceSwap(t, path, data, time.Now().Add(2*time.Second))
		time.Sleep(50 * time.Millisecond)
	}
	stop.Store(true)
	wg.Wait()

	requests := total.Load()
	if requests == 0 {
		t.Fatalf("no requests were issued")
	}
	t.Logf("requests=%d 2xx=%d non_2xx=%d 5xx=%d mixed=%d swaps=%d",
		requests, requests-nonOK.Load(), nonOK.Load(), serverErr.Load(), mixed.Load(), swaps)

	if bad := nonOK.Load(); float64(bad) >= 0.05*float64(requests) {
		t.Errorf("non-2xx responses = %d of %d (%.1f%%), want below 5%%", bad, requests, 100*float64(bad)/float64(requests))
	}
	if bad := serverErr.Load(); float64(bad) >= 0.05*float64(requests) {
		t.Errorf("5xx responses = %d of %d (%.1f%%), want below 5%%", bad, requests, 100*float64(bad)/float64(requests))
	}
	if bad := mixed.Load(); bad > 0 {
		t.Errorf("mixed bodies = %d of %d 2xx responses (first samples above)", bad, requests-nonOK.Load())
	}
}
