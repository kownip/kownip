package vod

import (
	"context"
	"fmt"
	"io"
	"log/slog"
	"os/exec"
	"runtime"
	"slices"
	"sync"

	"github.com/kownip/vod/internal/transcode/ffargs"
	"github.com/kownip/vod/internal/transcode/hw"
	"github.com/kownip/vod/internal/transcode/policy"
)

// HWAccel values for TranscodeOptions.HWAccel (backlog B8). Backend names are
// the ffargs.Backend values; "smart" lets the probe decide.
const (
	HWAccelNone  = "none"
	HWAccelSmart = "smart"
)

// HWBackendStatus is one row of the hardware report (plan §7.4). Software has a
// row too, named "software".
type HWBackendStatus struct {
	Name         string   `json:"name"`
	Usable       bool     `json:"usable"`
	Reason       string   `json:"reason,omitempty"`    // failure class when not usable, see hw.Reason*
	Detail       string   `json:"detail,omitempty"`    // stderr tail or note, for the admin
	Experimental bool     `json:"experimental"`        // not verified on real hardware by the project
	Codecs       []string `json:"codecs,omitempty"`    // output codecs that passed
	Speed        float64  `json:"speed"`               // video seconds per wall second at 1080p
	FirstSegment float64  `json:"first_segment"`       // seconds to the first segment
	FixedGOP     bool     `json:"fixed_gop,omitempty"` // grid only reachable with a fixed GOP (constant frame rate sources)
}

// validHWAccel reports whether v is a value HWAccel accepts.
func validHWAccel(v string) bool {
	switch v {
	case "", HWAccelNone, HWAccelSmart:
		return true
	}
	return ffargs.Known(ffargs.Backend(v))
}

// hwState is the engine's hardware view: the probe report and the inputs of
// the encoder policy. Until the probe finishes the report is empty and the
// policy answers software (plan §7.3), so New never waits on a GPU.
type hwState struct {
	mode   string // "", none, smart or a backend name
	off    bool   // mode is "" or none: probed for the report only, never used to encode
	prefer string
	device string
	max    int
	decode bool // HWDecode "on": decode and scale on the device where supported
	logger *slog.Logger

	// A probe re-runs when the device changes or a named backend is not in the
	// report, so the probe inputs live here too.
	cfg  hw.Config
	info ffargs.Info
	root context.Context // cancelled by close; every probe runs under it

	mu      sync.Mutex  // guards the settings above (mode, off, prefer, device, max, decode) and the fields below
	report_ []hw.Status // probe rows; empty until the probe finishes
	softSpd float64
	tm      map[string]ffargs.ToneMap // backend name or "software" -> chain that passed (plan §10)
	tmStat  []hw.ToneMapStatus
	goos    string
	wg      sync.WaitGroup
	cancel  context.CancelFunc // stops the probe now running; a newer probe replaces it
	stop    context.CancelFunc // stops every probe, for close
}

// newHWState starts the background probe. It runs when hardware is off too: the
// report tells an admin what the host could do, and the policy still answers
// software for "none" (ReasonOff), so probing changes no stream.
func newHWState(mode, prefer, device string, maxSessions int, ffmpeg string, info ffargs.Info, logger *slog.Logger) *hwState {
	root, stop := context.WithCancel(context.Background())
	h := &hwState{mode: mode, off: isOff(mode), prefer: prefer, device: device, max: maxSessions, logger: logger, goos: runtime.GOOS,
		cfg: hw.Config{FFmpeg: ffmpeg}, info: info, root: root, stop: stop}
	h.probe()
	return h
}

func isOff(mode string) bool { return mode == "" || mode == HWAccelNone }

// probe starts a background probe, replacing one that is still running: its
// result would describe settings that no longer apply. The report stays as it
// is until the new probe finishes, so streams keep choosing from what was
// measured.
func (h *hwState) probe() {
	h.mu.Lock()
	if h.cancel != nil {
		h.cancel()
	}
	ctx, cancel := context.WithCancel(h.root)
	h.cancel = cancel
	h.mu.Unlock()
	h.wg.Add(1)
	go func() {
		defer h.wg.Done()
		h.run(ctx, h.cfg, h.info, runtime.GOOS, hw.OS)
	}()
}

// HWSettings are the hardware settings of an engine that is already running
// (HWAccel, HWDevice, HWDecode, HWMaxSessions and HWPrefer of TranscodeOptions).
type HWSettings struct {
	Accel       string
	Device      string
	Decode      string
	MaxSessions int
	Prefer      string
}

func (s HWSettings) validate() error {
	if !validHWAccel(s.Accel) {
		return fmt.Errorf("vod: Options.Transcode.HWAccel %q: want none, smart or a known backend", s.Accel)
	}
	if s.MaxSessions < 0 {
		return fmt.Errorf("vod: Options.Transcode.HWMaxSessions %d is negative", s.MaxSessions)
	}
	switch s.Prefer {
	case "", policy.PreferEfficiency, policy.PreferSpeed:
	default:
		return fmt.Errorf("vod: Options.Transcode.HWPrefer %q: want efficiency or speed", s.Prefer)
	}
	switch s.Decode {
	case "", "on", "off":
	default:
		return fmt.Errorf("vod: Options.Transcode.HWDecode %q: want on or off", s.Decode)
	}
	return nil
}

