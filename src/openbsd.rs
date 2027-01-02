//! OpenBSD implementation.

use std::ffi::CStr;
use std::io;
use std::mem::{MaybeUninit, size_of, size_of_val};
use std::ptr::null_mut;

use crate::{CpuTimeInfo, DiskInfo, DiskIoInfo, Error, LoadAvg, MemInfo};

static OS_CTL_KERN: libc::c_int = 1;
static OS_KERN_BOOTTIME: libc::c_int = 21;

const HW_CPUSPEED: libc::c_int = 12;
const KERN_CPUSTATS: libc::c_int = 85;
const VM_UVMEXP: libc::c_int = 4;
const VFS_GENERIC: libc::c_int = 0;
const VFS_BCACHESTAT: libc::c_int = 3;
const HW_DISKSTATS: libc::c_int = 9;
const SWAP_NSWAP: libc::c_int = 3;
const SWAP_STATS: libc::c_int = 4;
const SWF_ENABLE: libc::c_int = 0x2;
const DEV_BSIZE: u64 = 512;
const BLOCKS_PER_KIB: u64 = 1024 / DEV_BSIZE;
const MNT_LOCAL: u32 = 0x0000_1000;
const CPUSTATS_ONLINE: u64 = 0x0001;
const CP_IDLE: usize = 5;

// These prefixes mirror the leading fields of the OpenBSD sysctl records.
#[repr(C)]
struct UvmexpPrefix {
    pagesize: libc::c_int,
    _pagemask: libc::c_int,
    _pageshift: libc::c_int,
    npages: libc::c_int,
    free: libc::c_int,
    _active: libc::c_int,
    inactive: libc::c_int,
}

#[repr(C)]
struct BcacheStatsPrefix {
    _numbufs: i64,
    numbufpages: i64,
}

#[repr(C)]
struct CpuStatsPrefix {
    time: [u64; 6],
    flags: u64,
}

// Mirrors struct diskstats from OpenBSD's sys/sys/disk.h.
#[repr(C)]
struct DiskStats {
    ds_name: [libc::c_char; 16],
    _ds_busy: libc::c_int,
    _ds_rxfer: u64,
    _ds_wxfer: u64,
    _ds_seek: u64,
    ds_rbytes: u64,
    ds_wbytes: u64,
    _ds_attachtime: libc::timeval,
    _ds_timestamp: libc::timeval,
    _ds_time: libc::timeval,
}

// OpenBSD libc does not expose swapent, so mirror its public sys/swap.h layout.
#[repr(C)]
struct SwapEntry {
    _device: libc::dev_t,
    flags: libc::c_int,
    nblks: libc::c_int,
    inuse: libc::c_int,
    _priority: libc::c_int,
    _path: [libc::c_char; libc::PATH_MAX as usize],
}

unsafe extern "C" {
    fn swapctl(cmd: libc::c_int, arg: *mut libc::c_void, misc: libc::c_int) -> libc::c_int;
}
/// Get operation system type.
pub fn os_type() -> Result<String, Error> {
    Ok("openbsd".to_string())
}

/// Get operation system release version.
pub fn os_release() -> Result<String, Error> {
    let mut name = MaybeUninit::<libc::utsname>::uninit();
    // SAFETY: `name` points to storage for the `utsname` output.
    if unsafe { libc::uname(name.as_mut_ptr()) } == -1 {
        return Err(Error::IO(io::Error::last_os_error()));
    }

    // SAFETY: `uname` returned success and initialized the output value.
    let name = unsafe { name.assume_init() };
    // SAFETY: `uname` writes a null-terminated release string to this field.
    let release = unsafe { CStr::from_ptr(name.release.as_ptr()) };
    Ok(release.to_string_lossy().into_owned())
}

/// Get cpu num quantity.
///
/// Notice, it returns the logical cpu quantity.
pub fn cpu_num() -> Result<u32, Error> {
    // SAFETY: `libc::sysconf` returns the number of online processors.
    // The return value is validated (>= 1, <= u32::MAX) below before use.
    let ret = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
    if ret < 1 || ret as i64 > u32::MAX as i64 {
        Err(Error::IO(std::io::Error::last_os_error()))
    } else {
        Ok(ret as u32)
    }
}

