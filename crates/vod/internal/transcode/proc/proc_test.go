package proc

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"testing"
	"time"
)

// helperFlag marks a child that should play the fake ffmpeg. It is passed as an
// argument rather than an environment variable: Starter has no env parameter,
// and an env var set in the test process would also flip the test process.
const helperFlag = "-proc-test-helper"

func TestMain(m *testing.M) {
	if len(os.Args) > 1 && os.Args[1] == helperFlag {
		runHelper(os.Args[2:])
		os.Exit(0)
	}
	os.Exit(m.Run())
}

// runHelper acts out one fake-ffmpeg behaviour. The modes that do not exit
// fall through to the sleep loop.
func runHelper(args []string) {
	switch args[0] {
	case "exit":
		code, _ := strconv.Atoi(args[1])
		fmt.Fprintln(os.Stderr, "fake ffmpeg: exiting")
		os.Exit(code)
	case "flood":
		n, _ := strconv.Atoi(args[1])
		os.Stderr.Write(bytes.Repeat([]byte("x"), n))
		fmt.Fprintln(os.Stderr, "END")
		os.Exit(0)
	case "ignore-term":
		signal.Ignore(syscall.SIGTERM)
		// The test waits for this line, so SIGTERM is not sent before the
		// handler is installed. Otherwise the default action would kill the
		// helper and the SIGKILL fallback would go untested.
		fmt.Fprintln(os.Stderr, "ready")
	case "handle-term":
		// Unlike ignore-term, this child runs a handler, so it needs SIGCONT
		// before it can act on SIGTERM. Darwin kills a stopped process on
		// SIGTERM anyway, so only a handler exposes a missing SIGCONT.
		term := make(chan os.Signal, 1)
		signal.Notify(term, syscall.SIGTERM)
		fmt.Fprintln(os.Stderr, "ready")
		<-term
		fmt.Fprintln(os.Stderr, "handled SIGTERM")
		os.Exit(0)
	case "grandchild":
		exe, err := os.Executable()
		if err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(2)
		}
		c := exec.Command(exe, helperFlag, "sleep")
		if err := c.Start(); err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(2)
		}
		// Rename so the reader never sees a partly written pid.
		if err := os.WriteFile(args[1]+".tmp", []byte(strconv.Itoa(c.Process.Pid)), 0o600); err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(2)
		}
		if err := os.Rename(args[1]+".tmp", args[1]); err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(2)
		}
	}
	for {
		time.Sleep(time.Hour)
	}
}

func helperArgv(t *testing.T, mode string, args ...string) []string {
	t.Helper()
	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	return append([]string{exe, helperFlag, mode}, args...)
}

func startArgv(t *testing.T, argv []string) Process {
	t.Helper()
	p, err := ExecStarter().Start(context.Background(), argv, t.TempDir())
	if err != nil {
		t.Fatalf("start %v: %v", argv[2:], err)
	}
	t.Cleanup(func() { _ = p.Stop(0) })
	return p
}

func startHelper(t *testing.T, mode string, args ...string) Process {
	t.Helper()
	return startArgv(t, helperArgv(t, mode, args...))
}

// waitWithin fails the test if the process has not exited within d.
func waitWithin(t *testing.T, p Process, d time.Duration) error {
	t.Helper()
	ch := make(chan error, 1)
	go func() { ch <- p.Wait() }()
	select {
	case err := <-ch:
		return err
	case <-time.After(d):
		t.Fatalf("process %d still running after %v", p.Pid(), d)
		return nil
	}
}

func waitFor(t *testing.T, d time.Duration, what string, ok func() bool) {
	t.Helper()
	deadline := time.Now().Add(d)
	for !ok() {
		if time.Now().After(deadline) {
			t.Fatalf("timed out after %v waiting for %s", d, what)
		}
		time.Sleep(10 * time.Millisecond)
	}
}

// alive reports whether pid still exists. A zombie counts as alive, so the
// caller must allow for reaping.
func alive(pid int) bool {
	p, err := os.FindProcess(pid)
	if err != nil {
		return false
	}
	defer p.Release()
	return p.Signal(syscall.Signal(0)) == nil
}

func TestNormalExit(t *testing.T) {
	p := startHelper(t, "exit", "0")
	if err := waitWithin(t, p, 10*time.Second); err != nil {
		t.Fatalf("Wait = %v, want nil", err)
	}
	if err := p.Wait(); err != nil {
		t.Fatalf("second Wait = %v, want the same nil", err)
	}
	if !strings.Contains(p.StderrTail(), "fake ffmpeg: exiting") {
		t.Fatalf("StderrTail = %q, want the helper's line", p.StderrTail())
	}
}

func TestNonZeroExit(t *testing.T) {
	p := startHelper(t, "exit", "3")
	err := waitWithin(t, p, 10*time.Second)
	var ee *exec.ExitError
	if !errors.As(err, &ee) || ee.ExitCode() != 3 {
		t.Fatalf("Wait = %v, want exit status 3", err)
	}
	if err2 := p.Wait(); err2 == nil || err2.Error() != err.Error() {
		t.Fatalf("second Wait = %v, want %v", err2, err)
	}
}