// configure applies new settings to streams started from now on; a stream keeps
// the encoder it began with. A new device, or a named backend the report does
// not list, starts a fresh probe.
func (h *hwState) configure(s HWSettings) {
	h.mu.Lock()
	reprobe := s.Device != h.device
	h.mode, h.off, h.prefer, h.device, h.max, h.decode = s.Accel, isOff(s.Accel), s.Prefer, s.Device, s.MaxSessions, s.Decode == "on"
	if !h.off && s.Accel != HWAccelSmart && len(h.report_) > 0 && !slices.ContainsFunc(h.report_, func(r hw.Status) bool { return r.Name == s.Accel }) {
		reprobe = true
	}
	h.mu.Unlock()
	if reprobe {
		h.probe()
	}
}

// run probes the candidate backends and software, and stores the report.
func (h *hwState) run(ctx context.Context, c hw.Config, info ffargs.Info, goos string, fsys hw.FS) {
	h.mu.Lock()
	mode, device := h.mode, h.device
	h.mu.Unlock()
	// Every candidate is probed whatever the mode is, so the settings can move
	// between backends without a new probe, and the report always lists all of
	// them. A named backend is probed even if enumeration did not list it: the
	// admin asked for it, and the probe says whether it works (plan §4.1).
	cands := hw.Candidates(goos, fsys, device)
	if b := ffargs.Backend(mode); mode != "" && mode != HWAccelNone && mode != HWAccelSmart &&
		!slices.ContainsFunc(cands, func(p ffargs.Profile) bool { return p.Backend == b }) {
		cands = append(cands, ffargs.Profile{Backend: b, Device: device, Windows: goos == "windows" && b == ffargs.BackendQSV})
	}
	var sts []hw.Status
	for _, p := range cands {
		if enc := p.Encoder(); enc == "" || !info.Encoders[enc] {
			sts = append(sts, hw.Status{Name: string(p.Backend), Profile: p,
				Experimental: hw.Experimental(p.Backend, goos), Reason: hw.ReasonEncoderMissing})
			continue
		}
		st := hw.Probe(ctx, c, p)
		if st.Usable {
			// The other output codecs are probed the same way (backlog B8 P7);
			// a backend lists the codecs whose probe passed.
			for _, codec := range []string{ffargs.CodecHEVC, ffargs.CodecAV1} {
				cp := p
				cp.Codec = codec
				if !ffargs.Supported(p.Backend, codec) || !info.Encoders[cp.Encoder()] {
					continue
				}
				if cs := hw.Probe(ctx, c, cp); cs.Usable {
					st.Codecs = append(st.Codecs, codec)
				} else {
					h.logger.Info("hardware codec probe", "backend", st.Name, "codec", codec, "reason", cs.Reason)
				}
			}
		}
		sts = append(sts, st)
		h.logger.Info("hardware probe", "backend", st.Name, "usable", st.Usable, "reason", st.Reason,
			"speed", st.Speed)
	}
	// Software is measured too: "prefer speed" compares against it (plan §7.2 3).
	sw := hw.Probe(ctx, c, ffargs.Profile{})
	sts = append(sts, sw)
	// Tone-map chains are probed with hardware off too: the setting can be
	// turned on while the engine runs, and the answer must be there already.
	tm, tmStat := h.probeToneMaps(ctx, c, info, sts)
	h.mu.Lock()
	// A probe that was replaced or stopped while it ran would store a report for
	// settings that no longer apply.
	if ctx.Err() == nil {
		h.report_, h.softSpd, h.goos, h.tm, h.tmStat = sts, sw.Speed, goos, tm, tmStat
	}
	h.mu.Unlock()
	h.logger.Info("hardware probe done", "mode", mode, "software_speed", sw.Speed)
}

// probeToneMaps test-runs every HDR to SDR chain the build has (plan §10): the
// software-frame chains once, each device chain on the backend it belongs to. It
// returns the best passing chain per usable hardware backend, and the best
// software chain under "software". Chains that fail stay out, so an HDR source
// is refused unless something passed.
func (h *hwState) probeToneMaps(ctx context.Context, c hw.Config, info ffargs.Info, sts []hw.Status) (map[string]ffargs.ToneMap, []hw.ToneMapStatus) {
	out := map[string]ffargs.ToneMap{}
	var stat []hw.ToneMapStatus
	soft := map[ffargs.ToneMap]bool{}
	for _, tm := range ffargs.ToneMaps {
		if tm.Available(info) && !tm.HardwareOutput() {
			r := hw.ProbeToneMap(ctx, c, tm, ffargs.Profile{})
			stat = append(stat, r)
			soft[tm] = r.Usable
			if r.Usable && out["software"] == ffargs.ToneMapNone {
				out["software"] = tm
			}
		}
	}
	for _, st := range sts {
		if !st.Usable || st.Profile.Backend == ffargs.BackendSoftware {
			continue
		}
		for _, tm := range ffargs.ToneMaps {
			if !tm.Available(info) || !tm.Fits(st.Profile.Backend) {
				continue
			}
			ok := soft[tm]
			if tm.HardwareOutput() {
				r := hw.ProbeToneMap(ctx, c, tm, st.Profile)
				stat = append(stat, r)
				ok = r.Usable
			}
			if ok {
				out[st.Name] = tm
				break
			}
		}
	}
	for tm, ok := range soft {
		h.logger.Info("tone-map probe", "chain", tm, "usable", ok)
	}
	return out, stat
}

