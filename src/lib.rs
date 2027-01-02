//! # Introduction
//! This crate focuses on getting system information.
//!
//! It supports OpenBSD, Solaris, Illumos, and Haiku.

use std::fmt;
use std::io;

#[cfg(target_os = "haiku")]
mod haiku;
#[cfg(target_os = "illumos")]
mod illumos;
#[cfg(target_os = "openbsd")]
mod openbsd;
#[cfg(target_os = "solaris")]
mod solaris;
#[cfg(not(any(
    target_os = "haiku",
    target_os = "illumos",
    target_os = "openbsd",
    target_os = "solaris"
)))]
mod unsupported;

// Re-export platform functions at crate root.

#[cfg(target_os = "haiku")]
pub use haiku::{
    boottime, cpu_num, cpu_speed, cpu_times, disk_info, hostname, mem_info, os_release, os_type,
    proc_total,
};
#[cfg(target_os = "illumos")]
pub use illumos::{
    boottime, cpu_num, cpu_speed, cpu_times, disk_info, disk_io, hostname, loadavg, mem_info,
    os_release, os_type, proc_total,
};
#[cfg(target_os = "openbsd")]
pub use openbsd::{
    boottime, cpu_num, cpu_speed, cpu_times, disk_info, disk_io, hostname, loadavg, mem_info,
    os_release, os_type, proc_total,
};
#[cfg(target_os = "solaris")]
pub use solaris::{
    boottime, cpu_num, cpu_speed, cpu_times, disk_info, disk_io, hostname, loadavg, mem_info,
    os_release, os_type, proc_total,
};
#[cfg(all(
    not(any(
        target_os = "haiku",
        target_os = "illumos",
        target_os = "openbsd",
        target_os = "solaris"
    )),
    unix
))]
pub use unsupported::boottime;
#[cfg(not(any(
    target_os = "haiku",
    target_os = "illumos",
    target_os = "openbsd",
    target_os = "solaris"
)))]
pub use unsupported::{
    cpu_num, cpu_speed, cpu_times, disk_info, hostname, loadavg, mem_info, os_release, os_type,
    proc_total,
};

/// System load average value.
#[repr(C)]
#[derive(Debug)]
pub struct LoadAvg {
    /// Average load within one minutes.
    pub one: f64,
    /// Average load within five minutes.
    pub five: f64,
    /// Average load within fifteen minutes.
    pub fifteen: f64,
}

/// Cumulative time counters for one logical CPU.
///
/// Counter units are native to each platform. Compare deltas from the same
/// platform to calculate CPU usage.
#[repr(C)]
#[derive(Debug)]
pub struct CpuTimeInfo {
    /// CPU identifier.
    pub name: String,
    /// Cumulative time spent doing work.
    pub active_time: u64,
    /// Cumulative total time, including idle time.
    pub total_time: u64,
}

/// Calculate average CPU utilization from two [`cpu_times`] snapshots.
///
/// The snapshots must contain the same logical CPUs. The result is a
/// percentage from 0 to 100, weighted by each CPU's elapsed-time counter.
pub fn cpu_average(previous: &[CpuTimeInfo], current: &[CpuTimeInfo]) -> Result<f64, Error> {
    use std::collections::{HashMap, HashSet};

    if previous.is_empty() || previous.len() != current.len() {
        return Err(Error::General(
            "CPU snapshots must contain the same non-empty CPU set".into(),
        ));
    }

    let mut current_by_name = HashMap::with_capacity(current.len());
    for cpu in current {
        if current_by_name.insert(cpu.name.as_str(), cpu).is_some() {
            return Err(Error::General(
                "CPU snapshot contains duplicate CPU names".into(),
            ));
        }
    }

    let mut previous_names = HashSet::with_capacity(previous.len());
    let mut active_total = 0_u128;
    let mut elapsed_total = 0_u128;
    for previous_cpu in previous {
        if !previous_names.insert(previous_cpu.name.as_str()) {
            return Err(Error::General(
                "CPU snapshot contains duplicate CPU names".into(),
            ));
        }
        let current_cpu = current_by_name
            .get(previous_cpu.name.as_str())
            .ok_or_else(|| Error::General("CPU set changed between snapshots".into()))?;
        let active_delta = current_cpu
            .active_time
            .checked_sub(previous_cpu.active_time)
            .ok_or_else(|| Error::General("CPU active-time counter decreased".into()))?;
        let elapsed_delta = current_cpu
            .total_time
            .checked_sub(previous_cpu.total_time)
            .ok_or_else(|| Error::General("CPU total-time counter decreased".into()))?;
        if active_delta > elapsed_delta {
            return Err(Error::General(
                "CPU active-time delta exceeds total-time delta".into(),
            ));
        }
        active_total = active_total
            .checked_add(u128::from(active_delta))
            .ok_or(Error::Unknown)?;
        elapsed_total = elapsed_total
            .checked_add(u128::from(elapsed_delta))
            .ok_or(Error::Unknown)?;
    }

    if elapsed_total == 0 {
        return Err(Error::General(
            "CPU counters did not advance between snapshots".into(),
        ));
    }

    Ok(active_total as f64 / elapsed_total as f64 * 100.0)
}

