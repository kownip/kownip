package mp4

import (
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"testing"

	"github.com/kownip/vod/internal/media"
)

// TestMutations replays the malformed-input table (tests/mutations/cases.json)
// against the reader and asserts the EXPECTED STATUS CLASS per mutant:
//
//	ok   - the file parses (HTTP 200 class)
//	fail - the reader rejects it with ErrBadData (HTTP 404 class, the
//	       reference's VOD_BAD_DATA mapping) or ErrNotThisFormat
//	       (identification miss, likewise 404)
//	skip - no local mutant (ffmpeg re-encodes, atoms the seed lacks)
//
// Notes, per the T-MP4 brief: the JSON expectations are transcribed from the
// reference's test table (reference/nginx-vod-module/test/
// setup_test_entries.py), NOT oracle-confirmed — assert the class, never the
// nginx error string. Several expectations are stale (ATOM_SIZE_OVERFLOW,
// NO_ATOM_PARSED, MISSING_64BIT_ATOM_SIZE name a walker message from a path
// the reference no longer reaches; CTTS_* are single-protocol entries because
// the seed has no ctts box); the class still holds and is noted below.
// TRUNCATED_MDAT is a deliberate fail-closed deviation: the reference drops
// the connection mid-segment (status 0) or warns-and-continues on the raw
// path (200); we reject at parse time (404 class).
//
// Mutants are produced by:
//
//	python3 tests/mutations/make_mutations.py --seed tests/corpus/files/avc_aac.mp4 --out /tmp/mutants
//
// (40 produced, 7 skipped with printed reasons). The test reads them from
// $MP4_MUTANTS_DIR (default /tmp/mutants); a missing mutant is a Skip naming
// the reason, never a pass.
func TestMutations(t *testing.T) {
	casesPath := filepath.Join("..", "..", "tests", "mutations", "cases.json")
	raw, err := os.ReadFile(casesPath)
	if err != nil {
		t.Fatalf("read cases.json: %v", err)
	}
	var cases []struct {
		Name         string `json:"name"`
		Expectations []struct {
			Protocol string `json:"protocol"`
			Status   int    `json:"status"`
		} `json:"expectations"`
	}
	if err := json.Unmarshal(raw, &cases); err != nil {
		t.Fatalf("parse cases.json: %v", err)
	}

	dir := os.Getenv("MP4_MUTANTS_DIR")
	if dir == "" {
		dir = "/tmp/mutants"
	}

	for _, c := range cases {
		want, note := mutationExpectation(c.Name)
		t.Run(c.Name, func(t *testing.T) {
			path := filepath.Join(dir, c.Name+".mp4")
			data, err := os.ReadFile(path)
			if err != nil {
				t.Skipf("no local mutant (%s): %v", note, err)
			}
			tracks, perr := ParseFile(data, ParseOptions{})
			switch want {
			case expectOK:
				if perr != nil {
					t.Fatalf("expected parse success (%s), got: %v", note, perr)
				}
				if c.Name == "BAD_MEDIA_TYPE" && len(tracks.Tracks) != 1 {
					t.Fatalf("BAD_MEDIA_TYPE: expected 1 surviving track (audio dropped), got %d", len(tracks.Tracks))
				}
			case expectFail:
				if perr == nil {
					t.Fatalf("expected rejection (%s), parse succeeded with %d tracks", note, len(tracks.Tracks))
				}
				if c.Name == "UNRECOGNIZED_FORMAT" && !errors.Is(perr, media.ErrNotThisFormat) {
					t.Fatalf("UNRECOGNIZED_FORMAT: expected identification miss, got: %v", perr)
				}
				if c.Name != "UNRECOGNIZED_FORMAT" && !errors.Is(perr, ErrBadData) {
					t.Fatalf("expected ErrBadData class (%s), got: %v", note, perr)
				}
				t.Logf("rejected as expected (%s): %v", note, perr)
			case expectSkip:
				t.Skipf("no local mutant: %s", note)
			}
		})
	}
}

type mutationWant int

const (
	expectOK mutationWant = iota
	expectFail
	expectSkip
)

// mutationExpectation transcribes the reference table's hls (demuxer-path)
// status per case into a class: 200 -> ok, 404/0 -> fail (0 is fail-closed,
// see the test doc), unproducible -> skip. Raw-path (clipper) divergences are
// out of scope and noted where the class differs.
func mutationExpectation(name string) (mutationWant, string) {
	switch name {
	case "VIDEO_ONLY", "AUDIO_ONLY", "NON_FAST_START", "NON_H264_VIDEO":
		return expectSkip, "ffmpeg re-encode, not materialised stdlib-only"
	case "CANT_FIND_FTYP":
		return expectOK, "ftyp absence is tolerated (debug log in the C)"
	case "BAD_MEDIA_TYPE":
		return expectOK, "bad hdlr drops the audio track, video survives (hls 200)"
	case "TRUNCATED_MDAT":
		return expectFail, "fail-closed: reference drops the connection (status 0) / warns on raw (200); we reject"
	case "HDLR_TOO_SMALL":
		return expectFail, "hls 404; raw-path 200 is the clipper, out of scope"
	case "ATOM_SIZE_OVERFLOW", "NO_ATOM_PARSED", "MISSING_64BIT_ATOM_SIZE",
		"ATOM_SIZE_LESS_THAN_HEADER", "CANT_FIND_MOOV", "MOOV_READ_ATTEMPTS":
		return expectFail, "stale message in cases.json, 404 class holds via probe exhaustion"
	case "CTTS_TOO_SMALL", "CTTS_ENTRIES_TOO_BIG", "CTTS_CANT_HOLD":
		return expectSkip, "seed avc_aac.mp4 has no ctts box (also single-protocol entries in cases.json)"
	case "UNRECOGNIZED_FORMAT", "MOOV_TOO_BIG", "TRUNCATED_MOOV", "NO_EXTRA_DATA",
		"MDHD_TOO_SMALL", "ZERO_TIMESCALE",
		"STTS_TOO_SMALL", "STTS_ENTRIES_TOO_BIG", "STTS_CANT_HOLD", "STTS_INITIAL_ALLOC_BIG",
		"STCO_TOO_SMALL", "STCO_ENTRIES_TOO_BIG", "STCO_CANT_HOLD", "STCO_TOO_FEW_ENTRIES",
		"STSC_TOO_SMALL", "STSC_ENTRIES_TOO_BIG", "STSC_CANT_HOLD", "STSC_ZERO_CHUNK_INDEX", "STSC_INVALID_SPC",
		"STSZ_TOO_SMALL", "STSZ_UNIFORM_SIZE_BIG", "STSZ_ENTRIES_TOO_SMALL", "STSZ_ENTRIES_TOO_BIG", "STSZ_CANT_HOLD", "STSZ_FRAME_TOO_BIG",
		"STSS_TOO_SMALL", "STSS_ENTRIES_TOO_BIG", "STSS_CANT_HOLD",
		"STSD_TOO_SMALL", "STSD_NO_ROOM_FOR_ENTRY":
		return expectFail, "reference 404"
	}
	return expectFail, "unknown case, defaulting to reject (update this table)"
}