/// Get cumulative CPU time counters for each logical CPU.
pub fn cpu_times() -> Result<Vec<CpuTimeInfo>, Error> {
    // Enumerate configured CPUs because the online CPU count does not identify
    // CPU indexes when the system has offline CPUs.
    // SAFETY: `sysconf` takes a scalar name and does not dereference pointers.
    let count = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_CONF) };
    if count < 1 {
        return Err(Error::IO(io::Error::last_os_error()));
    }

    let count = usize::try_from(count).map_err(|_| Error::Unknown)?;
    let mut times = Vec::new();
    times
        .try_reserve_exact(count)
        .map_err(|error| Error::General(error.to_string()))?;
    for index in 0..count {
        let index = libc::c_int::try_from(index).map_err(|_| Error::Unknown)?;
        let mut mib = [libc::CTL_KERN, KERN_CPUSTATS, index];
        let record = read_sysctl_record(&mut mib)?;
        let stats = parse_cpu_stats(&record)?;
        if let Some(cpu) = cpu_time_from_stats(index, &stats)? {
            times.push(cpu);
        }
    }

    if times.is_empty() {
        return Err(Error::Unknown);
    }
    Ok(times)
}

fn cpu_time_from_stats(
    index: libc::c_int,
    stats: &CpuStatsPrefix,
) -> Result<Option<CpuTimeInfo>, Error> {
    if stats.flags & CPUSTATS_ONLINE == 0 {
        return Ok(None);
    }

    let total_time = stats.time.iter().try_fold(0_u64, |total, state| {
        total.checked_add(*state).ok_or(Error::Unknown)
    })?;
    let active_time = total_time
        .checked_sub(stats.time[CP_IDLE])
        .ok_or(Error::Unknown)?;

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
    let mut mib = [libc::CTL_HW, HW_CPUSPEED];
    let mut speed = MaybeUninit::<libc::c_uint>::uninit();
    let mut size = size_of::<libc::c_uint>();
    // SAFETY: `mib` is a valid two-element array, and `speed` and `size` are
    // valid output pointers for the CPU speed sysctl.
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            speed.as_mut_ptr().cast(),
            &mut size,
            null_mut(),
            0,
        )
    } == -1
    {
        return Err(Error::IO(io::Error::last_os_error()));
    }
    if size != size_of::<libc::c_uint>() {
        return Err(Error::Unknown);
    }

    // SAFETY: `sysctl` returned success and wrote one c_uint.
    let speed = unsafe { speed.assume_init() };
    if speed == 0 {
        Err(Error::Unknown)
    } else {
        Ok(u64::from(speed))
    }
}

/// Get system load average value.
pub fn loadavg() -> Result<LoadAvg, Error> {
    let mut l: [f64; 3] = [0f64; 3];
    // SAFETY: `l` has exactly 3 elements and `getloadavg` writes at most 3 f64s
    // into it. Returns < 3 on failure, which is handled below.
    if unsafe { libc::getloadavg(l.as_mut_ptr(), l.len() as libc::c_int) } < 3 {
        Err(Error::Unknown)
    } else {
        Ok(LoadAvg {
            one: l[0],
            five: l[1],
            fifteen: l[2],
        })
    }
}