func TestStopSIGTERM(t *testing.T) {
	p := startHelper(t, "sleep")
	start := time.Now()
	if err := p.Stop(10 * time.Second); err != nil {
		t.Fatalf("Stop: %v", err)
	}
	// SIGTERM ends a plain process at once. Taking near the 10 s grace would
	// mean the signal was not delivered and only SIGKILL ended it.
	if d := time.Since(start); d > 5*time.Second {
		t.Fatalf("Stop took %v, want SIGTERM to end the process at once", d)
	}
	if err := waitWithin(t, p, time.Second); err == nil {
		t.Fatal("Wait = nil after Stop, want a signal exit")
	}
}

func TestStopFallsBackToSIGKILL(t *testing.T) {
	p := startHelper(t, "ignore-term")
	waitFor(t, 10*time.Second, "helper to ignore SIGTERM", func() bool {
		return strings.Contains(p.StderrTail(), "ready")
	})
	start := time.Now()
	if err := p.Stop(200 * time.Millisecond); err != nil {
		t.Fatalf("Stop: %v", err)
	}
	if d := time.Since(start); d < 200*time.Millisecond {
		t.Fatalf("Stop returned after %v, before the 200ms grace ended", d)
	}
	// Stop reaps the process before it returns, so Wait must not block.
	if err := waitWithin(t, p, time.Second); err == nil {
		t.Fatal("Wait = nil, want the process killed")
	}
	if alive(p.Pid()) {
		t.Fatalf("pid %d still exists after Stop", p.Pid())
	}
}

func TestPauseResume(t *testing.T) {
	p := startHelper(t, "sleep")
	err := p.Pause()
	if CanPause {
		if err != nil {
			t.Fatalf("Pause: %v", err)
		}
		if err := p.Resume(); err != nil {
			t.Fatalf("Resume: %v", err)
		}
	} else {
		if !errors.Is(err, ErrPauseUnsupported) {
			t.Fatalf("Pause = %v, want ErrPauseUnsupported", err)
		}
	}
	if err := p.Stop(time.Second); err != nil {
		t.Fatalf("Stop: %v", err)
	}
}

func TestStopWhilePaused(t *testing.T) {
	p := startHelper(t, "handle-term")
	waitFor(t, 10*time.Second, "helper to install its SIGTERM handler", func() bool {
		return strings.Contains(p.StderrTail(), "ready")
	})
	if CanPause {
		if err := p.Pause(); err != nil {
			t.Fatalf("Pause: %v", err)
		}
		// The handler cannot run while the process is stopped, so the SIGTERM
		// is only acted on after SIGCONT. Without SIGCONT the process would
		// survive until the 5 s SIGKILL, and the timing below tells the two apart.
		start := time.Now()
		if err := p.Stop(5 * time.Second); err != nil {
			t.Fatalf("Stop while paused: %v", err)
		}
		if d := time.Since(start); d >= 4*time.Second {
			t.Fatalf("Stop while paused took %v, want SIGCONT then SIGTERM to end it at once", d)
		}
		if !strings.Contains(p.StderrTail(), "handled SIGTERM") {
			t.Fatalf("StderrTail = %q, want the handler to have run", p.StderrTail())
		}
		if err := waitWithin(t, p, time.Second); err != nil {
			t.Fatalf("Wait = %v, want nil after the handler exits 0", err)
		}
	} else {
		if err := p.Pause(); !errors.Is(err, ErrPauseUnsupported) {
			t.Fatalf("Pause = %v, want ErrPauseUnsupported", err)
		}
		if err := p.Stop(time.Second); err != nil {
			t.Fatalf("Stop: %v", err)
		}
		if err := waitWithin(t, p, time.Second); err == nil {
			t.Fatal("Wait = nil after Stop, want a signal exit")
		}
	}
}

func TestStderrTailTruncation(t *testing.T) {
	p := startHelper(t, "flood", "20000")
	if err := waitWithin(t, p, 10*time.Second); err != nil {
		t.Fatalf("Wait = %v, want nil", err)
	}
	want := strings.Repeat("x", tailSize-len("END\n")) + "END\n"
	if got := p.StderrTail(); got != want {
		t.Fatalf("StderrTail is %d bytes, want the last %d bytes of output (%d bytes, ending in END)",
			len(got), tailSize, len(want))
	}
}

func TestGrandchildKilledWithGroup(t *testing.T) {
	pidFile := filepath.Join(t.TempDir(), "pid")
	p := startHelper(t, "grandchild", pidFile)
	var gpid int
	waitFor(t, 10*time.Second, "grandchild pid file", func() bool {
		b, err := os.ReadFile(pidFile)
		if err != nil {
			return false
		}
		n, err := strconv.Atoi(string(b))
		if err != nil {
			return false
		}
		gpid = n
		return true
	})
	if err := p.Stop(200 * time.Millisecond); err != nil {
		t.Fatalf("Stop: %v", err)
	}
	// The grandchild is reparented to init, which reaps it, so allow a moment.
	waitFor(t, 5*time.Second, fmt.Sprintf("grandchild %d to die", gpid), func() bool {
		return !alive(gpid)
	})
}

func TestContextCancelKills(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	p, err := ExecStarter().Start(ctx, helperArgv(t, "sleep"), t.TempDir())
	if err != nil {
		t.Fatalf("Start: %v", err)
	}
	t.Cleanup(func() { _ = p.Stop(0) })
	cancel()
	if err := waitWithin(t, p, 10*time.Second); err == nil {
		t.Fatal("Wait = nil after cancel, want the process killed")
	}
}
