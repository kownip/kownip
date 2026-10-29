package server

import (
	"math"
	"net/http"
	"net/url"
	"time"

	"github.com/kownip/moss/internal/admin/metricshistory"
	"github.com/kownip/moss/internal/platform/api"
)

// historyTick is the 10 s slot a time falls in, as the real ring keys them.
const historyTick = int64(metricshistory.Interval / time.Second)

// historyPointJSON mirrors the sample object of GET /api/v1/admin/metrics.
type historyPointJSON struct {
	Time time.Time      `json:"time"`
	CPU  historyCPUJSON `json:"cpu"`
	Net  historyNetJSON `json:"net"`
}

type historyCPUJSON struct {
	ProcessPct float64  `json:"process_pct"`
	HostPct    *float64 `json:"host_pct,omitempty"`
}

type historyNetJSON struct {
	OutBytesPerS float64 `json:"out_bytes_per_s"`
}

// historyReading is one synthetic sample before it is averaged into a bucket.
type historyReading struct {
	process, host, out float64
}

// syntheticReading is the fake reading of one 10 s slot. The curves are sums
// of sines over the slot number, so a request for the same slot always gets
// the same value, and a slot every so often is missing, as a real gap would be.
func syntheticReading(tick int64) (historyReading, bool) {
	if tick%173 == 0 {
		return historyReading{}, false
	}
	t := float64(tick)
	host := 40 + 20*math.Sin(t/151)
	return historyReading{
		process: 35 + 25*math.Sin(t/97) + 5*math.Sin(t/13),
		host:    math.Min(math.Max(host, 0), 100),
		out:     math.Max(0, 2.5e6*(1+math.Sin(t/181))),
	}, true
}

// metricsHistory answers GET /api/v1/admin/metrics with the same window and
// step rules as the real handler, over a synthetic series.
func (s *Server) metricsHistory(w http.ResponseWriter, r *http.Request) error {
	values, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	q, err := metricshistory.ParseQuery(values)
	if err != nil {
		return err
	}

	now := time.Now().UTC()
	perBucket := int64(q.Step/time.Second) / historyTick
	buckets := int64(q.Window / q.Step)
	last := now.Unix() / historyTick
	first := last - buckets*perBucket + 1

	samples := make([]*historyPointJSON, 0, buckets)
	for b := int64(0); b < buckets; b++ {
		var n int
		var sum historyReading
		for tick := first + b*perBucket; tick < first+(b+1)*perBucket; tick++ {
			reading, ok := syntheticReading(tick)
			if !ok {
				continue
			}
			n++
			sum.process += reading.process
			sum.host += reading.host
			sum.out += reading.out
		}
		if n == 0 {
			samples = append(samples, nil)
			continue
		}
		at := time.Unix((first+(b+1)*perBucket-1)*historyTick, 0).UTC()
		host := sum.host / float64(n)
		samples = append(samples, &historyPointJSON{
			Time: at,
			CPU:  historyCPUJSON{ProcessPct: sum.process / float64(n), HostPct: &host},
			Net:  historyNetJSON{OutBytesPerS: sum.out / float64(n)},
		})
	}

	api.WriteJSON(w, http.StatusOK, map[string]any{
		"window_s": int64(q.Window / time.Second),
		"step_s":   int64(q.Step / time.Second),
		"samples":  samples,
	})
	return nil
}
