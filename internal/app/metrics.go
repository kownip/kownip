package app

import (
	"time"

	"github.com/kownip/moss/internal/catalog/scan"
	"github.com/kownip/moss/internal/platform/jobs"
	"github.com/kownip/moss/internal/platform/metrics"
	"github.com/kownip/moss/internal/playback/mediabytes"
	"github.com/kownip/moss/internal/vodengine"
)

// jobBuckets are job duration bounds in seconds. Scans of large libraries run
// for minutes, so the top bucket is an hour.
var jobBuckets = []float64{0.1, 0.5, 1, 5, 15, 60, 300, 900, 3600}

// scanOutcomes are the scan.Result counts moss_scan_files_total reports.
var scanOutcomes = []string{"added", "updated", "unchanged", "restored", "removed", "purged", "failed"}

// recordJobs registers the job metrics and returns the runner's OnFinish hook,
// which counts every finished job by kind and state, times it, and adds up the
// files a scan saw by outcome. Paused jobs are not finished and never reach the
// hook, so the state label carries only completed, failed and canceled.
func recordJobs(reg *metrics.Registry) func(jobs.Job) {
	finished := reg.NewCounterVec("moss_jobs_total", "Background jobs finished, by kind and final state.", "kind", "state")
	duration := reg.NewHistogramVec("moss_job_duration_seconds", "Background job duration in seconds, by kind.", jobBuckets, "kind")
	scanFiles := reg.NewCounterVec("moss_scan_files_total", "Files seen by library scans, by outcome.", "outcome")
	// Create every outcome up front so each shows as 0 before the first scan.
	for _, outcome := range scanOutcomes {
		scanFiles.WithLabelValues(outcome)
	}

	return func(j jobs.Job) {
		finished.WithLabelValues(j.Kind, string(j.State)).Inc()
		// A job canceled while queued never started, so it has no duration.
		if !j.StartedAt.IsZero() {
			duration.WithLabelValues(j.Kind).Observe(j.FinishedAt.Sub(j.StartedAt).Seconds())
		}

		// A failed scan keeps the counts it reached, so they are recorded too.
		res, ok := j.Result.(scan.Result)
		if !ok || j.Kind != scan.Kind {
			return
		}
		counts := map[string]int{
			"added": res.Added, "updated": res.Updated, "unchanged": res.Unchanged,
			"restored": res.Restored, "removed": res.Removed, "purged": res.Purged,
			"failed": len(res.Failed),
		}
		for _, outcome := range scanOutcomes {
			scanFiles.WithLabelValues(outcome).Add(uint64(counts[outcome]))
		}
	}
}

// recordTranscodes registers the transcode metrics and returns two feeders.
// onTranscode is installed on the engine, wrapped with the activity recorder's
// and the admission limiter's hooks. rejected counts a start that moss's own
// admission cap refuses before it reaches vod, so no engine hook reports it.
func recordTranscodes(reg *metrics.Registry) (onTranscode func(vodengine.TranscodeEvent), rejected func()) {
	active := reg.NewGauge("moss_transcodes_active", "Transcode runs active in vod.")
	rejections := reg.NewCounterVec("moss_transcode_rejections_total", "Transcode requests refused by an admission cap.")
	failures := reg.NewCounterVec("moss_transcode_failures_total", "Transcode runs that ended with an error.")

	countRejection := func() { rejections.WithLabelValues().Inc() }
	return func(e vodengine.TranscodeEvent) {
		// Every event carries the runs alive after it, so the gauge needs no
		// counting of its own.
		active.Set(int64(e.Running))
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
