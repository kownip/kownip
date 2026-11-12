package session

import (
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"time"

	"github.com/kownip/vod/internal/transcode/ffargs"
	"github.com/kownip/vod/internal/transcode/spec"
)

// StreamKey identifies one stream: an item, its version, and every field that
// changes the bytes ffmpeg writes. Requests with the same key share segments and
// runs (plan D8).
type StreamKey struct {
	ID, Version string
	Spec        spec.Spec
	// Audio, when set, makes this an audio-only stream (backlog B7): one audio
	// track converted to fMP4 on the fixed grid, with no video, no burn-in and
	// no Spec. The zero value means a video transcode, and leaves every
	// existing hash as it was.
	Audio               spec.AudioSpec
	VideoPos            int // ContainerIndex of the video track (plan D7)
	AudioPos            int // -1 = none
	BurnPos             int // -1 = none
	SrcWidth, SrcHeight int
	SegmentMS           uint64
	DurationMS          uint64
	FMP4                bool // fragmented MP4 output (hlsfmp4); false = MPEG-TS
	// Encoder is the hardware profile this stream encodes with (backlog B8).
	// The zero value is software. The Manager fills it from Config.Encoder at the
	// first request, so it is fixed for the stream (plan §8.1); callers leave it
	// unset.
	Encoder ffargs.Profile
	// HDR marks an HDR source (the server detects it). ToneMap is the chain the
	// manager pins for it, with the encoder (plan §10); callers leave it unset.
	HDR     bool
	ToneMap ffargs.ToneMap
	// Intent is why the stream is wanted ("" interactive, "bulk" a download). It
	// only feeds the policy at the first request, so it is not part of Hash.
	Intent string
}

// Hash names the stream in the segment cache. Strings are quoted so that no
// field can run into the next one, and the digest is cut to 128 bits, which is
// enough to tell streams apart and short enough for a directory name. The
// container is marked only for fMP4, so every MPEG-TS hash stays what it was.
func (k StreamKey) Hash() string {
	h := sha256.New()
	fmt.Fprintf(h, "%q %q %q %d %d %d %d %d %d %d %d %d %d",
		k.ID, k.Version, k.Spec.VideoCodec, k.Spec.MaxHeight, k.Spec.MaxBitrateBPS, k.Spec.BurnSubtitle,
		k.VideoPos, k.AudioPos, k.BurnPos, k.SrcWidth, k.SrcHeight, k.SegmentMS, k.DurationMS)
	if k.FMP4 {
		fmt.Fprint(h, " fmp4")
	}
	if k.Encoder.Hardware() {
		fmt.Fprintf(h, " hw %q %q %q %d %t %t", k.Encoder.Backend, k.Encoder.Codec, k.Encoder.Device, k.Encoder.Q,
			k.Encoder.Windows, k.Encoder.AMD)
		if k.Encoder.Full {
			fmt.Fprint(h, " full")
		}
	}
	if k.HDR {
		fmt.Fprintf(h, " hdr %q", k.ToneMap)
	}
	if k.AudioOnly() {
		fmt.Fprintf(h, " audio %q %d %d", k.Audio.Codec, k.Audio.Channels, k.Audio.BitrateBPS)
	}
	return hex.EncodeToString(h.Sum(nil)[:16])
}

// AudioOnly reports whether the stream converts one audio track and carries no
// video.
func (k StreamKey) AudioOnly() bool { return k.Audio.Codec != "" }

// Segments is the number of segments on the fixed grid: ceil(DurationMS /
// SegmentMS). The subtraction keeps the division from overflowing.
func (k StreamKey) Segments() int {
	if k.SegmentMS == 0 || k.DurationMS == 0 {
		return 0
	}
	return int((k.DurationMS-1)/k.SegmentMS + 1)
}

// stream is the shared state of one StreamKey hash. Its runs are the ones that
// are not stopping; a stopping run is still alive but nobody may plan onto it.
type stream struct {
	key        StreamKey
	runs       []*run
	startupEst time.Duration     // EWMA of run start to first segment; starts at 3 s
	failedAt   map[int]time.Time // segment -> time of the last real encoder failure
	served     bool              // a segment of this stream was stored (fallback item 6 only applies before)
	changed    chan struct{}     // closed and replaced on every change a waiter may need
}

// signal wakes every waiter on the stream so that it re-checks its state.
func (s *stream) signal() {
	close(s.changed)
	s.changed = make(chan struct{})
}

// gapMax is how far past a run's next segment a request may still be served by
// that run: 24 s of segments, and never less than 2.
func gapMax(segMS uint64) int {
	g := 24000 / segMS
	if g < 2 {
		return 2
	}
	return int(g)
}

// reachingLocked is the "reaches" rule of plan §7.6: the run expected to finish
// segment k first, among those for which waiting is faster than a new start.
// Segments the run has already passed are not reached. Otherwise a waiter could
// hang for a segment that was evicted, since no run will produce it again.
func (m *Manager) reachingLocked(s *stream, k, gap int) *run {
	var best *run
	var bestCost time.Duration
	for _, r := range s.runs {
		if k < r.start || k < r.next || k-r.next > gap {
			continue
		}
		var cost time.Duration
		if r.haveRate {
			d := time.Duration(k - r.next + 1)
			cost = d * r.secPerSeg
			if cost > s.startupEst+r.secPerSeg {
				continue
			}
		} else {
			// Before the run has finished a segment only its first one is known
			// to be coming.
			if k != r.start {
				continue
			}
			cost = s.startupEst
		}
		if best == nil || cost < bestCost {
			best, bestCost = r, cost
		}
	}
	return best
}
