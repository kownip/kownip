package main

import (
	"context"
	"flag"
	"fmt"
	"io"
	"strings"
	"time"

	"github.com/kownip/vod"
)

// hwtestMain is `vod hwtest`: probe the hardware encoders of this host and print
// a table that can be pasted into an issue (backlog B8, plan §11.2). It returns
// the process exit code: 0 when every probed backend passed, 1 when one failed,
// 2 for a usage or ffmpeg error.
func hwtestMain(args []string, out, errOut io.Writer) int {
	fs := flag.NewFlagSet("hwtest", flag.ContinueOnError)
	fs.SetOutput(errOut)
	ffmpeg := fs.String("ffmpeg", "ffmpeg", "ffmpeg binary (a bare name is resolved through PATH)")
	backend := fs.String("hwaccel", "", "backend to test (default: every candidate of this OS)")
	device := fs.String("hwaccel-device", "", "device, e.g. /dev/dri/renderD128 or a CUDA index")
	if err := fs.Parse(args); err != nil {
		return 2
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Minute)
	defer cancel()
	rep, err := vod.HWTest(ctx, *ffmpeg, *backend, *device)
	if err != nil {
		fmt.Fprintln(errOut, err)
		return 2
	}
	fmt.Fprint(out, formatHWReport(rep))
	for _, b := range rep.Backends {
		if !b.Usable {
			return 1
		}
	}
	return 0
}

// formatHWReport renders the report as plain text.
func formatHWReport(r vod.HWTestReport) string {
	s := fmt.Sprintf("vod hwtest  %s/%s\n%s\n\n", r.OS, r.Arch, r.FFmpeg)
	s += fmt.Sprintf("%-14s %-7s %-12s %-18s %8s %8s  %s\n", "backend", "usable", "tier", "reason", "speed", "first", "codecs")
	for _, b := range r.Backends {
		tier := "A"
		if b.Experimental {
			tier = "experimental"
		}
		s += fmt.Sprintf("%-14s %-7v %-12s %-18s %7.1fx %7.2fs  %s\n", b.Name, b.Usable, tier, b.Reason, b.Speed, b.FirstSegment,
			strings.Join(b.Codecs, ","))
		if b.Detail != "" {
			s += "    " + b.Detail + "\n"
		}
	}
	if len(r.ToneMaps) > 0 {
		s += fmt.Sprintf("\n%-24s %-7s %s\n", "tone-map chain", "usable", "reason")
		for _, t := range r.ToneMaps {
			s += fmt.Sprintf("%-24s %-7v %s\n", t.Chain, t.Usable, t.Reason)
		}
	}
	return s
}
