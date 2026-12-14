//! Host counters, safe runtime diagnostics and embedded resource policy.
use crate::Services;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

#[derive(Clone, Default)]
pub struct Diagnostics {
    pub(crate) generation: u64,
    pub(crate) can_reincarnate: bool,
    peak: Arc<AtomicU64>,
    total: Option<u64>,
    rss: Option<u64>,
    arch: Option<&'static str>,
}

impl Services {
    /// Clone the sampler before running the blocking CPU measurement.
    #[must_use]
    pub fn diagnostics(&self) -> Diagnostics {
        self.diagnostics.clone()
    }
    /// Override host measurements only for a configured simulator fixture.
    pub fn fixture_resources(&mut self, total: Option<u64>, rss: Option<u64>, arch: &'static str) {
        self.diagnostics.total = total;
        self.diagnostics.rss = rss;
        self.diagnostics.arch = Some(arch);
    }
}

fn process_info() -> (System, Pid) {
    let mut system = System::new();
    let pid = Pid::from_u32(std::process::id());
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing()
            .with_memory()
            .with_user(sysinfo::UpdateKind::Always),
    );
    (system, pid)
}

#[cfg(any(test, target_os = "linux"))]
fn peak_bytes(status: &str) -> Option<u64> {
    status.lines().find_map(|line| {
        line.strip_prefix("VmHWM:")?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()?
            .checked_mul(1024)
    })
}

fn cpu_ticks() -> Vec<[u64; 5]> {
    #[cfg(target_os = "linux")]
    if let Ok(stat) = std::fs::read_to_string("/proc/stat") {
        return parse_ticks(&stat);
    }
    vec![]
}

#[cfg(any(test, target_os = "linux"))]
fn parse_ticks(text: &str) -> Vec<[u64; 5]> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            fields.next()?.strip_prefix("cpu")?.parse::<usize>().ok()?;
            let mut number = || fields.next()?.parse::<u64>().ok();
            let (user, nice, system, idle) = (number()?, number()?, number()?, number()?);
            let _iowait = number()?;
            Some([user, nice, system, idle, number()?])
        })
        .collect()
}

fn usage(start: &[u64; 5], end: &[u64; 5]) -> Value {
    let delta = std::array::from_fn::<_, 5, _>(|i| end[i].saturating_sub(start[i]));
    let total = delta.iter().copied().map(u128::from).sum::<u128>();
    let [user, nice, sys, idle, irq] = delta.map(|time| {
        (total > 0).then(|| {
            f64::from(
                u32::try_from((u128::from(time) * 10000 + total / 2) / total).unwrap_or(10000),
            ) / 100.
        })
    });
    json!({"usage":{"user":user,"nice":nice,"sys":sys,"idle":idle,"irq":irq}})
}

impl Diagnostics {
    fn peak(&self, rss: u64) -> u64 {
        self.peak.fetch_max(rss, Ordering::Relaxed).max(rss)
    }

    #[must_use]
    pub fn memory(&self) -> (u64, u64) {
        let rss = self.rss.unwrap_or_else(|| {
            let (system, pid) = process_info();
            system.process(pid).map_or(0, sysinfo::Process::memory)
        });
        self.peak(rss);
        let total = self.total.unwrap_or_else(|| {
            let mut system = System::new();
            system.refresh_memory();
            system.total_memory()
        });
        (rss, total)
    }