// policyBase is the engine-owned part of the policy input (session.Config).
func (h *hwState) policyBase() policy.Input {
	if h == nil {
		return policy.Input{}
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	return policy.Input{GOOS: h.goos, Mode: h.mode, Prefer: h.prefer, Report: h.report_,
		SoftwareSpd: h.softSpd, MaxSessions: h.max, Decode: h.decode, ToneMap: h.tm}
}

// active is the backend an interactive 1080p stream would get now, for
// Capabilities.
func (h *hwState) active() ffargs.Backend {
	if h == nil {
		return ffargs.BackendSoftware
	}
	in := h.policyBase()
	in.SegmentMS = 4000
	in.Source = policy.Source{Width: 1920, Height: 1080}
	return policy.Choose(in).Profile.Backend
}

// report is the current probe table, empty until the probe finishes.
func (h *hwState) report() []HWBackendStatus {
	if h == nil {
		return nil
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	if len(h.report_) == 0 {
		return nil
	}
	out := make([]HWBackendStatus, 0, len(h.report_))
	for _, s := range h.report_ {
		out = append(out, HWBackendStatus{Name: s.Name, Usable: s.Usable, Reason: s.Reason, Detail: s.Detail,
			Experimental: s.Experimental, Codecs: s.Codecs, Speed: s.Speed, FirstSegment: s.FirstSegment,
			FixedGOP: s.FixedGOP})
	}
	return out
}

func (h *hwState) close() {
	if h == nil {
		return
	}
	h.stop()
	h.wg.Wait()
}

// HWTestReport is the result of HWTest: the host and ffmpeg it ran on, and one
// row per backend plus software.
type HWTestReport struct {
	OS, Arch string
	FFmpeg   string // version line
	Backends []HWBackendStatus
	ToneMaps []HWToneMapStatus // HDR to SDR chains the build has, each test-run (plan §10)
}

// HWToneMapStatus is one tone-map chain's probe result.
type HWToneMapStatus struct {
	Chain  string
	Usable bool
	Reason string
	Detail string
}

// HWTest probes the hardware backends of this host once, with the real encoder
// flags and the grid check, and returns the table (backlog B8, plan §11.2 item
// 4). backend "" probes every candidate of this OS; a name probes that backend
// only. A report from real hardware is the evidence that promotes an
// experimental backend.
func HWTest(ctx context.Context, ffmpegPath, backend, device string) (HWTestReport, error) {
	path, err := exec.LookPath(ffmpegPath)
	if err != nil {
		return HWTestReport{}, fmt.Errorf("vod: hwtest: ffmpeg %q: %w", ffmpegPath, err)
	}
	info, err := ffargs.Detect(ctx, path)
	if err != nil {
		return HWTestReport{}, fmt.Errorf("vod: hwtest: %w", err)
	}
	if !validHWAccel(backend) || backend == HWAccelNone {
		return HWTestReport{}, fmt.Errorf("vod: hwtest: unknown backend %q", backend)
	}
	mode := backend
	if mode == "" {
		mode = HWAccelSmart
	}
	h := &hwState{mode: mode, device: device, logger: slog.New(slog.NewTextHandler(io.Discard, nil))}
	h.run(ctx, hw.Config{FFmpeg: path}, info, runtime.GOOS, hw.OS)
	rep := HWTestReport{OS: runtime.GOOS, Arch: runtime.GOARCH, FFmpeg: info.Version, Backends: h.report()}
	h.mu.Lock()
	for _, t := range h.tmStat {
		rep.ToneMaps = append(rep.ToneMaps, HWToneMapStatus{Chain: string(t.Chain), Usable: t.Usable, Reason: t.Reason, Detail: t.Detail})
	}
	h.mu.Unlock()
	return rep, nil
}

// codecs lists the output codecs beyond h264 that a usable hardware backend
// passed the probe for, in a fixed order (hevc, av1). Nil when none, or when
// hardware encoding is off or the probe has not finished.
func (h *hwState) codecs() []string {
	if h == nil {
		return nil
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	if h.off {
		return nil
	}
	var out []string
	for _, c := range []string{ffargs.CodecHEVC, ffargs.CodecAV1} {
		for _, s := range h.report_ {
			if s.Usable && s.Profile.Backend != ffargs.BackendSoftware && slices.Contains(s.Codecs, c) {
				out = append(out, c)
				break
			}
		}
	}
	return out
}

// toneMapAny reports whether any tone-mapping chain passed the probe, so HDR
// sources can be transcoded (plan §10). False when hardware is off.
func (h *hwState) toneMapAny() bool {
	if h == nil {
		return false
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	return !h.off && len(h.tm) > 0
}
