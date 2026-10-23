//go:build linux

package proc

import "syscall"

// Pdeathsig makes the kernel kill ffmpeg if vod dies without calling Stop or
// Close, so a crash does not leave an encoder running. The signal is tied to
// the thread that started the child, not to the process as a whole, so it
// fires only if that thread exits.
func init() {
	deathSignal = func(attr *syscall.SysProcAttr) {
		attr.Pdeathsig = syscall.SIGKILL
	}
}
