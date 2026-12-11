//! Runs a short-lived child process (an ffmpeg probe, an ffprobe check) to its
//! end and collects its output, without polling.

use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustix::process::{waitid, Pid, WaitId, WaitIdOptions};

use super::proc::force_kill;
use crate::context::Context;
use crate::error::Error;

/// How long the output may stay open after the child has exited or was killed.
/// A grandchild can hold the pipes for longer than the child lives.
const OUTPUT_LIMIT_EXITED: Duration = Duration::from_secs(5);
const OUTPUT_LIMIT_KILLED: Duration = Duration::from_secs(1);

pub(crate) struct Finished {
    pub status: ExitStatus,
    /// Why the child was killed: `ctx.err()`. `None` when it ended by itself.
    pub stopped: Option<Error>,
    pub stdout: io::Result<Vec<u8>>,
    pub stderr: io::Result<Vec<u8>>,
}

#[derive(Default)]
struct State {
    exited: bool,
    cancelled: bool,
}

/// Runs `cmd` until it exits, `ctx` is cancelled or the deadline of `ctx`
/// passes. In the last two cases the whole process group is killed. The streams
/// that `cmd` pipes are collected; `Err` means that the child could not be
/// started or waited for.
pub(crate) fn run_child(ctx: &Context, cmd: &mut Command) -> io::Result<Finished> {
    // Its own group, so that a kill reaches the helpers of the child. Such a
    // group is in the background of a terminal, where a read from stdin would
    // stop the child, so it gets no stdin.
    cmd.process_group(0);
    cmd.stdin(Stdio::null());
    let mut child = cmd.spawn()?;
    let pid = child.id() as i32;

    let state = Arc::new((Mutex::new(State::default()), Condvar::new()));
    let (output, waiter) = match start_threads(&mut child, &state) {
        Ok(started) => started,
        Err(err) => {
            let _ = force_kill(pid);
            let _ = child.wait();
            return Err(err);
        }
    };

    let exited = wait_for_end(ctx, &state);
    let stopped = if exited { None } else { ctx.err() };
    if !exited {
        let _ = force_kill(pid);
    }
    // The waiter does not reap the child, so the pid is the child's own until
    // `child.wait()`: the kill above cannot hit another process, and the waiter
    // is gone before the pid can be reused.
    let _ = waiter.join();
    let status = child.wait()?;

    let limit = if exited {
        OUTPUT_LIMIT_EXITED
    } else {
        OUTPUT_LIMIT_KILLED
    };
    let (stdout, stderr) = collect_output(output, limit);
    Ok(Finished {
        status,
        stopped,
        stdout,
        stderr,
    })
}

/// Blocks until the child has exited (`true`) or must be stopped (`false`).
fn wait_for_end(ctx: &Context, state: &Arc<(Mutex<State>, Condvar)>) -> bool {
    let on_cancel = state.clone();
    // Registered before the state is locked: see the invariants in `context`.
    let _watch = ctx.on_done(move || {
        on_cancel.0.lock().unwrap().cancelled = true;
        on_cancel.1.notify_all();
    });
    let (lock, cv) = &**state;
    let mut st = lock.lock().unwrap();
    while !st.exited && !st.cancelled {
        // `on_done` does not report a deadline, so the wait is bounded by it.
        st = match ctx.deadline() {
            None => cv.wait(st).unwrap(),
            Some(at) => {
                let left = at.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                cv.wait_timeout(st, left).unwrap().0
            }
        };
    }
    st.exited
}

#[derive(Clone, Copy)]
enum Stream {
    Stdout,
    Stderr,
}

type Chunk = (Stream, io::Result<Vec<u8>>);

fn start_threads(
    child: &mut Child,
    state: &Arc<(Mutex<State>, Condvar)>,
) -> io::Result<(mpsc::Receiver<Chunk>, JoinHandle<()>)> {
    let (tx, rx) = mpsc::channel();
    if let Some(stdout) = child.stdout.take() {
        spawn_reader(stdout, Stream::Stdout, tx.clone())?;
    }
    if let Some(stderr) = child.stderr.take() {
        spawn_reader(stderr, Stream::Stderr, tx)?;
    }
    let pid = Pid::from_child(child);
    let state = state.clone();
    let waiter = thread::Builder::new()
        .name("vod-child-wait".into())
        .spawn(move || {
            // An error other than EINTR means that there is no child to wait
            // for; the caller's own wait then reports it.
            let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
            while let Err(rustix::io::Errno::INTR) = waitid(WaitId::Pid(pid), options) {}
            state.0.lock().unwrap().exited = true;
            state.1.notify_all();
        })?;
    Ok((rx, waiter))
}

/// Sends what `from` delivers until its end. The thread also ends when the
/// caller has stopped listening and more output arrives.
fn spawn_reader(
    mut from: impl Read + Send + 'static,
    stream: Stream,
    tx: mpsc::Sender<Chunk>,
) -> io::Result<()> {
    thread::Builder::new()
        .name("vod-child-output".into())
        .spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                let chunk = match from.read(&mut buf) {
                    Ok(0) => return,
                    Ok(n) => Ok(buf[..n].to_vec()),
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(err) => Err(err),
                };
                let failed = chunk.is_err();
                if tx.send((stream, chunk)).is_err() || failed {
                    return;
                }
            }
        })?;
    Ok(())
}

