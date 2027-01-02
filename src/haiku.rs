//! Haiku implementation.

use crate::{CpuTimeInfo, DiskInfo, Error, MemInfo};

const BFS_FILESYSTEM_NAME: [libc::c_char; 4] = [
    b'b' as libc::c_char,
    b'f' as libc::c_char,
    b's' as libc::c_char,
    0,
];

fn haiku_status_error(function: &str, status: libc::status_t) -> Error {
    Error::General(format!("{function} failed with status {status}"))
}

fn system_info() -> Result<libc::system_info, Error> {
    // SAFETY: `system_info` contains only integer fields and character arrays.
    let mut info: libc::system_info = unsafe { std::mem::zeroed() };
    // SAFETY: `info` is a valid, writable output pointer for this call.
    let status = unsafe { libc::get_system_info(&mut info) };
    if status != libc::B_OK {
        return Err(haiku_status_error("get_system_info", status));
    }
    Ok(info)
}

/// Get operation system type.
pub fn os_type() -> Result<String, Error> {
    Ok("haiku".to_string())
}

/// Get operation system release version.
pub fn os_release() -> Result<String, Error> {
    // SAFETY: `libc::uname` writes a zeroed `utsname` struct on success.
    // `name.release` is a fixed-size C string (typically 65 bytes) that
    // is null-terminated by `uname`.
    let release: Option<String> = unsafe {
        let mut name: libc::utsname = std::mem::zeroed();
        if libc::uname(&mut name) < 0 {
            None
        } else {
            // SAFETY: `name.release` is a valid C string (<= 65 bytes) written
            // by `uname`. It is null-terminated and contains ASCII.
            let cstr = std::ffi::CStr::from_ptr(name.release.as_mut_ptr());
            Some(cstr.to_string_lossy().to_string())
        }
    };
    match release {
        None => Err(Error::Unknown),
        Some(release) => Ok(release),
    }
}

/// Get cpu num quantity.
///
/// Notice, it returns the logical cpu quantity.
pub fn cpu_num() -> Result<u32, Error> {
    Ok(system_info()?.cpu_count)
}

/// Get cumulative CPU time counters for each logical CPU.
pub fn cpu_times() -> Result<Vec<CpuTimeInfo>, Error> {
    let system = system_info()?;
    let count = usize::try_from(system.cpu_count).map_err(|_| Error::Unknown)?;
    if count == 0 {
        return Err(Error::Unknown);
    }

    let mut cpu_infos = Vec::<std::mem::MaybeUninit<libc::cpu_info>>::new();
    cpu_infos
        .try_reserve_exact(count)
        .map_err(|error| Error::General(error.to_string()))?;
    // SAFETY: `MaybeUninit` values are valid before the API writes each CPU record.
    unsafe { cpu_infos.set_len(count) };

    // SAFETY: The buffer has `count` slots, and the count and per-record size
    // match the Haiku API contract.
    let status = unsafe {
        libc::_get_cpu_info_etc(
            0,
            system.cpu_count,
            cpu_infos.as_mut_ptr().cast(),
            std::mem::size_of::<libc::cpu_info>(),
        )
    };
    if status != libc::B_OK {
        return Err(haiku_status_error("_get_cpu_info_etc", status));
    }

    // SAFETY: `system_time` returns monotonic elapsed microseconds since boot.
    let total_time = u64::try_from(unsafe { libc::system_time() }).map_err(|_| Error::Unknown)?;
    let mut times = Vec::new();
    times
        .try_reserve_exact(count)
        .map_err(|error| Error::General(error.to_string()))?;
    for (index, cpu_info) in cpu_infos.iter().enumerate() {
        // SAFETY: The successful API call initialized every requested CPU record.
        if let Some(cpu) =
            cpu_time_from_info(index, unsafe { cpu_info.assume_init_ref() }, total_time)?
        {
            times.push(cpu);
        }
    }
    if times.is_empty() {
        return Err(Error::Unknown);
    }

    Ok(times)
}

fn cpu_time_from_info(
    index: usize,
    info: &libc::cpu_info,
    total_time: u64,
) -> Result<Option<CpuTimeInfo>, Error> {
    if !info.enabled {
        return Ok(None);
    }

    let active_time = u64::try_from(info.active_time).map_err(|_| Error::Unknown)?;
    if active_time > total_time {
        return Err(Error::Unknown);
    }

    Ok(Some(CpuTimeInfo {
        name: format!("cpu{index}"),
        active_time,
        total_time,
    }))
}