/// Get current processes quantity.
pub fn proc_total() -> Result<u64, Error> {
    let mut count_mib = [libc::CTL_KERN, libc::KERN_NPROCS];
    let mut count = MaybeUninit::<libc::c_int>::uninit();
    let mut size = size_of::<libc::c_int>();
    // SAFETY: `count_mib` is a valid two-element array, and `count` and `size`
    // are valid output pointers for the process count sysctl.
    if unsafe {
        libc::sysctl(
            count_mib.as_mut_ptr(),
            count_mib.len() as libc::c_uint,
            count.as_mut_ptr().cast(),
            &mut size,
            null_mut(),
            0,
        )
    } == -1
    {
        return Err(Error::IO(io::Error::last_os_error()));
    }
    if size != size_of::<libc::c_int>() {
        return Err(Error::Unknown);
    }
    // SAFETY: `sysctl` returned success and wrote one c_int.
    let capacity = usize::try_from(unsafe { count.assume_init() }).map_err(|_| Error::Unknown)?;
    if capacity == 0 {
        return Err(Error::Unknown);
    }

    let process_size = size_of::<libc::kinfo_proc>();
    let process_size_mib = libc::c_int::try_from(process_size).map_err(|_| Error::Unknown)?;
    let mut processes = Vec::<MaybeUninit<libc::kinfo_proc>>::new();
    processes
        .try_reserve_exact(capacity)
        .map_err(|error| Error::General(error.to_string()))?;
    processes.resize_with(capacity, MaybeUninit::uninit);
    let buffer_size = capacity.checked_mul(process_size).ok_or(Error::Unknown)?;
    let mut size = buffer_size;
    let mut process_mib = [
        libc::CTL_KERN,
        libc::KERN_PROC,
        libc::KERN_PROC_ALL,
        0,
        process_size_mib,
        libc::c_int::try_from(capacity).map_err(|_| Error::Unknown)?,
    ];
    // SAFETY: `process_mib` matches the KERN_PROC_ALL MIB, and `processes` has
    // space for the requested number of kinfo_proc records.
    if unsafe {
        libc::sysctl(
            process_mib.as_mut_ptr(),
            process_mib.len() as libc::c_uint,
            processes.as_mut_ptr().cast(),
            &mut size,
            null_mut(),
            0,
        )
    } == -1
    {
        return Err(Error::IO(io::Error::last_os_error()));
    }
    if size % process_size != 0 || size > buffer_size {
        return Err(Error::Unknown);
    }

    let mut total = 0_u64;
    for process in processes.iter().take(size / process_size) {
        // SAFETY: The successful sysctl call initialized each returned record.
        let pid = unsafe { std::ptr::addr_of!((*process.as_ptr()).p_pid).read() };
        if pid != 0 {
            total = total.checked_add(1).ok_or(Error::Unknown)?;
        }
    }
    if total == 0 {
        Err(Error::Unknown)
    } else {
        Ok(total)
    }
}

/// Get memory information.
pub fn mem_info() -> Result<MemInfo, Error> {
    let mut uvm_mib = [libc::CTL_VM, VM_UVMEXP];
    let uvm = read_sysctl_record(&mut uvm_mib)?;
    let (page_size, total_pages, free_pages, inactive_pages) = parse_uvmexp(&uvm)?;
    if page_size <= 0 || total_pages <= 0 || free_pages < 0 || inactive_pages < 0 {
        return Err(Error::Unknown);
    }
    let page_size = u64::try_from(page_size).map_err(|_| Error::Unknown)?;
    let total_pages = u64::try_from(total_pages).map_err(|_| Error::Unknown)?;
    let free_pages = u64::try_from(free_pages).map_err(|_| Error::Unknown)?;
    let inactive_pages = u64::try_from(inactive_pages).map_err(|_| Error::Unknown)?;
    let avail_pages = free_pages
        .checked_add(inactive_pages)
        .filter(|pages| *pages <= total_pages)
        .ok_or(Error::Unknown)?;

    let mut bcache_mib = [libc::CTL_VFS, VFS_GENERIC, VFS_BCACHESTAT];
    let bcache = read_sysctl_record(&mut bcache_mib)?;
    let cached_pages = u64::try_from(parse_bcache_pages(&bcache)?).map_err(|_| Error::Unknown)?;
    let (swap_total, swap_free) = swap_memory_kib()?;

    Ok(MemInfo {
        total: pages_to_kib(total_pages, page_size)?,
        free: pages_to_kib(free_pages, page_size)?,
        avail: pages_to_kib(avail_pages, page_size)?,
        buffers: 0,
        cached: pages_to_kib(cached_pages, page_size)?,
        swap_total,
        swap_free,
    })
}

