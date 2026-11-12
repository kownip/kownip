package app

import (
	"time"

	"github.com/kownip/moss/internal/platform/metrics"
	"github.com/kownip/moss/internal/platform/tasks"
	"github.com/kownip/moss/internal/playback/mediabytes"
	"github.com/kownip/moss/internal/vodengine"
)

// taskBuckets are task duration and queue wait bounds in seconds. A walk of a
// big library runs for many minutes and a background task can wait for hours.
var taskBuckets = []float64{0.01, 0.1, 0.5, 1, 5, 15, 60, 300, 900, 3600, 21600}

// recordTasks registers the task metrics fed by the scheduler's hooks: attempts
// by kind and outcome, how long they ran, and how long each waited in the queue.
// The lane gauges need the scheduler itself; see registerLaneGauges.
func recordTasks(reg *metrics.Registry) (onStart func(kind string, wait time.Duration), onFinish func(kind, outcome string, took time.Duration)) {
	total := reg.NewCounterVec("moss_tasks_total", "Task attempts ended, by kind and outcome.", "kind", "outcome")
	duration := reg.NewHistogramVec("moss_task_duration_seconds", "Task attempt duration in seconds, by kind.", taskBuckets, "kind")
	wait := reg.NewHistogramVec("moss_task_queue_wait_seconds", "Time a task waited from eligible to started, in seconds, by kind.", taskBuckets, "kind")
	return func(kind string, w time.Duration) {
			wait.WithLabelValues(kind).Observe(w.Seconds())
		}, func(kind, outcome string, took time.Duration) {
			total.WithLabelValues(kind, outcome).Inc()
			duration.WithLabelValues(kind).Observe(took.Seconds())
		}
}

// registerLaneGauges registers the lanes' slots in use and their capacity,
// read from the scheduler at each scrape.
func registerLaneGauges(reg *metrics.Registry, sched *tasks.Scheduler) {
	lane := func(pick func(tasks.LaneStat) int) func() map[string]float64 {
		return func() map[string]float64 {
			out := map[string]float64{}
			for _, l := range sched.Lanes() {
				out[l.Name] = float64(pick(l))
			}
			return out
		}
	}
	reg.NewGaugeFunc("moss_task_lane_used", "Task slots in use, by lane.", "lane", lane(func(l tasks.LaneStat) int { return l.Used }))
	reg.NewGaugeFunc("moss_task_lane_capacity", "Task slots available, by lane.", "lane", lane(func(l tasks.LaneStat) int { return l.Capacity }))
}

// recordTranscodes registers the transcode metrics and returns two feeders.
// onTranscode is installed on the engine, wrapped with the activity recorder's
// and the admission limiter's hooks. rejected counts a start that moss's own
// admission cap refuses before it reaches vod, so no engine hook reports it.
func recordTranscodes(reg *metrics.Registry) (onTranscode func(vodengine.TranscodeEvent), rejected func()) {
	active := reg.NewGauge("moss_transcodes_active", "Transcode runs active in vod.")
	rejections := reg.NewCounterVec("moss_transcode_rejections_total", "Transcode requests refused by an admission cap.")
	failures := reg.NewCounterVec("moss_transcode_failures_total", "Transcode runs that ended with an error.")

	runs := reg.NewCounterVec("moss_transcode_runs_total", "Transcode runs started, by encoder (software or a hardware backend).", "encoder")

	countRejection := func() { rejections.WithLabelValues().Inc() }
	return func(e vodengine.TranscodeEvent) {
		// Every event carries the runs alive after it, so the gauge needs no
		// counting of its own.
		active.Set(int64(e.Running))
		if e.Kind == "start" {
			enc := e.Encoder
			if enc == "" {
				enc = "software"
			}
			runs.WithLabelValues(enc).Inc()
		}
		if e.Kind == "reject" {
			countRejection()
		}
		if e.Kind == "end" && e.Err != nil {
			failures.WithLabelValues().Inc()
		}
	}, countRejection
}

// recordMediaBytes registers moss_media_bytes_sent_total and returns the counter
// the /video/ handler writes through. Every byte added to the counter is also
// added to the metric, so the two never disagree.
func recordMediaBytes(reg *metrics.Registry) *mediabytes.Counter {
	sent := reg.NewCounterVec("moss_media_bytes_sent_total", "Media bytes written to clients on /video/.")
	return mediabytes.New(sent.WithLabelValues().Add)
}

// recordProcessCPU registers moss_process_cpu_seconds_total and returns the
// setter the metrics history sampler feeds with the cumulative CPU of the
// moss process tree. The value moves once per sample, every 10 s.
func recordProcessCPU(reg *metrics.Registry) func(time.Duration) {
	cpuSeconds := reg.NewFloatCounter("moss_process_cpu_seconds_total", "CPU seconds used by the moss process and its live child processes.")
	return func(total time.Duration) { cpuSeconds.Set(total.Seconds()) }
}
