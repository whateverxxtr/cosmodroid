//! Safe Linux `/proc/<pid>` telemetry reader for live per-instance RAM (RSS) and CPU tracking.

use std::fs;

use serde::{Deserialize, Serialize};

/// Snapshot of a single running hypervisor process sampled from Linux procfs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmTelemetrySample {
    pub pid: u32,
    /// Resident Set Size in MiB (`VmRSS` from `/proc/<pid>/status`).
    pub rss_mib: u64,
    /// Cumulative user + kernel CPU jiffies (`utime + stime` from `/proc/<pid>/stat`).
    pub cpu_ticks_total: u64,
    /// Active OS threads inside the hypervisor process.
    pub thread_count: u32,
}

/// Parses `(VmRSS MiB, Threads)` from `/proc/<pid>/status`.
pub fn parse_proc_status_rss_mib(content: &str) -> (u64, u32) {
    let mut rss_kib = 0u64;
    let mut threads = 0u32;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            rss_kib = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("Threads:") {
            threads = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
        }
    }
    (rss_kib / 1024, threads)
}

/// Parses cumulative `utime + stime` jiffies from `/proc/<pid>/stat`, safely handling
/// process command names containing spaces or nested parentheses.
pub fn parse_proc_stat_cpu_ticks(content: &str) -> Option<u64> {
    let (_, after_comm) = content.rsplit_once(')')?;
    let fields: Vec<&str> = after_comm.split_whitespace().collect();
    // After `)`, field 0 is state (3rd field overall), so utime (14th) is index 11 and stime (15th) is index 12.
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    Some(utime.saturating_add(stime))
}

/// Computes bounded CPU utilization percentage (`0..=100` normalized across `vcpus` cores)
/// between two procfs samples separated by `elapsed_ms`.
pub fn compute_cpu_percent(
    prev_ticks: u64,
    curr_ticks: u64,
    elapsed_ms: u64,
    ticks_per_sec: u64,
    vcpus: u32,
) -> u8 {
    if elapsed_ms == 0 || ticks_per_sec == 0 {
        return 0;
    }
    let delta_ticks = curr_ticks.saturating_sub(prev_ticks);
    let capacity_ticks_x1000 = ticks_per_sec
        .saturating_mul(elapsed_ms)
        .saturating_mul(u64::from(vcpus.max(1)));
    let denom = capacity_ticks_x1000 / 100;
    if denom == 0 {
        return 0;
    }
    let pct = delta_ticks.saturating_mul(1000) / denom;
    u8::try_from(pct.min(100)).unwrap_or(100)
}

/// Samples live RSS memory, CPU ticks, and thread count for `pid` from `/proc/<pid>`.
pub fn sample_process_telemetry(pid: u32) -> Option<VmTelemetrySample> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (rss_mib, thread_count) = parse_proc_status_rss_mib(&status);
    let cpu_ticks_total = parse_proc_stat_cpu_ticks(&stat).unwrap_or(0);
    Some(VmTelemetrySample {
        pid,
        rss_mib,
        cpu_ticks_total,
        thread_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_status_and_stat_with_spaces_in_comm() {
        let status =
            "Name:\tqemu-system-x86\nVmSize:\t 6000000 kB\nVmRSS:\t 1536000 kB\nThreads:\t12\n";
        assert_eq!(parse_proc_status_rss_mib(status), (1500, 12));

        let stat = "4242 (qemu (android) vm) S 1 4242 4242 0 -1 4194304 100 0 0 0 250 150 0 0 20 0 12 0 12345";
        assert_eq!(parse_proc_stat_cpu_ticks(stat), Some(400));
    }

    #[test]
    fn computes_bounded_cpu_percentage_across_vcpus() {
        // 100 ticks/sec, 1000ms elapsed, 2 vCPUs -> capacity is 200 ticks. 100 delta ticks = 50%.
        assert_eq!(compute_cpu_percent(1000, 1100, 1000, 100, 2), 50);
        // Overshoot clamps cleanly to 100.
        assert_eq!(compute_cpu_percent(0, 900, 1000, 100, 2), 100);
        assert_eq!(compute_cpu_percent(100, 100, 0, 100, 2), 0);
    }

    #[test]
    fn samples_current_process_on_linux() {
        let sample = sample_process_telemetry(std::process::id()).expect("procfs self sample");
        assert!(sample.thread_count >= 1);
    }
}
