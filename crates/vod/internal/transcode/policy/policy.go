// Package policy chooses the encoder of a new stream (backlog B8, plan §8.4).
// Choose is a pure function: the session manager calls it once, when a stream's
// first run starts, and keeps the decision with the stream.
package policy

import (
	"slices"
	"time"

	"github.com/kownip/vod/internal/transcode/ffargs"
	"github.com/kownip/vod/internal/transcode/hw"
)

// Intent says why a stream is wanted (plan §8.2).
type Intent string

const (
	IntentNormal Intent = ""     // interactive playback: save CPU
	IntentBulk   Intent = "bulk" // a download or prepared transcode: be fast
)

// Prefer values of the admin setting.
const (
	PreferEfficiency = "efficiency"
	PreferSpeed      = "speed"
)

// Decision reasons, recorded in the start event and the logs.
const (
	ReasonHardware       = "hardware"
	ReasonFast           = "fast"             // the fastest encoder was chosen and it is hardware
	ReasonFastSoftware   = "fast_software"    // the fastest encoder was chosen and it is software
	ReasonOff            = "off"              // hardware encoding is not enabled
	ReasonProbePending   = "probe_pending"    // the probe has not finished
	ReasonUnusable       = "backend_unusable" // the probe says the backend does not work
	ReasonDegraded       = "degraded"         // too many recent failures
	ReasonSource         = "source"           // outside what the backend handles
	ReasonGrid           = "grid"             // the grid cannot be met for this source
	ReasonHDR            = "hdr"              // HDR input and no hardware tone-map chain
	ReasonMaxSessions    = "max_sessions"
	ReasonSmartNone      = "smart_none" // smart found no backend that qualifies
	ReasonHardwareFailed = "hw_failed"  // set by the manager on a software restart
	// ReasonCodecUnavailable: HEVC or AV1 was asked for and no usable hardware
	// encoder has it. There is no software fallback for these codecs.
	ReasonCodecUnavailable = "codec_unavailable"
)

// Source is what the policy needs to know about the input video.
type Source struct {
	Width, Height int
	BitDepth      int // 0 = unknown, treated as 8
	FPS           float64
	VFR           bool
	HDR           bool
}

// MaxHWDim is the largest side a hardware H.264 encoder is assumed to take.
// Above it the run uses software (plan §9 item 2).
const MaxHWDim = 4096

// Input is everything Choose looks at.
type Input struct {
	GOOS        string
	Mode        string // "", "none", "smart" or a backend name
	Prefer      string // PreferEfficiency (default) or PreferSpeed
	Intent      Intent
	Report      []hw.Status // empty until the probe has finished
	SoftwareSpd float64     // measured software speed at 1080p; 0 = unknown
	HWInUse     int         // hardware streams currently started
	MaxSessions int         // 0 = unlimited
	Degraded    map[string]bool
	Source      Source
	SegmentMS   uint64
	// ToneMap is the chain that passed the probe for each backend, keyed by
	// backend name; "software" holds the software-frame chain (plan §10).
	ToneMap map[string]ffargs.ToneMap
	Decode  bool   // decode and scale on the device too (HWDecode "on")
	Codec   string // output codec; "" is h264
	Burn    bool   // the stream burns in a subtitle, which needs software frames
}

// Decision is the encoder profile to use and why.
type Decision struct {
	Profile ffargs.Profile
	Reason  string
	ToneMap ffargs.ToneMap // HDR source: the chain to run; none = no chain (refused)
}

func software(reason string) Decision { return Decision{Reason: reason} }

// Choose applies plan §8 and §9 in order. HEVC and AV1 (backlog B8 P7) are
// hardware-only: the report is narrowed to the backends whose probe passed the
// codec, and anything that would end in software is ReasonCodecUnavailable.
func Choose(in Input) Decision {
	d := chooseCodec(in)
	if in.Source.HDR && !d.Profile.Hardware() && d.Reason != ReasonCodecUnavailable {
		// A software run tone-maps with the software chain, when one passed.
		d.ToneMap = in.ToneMap["software"]
	}
	return d
}

func chooseCodec(in Input) Decision {
	if in.Codec == "" || in.Codec == ffargs.CodecH264 {
		return choose(in)
	}
	var rep []hw.Status
	for _, s := range in.Report {
		if s.Profile.Backend != ffargs.BackendSoftware && s.Name != "software" && slices.Contains(s.Codecs, in.Codec) {
			rep = append(rep, s)
		}
	}
	in.Report = rep
	d := choose(in)
	if !d.Profile.Hardware() {
		return Decision{Reason: ReasonCodecUnavailable}
	}
	d.Profile.Codec = in.Codec
	return d
}