/// Get cpu speed.
///
/// Such as 2500, that is 2500 MHz.
pub fn cpu_speed() -> Result<u64, Error> {
    let mut node_count = 0;
    // SAFETY: Haiku allows a null topology pointer to query the required count.
    let status = unsafe { libc::get_cpu_topology_info(std::ptr::null_mut(), &mut node_count) };
    if status != libc::B_OK {
        return Err(haiku_status_error("get_cpu_topology_info", status));
    }

    let capacity = usize::try_from(node_count).map_err(|_| Error::Unknown)?;
    if capacity == 0 {
        return Ok(0);
    }

    let mut nodes = Vec::<std::mem::MaybeUninit<libc::cpu_topology_node_info>>::new();
    nodes
        .try_reserve_exact(capacity)
        .map_err(|error| Error::General(error.to_string()))?;
    // SAFETY: `MaybeUninit` values are valid before the API writes each node.
    unsafe { nodes.set_len(capacity) };

    let mut returned_count = node_count;
    // SAFETY: The buffer has `capacity` slots, and that capacity is passed in
    // `returned_count` as required by the Haiku API.
    let status = unsafe {
        libc::get_cpu_topology_info(
            nodes.as_mut_ptr().cast::<libc::cpu_topology_node_info>(),
            &mut returned_count,
        )
    };
    if status != libc::B_OK {
        return Err(haiku_status_error("get_cpu_topology_info", status));
    }

    let returned_count = usize::try_from(returned_count).map_err(|_| Error::Unknown)?;
    if returned_count > capacity {
        return Err(Error::General(
            "CPU topology returned more nodes than the allocated buffer".into(),
        ));
    }

    for node in nodes.iter().take(returned_count) {
        // SAFETY: A successful call initializes every node in the returned count.
        let node = unsafe { node.assume_init_ref() };
        if node.type_ == libc::B_TOPOLOGY_CORE {
            // SAFETY: `type_` identifies the active `core` union field.
            let frequency = unsafe { node.data.core.default_frequency };
            return Ok(frequency / 1_000_000);
        }
    }

    Ok(0)
}

/// Get current processes quantity.
pub fn proc_total() -> Result<u64, Error> {
    Ok(u64::from(system_info()?.used_teams))
}

/// Get memory information.
pub fn mem_info() -> Result<MemInfo, Error> {
    mem_info_from_system_info(&system_info()?)
}

/// Get disk information.
pub fn disk_info() -> Result<DiskInfo, Error> {
    let mut cookie = 0;
    let mut total = 0;
    let mut free = 0;

    loop {
        // SAFETY: `cookie` is a valid writable iterator state for `next_dev`.
        let device = unsafe { libc::next_dev(&mut cookie) };
        if device < 0 {
            break;
        }

        // SAFETY: `fs_info` contains only integer fields and character arrays.
        let mut info: libc::fs_info = unsafe { std::mem::zeroed() };
        // SAFETY: `device` came from `next_dev` and `info` is a valid output pointer.
        let status = unsafe { libc::fs_stat_dev(device, &mut info) };
        if status < 0 {
            return Err(haiku_status_error("fs_stat_dev", status));
        }

        if info.fsh_name.starts_with(&BFS_FILESYSTEM_NAME) {
            total = total
                .checked_add(blocks_to_kib(info.total_blocks, info.block_size)?)
                .ok_or(Error::Unknown)?;
            free = free
                .checked_add(blocks_to_kib(info.free_blocks, info.block_size)?)
                .ok_or(Error::Unknown)?;
        }
    }

    Ok(DiskInfo { total, free })
}

/// Get hostname.
pub fn hostname() -> Result<String, Error> {
    crate::get_hostname()
}

/// Get system boottime.
pub fn boottime() -> Result<libc::timeval, Error> {
    let info = system_info()?;
    let mut now: libc::time_t = 0;
    // SAFETY: `now` points to a valid, writable `time_t`.
    if unsafe { libc::time(&mut now) } == -1 {
        return Err(Error::IO(std::io::Error::last_os_error()));
    }
    boottime_from_epoch(now, info.boot_time)
}