/// Gathers the output until both readers have ended, or for at most `limit`.
fn collect_output(
    rx: mpsc::Receiver<Chunk>,
    limit: Duration,
) -> (io::Result<Vec<u8>>, io::Result<Vec<u8>>) {
    let until = Instant::now() + limit;
    let mut stdout = Ok(Vec::new());
    let mut stderr = Ok(Vec::new());
    while let Ok((stream, chunk)) = rx.recv_timeout(until.saturating_duration_since(Instant::now()))
    {
        let into = match stream {
            Stream::Stdout => &mut stdout,
            Stream::Stderr => &mut stderr,
        };
        match (chunk, &mut *into) {
            (Ok(bytes), Ok(all)) => all.extend_from_slice(&bytes),
            (Err(err), _) => *into = Err(err),
            (Ok(_), Err(_)) => {}
        }
        if Instant::now() >= until {
            break;
        }
    }
    (stdout, stderr)
}

/// Writes an executable shell script that stands in for ffmpeg or ffprobe. A
/// child writes the file: a write descriptor in this process could be inherited
/// by another test's child, and on Linux the script then fails with ETXTBSY.
#[cfg(test)]
pub(crate) fn write_program(path: &std::path::Path, script: &str) {
    let status = Command::new("/bin/sh")
        .args([
            "-c",
            "printf '#!/bin/sh\\n%s\\n' \"$2\" > \"$1\" && chmod 755 \"$1\"",
            "sh",
        ])
        .arg(path)
        .arg(script)
        .status()
        .unwrap();
    assert!(status.success());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::{CONTEXT_CANCELED, DEADLINE_EXCEEDED};
    use std::path::Path;

    fn sh(script: &str, arg: &Path) -> Command {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", script, "sh"])
            .arg(arg)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    fn wait_for<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(v) = ready() {
                return v;
            }
            assert!(Instant::now() < until, "timed out waiting for {what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn read_pids(file: &Path) -> Option<Vec<i32>> {
        let text = std::fs::read_to_string(file).ok()?;
        // The last line ends the file, so a half-written file is not used.
        let pids = text.strip_suffix("end\n")?;
        Some(pids.lines().map(|l| l.parse().unwrap()).collect())
    }

    fn gone(pid: i32) -> bool {
        rustix::process::test_kill_process(Pid::from_raw(pid).unwrap())
            == Err(rustix::io::Errno::SRCH)
    }

    #[test]
    fn cancel_kills_the_group_and_reaps_the_child() {
        let _slot = crate::test_support::child_slot();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pids");
        let (ctx, cancel) = Context::background().with_cancel();
        let pid_file = file.clone();
        let canceller = thread::spawn(move || {
            let pids = wait_for("the pid file", || read_pids(&pid_file));
            let at = Instant::now();
            cancel.cancel();
            (pids, at)
        });
        let done = run_child(
            &ctx,
            &mut sh(
                "echo before >&2; sleep 1000 & { echo $$; echo $!; echo end; } > \"$1\"; wait",
                &file,
            ),
        )
        .unwrap();
        let returned = Instant::now();
        let (pids, cancelled_at) = canceller.join().unwrap();
        let took = returned.duration_since(cancelled_at);
        assert!(
            took < Duration::from_millis(500),
            "took {took:?} after the cancel"
        );
        assert!(done.stopped.unwrap().is(&CONTEXT_CANCELED));
        assert_eq!(done.stderr.unwrap(), b"before\n");
        assert!(gone(pids[0]), "the child was not reaped");
        wait_for("the grandchild to die", || gone(pids[1]).then_some(()));
    }

    #[test]
    fn deadline_stops_a_child_that_never_ends() {
        let _slot = crate::test_support::child_slot();
        let dir = tempfile::tempdir().unwrap();
        let (ctx, _cancel) = Context::background().with_timeout(Duration::from_millis(200));
        let start = Instant::now();
        let done = run_child(&ctx, &mut sh("exec sleep 1000", dir.path())).unwrap();
        assert!(done.stopped.unwrap().is(&DEADLINE_EXCEEDED));
        let took = start.elapsed();
        assert!(
            took >= Duration::from_millis(200) && took < Duration::from_secs(5),
            "took {took:?}"
        );
    }

    #[test]
    fn output_larger_than_a_pipe_is_collected() {
        let _slot = crate::test_support::child_slot();
        let dir = tempfile::tempdir().unwrap();
        let done = run_child(
            &Context::background(),
            &mut sh(
                "head -c 1000000 /dev/zero; head -c 1000000 /dev/zero >&2; exit 3",
                dir.path(),
            ),
        )
        .unwrap();
        assert!(done.stopped.is_none());
        assert_eq!(done.status.code(), Some(3));
        assert_eq!(done.stdout.unwrap().len(), 1_000_000);
        assert_eq!(done.stderr.unwrap().len(), 1_000_000);
    }

    #[test]
    fn grandchild_holding_stdout_does_not_block_for_ever() {
        let _slot = crate::test_support::child_slot();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pids");
        let start = Instant::now();
        let done = run_child(
            &Context::background(),
            &mut sh(
                "echo out; sleep 1000 & { echo $!; echo end; } > \"$1\"",
                &file,
            ),
        )
        .unwrap();
        let took = start.elapsed();
        let orphan = read_pids(&file).unwrap()[0];
        let _ = rustix::process::kill_process(
            Pid::from_raw(orphan).unwrap(),
            rustix::process::Signal::KILL,
        );
        assert!(done.stopped.is_none());
        assert!(done.status.success());
        assert_eq!(done.stdout.unwrap(), b"out\n");
        assert!(
            took >= OUTPUT_LIMIT_EXITED && took < OUTPUT_LIMIT_EXITED + Duration::from_secs(3),
            "took {took:?}"
        );
    }

    #[test]
    fn missing_program_is_an_io_error() {
        let err = run_child(
            &Context::background(),
            &mut Command::new("/nonexistent/ffmpeg"),
        )
        .err()
        .unwrap();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }
}
