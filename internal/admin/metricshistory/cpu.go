package metricshistory

import (
	"context"
	"fmt"
	"os"
	"time"

	"github.com/shirou/gopsutil/v4/cpu"
	"github.com/shirou/gopsutil/v4/process"
)

// gopsutilCPU reads CPU times from the operating system. The moss process
// alone would miss ffmpeg, which vod runs as a child and where most of the
// load sits, so the tree is walked from moss down.
type gopsutilCPU struct {
	pid int32
}

// NewCPU returns the CPU source for this process.
func NewCPU() CPUSource {
	return gopsutilCPU{pid: int32(os.Getpid())}
}

func (c gopsutilCPU) ProcessTree(ctx context.Context) (map[int32]time.Duration, error) {
	root, err := process.NewProcessWithContext(ctx, c.pid)
	if err != nil {
		return nil, fmt.Errorf("metricshistory: process: %w", err)
	}
	rootTimes, err := root.TimesWithContext(ctx)
	if err != nil {
		return nil, fmt.Errorf("metricshistory: process times: %w", err)
	}

	out := map[int32]time.Duration{root.Pid: seconds(rootTimes.User + rootTimes.System)}
	queue := []*process.Process{root}
	for len(queue) > 0 {
		p := queue[0]
		queue = queue[1:]
		// A child that exits mid-walk drops out of the sum; the error is not a
		// failure of the sample.
		children, _ := p.ChildrenWithContext(ctx)
		for _, child := range children {
			times, err := child.TimesWithContext(ctx)
			if err != nil {
				continue
			}
			out[child.Pid] = seconds(times.User + times.System)
			queue = append(queue, child)
		}
	}
	return out, nil
}

func (gopsutilCPU) Host(ctx context.Context) (idle, total time.Duration, err error) {
	stats, err := cpu.TimesWithContext(ctx, false)
	if err != nil {
		return 0, 0, fmt.Errorf("metricshistory: host cpu: %w", err)
	}
	if len(stats) == 0 {
		return 0, 0, fmt.Errorf("metricshistory: host cpu: no cpu reported")
	}
	// iowait is time the CPU sits idle waiting on disk, so it counts as idle.
	t := stats[0]
	return seconds(t.Idle + t.Iowait), seconds(t.Total()), nil
}

func seconds(s float64) time.Duration {
	return time.Duration(s * float64(time.Second))
}
