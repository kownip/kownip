// Package hw proves which hardware encoders work on this host (backlog B8,
// plan §7). It encodes a short generated clip with the real encoder flags and
// checks the result lands on the segment grid, so a backend that merely appears
// in `ffmpeg -encoders` is never trusted.
package hw

import (
	"bytes"
	"context"
	"fmt"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"time"

	"github.com/kownip/vod/internal/transcode/ffargs"
	"github.com/kownip/vod/internal/transcode/spec"
)

// Failure reasons (plan §7.2). Empty means usable.
const (
	ReasonEncoderMissing   = "encoder_missing"
	ReasonDeviceMissing    = "device_missing"
	ReasonPermissionDenied = "permission_denied"
	ReasonDriverError      = "driver_error"
	ReasonSessionLimit     = "session_limit"
	ReasonGridFailed       = "grid_failed"
	ReasonToneMapFailed    = "tonemap_failed" // the chain ran but did not convert the picture (plan §10)
	ReasonTimeout          = "timeout"
	ReasonUnknown          = "unknown"
)

// Status is one row of the probe report (plan §7.4). Software has a row too.
type Status struct {
	Name         string
	Usable       bool
	Reason       string
	Detail       string         // stderr tail, for the admin
	Experimental bool           // Tier B
	Codecs       []string       // output codecs that passed
	Speed        float64        // video seconds per wall second at 1080p
	FirstSegment float64        // seconds to the first segment (whole probe run when unmeasured)
	Profile      ffargs.Profile // the profile that was probed (device, vendor flags); zero Backend for software
	FixedGOP     bool           // the backend can only hit the grid with a fixed GOP (strategy G, plan §6.2)
}

// Runner runs one ffmpeg argv and returns its stderr. The production runner
// executes the binary; tests substitute a fake (plan §11.2).
type Runner func(ctx context.Context, argv []string) (stderr string, err error)

// Grid checks the segments a probe wrote (plan §7.2 step 2).
type Grid func(ctx context.Context, dir string, segMS uint64, segments int) error

// Config wires a probe.
type Config struct {
	FFmpeg  string
	Run     Runner        // nil = exec
	Grid    Grid          // nil = ffprobe next to FFmpeg; skipped with a Detail note when absent
	Timeout time.Duration // per backend; 0 = 60 s
	TempDir string        // "" = os.TempDir()
}

const (
	probeSegMS    = 4000
	probeSegments = 3
)

// Experimental says whether a backend is Tier B on goos (plan §5): not yet
// passed by a vod hwtest report from real hardware. Tier A is VideoToolbox on
// macOS (verified), and QSV and VAAPI on Linux (planned for the Intel box; their
// probe still has to pass a real encode and the grid check on each host, which is
// the evidence `smart` relies on). Everything on Windows is experimental.
func Experimental(b ffargs.Backend, goos string) bool {
	switch {
	case b == ffargs.BackendVideoToolbox && goos == "darwin":
		return false
	case (b == ffargs.BackendQSV || b == ffargs.BackendVAAPI) && goos == "linux":
		return false
	}
	return true
}

// Probe tests one backend. A backend whose encoder the caller already knows
// is missing should be reported by the caller as ReasonEncoderMissing without
// calling Probe.
func Probe(ctx context.Context, c Config, p ffargs.Profile) Status {
	b := p.Backend
	st := Status{Name: string(b), Experimental: Experimental(b, runtime.GOOS), Profile: p}
	if b == ffargs.BackendSoftware {
		st.Name = "software"
		st.Experimental = false
	}
	timeout := c.Timeout
	if timeout == 0 {
		timeout = 60 * time.Second
	}
	run := c.Run
	if run == nil {
		run = execRunner
	}
	dir, err := os.MkdirTemp(c.TempDir, "vod-hwprobe-")
	if err != nil {
		st.Reason, st.Detail = ReasonUnknown, err.Error()
		return st
	}
	defer os.RemoveAll(dir)

	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	argv := ffargs.ProbeArgs(ffargs.ProbeJob{
		FFmpeg: c.FFmpeg, SegmentMS: probeSegMS, Segments: probeSegments,
		Encoder: p, OutDir: dir,
	})
	start := time.Now()
	stderr, err := run(ctx, argv)
	wall := time.Since(start).Seconds()
	if err != nil {
		if ctx.Err() != nil {
			st.Reason = ReasonTimeout
		} else {
			st.Reason = Classify(stderr)
		}
		st.Detail = tail(stderr)
		return st
	}
	grid := c.Grid
	if grid == nil {
		grid = ffprobeGrid(c.FFmpeg)
	}
	if grid != nil {
		if err := grid(ctx, dir, probeSegMS, probeSegments); err != nil {
			st.Reason, st.Detail = ReasonGridFailed, err.Error()
			return st
		}
	} else {
		st.Detail = "grid unchecked: ffprobe not found"
	}
	st.Usable = true
	st.Codecs = []string{p.Codec}
	if p.Codec == "" {
		st.Codecs = []string{ffargs.CodecH264}
	}
	st.FirstSegment = wall
	// A floor of 1 ms keeps Speed positive on a coarse clock or a fake runner.
	st.Speed = float64(probeSegMS*probeSegments) / 1000 / math.Max(wall, 0.001)
	return st
}