/// System memory information.
#[repr(C)]
#[derive(Debug)]
pub struct MemInfo {
    /// Total physical memory in kibibytes (KiB).
    pub total: u64,
    /// Free physical memory in KiB.
    pub free: u64,
    /// Estimated available physical memory in KiB. The estimate can include
    /// memory that the platform can reclaim. Zero can mean no estimate is provided.
    pub avail: u64,

    /// Buffer memory in KiB.
    pub buffers: u64,
    /// Cached memory in KiB.
    pub cached: u64,

    /// Total swap memory in KiB.
    pub swap_total: u64,
    /// Free swap memory in KiB.
    pub swap_free: u64,
}

/// Disk information.
#[repr(C)]
#[derive(Debug)]
pub struct DiskInfo {
    /// Total disk space in kibibytes (KiB).
    pub total: u64,
    /// Free disk space in KiB.
    pub free: u64,
}

/// Cumulative disk I/O counters for one device.
#[repr(C)]
#[derive(Debug)]
pub struct DiskIoInfo {
    /// Device name.
    pub name: String,
    /// Total bytes read by the device.
    pub read_bytes: u64,
    /// Total bytes written by the device.
    pub write_bytes: u64,
}

/// Get cumulative disk I/O counters for each device.
///
/// OpenBSD, Solaris, and illumos provide these counters. Haiku does not expose
/// per-device counters through its public system APIs. Other targets return
/// [`Error::UnsupportedSystem`]. Compare snapshots to calculate I/O rates.
#[cfg(not(any(target_os = "openbsd", target_os = "illumos", target_os = "solaris")))]
pub fn disk_io() -> Result<Vec<DiskIoInfo>, Error> {
    Err(Error::UnsupportedSystem)
}

/// Error types.
#[derive(Debug)]
pub enum Error {
    UnsupportedSystem,
    ExecFailed(io::Error),
    IO(io::Error),
    SystemTime(std::time::SystemTimeError),
    General(String),
    Unknown,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Error::UnsupportedSystem => write!(f, "System is not supported"),
            Error::ExecFailed(ref e) => write!(f, "Execution failed: {}", e),
            Error::IO(ref e) => write!(f, "IO error: {}", e),
            Error::SystemTime(ref e) => write!(f, "System time error: {}", e),
            Error::General(ref e) => write!(f, "Error: {}", e),
            Error::Unknown => write!(f, "An unknown error occurred"),
        }
    }
}

impl std::error::Error for Error {
    fn description(&self) -> &str {
        match *self {
            Error::UnsupportedSystem => "unsupported system",
            Error::ExecFailed(_) => "execution failed",
            Error::IO(_) => "io error",
            Error::SystemTime(_) => "system time",
            Error::General(_) => "general error",
            Error::Unknown => "unknown error",
        }
    }

    fn cause(&self) -> Option<&dyn std::error::Error> {
        match *self {
            Error::UnsupportedSystem => None,
            Error::ExecFailed(ref e) => Some(e),
            Error::IO(ref e) => Some(e),
            Error::SystemTime(ref e) => Some(e),
            Error::General(_) => None,
            Error::Unknown => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Error {
        Error::IO(e)
    }
}

impl From<std::time::SystemTimeError> for Error {
    fn from(e: std::time::SystemTimeError) -> Error {
        Error::SystemTime(e)
    }
}

impl From<Box<dyn std::error::Error>> for Error {
    fn from(e: Box<dyn std::error::Error>) -> Error {
        Error::General(e.to_string())
    }
}

#[cfg(test)]
mod cpu_average_tests {
    use super::{CpuTimeInfo, cpu_average};

    fn cpu(name: &str, active_time: u64, total_time: u64) -> CpuTimeInfo {
        CpuTimeInfo {
            name: name.into(),
            active_time,
            total_time,
        }
    }

    #[test]
    fn calculates_weighted_average_from_counter_deltas() {
        let previous = [cpu("cpu0", 10, 20), cpu("cpu1", 5, 10)];
        let current = [cpu("cpu0", 20, 40), cpu("cpu1", 10, 30)];

        assert_eq!(cpu_average(&previous, &current).ok(), Some(37.5));
    }

    #[test]
    fn rejects_changed_cpu_sets_and_invalid_counter_deltas() {
        let previous = [cpu("cpu0", 10, 20)];
        let changed = [cpu("cpu1", 20, 40)];
        assert!(cpu_average(&previous, &changed).is_err());

        let decreased = [cpu("cpu0", 9, 40)];
        assert!(cpu_average(&previous, &decreased).is_err());

        let unchanged = [cpu("cpu0", 10, 20)];
        assert!(cpu_average(&previous, &unchanged).is_err());
    }
}

#[cfg(all(
    unix,
    any(
        target_os = "haiku",
        target_os = "illumos",
        target_os = "openbsd",
        target_os = "solaris"
    )
))]
pub(crate) fn get_hostname() -> Result<String, Error> {
    const HOSTNAME_BUFFER_FALLBACK: usize = 255;

    // SAFETY: `sysconf` takes a scalar name and does not dereference pointers.
    let requested_size = unsafe { libc::sysconf(libc::_SC_HOST_NAME_MAX) };
    let buffer_size = if requested_size > 0 {
        usize::try_from(requested_size).map_err(|_| Error::Unknown)?
    } else {
        HOSTNAME_BUFFER_FALLBACK
    };

    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(buffer_size)
        .map_err(|error| Error::General(error.to_string()))?;
    buffer.resize(buffer_size, 0);

    // SAFETY: The buffer is initialized and its pointer is valid for `buffer.len()` bytes.
    if unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } != 0 {
        return Err(Error::IO(io::Error::last_os_error()));
    }

    let hostname_len = buffer
        .iter()
        .position(|byte| *byte == 0)
        .ok_or_else(|| Error::General("hostname exceeds the available buffer".into()))?;

    String::from_utf8(buffer[..hostname_len].to_vec())
        .map_err(|error| Error::General(error.to_string()))
}