/// Get disk information.
pub fn disk_info() -> Result<DiskInfo, Error> {
    // SAFETY: A null buffer with a zero size asks getfsstat for the mount count.
    let count = unsafe { libc::getfsstat(null_mut(), 0, libc::MNT_WAIT) };
    if count == -1 {
        return Err(Error::IO(io::Error::last_os_error()));
    }

    let count = usize::try_from(count).map_err(|_| Error::Unknown)?;
    let mut mounts = Vec::<MaybeUninit<libc::statfs>>::new();
    mounts
        .try_reserve_exact(count)
        .map_err(|error| Error::General(error.to_string()))?;
    mounts.resize_with(count, MaybeUninit::uninit);
    let buffer_size = count
        .checked_mul(size_of::<libc::statfs>())
        .ok_or(Error::Unknown)?;

    // SAFETY: `mounts` has space for `count` statfs records, and `buffer_size`
    // is the size of that storage in bytes.
    let written =
        unsafe { libc::getfsstat(mounts.as_mut_ptr().cast(), buffer_size, libc::MNT_WAIT) };
    if written == -1 {
        return Err(Error::IO(io::Error::last_os_error()));
    }

    let written = usize::try_from(written).map_err(|_| Error::Unknown)?;
    if written > count {
        return Err(Error::Unknown);
    }
    // SAFETY: getfsstat returned success and initialized each reported record.
    let mounts: &[libc::statfs] =
        unsafe { std::slice::from_raw_parts(mounts.as_ptr().cast(), written) };

    let mut total_bytes = 0_u128;
    let mut free_bytes = 0_u128;
    for mount in mounts {
        if mount.f_flags & MNT_LOCAL == 0 {
            continue;
        }

        total_bytes = total_bytes
            .checked_add(
                u128::from(mount.f_blocks)
                    .checked_mul(u128::from(mount.f_bsize))
                    .ok_or(Error::Unknown)?,
            )
            .ok_or(Error::Unknown)?;
        free_bytes = free_bytes
            .checked_add(
                u128::from(mount.f_bfree)
                    .checked_mul(u128::from(mount.f_bsize))
                    .ok_or(Error::Unknown)?,
            )
            .ok_or(Error::Unknown)?;
    }

    Ok(DiskInfo {
        total: bytes_to_kib(total_bytes)?,
        free: bytes_to_kib(free_bytes)?,
    })
}

/// Get cumulative read and write byte counts for each disk device.
///
/// Compare snapshots to calculate disk I/O rates.
pub fn disk_io() -> Result<Vec<DiskIoInfo>, Error> {
    let mut mib = [libc::CTL_HW, HW_DISKSTATS];
    let mut size = 0;
    // SAFETY: A null output pointer asks sysctl for the required buffer size.
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            null_mut(),
            &mut size,
            null_mut(),
            0,
        )
    } == -1
    {
        return Err(Error::IO(io::Error::last_os_error()));
    }

    let stats_size = size_of::<DiskStats>();
    if size == 0 {
        return Ok(Vec::new());
    }
    if size % stats_size != 0 {
        return Err(Error::Unknown);
    }

    let count = size / stats_size;
    let buffer_size = count.checked_mul(stats_size).ok_or(Error::Unknown)?;
    let mut stats = Vec::<MaybeUninit<DiskStats>>::new();
    stats
        .try_reserve_exact(count)
        .map_err(|error| Error::General(error.to_string()))?;
    stats.resize_with(count, MaybeUninit::uninit);

    let mut written = buffer_size;
    // SAFETY: `stats` has `count` aligned slots and `written` is their size in bytes.
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            stats.as_mut_ptr().cast(),
            &mut written,
            null_mut(),
            0,
        )
    } == -1
    {
        return Err(Error::IO(io::Error::last_os_error()));
    }
    if written > buffer_size || written % stats_size != 0 {
        return Err(Error::Unknown);
    }

    let mut disks = Vec::new();
    disks
        .try_reserve_exact(written / stats_size)
        .map_err(|error| Error::General(error.to_string()))?;
    for stats in stats.iter().take(written / stats_size) {
        // SAFETY: The successful sysctl call initialized each returned record.
        disks.push(disk_io_from_stats(unsafe { stats.assume_init_ref() })?);
    }

    Ok(disks)
}

