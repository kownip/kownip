//! CPU readings from the operating system. Port of
//! `internal/admin/metricshistory/cpu.go`, with `sysinfo` in place of
//! gopsutil (handoff decision D9).
//!
//! The moss process alone would miss ffmpeg, which vod runs as a child and
//! where most of the load sits, so the tree is walked from moss down.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use sysinfo::{Pid, ProcessesToUpdate, System};

use moss_platform::timestamp::Duration;

/// Reports cumulative CPU time. The sampler differences successive readings,
/// so every value must only grow, except for processes that exit.
pub trait CpuSource: Send + Sync {
    /// The cumulative CPU time of every live process in the moss tree, moss
    /// itself included, keyed by pid.
    fn process_tree(&self) -> Result<HashMap<i32, Duration>, String>;
    /// The cumulative idle and total CPU time of the machine.
    fn host(&self) -> Result<(Duration, Duration), String>;
}

/// The CPU source for this process.
pub fn new_cpu() -> SysinfoCpu {
    SysinfoCpu::new(std::process::id())
}

/// Reads CPU times through `sysinfo`.
pub struct SysinfoCpu {
    pid: u32,
    host: Mutex<HostState>,
}

struct HostState {
    /// Cumulative wall time since the source was created, in milliseconds,
    /// times the number of CPUs.
    total_ms: f64,
    /// The idle share of `total_ms`.
    idle_ms: f64,
    last: Instant,
}

impl SysinfoCpu {
    /// A source for process `pid`.
    pub fn new(pid: u32) -> SysinfoCpu {
        SysinfoCpu {
            pid,
            host: Mutex::new(HostState {
                total_ms: 0.0,
                idle_ms: 0.0,
                last: Instant::now(),
            }),
        }
    }

    /// The number of CPUs `sysinfo` reports, at least one.
    fn cpu_count(system: &System) -> f64 {
        let count = system.cpus().len();
        if count == 0 {
            1.0
        } else {
            count as f64
        }
    }
}

impl CpuSource for SysinfoCpu {
    fn process_tree(&self) -> Result<HashMap<i32, Duration>, String> {
        let mut system = System::new().map_err(|e| format!("metricshistory: process: {e}"))?;
        system.refresh_processes(ProcessesToUpdate::All, true);
        let root = Pid::from_u32(self.pid);
        let Some(root_process) = system.process(root) else {
            return Err(format!(
                "metricshistory: process: no such process {}",
                self.pid
            ));
        };
        let mut out: HashMap<i32, Duration> = HashMap::new();
        out.insert(
            self.pid as i32,
            Duration((root_process.accumulated_cpu_time() as i64) * 1_000_000),
        );

        // A child that exits mid-walk drops out of the sum; the error is not a
        // failure of the sample.
        let mut queue = vec![root];
        while let Some(pid) = queue.pop() {
            for (child_pid, child) in system.processes() {
                if child.parent() != Some(pid) {
                    continue;
                }
                let seconds = child.accumulated_cpu_time() as i64;
                out.insert(child_pid.as_u32() as i32, Duration(seconds * 1_000_000));
                queue.push(*child_pid);
            }
        }
        Ok(out)
    }

    fn host(&self) -> Result<(Duration, Duration), String> {
        let mut system = System::new().map_err(|e| format!("metricshistory: host cpu: {e}"))?;
        system.refresh_cpu_usage();
        let busy_pct = f64::from(system.global_cpu_usage()).clamp(0.0, 100.0);
        let cpus = Self::cpu_count(&system);

        let mut state = self.host.lock().expect("metricshistory: host lock");
        let now = Instant::now();
        let elapsed_ms = now.duration_since(state.last).as_secs_f64() * 1000.0;
        let total = elapsed_ms * cpus;
        state.total_ms += total;
        state.idle_ms += total * (1.0 - busy_pct / 100.0);
        state.last = now;
        let idle = Duration((state.idle_ms * 1_000_000.0) as i64);
        let total = Duration((state.total_ms * 1_000_000.0) as i64);
        Ok((idle, total))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_cpu_reads_this_process() {
        let cpu = new_cpu();
        let procs = cpu.process_tree().expect("process tree");
        let pid = std::process::id() as i32;
        assert!(
            procs.contains_key(&pid),
            "process tree lacks kownip's own pid"
        );
        let (idle, total) = cpu.host().expect("host");
        assert!(total.0 > 0, "host total must be positive");
        assert!(idle.0 >= 0 && idle.0 <= total.0, "0 <= idle <= total");
    }
}
