//! Linux implementation.

use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read};

use crate::{DiskInfo, Error, LoadAvg, MemInfo};

/// Get operation system type.
pub fn os_type() -> Result<String, Error> {
    let mut s = String::new();
    File::open("/proc/sys/kernel/ostype")?.read_to_string(&mut s)?;
    s.pop(); // pop '\n'
    Ok(s)
}

/// Get operation system release version.
pub fn os_release() -> Result<String, Error> {
    let mut s = String::new();
    File::open("/proc/sys/kernel/osrelease")?.read_to_string(&mut s)?;
    s.pop(); // pop '\n'
    Ok(s)
}

/// Get cpu num quantity.
///
/// Notice, it returns the logical cpu quantity.
pub fn cpu_num() -> Result<u32, Error> {
    // SAFETY: `libc::sysconf` returns the number of online processors.
    // The return value is validated (>= 1, <= u32::MAX) below before use.
    let ret = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
    if ret < 1 || ret as i64 > u32::MAX as i64 {
        Err(Error::IO(io::Error::last_os_error()))
    } else {
        Ok(ret as u32)
    }
}

/// Get cpu speed.
///
/// Such as 2500, that is 2500 MHz.
pub fn cpu_speed() -> Result<u64, Error> {
    let mut s = String::new();
    File::open("/proc/cpuinfo")?.read_to_string(&mut s)?;

    parse_cpu_speed(&s).or_else(|_| cpu_speed_from_sysfs())
}

fn parse_cpu_speed(input: &str) -> Result<u64, Error> {
    input
        .lines()
        .find(|line| line.starts_with("cpu MHz\t") || line.starts_with("clock\t"))
        .and_then(|line| line.split(':').next_back())
        .and_then(|val| val.replace("MHz", "").trim().parse::<f64>().ok())
        .map(|speed| speed as u64)
        .ok_or(Error::Unknown)
}