#[cfg(all(
    test,
    any(
        target_os = "haiku",
        target_os = "illumos",
        target_os = "openbsd",
        target_os = "solaris"
    )
))]
#[allow(clippy::unwrap_used, clippy::len_zero)]
mod test {
    use crate::boottime;
    use crate::cpu_speed;
    use crate::cpu_times;
    #[cfg(not(any(target_os = "solaris", target_os = "illumos")))]
    use crate::disk_info;
    #[cfg(any(target_os = "openbsd", target_os = "illumos", target_os = "solaris"))]
    use crate::disk_io;
    #[cfg(not(target_os = "haiku"))]
    use crate::loadavg;
    use crate::{cpu_num, hostname, mem_info, os_release, os_type, proc_total};

    #[test]
    pub fn test_os_type() {
        let typ = os_type().unwrap();
        assert!(!typ.is_empty());
        println!("os_type(): {}", typ);
    }

    #[test]
    pub fn test_os_release() {
        let release = os_release().unwrap();
        assert!(!release.is_empty());
        println!("os_release(): {}", release);
    }

    #[test]
    pub fn test_cpu_num() {
        let num = cpu_num().unwrap();
        assert!(num > 0);
        println!("cpu_num(): {}", num);
    }

    #[test]
    pub fn test_cpu_speed() {
        match cpu_speed() {
            Ok(speed) => {
                assert!(speed > 0);
                println!("cpu_speed(): {}", speed);
            }
            Err(crate::Error::Unknown) => {
                println!("cpu speed is not available on this system");
            }
            Err(error) => panic!("failed to get CPU speed: {}", error),
        }
    }

    #[test]
    pub fn test_cpu_times() {
        let cpus = cpu_times().unwrap();
        assert!(!cpus.is_empty());
        assert!(
            cpus.iter()
                .all(|cpu| { !cpu.name.is_empty() && cpu.active_time <= cpu.total_time })
        );
        println!("cpu_times(): {:?}", cpus);
    }

    #[test]
    #[cfg(not(target_os = "haiku"))]
    pub fn test_loadavg() {
        let load = loadavg().unwrap();
        println!("loadavg(): {:?}", load);
    }

    #[test]
    pub fn test_proc_total() {
        let procs = proc_total().unwrap();
        assert!(procs > 0);
        println!("proc_total(): {}", procs);
    }

    #[test]
    pub fn test_mem_info() {
        let mem = mem_info().unwrap();
        assert!(mem.total > 0);
        assert!(mem.avail <= mem.total);
        println!("mem_info(): {:?}", mem);
    }

    #[test]
    #[cfg(not(any(target_os = "solaris", target_os = "illumos")))]
    pub fn test_disk_info() {
        let info = disk_info().unwrap();
        println!("disk_info(): {:?}", info);
    }

    #[test]
    #[cfg(any(target_os = "openbsd", target_os = "illumos", target_os = "solaris"))]
    pub fn test_disk_io() {
        let disks = disk_io().unwrap();
        assert!(disks.iter().all(|disk| !disk.name.is_empty()));
        println!("disk_io(): {:?}", disks);
    }

    #[test]
    #[cfg(target_os = "haiku")]
    pub fn test_disk_io_is_unsupported() {
        assert!(matches!(
            crate::disk_io(),
            Err(crate::Error::UnsupportedSystem)
        ));
    }

    #[test]
    pub fn test_hostname() {
        let host = hostname().unwrap();
        assert!(!host.is_empty());
        println!("hostname(): {}", host);
    }

    #[test]
    pub fn test_boottime() {
        let bt = boottime().unwrap();
        println!("boottime(): {} {}", bt.tv_sec, bt.tv_usec);
        assert!(bt.tv_sec > 0 || bt.tv_usec > 0);
    }
}
