package vod_test

import (
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"io"
	"log/slog"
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
	"/hls/media.mp4/master.m3u8",
	"/hls/media.mp4/index.m3u8",
	"/hls/media.mp4/seg-1-v1-a1.ts",
	"/dash/media.mp4/manifest.mpd",
	"/dash/media.mp4/fragment-1-v1-x3.m4s",
}

type replaceReply struct {
	status int
	sha256 string
}

// newTestHandler is the single seam between these tests and the public API:
// every handler in this file is built here, so the Source/Engine migration is
// a one-function change. These tests revalidate on every request so a swap is
// observed immediately rather than after the production window.
func newTestHandler(t *testing.T, root string, revalidate time.Duration) http.Handler {
	t.Helper()
	e, err := vod.New(vod.Options{
		Root:            root,
		RevalidateAfter: revalidate,
		Logger:          slog.New(slog.NewTextHandler(io.Discard, nil)),
	})
	if err != nil {
		t.Fatalf("vod.New(root=%q, RevalidateAfter=%v): %v", root, revalidate, err)
	}
	return e.Handler()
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

// TestReplace_ValidationOn_ServesFreshBytes is the oracle test: after an
// atomic replacement under a running handler, every response must equal what a
// cold parse of the NEW file produces.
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
	h1 := newTestHandler(t, dir1, -1)

	old := replaceServe(t, h1, replaceURLs)
	replaceSwap(t, path1, b, time.Now().Add(2*time.Second))
	got := replaceServe(t, h1, replaceURLs)

	dir2 := t.TempDir()
	replaceWrite(t, filepath.Join(dir2, "media.mp4"), b)
	h2 := newTestHandler(t, dir2, -1)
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

// TestReplace_ValidationOff_NeverServesAMixture is the stage-3 invariant on
// the replacement path that used to be the documented gap: cache validation by
// version is always on, and sample bytes are served through the SAME File the
// metadata was parsed from, so after an atomic replacement every response is
// either the old body or a cold parse of the new file, never the old frame
// table applied to the new bytes. (Historically this test ran with validation
// off, C1 stage 1-2; D5 is retired and the opt-in no longer exists.)
func TestReplace_ValidationOff_NeverServesAMixture(t *testing.T) {
	corpus := replaceCorpusDir(t)
	a := replaceFixture(t, corpus, "tiny_3s.mp4")
	b := replaceFixture(t, corpus, "avc_ac3.mp4")
	if len(a) == len(b) {
		t.Fatalf("fixtures must differ in size for this test to be meaningful (%d bytes each)", len(a))
	}

	dir := t.TempDir()
	path := filepath.Join(dir, "media.mp4")
	replaceWrite(t, path, a)
	h := newTestHandler(t, dir, -1)

	old := replaceServe(t, h, replaceURLs)
	replaceSwap(t, path, b, time.Now().Add(2*time.Second))
	got := replaceServe(t, h, replaceURLs)

	dir2 := t.TempDir()
	replaceWrite(t, filepath.Join(dir2, "media.mp4"), b)
	want := replaceServe(t, newTestHandler(t, dir2, -1), replaceURLs)

	for _, u := range replaceURLs {
		if got[u] != old[u] && got[u] != want[u] {
			t.Errorf("%s with validation off after replace: got status=%d sha256=%s, which is neither the old (%s) nor the cold-new (%s) response: a hybrid",
				u, got[u].status, got[u].sha256, old[u].sha256, want[u].sha256)
		}
	}
}

// replaceMutateMOOV changes the moov payload without changing the file length:
// it halves the first trak's mdhd timescale, so the parsed track tables (and
// therefore the manifests and segment windows) differ from the original while
// the byte count stays identical. Flipping an mdat byte would leave every table
// untouched and demonstrate nothing.
func replaceMutateMOOV(t *testing.T, data []byte) []byte {
	t.Helper()
	out := append([]byte(nil), data...)
	moovOff, moovSize, ok := replaceChildBox(out, 0, len(out), "moov")
	if !ok {
		t.Fatalf("fixture has no moov box")
	}
	trakOff, trakSize, ok := replaceChildBox(out, moovOff, moovOff+moovSize, "trak")
	if !ok {
		t.Fatalf("fixture's moov has no trak box")
	}
	mdiaOff, mdiaSize, ok := replaceChildBox(out, trakOff, trakOff+trakSize, "mdia")
	if !ok {
		t.Fatalf("fixture's first trak has no mdia box")
	}
	mdhdOff, mdhdSize, ok := replaceChildBox(out, mdiaOff, mdiaOff+mdiaSize, "mdhd")
	if !ok || mdhdSize < 20 {
		t.Fatalf("fixture's first mdia has no usable mdhd box")
	}
	if out[mdhdOff] != 0 {
		t.Fatalf("mdhd version %d is not the version-0 layout this helper understands", out[mdhdOff])
	}
	timescale := binary.BigEndian.Uint32(out[mdhdOff+12 : mdhdOff+16])
	if timescale < 2 {
		t.Fatalf("mdhd timescale %d cannot be halved", timescale)
	}
	binary.BigEndian.PutUint32(out[mdhdOff+12:mdhdOff+16], timescale/2)
	return out
}

// replaceChildBox returns the payload offset and size of the first child box of
// type typ inside buf[start:end].
func replaceChildBox(buf []byte, start, end int, typ string) (int, int, bool) {
	for pos := start; pos+8 <= end; {
		size := int(binary.BigEndian.Uint32(buf[pos:]))
		kind := string(buf[pos+4 : pos+8])
		hdr := 8
		switch size {
		case 0:
			size = end - pos
		case 1:
			if pos+16 > end {
				return 0, 0, false
			}
			size = int(binary.BigEndian.Uint64(buf[pos+8:]))
			hdr = 16
		}
		if size < hdr || pos+size > end {
			return 0, 0, false
		}
		if kind == typ {
			return pos + hdr, size - hdr, true
		}
		pos += size
	}
	return 0, 0, false
}

// TestReplace_SameSizeSameMtime proves the version key catches what the retired
// size+mtime validator could not: the replacement has the SAME length and the
// SAME mtime as the original but a different inode and a different moov. The
// old frame table must never be applied to the new bytes. It used to be a known
// gap; it is now an assertion.
func TestReplace_SameSizeSameMtime(t *testing.T) {
	corpus := replaceCorpusDir(t)
	a := replaceFixture(t, corpus, "tiny_3s.mp4")
	bPrime := replaceMutateMOOV(t, a)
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
	h1 := newTestHandler(t, dir1, -1)
	old := replaceServe(t, h1, replaceURLs)

	// Same length, same mtime, different inode (atomic rename).
	replaceSwap(t, path1, bPrime, originalMtime)
	got := replaceServe(t, h1, replaceURLs)

	dir2 := t.TempDir()
	replaceWrite(t, filepath.Join(dir2, "media.mp4"), bPrime)
	h2 := newTestHandler(t, dir2, -1)
	want := replaceServe(t, h2, replaceURLs)

	observable := false
	for _, u := range replaceURLs {
		if old[u] != want[u] {
			observable = true
			break
		}
	}
	if !observable {
		t.Fatalf("the moov mutation produced identical responses for every URL; the replacement cannot be observed")
	}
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
	corpus := replaceCorpusDir(t)
	a := replaceFixture(t, corpus, "tiny_3s.mp4")
	b := replaceFixture(t, corpus, "avc_ac3.mp4")
	if len(a) == len(b) {
		t.Fatalf("fixtures must differ in size for this test to be meaningful (%d bytes each)", len(a))
	}

	dirA := t.TempDir()
	replaceWrite(t, filepath.Join(dirA, "media.mp4"), a)
	hashA := replaceServe(t, newTestHandler(t, dirA, -1), replaceURLs)
	dirB := t.TempDir()
	replaceWrite(t, filepath.Join(dirB, "media.mp4"), b)
	hashB := replaceServe(t, newTestHandler(t, dirB, -1), replaceURLs)
	for _, u := range replaceURLs {
		if hashA[u].status != http.StatusOK || hashB[u].status != http.StatusOK {
			t.Fatalf("%s must be 200 under both fixtures (A=%d, B=%d); the race assertions would be vacuous",
				u, hashA[u].status, hashB[u].status)
		}
	}

	dir := t.TempDir()
	path := filepath.Join(dir, "media.mp4")
	replaceWrite(t, path, a)
	h := newTestHandler(t, dir, -1)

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

// replaceSegmentURLs is the segment-only request set for the swap-under-load
// stress: one media artifact per protocol, all 200 for both fixtures.
var replaceSegmentURLs = []string{
	"/hls/media.mp4/seg-1-v1-a1.ts",
	"/hlsfmp4/media.mp4/seg-1-v1-a1.m4s",
	"/dash/media.mp4/fragment-1-v1-x3.m4s",
}

// TestReplace_SwapUnderLoad_NoHybrids is the stage-3 stress gate: eight
// workers fetch segments of one file while another loop atomically swaps two
// different files (same name) under it for ~2 s, with revalidation on every
// request (RevalidateAfter < 0). Every 200 body must hash exactly like the
// same segment served from a cold A directory or a cold B directory. A hybrid
// (A's frame table over B's bytes) matches neither and fails the test.
func TestReplace_SwapUnderLoad_NoHybrids(t *testing.T) {
	corpus := replaceCorpusDir(t)
	a := replaceFixture(t, corpus, "tiny_3s.mp4")
	b := replaceFixture(t, corpus, "avc_ac3.mp4")
	if len(a) == len(b) {
		t.Fatalf("fixtures must differ in size for this test to be meaningful (%d bytes each)", len(a))
	}

	dirA := t.TempDir()
	replaceWrite(t, filepath.Join(dirA, "media.mp4"), a)
	coldA := replaceServe(t, newTestHandler(t, dirA, -1), replaceSegmentURLs)
	dirB := t.TempDir()
	replaceWrite(t, filepath.Join(dirB, "media.mp4"), b)
	coldB := replaceServe(t, newTestHandler(t, dirB, -1), replaceSegmentURLs)
	for _, u := range replaceSegmentURLs {
		if coldA[u].status != http.StatusOK || coldB[u].status != http.StatusOK {
			t.Fatalf("%s must be 200 under both fixtures (A=%d, B=%d)", u, coldA[u].status, coldB[u].status)
		}
		if coldA[u].sha256 == coldB[u].sha256 {
			t.Fatalf("%s served identical bytes for A and B; the classification would be vacuous", u)
		}
	}

	dir := t.TempDir()
	path := filepath.Join(dir, "media.mp4")
	replaceWrite(t, path, a)
	h := newTestHandler(t, dir, -1)

	const workers = 8
	var (
		ok     atomic.Int64
		nonOK  atomic.Int64
		hybrid atomic.Int64
		stop   atomic.Bool
		wg     sync.WaitGroup
	)
	wg.Add(workers)
	for i := 0; i < workers; i++ {
		go func() {
			defer wg.Done()
			for !stop.Load() {
				for _, u := range replaceSegmentURLs {
					rec := httptest.NewRecorder()
					h.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "http://vod.test"+u, nil))
					if rec.Code < 200 || rec.Code >= 300 {
						nonOK.Add(1)
						continue
					}
					ok.Add(1)
					got := replaceDigest(rec.Body.Bytes())
					if got == coldA[u].sha256 || got == coldB[u].sha256 {
						continue
					}
					if n := hybrid.Add(1); n <= 5 {
						t.Errorf("%s: body sha256 %s is neither the cold-A (%s) nor the cold-B (%s) segment: a hybrid",
							u, got, coldA[u].sha256, coldB[u].sha256)
					}
				}
			}
		}()
	}
	defer func() {
		stop.Store(true)
		wg.Wait()
	}()

	swaps := 0
	for end := time.Now().Add(2 * time.Second); time.Now().Before(end); swaps++ {
		data := a
		if swaps%2 == 1 {
			data = b
		}
		replaceSwap(t, path, data, time.Now().Add(2*time.Second))
		time.Sleep(50 * time.Millisecond)
	}
	stop.Store(true)
	wg.Wait()

	t.Logf("2xx=%d non_2xx=%d hybrids=%d swaps=%d", ok.Load(), nonOK.Load(), hybrid.Load(), swaps)
	if ok.Load() == 0 {
		t.Fatalf("no 2xx segment responses were served")
	}
	if hybrid.Load() > 0 {
		t.Errorf("hybrid segment bodies = %d of %d (first samples above)", hybrid.Load(), ok.Load())
	}
}