fn cpu_speed_from_sysfs() -> Result<u64, Error> {
    const CPU_FREQUENCY_PATHS: [&str; 4] = [
        "/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq",
        "/sys/devices/system/cpu/cpufreq/policy0/cpuinfo_max_freq",
        "/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq",
        "/sys/devices/system/cpu/cpufreq/policy0/scaling_cur_freq",
    ];

    for path in CPU_FREQUENCY_PATHS {
        let mut input = String::new();
        match File::open(path) {
            Ok(mut file) => {
                file.read_to_string(&mut input)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(Error::IO(error)),
        }

        if let Ok(speed) = parse_sysfs_cpu_speed(&input) {
            return Ok(speed);
        }
    }

    Err(Error::Unknown)
}

fn parse_sysfs_cpu_speed(input: &str) -> Result<u64, Error> {
    let frequency_khz = input.trim().parse::<u64>().map_err(|_| Error::Unknown)?;
    let frequency_mhz = frequency_khz / 1000;
    if frequency_mhz == 0 {
        Err(Error::Unknown)
    } else {
        Ok(frequency_mhz)
    }
}

/// Get system load average value.
pub fn loadavg() -> Result<LoadAvg, Error> {
    let mut s = String::new();
    File::open("/proc/loadavg")?.read_to_string(&mut s)?;
    parse_loadavg(&s)
}

fn parse_loadavg(input: &str) -> Result<LoadAvg, Error> {
    let mut values = input
        .split_whitespace()
        .take(3)
        .map(|value| value.parse::<f64>().map_err(|_| Error::Unknown));

    let one = values.next().transpose()?.ok_or(Error::Unknown)?;
    let five = values.next().transpose()?.ok_or(Error::Unknown)?;
    let fifteen = values.next().transpose()?.ok_or(Error::Unknown)?;

    Ok(LoadAvg { one, five, fifteen })
}

/// Get current processes quantity.
pub fn proc_total() -> Result<u64, Error> {
    let mut s = String::new();
    File::open("/proc/loadavg")?.read_to_string(&mut s)?;
    s.split(' ')
        .nth(3)
        .and_then(|val| val.split('/').next_back())
        .and_then(|val| val.parse::<u64>().ok())
        .ok_or(Error::Unknown)
}

/// Get memory information.
pub fn mem_info() -> Result<MemInfo, Error> {
    let mut s = String::new();
    File::open("/proc/meminfo")?.read_to_string(&mut s)?;
    let mut meminfo_hashmap = HashMap::new();
    for line in s.lines() {
        let mut split_line = line.split_whitespace();
        let label = split_line.next();
        let value = split_line.next();
        if let (Some(label), Some(value)) = (label, value) {
            let label = label.split(':').next().ok_or(Error::Unknown)?;
            let value = value.parse::<u64>().ok().ok_or(Error::Unknown)?;
            meminfo_hashmap.insert(label, value);
        }
    }
    let total = *meminfo_hashmap.get("MemTotal").ok_or(Error::Unknown)?;
    let free = *meminfo_hashmap.get("MemFree").ok_or(Error::Unknown)?;
    let buffers = *meminfo_hashmap.get("Buffers").ok_or(Error::Unknown)?;
    let cached = *meminfo_hashmap.get("Cached").ok_or(Error::Unknown)?;
    let avail = meminfo_hashmap
        .get("MemAvailable")
        .copied()
        .or_else(|| {
            let sreclaimable = *meminfo_hashmap.get("SReclaimable")?;
            let shmem = *meminfo_hashmap.get("Shmem")?;
            Some(free + buffers + cached + sreclaimable - shmem)
        })
        .ok_or(Error::Unknown)?;
    let swap_total = *meminfo_hashmap.get("SwapTotal").ok_or(Error::Unknown)?;
    let swap_free = *meminfo_hashmap.get("SwapFree").ok_or(Error::Unknown)?;
    Ok(MemInfo {
        total,
        free,
        avail,
        buffers,
        cached,
        swap_total,
        swap_free,
    })
}

/// Get disk information.
pub fn disk_info() -> Result<DiskInfo, Error> {
    let mut mounts = String::new();
    File::open("/proc/mounts")?.read_to_string(&mut mounts)?;

    let mut seen_devices = HashSet::new();
    let mut total_bytes = 0u128;
    let mut free_bytes = 0u128;

    for line in mounts.lines() {
        let mut fields = line.split_whitespace();
        let (Some(device), Some(mountpoint), Some(filesystem), Some(options)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };

        if !is_local_writable_device(device, filesystem, options) || !seen_devices.insert(device) {
            continue;
        }

        let mountpoint =
            CString::new(unescape_mount_field(mountpoint)).map_err(|_| Error::Unknown)?;
        let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        // SAFETY: `mountpoint` is a valid C string and `stats` points to
        // uninitialized storage for the `statvfs` output value.
        if unsafe { libc::statvfs(mountpoint.as_ptr(), stats.as_mut_ptr()) } != 0 {
            continue;
        }
        // SAFETY: `statvfs` returned success and initialized the output value.
        let stats = unsafe { stats.assume_init() };
        let block_size = u128::from(stats.f_bsize);
        let device_total_bytes = u128::from(stats.f_blocks)
            .checked_mul(block_size)
            .ok_or(Error::Unknown)?;
        let device_free_bytes = u128::from(stats.f_bavail)
            .checked_mul(block_size)
            .ok_or(Error::Unknown)?;
        total_bytes = total_bytes
            .checked_add(device_total_bytes)
            .ok_or(Error::Unknown)?;
        free_bytes = free_bytes
            .checked_add(device_free_bytes)
            .ok_or(Error::Unknown)?;
    }

    Ok(DiskInfo {
        total: u64::try_from(total_bytes / 1024).map_err(|_| Error::Unknown)?,
        free: u64::try_from(free_bytes / 1024).map_err(|_| Error::Unknown)?,
    })
}

fn is_local_writable_device(device: &str, filesystem: &str, options: &str) -> bool {
    let is_remote = device.contains(':')
        || (filesystem == "smbfs" && device.starts_with("//"))
        || filesystem.starts_with("nfs")
        || matches!(filesystem, "autofs" | "gfs" | "none");

    !options.starts_with("ro")
        && !is_remote
        && (device.starts_with("/dev/") || device.starts_with("/dev2/"))
}

fn unescape_mount_field(field: &str) -> Vec<u8> {
    let bytes = field.as_bytes();
    let mut unescaped = Vec::with_capacity(bytes.len());
    let mut index = 0;

    while index < bytes.len() {
        if bytes[index] == b'\\' && index + 3 < bytes.len() {
            let escape = &bytes[index + 1..index + 4];
            if escape.iter().all(|byte| (b'0'..=b'7').contains(byte)) {
                let byte = (escape[0] - b'0') * 64 + (escape[1] - b'0') * 8 + (escape[2] - b'0');
                unescaped.push(byte);
                index += 4;
                continue;
            }
        }

        unescaped.push(bytes[index]);
        index += 1;
    }

    unescaped
}

/// Get hostname.
pub fn hostname() -> Result<String, Error> {
    crate::get_hostname()
}

/// Get system boottime.
pub fn boottime() -> Result<libc::timeval, Error> {
    let mut s = String::new();
    File::open("/proc/uptime")?.read_to_string(&mut s)?;
    parse_uptime(&s)
}

fn parse_uptime(input: &str) -> Result<libc::timeval, Error> {
    let uptime = input.split_whitespace().next().ok_or(Error::Unknown)?;
    let (seconds, fractional_seconds) = uptime.split_once('.').unwrap_or((uptime, ""));
    if seconds.is_empty()
        || !seconds.bytes().all(|byte| byte.is_ascii_digit())
        || !fractional_seconds.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(Error::Unknown);
    }

    let tv_sec = seconds
        .parse::<libc::time_t>()
        .map_err(|_| Error::Unknown)?;
    let mut fractional_microseconds: String = fractional_seconds.chars().take(6).collect();
    while fractional_microseconds.len() < 6 {
        fractional_microseconds.push('0');
    }
    let tv_usec = fractional_microseconds
        .parse::<libc::suseconds_t>()
        .map_err(|_| Error::Unknown)?;

    Ok(libc::timeval { tv_sec, tv_usec })
}

