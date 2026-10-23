// Package proc starts one ffmpeg process and controls it: stop with a grace
// period, pause and resume, and the tail of its stderr. The session manager
// sees only the Starter and Process interfaces, so its tests can substitute a
// fake process.
//
// Why a process group: ffmpeg can run helpers of its own, and a signal sent to
// the leader alone would leave them running after vod has stopped the job. On
// Unix every signal goes to the group. Windows has no equivalent here, so Stop
// there kills the leader only.
package proc

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"sync"
	"time"
)

// ErrPauseUnsupported is returned by Pause and Resume where SIGSTOP and SIGCONT
// do not exist. The session manager reads it as "stop the run instead".
var ErrPauseUnsupported = errors.New("proc: pause not supported on this platform")

// Starter launches a process. The interface exists so that the session manager
// can be tested without ffmpeg.
type Starter interface {
	Start(ctx context.Context, argv []string, dir string) (Process, error)
}

// Process is one running child. Wait may be called from several goroutines.
type Process interface {
	// Wait returns once the process has exited. Later calls return the same error.
	Wait() error
	// Stop sends SIGTERM to the process group and SIGKILL after grace if the
	// process is still running. It returns once the process has been reaped.
	Stop(grace time.Duration) error
	Pause() error
	Resume() error
	// StderrTail returns the last 8 KiB of stderr.
	StderrTail() string
	Pid() int
}

const tailSize = 8 << 10

// waitDelay bounds how long Wait keeps copying stderr after the leader exits.
// A grandchild that outlives the leader and still holds the pipe would
// otherwise keep Wait, and therefore Stop, blocked.
const waitDelay = 2 * time.Second

// ExecStarter returns the Starter that runs real processes.
func ExecStarter() Starter { return execStarter{} }

type execStarter struct{}

func (execStarter) Start(ctx context.Context, argv []string, dir string) (Process, error) {
	if len(argv) == 0 {
		return nil, errors.New("proc: empty argv")
	}
	cmd := exec.CommandContext(ctx, argv[0], argv[1:]...)
	cmd.Dir = dir
	// A nil stdin is /dev/null and a nil stdout is discarded. ffmpeg also gets
	// -nostdin, so it never waits on a read that cannot be answered.
	cmd.WaitDelay = waitDelay
	configure(cmd)
	cmd.Cancel = func() error {
		// Cancellation kills the group at once; there is no grace on this path.
		err := forceKill(cmd.Process.Pid)
		if errors.Is(err, os.ErrProcessDone) {
			return nil
		}
		return err
	}
	tail := &tailWriter{}
	cmd.Stderr = tail
	if err := cmd.Start(); err != nil {
		return nil, fmt.Errorf("proc: start %s: %w", argv[0], err)
	}
	p := &process{pid: cmd.Process.Pid, done: make(chan struct{}), stderr: tail}
	go func() {
		p.err = cmd.Wait()
		close(p.done)
	}()
	return p, nil
}

type process struct {
	pid    int
	done   chan struct{} // closed after err is set and the process is reaped
	err    error
	stderr *tailWriter

	mu     sync.Mutex
	paused bool
}

func (p *process) Wait() error {
	<-p.done
	return p.err
}

func (p *process) Stop(grace time.Duration) error {
	if p.exited() {
		// Nothing to stop. Once the leader is reaped its pid, and so its group
		// id, may be reused, so no signal is sent.
		return nil
	}
	p.mu.Lock()
	if p.paused {
		// A stopped process cannot run its SIGTERM handler, so wake it first.
		if err := resumeGroup(p.pid); err != nil && !errors.Is(err, os.ErrProcessDone) {
			p.mu.Unlock()
			return fmt.Errorf("proc: resume pid %d before stop: %w", p.pid, err)
		}
		p.paused = false
	}
	err := terminate(p.pid)
	p.mu.Unlock()
	if err != nil && !errors.Is(err, os.ErrProcessDone) {
		return fmt.Errorf("proc: terminate pid %d: %w", p.pid, err)
	}

	timer := time.NewTimer(grace)
	defer timer.Stop()
	select {
	case <-p.done:
		return nil
	case <-timer.C:
	}
	// SIGKILL works on a stopped process too, so no SIGCONT is needed here.
	if err := forceKill(p.pid); err != nil && !errors.Is(err, os.ErrProcessDone) {
		return fmt.Errorf("proc: kill pid %d: %w", p.pid, err)
	}
	<-p.done
	return nil
}

func (p *process) Pause() error {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.paused || p.exited() {
		return nil
	}
	if err := pauseGroup(p.pid); err != nil {
		if errors.Is(err, os.ErrProcessDone) {
			return nil
		}
		return fmt.Errorf("proc: pause pid %d: %w", p.pid, err)
	}
	p.paused = true
	return nil
}

func (p *process) Resume() error {
	p.mu.Lock()
	defer p.mu.Unlock()
	if !p.paused {
		return nil
	}
	if err := resumeGroup(p.pid); err != nil {
		if errors.Is(err, os.ErrProcessDone) {
			p.paused = false
			return nil
		}
		return fmt.Errorf("proc: resume pid %d: %w", p.pid, err)
	}
	p.paused = false
	return nil
}

func (p *process) StderrTail() string { return p.stderr.String() }

func (p *process) Pid() int { return p.pid }

func (p *process) exited() bool {
	select {
	case <-p.done:
		return true
	default:
		return false
	}
}

// tailWriter keeps the last tailSize bytes written to it. It trims only once the
// buffer is twice that size, so a chatty encoder does not copy on every write.
type tailWriter struct {
	mu  sync.Mutex
	buf []byte
}

func (w *tailWriter) Write(b []byte) (int, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	w.buf = append(w.buf, b...)
	if len(w.buf) > 2*tailSize {
		w.buf = bytes.Clone(w.buf[len(w.buf)-tailSize:])
	}
	return len(b), nil
}

func (w *tailWriter) String() string {
	w.mu.Lock()
	defer w.mu.Unlock()
	buf := w.buf
	if len(buf) > tailSize {
		buf = buf[len(buf)-tailSize:]
	}
	return string(buf)
}
