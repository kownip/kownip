package hardening

import (
	"crypto/sha256"
	"fmt"
	"os"
	"path/filepath"
	"sync"
	"testing"

	"github.com/kownip/vod/internal/httpx"
	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/mkv"
	"github.com/kownip/vod/internal/mp4"
)

// TestConcurrentRangedRequests serves overlapping and duplicate ranged
// requests concurrently through the real engine path: one LoadAsset per file
// (the metadata cache holds a single parsed asset, keyed md5(host+path)),
// then concurrent ServeTracks + fragment/init bodies for several segment
// indexes of both an MP4 and an MKV asset.
//
// What it proves:
//   - the DEMUXER contracts are safe for the engine's usage: the engine
//     parses once and slices immutable frame tables (ServeTracks copies the
//     frame slice before rescaling), and MKV frame offsets index a shared
//     read-only window served through per-request MemoryReaders;
//   - concurrent full re-parses of the same shared input bytes are safe;
//   - every concurrent response is byte-identical to its single-threaded
//     baseline (determinism, not just race-freedom).
//
// Run with: go test -race -count=5 ./internal/hardening/
func TestConcurrentRangedRequests(t *testing.T) {
	root := t.TempDir()
	for _, f := range []string{"avc_aac.mp4", "avc_aac.mkv"} {
		data, err := os.ReadFile(filepath.Join("..", "..", "tests", "corpus", "files", f))
		if err != nil {
			t.Fatalf("corpus: %v", err)
		}
		if err := os.WriteFile(filepath.Join(root, f), data, 0o644); err != nil {
			t.Fatalf("stage %s: %v", f, err)
		}
	}
	engine, err := httpx.NewEngine(root, 4000)
	if err != nil {
		t.Fatalf("NewEngine: %v", err)
	}

	type job struct {
		uri     string
		isInit  bool
		asset   *httpx.Asset
		route   *httpx.Route
		baseSum [32]byte
	}
	var jobs []job
	segURIs := []string{
		"/local/hlsfmp4/content/avc_aac.mp4/seg-1-v1-a1.m4s",
		"/local/hlsfmp4/content/avc_aac.mp4/seg-2-v1-a1.m4s",
		"/local/hlsfmp4/content/avc_aac.mp4/seg-1-v1-a1.m4s", // duplicate
		"/local/hlsfmp4/content/avc_aac.mkv/seg-1-v1-a1.m4s",
		"/local/hlsfmp4/content/avc_aac.mkv/seg-2-v1-a1.m4s",
		"/local/hlsfmp4/content/avc_aac.mkv/seg-1-v1-a1.m4s", // duplicate
		"/local/dash/content/avc_aac.mp4/fragment-1-v1.m4s",
		"/local/dash/content/avc_aac.mkv/fragment-1-v1.m4s",
	}
	initURIs := []string{
		"/local/hlsfmp4/content/avc_aac.mp4/init-v1-a1.mp4",
		"/local/hlsfmp4/content/avc_aac.mkv/init-v1-a1.mp4",
	}
	serve := func(uri string, isInit bool) job {
		route, err := httpx.ParseRoute(uri)
		if err != nil {
			t.Fatalf("ParseRoute(%q): %v", uri, err)
		}
		mapped, err := engine.MappedPath(route.File)
		if err != nil {
			t.Fatalf("MappedPath(%q): %v", route.File, err)
		}
		asset, err := engine.LoadAsset("localhost", mapped)
		if err != nil {
			t.Fatalf("LoadAsset(%q): %v", uri, err)
		}
		var body []byte
		if isInit {
			body, _, err = engine.InitBody(httpx.InitModeHLS, route, asset)
		} else {
			body, _, err = engine.FragmentBody(route, asset)
		}
		if err != nil {
			t.Fatalf("baseline %q: %v", uri, err)
		}
		return job{uri: uri, isInit: isInit, asset: asset, route: route, baseSum: sha256.Sum256(body)}
	}
	for _, u := range segURIs {
		jobs = append(jobs, serve(u, false))
	}
	for _, u := range initURIs {
		jobs = append(jobs, serve(u, true))
	}

	// The cache must hold exactly one asset per file after the warm-up:
	// every job for the same file shares the pointer.
	seen := map[string]*httpx.Asset{}
	for _, j := range jobs {
		if prev, ok := seen[j.route.File]; ok {
			if prev != j.asset {
				t.Fatalf("%s: cache returned distinct assets for one file", j.route.File)
			}
		} else {
			seen[j.route.File] = j.asset
		}
	}

	// Shared demuxer-level inputs (the engine's whole-file buffers).
	mp4Data, _ := os.ReadFile(filepath.Join(root, "avc_aac.mp4"))
	mkvData, _ := os.ReadFile(filepath.Join(root, "avc_aac.mkv"))
	mkvTracks, _, err := mkv.ParseAll(mkvData, media.ParseParams{CodecsMask: ^uint64(0)})
	if err != nil {
		t.Fatalf("mkv baseline parse: %v", err)
	}

	const workers = 32
	const iters = 25
	var wg sync.WaitGroup
	errs := make(chan error, workers*iters*2)
	for w := 0; w < workers; w++ {
		wg.Add(1)
		go func(w int) {
			defer wg.Done()
			for i := 0; i < iters; i++ {
				// 1. Engine path: overlapping/duplicate ranged requests.
				for _, j := range jobs {
					var body []byte
					var err error
					if j.isInit {
						body, _, err = engine.InitBody(httpx.InitModeHLS, j.route, j.asset)
					} else {
						body, _, err = engine.FragmentBody(j.route, j.asset)
					}
					if err != nil {
						errs <- fmt.Errorf("worker %d %s: %v", w, j.uri, err)
						return
					}
					if sum := sha256.Sum256(body); sum != j.baseSum {
						errs <- fmt.Errorf("worker %d %s: body mismatch vs baseline", w, j.uri)
						return
					}
				}
				// 2. Demuxer path: full re-parses of the shared input bytes.
				if _, err := mp4.ParseFile(mp4Data, mp4.ParseOptions{}); err != nil {
					errs <- fmt.Errorf("worker %d mp4 reparse: %v", w, err)
					return
				}
				if _, _, err := mkv.ParseAll(mkvData, media.ParseParams{CodecsMask: ^uint64(0)}); err != nil {
					errs <- fmt.Errorf("worker %d mkv reparse: %v", w, err)
					return
				}
				// 3. Shared MKV bytes: per-request readers over one buffer.
				// Frame structs are copied before use; the buffer is never
				// written (MemoryReader returns subslices). Offsets are
				// absolute file positions (C1 stage 2), so readers serve
				// from the file bytes, not a retained cluster window.
				var sizes uint64
				for ti := range mkvTracks {
					for fi := range mkvTracks[ti].Frames {
						fr := mkvTracks[ti].Frames[fi] // copy
						r := mkv.NewMemoryReader(mkvData)
						r.StartFrame(&fr, 0)
						buf, done, err := r.Read()
						if err != nil || !done || uint32(len(buf)) != fr.Size {
							errs <- fmt.Errorf("worker %d mkv window read t%d f%d: %v done=%v len=%d want=%d",
								w, ti, fi, err, done, len(buf), fr.Size)
							return
						}
						sizes += uint64(len(buf))
					}
				}
				_ = sizes
			}
		}(w)
	}
	wg.Wait()
	close(errs)
	for err := range errs {
		t.Fatal(err)
	}
}