#[cfg(test)]
mod tests {
    use super::{
        is_local_writable_device, parse_cpu_speed, parse_loadavg, parse_sysfs_cpu_speed,
        parse_uptime, unescape_mount_field,
    };

    #[test]
    fn parse_loadavg_accepts_three_values_and_trailing_fields() {
        let Ok(load) = parse_loadavg("0.25 1.5 2.75 4/5 6") else {
            panic!("valid load average input was rejected");
        };

        assert_eq!(load.one, 0.25);
        assert_eq!(load.five, 1.5);
        assert_eq!(load.fifteen, 2.75);
    }

    #[test]
    fn parse_loadavg_rejects_missing_or_invalid_values() {
        assert!(parse_loadavg("1.0 2.0").is_err());
        assert!(parse_loadavg("1.0 invalid 3.0").is_err());
    }

    #[test]
    fn parse_uptime_uses_fractional_uptime_for_microseconds() {
        let Ok(value) = parse_uptime("123.45 900.00\n") else {
            panic!("valid uptime input was rejected");
        };

        assert_eq!(value.tv_sec, 123);
        assert_eq!(value.tv_usec, 450_000);
    }

    #[test]
    fn parse_uptime_rejects_missing_or_invalid_values() {
        assert!(parse_uptime("").is_err());
        assert!(parse_uptime("123.invalid 9").is_err());
    }

    #[test]
    fn parse_cpu_speed_does_not_use_bogomips() {
        assert!(parse_cpu_speed("BogoMIPS : 4000\n").is_err());
        assert_eq!(parse_cpu_speed("cpu MHz\t: 2400.00\n").ok(), Some(2400));
    }

    #[test]
    fn parse_sysfs_cpu_speed_converts_kilohertz_to_megahertz() {
        assert_eq!(parse_sysfs_cpu_speed("2400000\n").ok(), Some(2400));
        assert!(parse_sysfs_cpu_speed("0\n").is_err());
        assert!(parse_sysfs_cpu_speed("invalid\n").is_err());
    }

    #[test]
    fn disk_filter_accepts_only_writable_local_device_mounts() {
        assert!(is_local_writable_device("/dev/sda1", "ext4", "rw,relatime"));
        assert!(is_local_writable_device("/dev2/disk0", "ufs", "rw"));
        assert!(!is_local_writable_device(
            "/dev/sda1",
            "ext4",
            "ro,relatime"
        ));
        assert!(!is_local_writable_device("server:/data", "nfs4", "rw"));
        assert!(!is_local_writable_device("//server/share", "smbfs", "rw"));
        assert!(!is_local_writable_device("overlay", "overlay", "rw"));
    }

    #[test]
    fn mount_field_unescapes_octal_sequences() {
        assert_eq!(
            unescape_mount_field("/mnt/a\\040b\\011c\\134d"),
            b"/mnt/a b\tc\\d"
        );
    }
}