fn disk_io_from_stats(stats: &DiskStats) -> Result<DiskIoInfo, Error> {
    let name_bytes = stats
        .ds_name
        .iter()
        .take_while(|byte| **byte != 0)
        .map(|byte| *byte as u8)
        .collect::<Vec<_>>();
    if name_bytes.is_empty() {
        return Err(Error::Unknown);
    }

    Ok(DiskIoInfo {
        name: String::from_utf8_lossy(&name_bytes).into_owned(),
        read_bytes: stats.ds_rbytes,
        write_bytes: stats.ds_wbytes,
    })
}

fn read_sysctl_record(mib: &mut [libc::c_int]) -> Result<Vec<u8>, Error> {
    let mut size = 0;
    // SAFETY: `mib` is a valid sysctl name. A null output pointer asks sysctl
    // for the required record size.
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            null_mut(),
            &mut size,
            null_mut(),
            0,
        )
    } == -1
    {
        return Err(Error::IO(io::Error::last_os_error()));
    }
    if size == 0 {
        return Err(Error::Unknown);
    }

    let mut record = Vec::new();
    record
        .try_reserve_exact(size)
        .map_err(|error| Error::General(error.to_string()))?;
    record.resize(size, 0);
    let mut written = size;
    // SAFETY: `record` has `size` writable bytes, as reported by the first
    // sysctl call.
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            record.as_mut_ptr().cast(),
            &mut written,
            null_mut(),
            0,
        )
    } == -1
    {
        return Err(Error::IO(io::Error::last_os_error()));
    }
    if written > size {
        return Err(Error::Unknown);
    }
    record.truncate(written);
    Ok(record)
}

fn parse_uvmexp(
    data: &[u8],
) -> Result<(libc::c_int, libc::c_int, libc::c_int, libc::c_int), Error> {
    if data.len() < size_of::<UvmexpPrefix>() {
        return Err(Error::Unknown);
    }

    Ok((
        read_i32(data, std::mem::offset_of!(UvmexpPrefix, pagesize))?,
        read_i32(data, std::mem::offset_of!(UvmexpPrefix, npages))?,
        read_i32(data, std::mem::offset_of!(UvmexpPrefix, free))?,
        read_i32(data, std::mem::offset_of!(UvmexpPrefix, inactive))?,
    ))
}

fn parse_bcache_pages(data: &[u8]) -> Result<i64, Error> {
    if data.len() < size_of::<BcacheStatsPrefix>() {
        return Err(Error::Unknown);
    }
    read_i64(data, std::mem::offset_of!(BcacheStatsPrefix, numbufpages))
}

fn parse_cpu_stats(data: &[u8]) -> Result<CpuStatsPrefix, Error> {
    if data.len() < size_of::<CpuStatsPrefix>() {
        return Err(Error::Unknown);
    }

    let mut time = [0; 6];
    let offset = std::mem::offset_of!(CpuStatsPrefix, time);
    for (index, state) in time.iter_mut().enumerate() {
        *state = read_u64(
            data,
            offset
                .checked_add(index.checked_mul(size_of::<u64>()).ok_or(Error::Unknown)?)
                .ok_or(Error::Unknown)?,
        )?;
    }

    Ok(CpuStatsPrefix {
        time,
        flags: read_u64(data, std::mem::offset_of!(CpuStatsPrefix, flags))?,
    })
}

fn read_i32(data: &[u8], offset: usize) -> Result<libc::c_int, Error> {
    let end = offset
        .checked_add(size_of::<libc::c_int>())
        .ok_or(Error::Unknown)?;
    let bytes = data.get(offset..end).ok_or(Error::Unknown)?;
    let bytes = bytes.try_into().map_err(|_| Error::Unknown)?;
    Ok(libc::c_int::from_ne_bytes(bytes))
}

fn read_u64(data: &[u8], offset: usize) -> Result<u64, Error> {
    let end = offset.checked_add(size_of::<u64>()).ok_or(Error::Unknown)?;
    let bytes = data.get(offset..end).ok_or(Error::Unknown)?;
    let bytes = bytes.try_into().map_err(|_| Error::Unknown)?;
    Ok(u64::from_ne_bytes(bytes))
}

