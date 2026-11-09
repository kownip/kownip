package jobsapi

import "time"

// SetHeartbeatForTest shortens the keepalive interval; the returned func restores it.
func SetHeartbeatForTest(d time.Duration) func() {
	old := logHeartbeat
	logHeartbeat = d
	return func() { logHeartbeat = old }
}

// SetPollForTest shortens how often a job log stream looks for stored lines.
func SetPollForTest(d time.Duration) func() {
	old := logPoll
	logPoll = d
	return func() { logPoll = old }
}
