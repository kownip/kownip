package tasks

// Lane names. A lane is a plain string; the dispatcher knows only sizes.
const (
	LaneWorkers = "workers" // total running tasks; every task holds it
	LaneDisk    = "disk"    // file I/O: walk and probe
	LaneCPU     = "cpu"     // CPU-heavy kinds
	LaneTMDB    = "tmdb"    // metadata tasks
)

// LaneSizes are the configured lane sizes (Q14); 0 means auto.
type LaneSizes struct {
	Workers, Disk, CPU, TMDB int
}

// Resolve applies the defaults for procs (runtime.GOMAXPROCS): workers
// max(4, procs), disk 4, cpu max(1, procs/2), tmdb 1. A lane absent from the
// result (a kind's private lane) is unlimited.
func (z LaneSizes) Resolve(procs int) map[string]int {
	or := func(v, auto int) int {
		if v > 0 {
			return v
		}
		return auto
	}
	return map[string]int{
		LaneWorkers: or(z.Workers, max(4, procs)),
		LaneDisk:    or(z.Disk, 4),
		LaneCPU:     or(z.CPU, max(1, procs/2)),
		LaneTMDB:    or(z.TMDB, 1),
	}
}

// Governor reports the capacity a lane has right now. configured is the lane's
// configured size. It is called with the scheduler's lock held, so it must be
// quick and must not call the scheduler.
type Governor interface {
	Capacity(lane string, configured int) int
}

// StaticGovernor is the stub governor: it returns the configured size (Q29).
type StaticGovernor struct{}

func (StaticGovernor) Capacity(_ string, configured int) int { return configured }