fn read_i64(data: &[u8], offset: usize) -> Result<i64, Error> {
    let end = offset.checked_add(size_of::<i64>()).ok_or(Error::Unknown)?;
    let bytes = data.get(offset..end).ok_or(Error::Unknown)?;
    let bytes = bytes.try_into().map_err(|_| Error::Unknown)?;
    Ok(i64::from_ne_bytes(bytes))
}

fn swap_memory_kib() -> Result<(u64, u64), Error> {
    // SAFETY: `SWAP_NSWAP` accepts a null pointer to return the swap-device count.
    let count = unsafe { swapctl(SWAP_NSWAP, null_mut(), 0) };
    if count == -1 {
        return Err(Error::IO(io::Error::last_os_error()));
    }
    let capacity = usize::try_from(count).map_err(|_| Error::Unknown)?;
    if capacity == 0 {
        return Ok((0, 0));
    }

    let mut entries = Vec::<MaybeUninit<SwapEntry>>::new();
    entries
        .try_reserve_exact(capacity)
        .map_err(|error| Error::General(error.to_string()))?;
    entries.resize_with(capacity, MaybeUninit::uninit);
    // SAFETY: `entries` has room for `capacity` swap entries, matching the
    // count returned by `SWAP_NSWAP`.
    let returned = unsafe { swapctl(SWAP_STATS, entries.as_mut_ptr().cast(), count) };
    if returned == -1 {
        return Err(Error::IO(io::Error::last_os_error()));
    }
    if returned != count {
        return Err(Error::Unknown);
    }

    let mut total = 0_u64;
    let mut free = 0_u64;
    for entry in &entries {
        // SAFETY: `swapctl` returned success and initialized every entry.
        let entry = unsafe { entry.assume_init_ref() };
        if entry.flags & SWF_ENABLE == 0 {
            continue;
        }

        let blocks = u64::try_from(entry.nblks).map_err(|_| Error::Unknown)?;
        let used = u64::try_from(entry.inuse).map_err(|_| Error::Unknown)?;
        let free_blocks = blocks.checked_sub(used).ok_or(Error::Unknown)?;
        total = total
            .checked_add(blocks / BLOCKS_PER_KIB)
            .ok_or(Error::Unknown)?;
        free = free
            .checked_add(free_blocks / BLOCKS_PER_KIB)
            .ok_or(Error::Unknown)?;
    }

    Ok((total, free))
}

fn pages_to_kib(pages: u64, page_size: u64) -> Result<u64, Error> {
    let bytes = u128::from(pages)
        .checked_mul(u128::from(page_size))
        .ok_or(Error::Unknown)?;
    bytes_to_kib(bytes)
}

fn bytes_to_kib(bytes: u128) -> Result<u64, Error> {
    u64::try_from(bytes / 1024).map_err(|_| Error::Unknown)
}

#[cfg(test)]
mod tests {
    use super::{
        BcacheStatsPrefix, CpuStatsPrefix, DiskStats, UvmexpPrefix, cpu_time_from_stats,
        disk_io_from_stats, parse_bcache_pages, parse_cpu_stats, parse_uvmexp,
    };
    use std::mem::{offset_of, size_of};

    fn write_i32(data: &mut [u8], offset: usize, value: i32) {
        let end = offset + size_of::<i32>();
        data[offset..end].copy_from_slice(&value.to_ne_bytes());
    }

    fn write_u64(data: &mut [u8], offset: usize, value: u64) {
        let end = offset + size_of::<u64>();
        data[offset..end].copy_from_slice(&value.to_ne_bytes());
    }

    #[test]
    fn parses_openbsd_memory_sysctl_prefixes() {
        let mut uvm = vec![0; size_of::<UvmexpPrefix>()];
        write_i32(&mut uvm, offset_of!(UvmexpPrefix, pagesize), 4_096);
        write_i32(&mut uvm, offset_of!(UvmexpPrefix, npages), 2_000);
        write_i32(&mut uvm, offset_of!(UvmexpPrefix, free), 300);
        write_i32(&mut uvm, offset_of!(UvmexpPrefix, inactive), 200);
        assert_eq!(parse_uvmexp(&uvm).ok(), Some((4_096, 2_000, 300, 200)));

        let mut bcache = vec![0; size_of::<BcacheStatsPrefix>()];
        let offset = offset_of!(BcacheStatsPrefix, numbufpages);
        bcache[offset..offset + size_of::<i64>()].copy_from_slice(&120_i64.to_ne_bytes());
        assert_eq!(parse_bcache_pages(&bcache).ok(), Some(120));
    }

