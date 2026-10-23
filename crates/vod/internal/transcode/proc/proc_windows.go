//go:build windows

package proc

import (
	"os"
	"os/exec"
)

// CanPause is false here: there is no SIGSTOP, so Pause reports
// ErrPauseUnsupported and the session manager stops the run instead.
const CanPause bool = false

// configure does nothing: there are no process groups in this build, so Stop
// kills the leader only.
func configure(*exec.Cmd) {}

// terminate kills at once, because Windows has no SIGTERM that a console
// process can handle here. The grace period in Stop is therefore not used.
func terminate(pid int) error { return forceKill(pid) }

func forceKill(pid int) error {
	p, err := os.FindProcess(pid)
	if err != nil {
		return err
	}
	defer p.Release()
	return p.Kill()
}

func pauseGroup(int) error  { return ErrPauseUnsupported }
func resumeGroup(int) error { return ErrPauseUnsupported }