// Classify maps an ffmpeg stderr tail to a failure reason (plan §7.2 step 1).
// The patterns are lower-cased substrings seen in real failures; unknown text
// stays unknown rather than being guessed.
func Classify(stderr string) string {
	s := strings.ToLower(stderr)
	has := func(subs ...string) bool {
		for _, x := range subs {
			if strings.Contains(s, x) {
				return true
			}
		}
		return false
	}
	switch {
	case has("permission denied", "operation not permitted"):
		return ReasonPermissionDenied
	case has("no such file or directory", "cannot open display", "no device", "device not found",
		"failed to open", "no vaapi device", "cannot load libcuda", "no capable devices"):
		return ReasonDeviceMissing
	case has("openencodesessionex failed", "incompatible client key", "out of memory", "too many sessions",
		"no free encoder", "encoder session"):
		return ReasonSessionLimit
	case has("driver", "unsupported", "not supported", "libva", "vaapi", "error initializing",
		"mfx", "hardware", "failed to create", "cannot create"):
		return ReasonDriverError
	}
	return ReasonUnknown
}

// tail keeps the last 600 bytes of s, which is where ffmpeg puts the cause.
func tail(s string) string {
	s = strings.TrimSpace(s)
	if len(s) > 600 {
		s = "..." + s[len(s)-600:]
	}
	return s
}

func execRunner(ctx context.Context, argv []string) (string, error) {
	cmd := exec.CommandContext(ctx, argv[0], argv[1:]...)
	var buf bytes.Buffer
	cmd.Stderr = &buf
	err := cmd.Run()
	return buf.String(), err
}

// ffprobeGrid returns a Grid backed by the ffprobe that sits beside ffmpeg, or
// nil when there is none.
func ffprobeGrid(ffmpeg string) Grid {
	probe := filepath.Join(filepath.Dir(ffmpeg), "ffprobe")
	if filepath.Base(ffmpeg) == ffmpeg { // bare name: look it up
		p, err := exec.LookPath("ffprobe")
		if err != nil {
			return nil
		}
		probe = p
	} else if _, err := os.Stat(probe); err != nil {
		return nil
	}
	return func(ctx context.Context, dir string, segMS uint64, n int) error {
		for k := 0; k < n; k++ {
			out, err := exec.CommandContext(ctx, probe, "-v", "error", "-select_streams", "v:0",
				"-show_entries", "packet=pts_time,flags", "-of", "csv=p=0",
				filepath.Join(dir, fmt.Sprintf("seg-%d.ts", k))).Output()
			if err != nil {
				return fmt.Errorf("segment %d: ffprobe: %w", k, err)
			}
			if err := CheckPackets(string(out), k, segMS); err != nil {
				return err
			}
		}
		return nil
	}
}

// CheckPackets verifies one segment's packets, given as ffprobe csv lines
// "pts_time,flags": the first packet is a keyframe at 10 + k*D within 1 ms and
// no other packet is a keyframe (plan §7.2 step 2, a small TG3).
func CheckPackets(csv string, k int, segMS uint64) error {
	var first float64
	seen, keys := false, 0
	var firstKey bool
	for _, line := range strings.Split(strings.TrimSpace(csv), "\n") {
		pts, flags, ok := strings.Cut(strings.TrimSpace(line), ",")
		if !ok {
			continue
		}
		t, err := strconv.ParseFloat(pts, 64)
		if err != nil {
			continue
		}
		key := strings.HasPrefix(flags, "K")
		if !seen {
			first, firstKey, seen = t, key, true
		}
		if key {
			keys++
		}
	}
	if !seen {
		return fmt.Errorf("segment %d has no video packets", k)
	}
	want := float64(spec.BaseOffsetMS)/1000 + float64(k)*float64(segMS)/1000
	if !firstKey {
		return fmt.Errorf("segment %d does not start with a keyframe", k)
	}
	if keys != 1 {
		return fmt.Errorf("segment %d has %d keyframes, want 1", k, keys)
	}
	if math.Abs(first-want) > 0.001 {
		return fmt.Errorf("segment %d starts at %.3f s, want %.3f s", k, first, want)
	}
	return nil
}

