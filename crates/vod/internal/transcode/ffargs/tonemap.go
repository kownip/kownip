package ffargs

import "strings"

// ToneMap names an HDR to SDR chain (plan §10). The zero value is none. Each
// chain is a filter string that takes the decoded HDR frames (BT.2020, PQ or HLG,
// 10 bit) and produces SDR BT.709, and the same chain is what the probe test-runs
// on a PQ sample, so a build that lacks it is discovered before a stream needs it.
type ToneMap string

const (
	ToneMapNone    ToneMap = ""
	ToneMapZscale  ToneMap = "zscale"               // zscale + tonemap, software, needs libzimg
	ToneMapPlacebo ToneMap = "libplacebo"           // Vulkan
	ToneMapOpenCL  ToneMap = "tonemap_opencl"       // OpenCL device
	ToneMapVAAPI   ToneMap = "tonemap_vaapi"        // Intel VAAPI
	ToneMapQSV     ToneMap = "vpp_qsv"              // Intel QSV
	ToneMapVT      ToneMap = "tonemap_videotoolbox" // jellyfin-ffmpeg on macOS
)

// ToneMaps lists every chain, in the order a backend prefers them.
var ToneMaps = []ToneMap{ToneMapVT, ToneMapVAAPI, ToneMapQSV, ToneMapPlacebo, ToneMapOpenCL, ToneMapZscale}

// Filters are the ffmpeg filters the chain needs; Detect's Info.Filters says
// whether the binary has them.
func (t ToneMap) Filters() []string {
	switch t {
	case ToneMapZscale:
		return []string{"zscale", "tonemap"}
	case ToneMapPlacebo:
		return []string{"libplacebo"}
	case ToneMapOpenCL:
		return []string{"tonemap_opencl", "hwupload"}
	case ToneMapVAAPI:
		return []string{"tonemap_vaapi"}
	case ToneMapQSV:
		return []string{"vpp_qsv"}
	case ToneMapVT:
		return []string{"tonemap_videotoolbox"}
	}
	return nil
}

// Available reports whether the build has every filter of the chain.
func (t ToneMap) Available(info Info) bool {
	if t == ToneMapNone {
		return false
	}
	for _, f := range t.Filters() {
		if !info.Filters[f] {
			return false
		}
	}
	return true
}

// Fits reports whether the chain can feed encoder backend b. The device chains
// belong to one backend because their frames stay on that device.
func (t ToneMap) Fits(b Backend) bool {
	switch t {
	case ToneMapVT:
		return b == BackendVideoToolbox
	case ToneMapVAAPI:
		return b == BackendVAAPI
	case ToneMapQSV:
		return b == BackendQSV
	}
	return true
}

// HardwareOutput reports whether the chain leaves frames on the device, in
// which case the encoder's own pixel filter and upload are skipped.
func (t ToneMap) HardwareOutput() bool {
	return t == ToneMapVAAPI || t == ToneMapQSV || t == ToneMapVT
}

// NeedsFull reports whether the chain only works on decoded device frames.
func (t ToneMap) NeedsFull() bool { return t == ToneMapVT }

func (t ToneMap) initArgs() []string {
	if t == ToneMapOpenCL {
		return []string{"-init_hw_device", "opencl=ocl", "-filter_hw_device", "ocl"}
	}
	return nil
}

// chain is the filter string from the decoded frames to SDR BT.709.
func (t ToneMap) chain() string {
	const sdr = "p=bt709:t=bt709:m=bt709"
	switch t {
	case ToneMapZscale:
		return strings.Join([]string{
			"zscale=t=linear:npl=100", "format=gbrpf32le", "zscale=p=bt709",
			"tonemap=tonemap=mobius:desat=0", "zscale=t=bt709:m=bt709:r=tv", "format=yuv420p"}, ",")
	case ToneMapPlacebo:
		return "libplacebo=tonemapping=bt.2390:colorspace=bt709:color_primaries=bt709:color_trc=bt709:format=yuv420p"
	case ToneMapOpenCL:
		return "format=p010le,hwupload,tonemap_opencl=tonemap=bt2390:format=nv12:" + sdr + ",hwdownload,format=nv12"
	case ToneMapVAAPI:
		return "format=p010le,hwupload,tonemap_vaapi=format=nv12:" + sdr
	case ToneMapQSV:
		return "format=p010le,hwupload=extra_hw_frames=64,vpp_qsv=tonemap=1:format=nv12"
	case ToneMapVT:
		return "tonemap_videotoolbox=format=nv12:" + sdr
	}
	return ""
}

// ToneMapChain exposes the filter string for the probe, which runs it on a
// generated sample.
func ToneMapChain(t ToneMap) string { return t.chain() }

// ToneMapInit exposes the device arguments the chain needs.
func ToneMapInit(t ToneMap) []string { return t.initArgs() }

// ToneMapProbeArgs is the argv of the probe of chain tm (plan §10): a generated
// PQ sample (BT.2020, SMPTE 2084, 10 bit) goes through the chain and a luma
// statistic is written to statsFile. tm "" is the control run: the same sample
// with its colour tags dropped and no conversion, which is what a chain that
// only relabels the stream produces.
func ToneMapProbeArgs(ffmpeg string, tm ToneMap, enc Profile, sample, statsFile string) []string {
	enc.Full = false
	argv := []string{ffmpeg, "-hide_banner", "-nostdin", "-loglevel", "error", "-y"}
	argv = append(argv, enc.initArgs()...)
	argv = append(argv, tm.initArgs()...)
	if tm == ToneMapVT {
		argv = append(argv, "-init_hw_device", "videotoolbox=vt", "-filter_hw_device", "vt")
	}
	chain := tm.chain()
	switch {
	case tm == ToneMapNone:
		chain = "format=yuv420p"
	case tm == ToneMapVT:
		chain = "format=p010le,hwupload," + chain + ",hwdownload,format=nv12"
	case tm.HardwareOutput():
		chain += ",hwdownload,format=nv12"
	}
	in := []string{"-f", "lavfi", "-i",
		"testsrc2=size=1280x720:rate=25,format=yuv420p10le,setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc:range=tv"}
	if sample != "" {
		in = []string{"-i", sample}
	}
	argv = append(argv, in...)
	argv = append(argv,
		"-t", "1", "-vf", chain+",signalstats,metadata=print:key=lavfi.signalstats.YAVG:file="+statsFile,
		"-f", "null", "-")
	return argv
}

// ToneMapSampleArgs is the argv that writes the probe's HDR10 sample to path: the
// same PQ pattern as the lavfi source, encoded with the static metadata (mastering
// display and light levels) a real HDR10 stream carries. The VAAPI chain refuses
// frames without it ("No mastering display data from input"), so a chain that
// needs it is probed on this file, not on bare lavfi frames. It needs libx265.
func ToneMapSampleArgs(ffmpeg, path string) []string {
	return []string{ffmpeg, "-hide_banner", "-nostdin", "-loglevel", "error", "-y",
		"-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=25,format=yuv420p10le,setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc:range=tv",
		"-t", "1", "-c:v", "libx265", "-pix_fmt", "yuv420p10le",
		"-x265-params", "log-level=error:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:hdr10=1:repeat-headers=1:" +
			"master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,1):max-cll=1000,400",
		"-f", "matroska", path}
}
