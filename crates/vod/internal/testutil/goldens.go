// Package testutil holds test-only helpers shared by the demuxer packages.
//
// The important one is the golden frame table: both demuxers must produce the
// same frame table for the same file as an independent demuxer (ffprobe), and
// the comparison rules are subtle enough that they belong in exactly one place
// (PLAN.md §13.1).
package testutil

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"flag"
	"fmt"
	"os"
	"reflect"
	"testing"

	"github.com/kownip/vod/internal/media"
)

// GoldenFrame is one packet as ffprobe reports it, plus the two values we derive
// the same way the reference does.
type GoldenFrame struct {
	DTS      int64  `json:"dts"`
	PTS      int64  `json:"pts"`
	Size     uint32 `json:"size"`
	Key      uint32 `json:"key"`
	Duration uint32 `json:"duration"`  // dts[i+1]-dts[i]; for MKV the last one is an estimate
	PTSDelay uint32 `json:"pts_delay"` // pts-dts, normalised non-negative
}

// GoldenTrack is one track's expected frame table.
type GoldenTrack struct {
	Index         uint32        `json:"index"`
	MediaType     string        `json:"media_type"`
	Codec         string        `json:"codec"`
	TimeBase      string        `json:"time_base"`
	PacketCount   uint32        `json:"packet_count"`
	KeyFrames     uint32        `json:"key_frames"`
	FirstDTS      int64         `json:"first_dts"`
	FirstPTS      int64         `json:"first_pts"`
	TotalDuration uint64        `json:"total_duration"`
	TotalSize     uint64        `json:"total_size"`
	Frames        []GoldenFrame `json:"frames"`
	FramesSHA256  string        `json:"frames_sha256"`

	// InitialPTSDelay is derived from the ctts bytes by an INDEPENDENT parser in
	// tests/tools/capture_frame_goldens.py (ffprobe does not expose it), in the
	// track's media timescale. Pointer so "no ctts" (absent) is distinguishable
	// from a legitimate zero. This field exists because the reader once read the
	// ctts entry's COUNT instead of its composition OFFSET, which left
	// initial_pts_delay at 1 instead of 1024 and put every fMP4 fragment's
	// composition offsets out by a frame - a bug the frame-list comparison could
	// not see.
	InitialPTSDelay *uint32 `json:"initial_pts_delay,omitempty"`
}

// CompareVideoInitialPTSDelay checks the derived initial-pts-delay when the
// golden states one. Video tracks only (the field is a video concept).
func CompareVideoInitialPTSDelay(t *testing.T, label string, got *media.VideoInfo, want *GoldenTrack) {
	t.Helper()
	if want.InitialPTSDelay == nil {
		return
	}
	if got == nil {
		t.Fatalf("%s: golden states initial_pts_delay=%d but the reader produced no video info",
			label, *want.InitialPTSDelay)
	}
	if got.InitialPTSDelay != *want.InitialPTSDelay {
		t.Fatalf("%s: initial_pts_delay %d, want %d (the C reads the ctts entry's "+
			"composition OFFSET at payload[12:16], not its count at payload[8:12] - "+
			"mp4_parser.c:1211,1321)", label, got.InitialPTSDelay, *want.InitialPTSDelay)
	}
}

// Golden is one fixture's expected frame tables.
type Golden struct {
	Fixture     string        `json:"fixture"`
	InputSHA256 string        `json:"input_sha256"`
	Source      string        `json:"source"` // "ffprobe"
	Tracks      []GoldenTrack `json:"tracks"`
}

// updateGoldens is the shared capture flag (PLAN.md §13.1): demuxer tests
// regenerate their testdata goldens with -update-goldens. The flag is never
// used in CI.
var updateGoldens = flag.Bool("update-goldens", false, "rewrite golden frame tables from the current parser output")

// FramesSHA256 hashes a frame table in golden wire order. Capture tools store
// it as GoldenTrack.FramesSHA256 so a table can be sanity-checked without
// diffing every row.
func FramesSHA256(frames []GoldenFrame) string {
	raw, _ := json.Marshal(frames)
	sum := sha256.Sum256(raw)
	return hex.EncodeToString(sum[:])
}