func choose(in Input) Decision {
	if in.Mode == "" || in.Mode == "none" {
		return software(ReasonOff)
	}
	if len(in.Report) == 0 {
		return software(ReasonProbePending)
	}

	var st hw.Status
	if in.Mode == "smart" {
		var ok bool
		if st, ok = hw.Smart(in.GOOS, in.Report); !ok {
			return software(ReasonSmartNone)
		}
	} else {
		var ok bool
		if st, ok = find(in.Report, in.Mode); !ok || !st.Usable {
			return software(ReasonUnusable)
		}
	}
	b := ffargs.Backend(st.Name)
	if in.Degraded[string(b)] {
		return software(ReasonDegraded)
	}
	if in.Source.Width > MaxHWDim || in.Source.Height > MaxHWDim || in.Source.BitDepth > 10 {
		return software(ReasonSource)
	}
	if !gridOK(st, in.Source, in.SegmentMS) {
		return software(ReasonGrid)
	}
	tm := ffargs.ToneMapNone
	if in.Source.HDR {
		tm = in.ToneMap[string(b)]
		fullOK := in.Decode && !in.Burn && b == ffargs.BackendVideoToolbox
		if tm == ffargs.ToneMapNone || (in.Burn && tm.HardwareOutput()) || (tm.NeedsFull() && !fullOK) {
			return software(ReasonHDR)
		}
	}
	if in.MaxSessions > 0 && in.HWInUse >= in.MaxSessions {
		return software(ReasonMaxSessions)
	}

	hwProfile := st.Profile
	if hwProfile.Backend == ffargs.BackendSoftware {
		hwProfile = ffargs.Profile{Backend: b}
	}
	// Full mode (plan §6.4): VideoToolbox decodes and scales on the device.
	// A software tone-map chain needs software frames, so it rules Full out.
	hwProfile.Full = in.Decode && !in.Burn && b == ffargs.BackendVideoToolbox &&
		(tm == ffargs.ToneMapNone || tm.NeedsFull())
	if in.Intent == IntentBulk || in.Prefer == PreferSpeed {
		// Fast stream (plan §8.1): whichever encoder the probe measured
		// quickest, which can be software.
		if in.SoftwareSpd > 0 && in.SoftwareSpd >= st.Speed {
			return software(ReasonFastSoftware)
		}
		return Decision{Profile: hwProfile, Reason: ReasonFast, ToneMap: tm}
	}
	return Decision{Profile: hwProfile, Reason: ReasonHardware, ToneMap: tm}
}

func find(r []hw.Status, name string) (hw.Status, bool) {
	for _, s := range r {
		if s.Name == name {
			return s, true
		}
	}
	return hw.Status{}, false
}

// gridOK is plan §6.2: a backend on strategy F is always exact; one limited to a
// fixed GOP (strategy G) needs a constant frame rate where D x fps is a whole
// number of frames.
func gridOK(st hw.Status, src Source, segMS uint64) bool {
	if !st.FixedGOP {
		return true
	}
	if src.VFR || src.FPS <= 0 {
		return false
	}
	frames := src.FPS * float64(segMS) / 1000
	r := frames - float64(int64(frames+0.5))
	if r < 0 {
		r = -r
	}
	return r < 1e-6
}

// Health counts hardware failures per backend and marks a backend degraded
// after Limit failures within Window, for Cooldown (plan §9: 3 in 5 minutes,
// then 10 minutes). It is safe to use from one goroutine at a time; the manager
// calls it under its own lock.
type Health struct {
	Limit    int
	Window   time.Duration
	Cooldown time.Duration
	fails    map[string][]time.Time
	until    map[string]time.Time
}

// NewHealth returns a Health with the plan's numbers.
func NewHealth() *Health {
	return &Health{Limit: 3, Window: 5 * time.Minute, Cooldown: 10 * time.Minute,
		fails: map[string][]time.Time{}, until: map[string]time.Time{}}
}

// Fail records a failure of backend at now.
func (h *Health) Fail(backend string, now time.Time) {
	keep := h.fails[backend][:0]
	for _, t := range h.fails[backend] {
		if now.Sub(t) < h.Window {
			keep = append(keep, t)
		}
	}
	keep = append(keep, now)
	h.fails[backend] = keep
	if len(keep) >= h.Limit {
		h.until[backend] = now.Add(h.Cooldown)
		h.fails[backend] = nil
	}
}

// Degraded lists the backends that are degraded at now.
func (h *Health) Degraded(now time.Time) map[string]bool {
	out := map[string]bool{}
	for b, t := range h.until {
		if now.Before(t) {
			out[b] = true
		}
	}
	return out
}