    /// Host sampling blocks for one measurement interval.
    #[must_use]
    pub fn info(&self, runtime: bool) -> Value {
        let (mut system, pid) = process_info();
        let process = system.process(pid);
        if runtime {
            let exe = std::env::current_exe().ok();
            return json!({
                "uptime":process.map(sysinfo::Process::run_time),
                "argv":[exe],"execArgv":[],"execPath":exe,
                "uid":process.and_then(sysinfo::Process::effective_user_id).map_or(-1,|uid|i64::from(**uid)),
                "gid":process.and_then(sysinfo::Process::effective_group_id).map_or(-1,|gid|i64::from(*gid)),
                "pid":pid.as_u32(),"versions":{"valetudo-services":env!("CARGO_PKG_VERSION")},"env":{},
                "phoenix":{"canReincarnate":self.can_reincarnate,"generation":self.generation}
            });
        }
        let memory = self
            .rss
            .unwrap_or_else(|| process.map_or(0, sysinfo::Process::memory));
        #[cfg(target_os = "linux")]
        if self.rss.is_none()
            && let Ok(status) = std::fs::read_to_string("/proc/self/status")
            && let Some(high_water_mark) = peak_bytes(&status)
        {
            self.peak(high_water_mark);
        }
        system.refresh_memory();
        let start = cpu_ticks();
        let cpus: Vec<_> = if start.is_empty() {
            system.refresh_cpu_usage();
            std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
            system.refresh_cpu_usage();
            system
                .cpus()
                .iter()
                .map(|cpu| json!({"usage":{"idle":100.-cpu.cpu_usage(),"busy":cpu.cpu_usage()}}))
                .collect()
        } else {
            std::thread::sleep(std::time::Duration::from_millis(100));
            start
                .iter()
                .zip(cpu_ticks())
                .map(|(a, b)| usage(a, &b))
                .collect()
        };
        let load = System::load_average();
        let n = f64::from(u32::try_from(cpus.len().max(1)).unwrap_or(u32::MAX));
        let arch = self.arch.unwrap_or(match std::env::consts::ARCH {
            "x86_64" => "x64",
            "aarch64" => "arm64",
            "x86" => "ia32",
            other => other,
        });
        let total = self.total.unwrap_or_else(|| system.total_memory());
        let free = self.total.map_or_else(
            || {
                if cfg!(target_os = "linux") {
                    system.available_memory()
                } else {
                    system.free_memory()
                }
            },
            |n| n.saturating_sub(memory),
        );
        json!({"hostname":System::host_name(),"arch":arch,"uptime":System::uptime(),
            "mem":{"total":total,"free":free,"valetudo_current":memory,"valetudo_max":self.peak(memory)},
            "load":{"1":load.one/n,"5":load.five/n,"15":load.fifteen/n},"cpus":cpus})
    }
}

/// Only an embedding adapter can supply process-control operations. There
/// is no implicit operating-system implementation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    OomScoreAdj,
    Priority,
}

pub trait ProcessControls {
    /// # Errors
    /// Report unavailable values and denied reads.
    fn read(&self, control: Control) -> std::io::Result<i32>;
    /// # Errors
    /// Report denied writes or unsupported process controls.
    fn write(&self, control: Control, value: i32) -> std::io::Result<()>;
}

/// Set one embedded control. Priority remains independent of OOM support.
///
/// # Errors
/// Propagates adapter failures without inventing an initial value.
pub fn configure(host: &impl ProcessControls, control: Control) -> std::io::Result<(i32, i32)> {
    let previous = host.read(control)?;
    let (oom, priority) = embedded_limits(previous);
    let next = match control {
        Control::OomScoreAdj => oom,
        Control::Priority => priority,
    };
    if control == Control::Priority || previous <= 666 {
        host.write(control, next)?;
    }
    Ok((previous, next))
}

/// The embedded runtime must never lower an already higher OOM adjustment.
#[must_use]
pub fn embedded_limits(previous_oom: i32) -> (i32, i32) {
    (previous_oom.max(666), 10)
}

fn mib(bytes: u64) -> String {
    let hundredths = (u128::from(bytes) * 100 + (1 << 19)) >> 20;
    format!("{}.{:02}", hundredths / 100, hundredths % 100)
}

/// Strict one-third RSS guard. An unavailable total cannot establish a limit.
#[must_use]
pub fn memory_excess(rss: u64, total: u64) -> Option<String> {
    (total != 0 && rss > total / 3).then(|| {
        format!(
            "RSS {} MiB exceeding the safe limit of {} MiB.",
            mib(rss),
            mib(total / 3)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cpu_percentages_and_resource_limits() {
        assert_eq!(peak_bytes("VmRSS: 1024 kB\nVmHWM: 2048 kB"), Some(2 << 20));
        let counters = parse_ticks("cpu 1 2 3 4 5 6\ncpu0 20 10 20 45 20 5 10\n");
        assert_eq!(counters, [[20, 10, 20, 45, 5]]);
        assert_eq!(usage(&[0; 5], &counters[0])["usage"]["idle"], 45.);
        assert_eq!(embedded_limits(900), (900, 10));
        assert_eq!(embedded_limits(0), (666, 10));
        assert!(memory_excess(2, 6).is_none());
        assert!(memory_excess(50, 0).is_none());
        assert_eq!(
            memory_excess(101 << 20, 300 << 20).unwrap(),
            "RSS 101.00 MiB exceeding the safe limit of 100.00 MiB."
        );
    }
}