fn boottime_from_epoch(now: libc::time_t, boot_time: i64) -> Result<libc::timeval, Error> {
    let uptime_micros = i128::from(now) * 1_000_000 - i128::from(boot_time);
    if uptime_micros < 0 {
        return Err(Error::General("system boot time is in the future".into()));
    }

    Ok(libc::timeval {
        tv_sec: libc::time_t::try_from(uptime_micros / 1_000_000).map_err(|_| Error::Unknown)?,
        tv_usec: libc::suseconds_t::try_from(uptime_micros % 1_000_000)
            .map_err(|_| Error::Unknown)?,
    })
}

fn pages_to_kib(pages: u64) -> Result<u64, Error> {
    let kib_per_page = u64::try_from(libc::B_PAGE_SIZE / 1024).map_err(|_| Error::Unknown)?;
    pages.checked_mul(kib_per_page).ok_or(Error::Unknown)
}

fn mem_info_from_system_info(info: &libc::system_info) -> Result<MemInfo, Error> {
    Ok(MemInfo {
        total: pages_to_kib(info.max_pages)?,
        free: pages_to_kib(info.max_pages.saturating_sub(info.used_pages))?,
        avail: info.free_memory / 1024,
        buffers: 0,
        cached: pages_to_kib(info.cached_pages)?,
        swap_total: pages_to_kib(info.max_swap_pages)?,
        swap_free: pages_to_kib(info.free_swap_pages)?,
    })
}

fn blocks_to_kib(blocks: libc::off_t, block_size: libc::off_t) -> Result<u64, Error> {
    let blocks = u64::try_from(blocks).map_err(|_| Error::Unknown)?;
    let block_size = u64::try_from(block_size).map_err(|_| Error::Unknown)?;
    blocks
        .checked_mul(block_size)
        .map(|bytes| bytes / 1024)
        .ok_or(Error::Unknown)
}

#[cfg(test)]
mod tests {
    use super::{
        blocks_to_kib, boottime_from_epoch, cpu_time_from_info, mem_info_from_system_info,
    };

    #[test]
    fn boottime_uses_elapsed_microseconds() {
        let Ok(value) = boottime_from_epoch(1_000, 500_800_000) else {
            panic!("boot time conversion failed");
        };

        assert_eq!(value.tv_sec, 499);
        assert_eq!(value.tv_usec, 200_000);
    }

    #[test]
    fn memory_values_are_reported_in_kibibytes() {
        // SAFETY: `system_info` contains only integer fields and character arrays.
        let mut info: libc::system_info = unsafe { std::mem::zeroed() };
        info.max_pages = 100;
        info.used_pages = 25;
        info.cached_pages = 10;
        info.free_memory = 64 * 1024;
        info.max_swap_pages = 40;
        info.free_swap_pages = 30;

        let Ok(memory) = mem_info_from_system_info(&info) else {
            panic!("memory conversion failed");
        };
        assert_eq!(memory.total, 400);
        assert_eq!(memory.free, 300);
        assert_eq!(memory.avail, 64);
        assert_eq!(memory.cached, 40);
        assert_eq!(memory.swap_total, 160);
        assert_eq!(memory.swap_free, 120);
    }

    #[test]
    fn cpu_time_uses_active_microseconds() {
        let info = libc::cpu_info {
            active_time: 400,
            enabled: true,
            current_frequency: 0,
        };
        let Ok(Some(cpu)) = cpu_time_from_info(2, &info, 1_000) else {
            panic!("CPU time conversion failed");
        };
        assert_eq!(cpu.name, "cpu2");
        assert_eq!(cpu.active_time, 400);
        assert_eq!(cpu.total_time, 1_000);
    }

    #[test]
    fn skips_disabled_cpus() {
        let info = libc::cpu_info {
            active_time: 0,
            enabled: false,
            current_frequency: 0,
        };
        assert!(matches!(cpu_time_from_info(0, &info, 1_000), Ok(None)));
    }

    #[test]
    fn disk_blocks_are_converted_to_kibibytes() {
        let Ok(size) = blocks_to_kib(8, 4096) else {
            panic!("disk size conversion failed");
        };
        assert_eq!(size, 32);
    }
}
