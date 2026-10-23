//go:build unix

package proc

import (
	"errors"
	"fmt"
	"os"
	"os/exec"
	"syscall"
)

// CanPause reports whether Pause and Resume work on this platform.
const CanPause bool = true

// deathSignal is replaced on Linux by proc_linux.go. It is a variable so that
// this file needs no per-OS copy for the other Unix systems.
var deathSignal = func(*syscall.SysProcAttr) {}

func configure(cmd *exec.Cmd) {
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	deathSignal(cmd.SysProcAttr)
}

func terminate(pid int) error   { return signalGroup(pid, syscall.SIGTERM) }
func forceKill(pid int) error   { return signalGroup(pid, syscall.SIGKILL) }
func pauseGroup(pid int) error  { return signalGroup(pid, syscall.SIGSTOP) }
func resumeGroup(pid int) error { return signalGroup(pid, syscall.SIGCONT) }

// signalGroup maps ESRCH to os.ErrProcessDone so that callers racing with an
// exit can tell it apart from a real failure.
func signalGroup(pid int, sig syscall.Signal) error {
	err := syscall.Kill(-pid, sig)
	if errors.Is(err, syscall.ESRCH) {
		return os.ErrProcessDone
	}
	if err != nil {
		return fmt.Errorf("signal group %d with %v: %w", pid, sig, err)
	}
	return nil
}