    #[test]
    fn rejects_truncated_openbsd_memory_sysctl_records() {
        assert!(parse_uvmexp(&[0; size_of::<UvmexpPrefix>() - 1]).is_err());
        assert!(parse_bcache_pages(&[0; size_of::<BcacheStatsPrefix>() - 1]).is_err());
    }

    #[test]
    fn parses_openbsd_cpu_counters_and_skips_offline_cpus() {
        let mut bytes = vec![0; size_of::<CpuStatsPrefix>()];
        let time_offset = offset_of!(CpuStatsPrefix, time);
        for (index, value) in [10, 2, 20, 3, 4, 50].into_iter().enumerate() {
            write_u64(&mut bytes, time_offset + index * size_of::<u64>(), value);
        }
        write_u64(&mut bytes, offset_of!(CpuStatsPrefix, flags), 1);

        let Ok(stats) = parse_cpu_stats(&bytes) else {
            panic!("CPU stats parsing failed");
        };
        let Ok(Some(cpu)) = cpu_time_from_stats(2, &stats) else {
            panic!("CPU stats conversion failed");
        };
        assert_eq!(cpu.name, "cpu2");
        assert_eq!(cpu.active_time, 39);
        assert_eq!(cpu.total_time, 89);

        write_u64(&mut bytes, offset_of!(CpuStatsPrefix, flags), 0);
        let Ok(stats) = parse_cpu_stats(&bytes) else {
            panic!("offline CPU stats parsing failed");
        };
        assert!(matches!(cpu_time_from_stats(2, &stats), Ok(None)));
    }

    #[test]
    fn rejects_truncated_openbsd_cpu_stats() {
        assert!(parse_cpu_stats(&[0; size_of::<CpuStatsPrefix>() - 1]).is_err());
    }

    #[test]
    fn maps_openbsd_disk_byte_counters() {
        let mut name = [0; 16];
        name[..3].copy_from_slice(&[
            b's' as libc::c_char,
            b'd' as libc::c_char,
            b'0' as libc::c_char,
        ]);
        let stats = DiskStats {
            ds_name: name,
            _ds_busy: 0,
            _ds_rxfer: 0,
            _ds_wxfer: 0,
            _ds_seek: 0,
            ds_rbytes: 4_096,
            ds_wbytes: 8_192,
            _ds_attachtime: libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
            _ds_timestamp: libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
            _ds_time: libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
        };

        let Ok(disk) = disk_io_from_stats(&stats) else {
            panic!("disk stats conversion failed");
        };
        assert_eq!(disk.name, "sd0");
        assert_eq!(disk.read_bytes, 4_096);
        assert_eq!(disk.write_bytes, 8_192);
    }
}

/// Get hostname.
pub fn hostname() -> Result<String, Error> {
    crate::get_hostname()
}

/// Get system boottime.
pub fn boottime() -> Result<libc::timeval, Error> {
    let mut bt = libc::timeval {
        tv_sec: 0,
        tv_usec: 0,
    };

    let mib = [OS_CTL_KERN, OS_KERN_BOOTTIME];
    let mut size: libc::size_t = size_of_val(&bt) as libc::size_t;
    let ret = unsafe {
        // SAFETY: `mib` is a valid 2-element array. `bt` is a valid `timeval`
        // passed by reference. `sysctl` writes at most `size` bytes into `bt`.
        libc::sysctl(
            mib.as_ptr(),
            2,
            &mut bt as *mut libc::timeval as *mut libc::c_void,
            &mut size,
            null_mut(),
            0,
        )
    };
    if ret == -1 {
        Err(Error::IO(std::io::Error::last_os_error()))
    } else {
        Ok(bt)
    }
}
