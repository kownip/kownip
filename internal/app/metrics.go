package app

import (
	"github.com/kownip/moss/internal/catalog/scan"
	"github.com/kownip/moss/internal/platform/jobs"
	"github.com/kownip/moss/internal/platform/metrics"
)

// jobBuckets are job duration bounds in seconds. Scans of large libraries run
// for minutes, so the top bucket is an hour.
var jobBuckets = []float64{0.1, 0.5, 1, 5, 15, 60, 300, 900, 3600}

// scanOutcomes are the scan.Result counts moss_scan_files_total reports.
var scanOutcomes = []string{"added", "updated", "unchanged", "restored", "removed", "purged", "failed"}

// recordJobs registers the job metrics and returns the runner's OnFinish hook,
// which counts every finished job by kind and state, times it, and adds up the
// files a scan saw by outcome.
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
		duration.WithLabelValues(j.Kind).Observe(j.FinishedAt.Sub(j.StartedAt).Seconds())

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