// Encoder is the ffmpeg H.264 encoder name a backend needs, "" when it has none.
func Encoder(b ffargs.Backend) string { return ffargs.Profile{Backend: b}.Encoder() }

// FS is the part of the file system enumeration reads, so tests can fake a host
// (plan §7.1).
type FS interface {
	Glob(pattern string) []string
	ReadFile(name string) (string, bool)
}

type osFS struct{}

func (osFS) Glob(p string) []string { m, _ := filepath.Glob(p); return m }
func (osFS) ReadFile(n string) (string, bool) {
	b, err := os.ReadFile(n)
	return strings.TrimSpace(string(b)), err == nil
}

// OS is the real file system.
var OS FS = osFS{}

// Candidates lists the profiles worth probing on goos (plan §7.1), cheaply and
// without running ffmpeg. device overrides the render node or device index; ""
// means each backend's default.
func Candidates(goos string, fsys FS, device string) []ffargs.Profile {
	switch goos {
	case "darwin":
		return []ffargs.Profile{{Backend: ffargs.BackendVideoToolbox}}
	case "windows":
		return []ffargs.Profile{
			{Backend: ffargs.BackendQSV, Windows: true},
			{Backend: ffargs.BackendNVENC, Device: device},
			{Backend: ffargs.BackendAMF},
		}
	case "linux":
		return linuxCandidates(fsys, device)
	}
	return nil
}

func linuxCandidates(fsys FS, device string) []ffargs.Profile {
	var out []ffargs.Profile
	nodes := fsys.Glob("/dev/dri/renderD*")
	node := device
	if node == "" && len(nodes) > 0 {
		node = nodes[0]
	}
	var intel, amd, nvidia bool
	for _, v := range fsys.Glob("/sys/class/drm/card*/device/vendor") {
		id, _ := fsys.ReadFile(v)
		switch id {
		case "0x8086":
			intel = true
		case "0x1002":
			amd = true
		case "0x10de":
			nvidia = true
		}
	}
	if intel && node != "" {
		out = append(out, ffargs.Profile{Backend: ffargs.BackendQSV, Device: node},
			ffargs.Profile{Backend: ffargs.BackendVAAPI, Device: node})
	}
	if amd && node != "" {
		out = append(out, ffargs.Profile{Backend: ffargs.BackendVAAPI, Device: node, AMD: true})
	}
	if nvidia || len(fsys.Glob("/dev/nvidia0")) > 0 {
		out = append(out, ffargs.Profile{Backend: ffargs.BackendNVENC, Device: device})
	}
	if len(fsys.Glob("/dev/mpp_service")) > 0 {
		out = append(out, ffargs.Profile{Backend: ffargs.BackendRKMPP})
	}
	if len(fsys.Glob("/dev/video*")) > 0 {
		out = append(out, ffargs.Profile{Backend: ffargs.BackendV4L2M2M})
	}
	return out
}

// SmartMinSpeed is the floor `smart` applies (plan §7.3): below it a backend
// would start every stream behind playback.
const SmartMinSpeed = 2.0

// smartOrder is the fixed preference per OS (plan §7.3 step 3). Windows has none:
// every backend there is experimental.
func smartOrder(goos string) []ffargs.Backend {
	switch goos {
	case "darwin":
		return []ffargs.Backend{ffargs.BackendVideoToolbox}
	case "linux":
		return []ffargs.Backend{ffargs.BackendQSV, ffargs.BackendVAAPI}
	}
	return nil
}

// Smart picks a status from probe results the way plan §7.3 says: usable, not
// experimental, at least SmartMinSpeed, then the first in goos order. ok is
// false (software) when none qualifies.
func Smart(goos string, statuses []Status) (Status, bool) {
	for _, b := range smartOrder(goos) {
		for _, s := range statuses {
			if s.Profile.Backend == b && s.Usable && !s.Experimental && s.Speed >= SmartMinSpeed {
				return s, true
			}
		}
	}
	return Status{}, false
}