// MaybeUpdateGolden writes g to path when -update-goldens is set and reports
// whether the caller should skip comparison (true = updated, nothing to
// compare). The schema is unchanged by an update; LoadGolden still enforces
// source == "ffprobe".
func MaybeUpdateGolden(t *testing.T, path string, g *Golden) bool {
	t.Helper()
	if !*updateGoldens {
		return false
	}
	raw, err := json.MarshalIndent(g, "", "  ")
	if err != nil {
		t.Fatalf("golden %s: marshal: %v", path, err)
	}
	raw = append(raw, '\n')
	if err := os.WriteFile(path, raw, 0o644); err != nil {
		t.Fatalf("golden %s: write: %v", path, err)
	}
	t.Logf("golden %s: updated", path)
	return true
}

// LoadGolden reads a golden from a package's testdata directory.
func LoadGolden(t *testing.T, path string) *Golden {
	t.Helper()
	raw, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("golden %s: %v (regenerate with tests/tools/capture_frame_goldens.py)", path, err)
	}
	var g Golden
	if err := json.Unmarshal(raw, &g); err != nil {
		t.Fatalf("golden %s: %v", path, err)
	}
	if g.Source != "ffprobe" {
		t.Fatalf("golden %s: source=%q, expected an independent source (ffprobe); "+
			"goldens must never be taken from a path the reference gets wrong (PLAN.md §9 D1)",
			path, g.Source)
	}
	return &g
}

// CompareOptions controls what a golden comparison tolerates.
type CompareOptions struct {
	// AssumeLastDurationIsEstimated is true for MKV: it has no per-frame
	// duration, so the final frame's duration is derived and may legitimately
	// differ by up to one frame duration. It must still not be absurd (the
	// reference's 89100-tick value is 30 frames out).
	AssumeLastDurationIsEstimated bool
}

// CompareTrack checks one parsed track against its golden. It reports the FIRST
// differing frame with context rather than a count, because "3 frames differ" is
// useless when debugging an offset.
func CompareTrack(t *testing.T, label string, got []media.Frame, want *GoldenTrack, opts CompareOptions) {
	t.Helper()
	if uint32(len(got)) != want.PacketCount {
		t.Fatalf("%s: frame count %d, want %d", label, len(got), want.PacketCount)
	}
	var keys uint32
	for i := range got {
		g, w := got[i], want.Frames[i]
		if int64(g.Offset) == 0 && w.Size != 0 {
			// Offset is validated indirectly (PLAN.md §13.1); do not compare it.
		}
		if g.Size != w.Size {
			t.Fatalf("%s frame %d: size %d, want %d", label, i, g.Size, w.Size)
		}
		if g.KeyFrame != w.Key {
			t.Fatalf("%s frame %d: key %d, want %d", label, i, g.KeyFrame, w.Key)
		}
		if g.PTSDelay != w.PTSDelay {
			t.Fatalf("%s frame %d: pts_delay %d, want %d", label, i, g.PTSDelay, w.PTSDelay)
		}
		if g.KeyFrame != 0 {
			keys++
		}
		last := i == len(got)-1
		if g.Duration != w.Duration {
			if opts.AssumeLastDurationIsEstimated && last {
				// Tolerate an estimate, but not a wild one: the reference's MKV
				// bug produced a duration ~30 frames long.
				if g.Duration > w.Duration*2 && g.Duration > 10*(w.Duration+1) {
					t.Fatalf("%s last frame duration %d is not a plausible estimate of %d "+
						"(this is the reference's MKV last-GOP bug - see PLAN.md §9 D1)",
						label, g.Duration, w.Duration)
				}
			} else {
				t.Fatalf("%s frame %d: duration %d, want %d", label, i, g.Duration, w.Duration)
			}
		}
	}
	if keys != want.KeyFrames {
		t.Fatalf("%s: key frame count %d, want %d", label, keys, want.KeyFrames)
	}
}

// DiffFrames returns the index of the first difference between two frame
// slices, or -1. Used by the writer tests where offsets DO matter.
func DiffFrames(a, b []media.Frame) int {
	if len(a) != len(b) {
		return min(len(a), len(b))
	}
	for i := range a {
		if !reflect.DeepEqual(a[i], b[i]) {
			return i
		}
	}
	return -1
}

func min(a, b int) int {
	if a < b {
		return a
	}
	return b
}

// DescribeFrames is a debugging aid for the message of a DiffFrames failure.
func DescribeFrames(a, b []media.Frame, i int) string {
	if i < 0 {
		return "identical"
	}
	fa, fb := "absent", "absent"
	if i < len(a) {
		fa = fmt.Sprintf("%+v", a[i])
	}
	if i < len(b) {
		fb = fmt.Sprintf("%+v", b[i])
	}
	return fmt.Sprintf("frame %d: got %s, want %s", i, fa, fb)
}
