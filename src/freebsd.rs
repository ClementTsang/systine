//! FreeBSD implementation.

use std::ffi::CStr;
use std::io;
use std::mem::size_of_val;
use std::mem::{MaybeUninit, size_of};
use std::ptr::{addr_of, null_mut};

use crate::{DiskInfo, Error, LoadAvg, MemInfo};

static OS_CTL_KERN: libc::c_int = 1;
static OS_KERN_BOOTTIME: libc::c_int = 21;

// libc does not expose xswdev, so model the kernel ABI layouts used by versions 1 and 2.
#[repr(C)]
struct SwapInfoV1 {
    _version: libc::c_uint,
    _device: u32,
    _flags: libc::c_int,
    blocks: libc::c_int,
    used: libc::c_int,
}

#[repr(C)]
struct SwapInfoV2 {
    _version: libc::c_uint,
    _device: u64,
    _flags: libc::c_int,
    blocks: libc::c_int,
    used: libc::c_int,
}

/// Get operation system type.
pub fn os_type() -> Result<String, Error> {
    Ok("freebsd".to_string())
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

/// Get cpu speed.
///
/// Such as 2500, that is 2500 MHz.
pub fn cpu_speed() -> Result<u64, Error> {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        let mut frequency = MaybeUninit::<u64>::uninit();
        let mut size = size_of::<u64>();
        // SAFETY: `frequency` and `size` are valid output pointers for the
        // `machdep.tsc_freq` sysctl value.
        if unsafe {
            libc::sysctlbyname(
                c"machdep.tsc_freq".as_ptr(),
                frequency.as_mut_ptr().cast(),
                &mut size,
                null_mut(),
                0,
            )
        } == -1
        {
            return Err(Error::IO(io::Error::last_os_error()));
        }
        if size != size_of::<u64>() {
            return Err(Error::Unknown);
        }
        // SAFETY: `sysctlbyname` returned success and wrote one `u64`.
        let frequency = unsafe { frequency.assume_init() };
        if frequency == 0 {
            return Err(Error::Unknown);
        }
        Ok(frequency / 1_000_000)
    }

    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    Ok(1_000)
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
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PROC];
    let mut size = 0;
    // SAFETY: The MIB is a valid three-element array. A null output pointer
    // asks sysctl for the required buffer size.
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

    let process_size = size_of::<libc::kinfo_proc>();
    if size % process_size != 0 {
        return Err(Error::Unknown);
    }

    let capacity = size / process_size;
    let mut processes = Vec::<MaybeUninit<libc::kinfo_proc>>::new();
    processes
        .try_reserve_exact(capacity)
        .map_err(|error| Error::General(error.to_string()))?;
    processes.resize_with(capacity, MaybeUninit::uninit);

    // SAFETY: The vector has space for `capacity` process records, and `size`
    // is the byte count requested by the first sysctl call.
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            processes.as_mut_ptr().cast(),
            &mut size,
            null_mut(),
            0,
        )
    } == -1
    {
        return Err(Error::IO(io::Error::last_os_error()));
    }
    if size % process_size != 0 || size / process_size > capacity {
        return Err(Error::Unknown);
    }

    let mut count = 0_u64;
    for process in processes.iter().take(size / process_size) {
        // SAFETY: The successful sysctl call initialized each returned record.
        let pid = unsafe { addr_of!((*process.as_ptr()).ki_pid).read() };
        if pid != 0 {
            count = count.checked_add(1).ok_or(Error::Unknown)?;
        }
    }
    if count == 0 {
        Err(Error::Unknown)
    } else {
        Ok(count)
    }
}

/// Get memory information.
pub fn mem_info() -> Result<MemInfo, Error> {
    let mut info = MemInfo {
        total: 0,
        free: 0,
        avail: 0,
        buffers: 0,
        cached: 0,
        swap_total: 0,
        swap_free: 0,
    };

    info.total = bytes_to_kib(u128::from(read_sysctl_ulong(c"hw.realmem")?))?;
    let _ = read_sysctl_ulong(c"hw.physmem")?;

    let mut vmt = MaybeUninit::<libc::vmtotal>::uninit();
    let mut mib = [libc::CTL_VM, libc::VM_TOTAL];
    let mut size = size_of::<libc::vmtotal>();
    // SAFETY: `mib` is a valid two-element array, and `vmt` and `size` are
    // valid output pointers for the `VM_TOTAL` sysctl value.
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            vmt.as_mut_ptr().cast(),
            &mut size,
            null_mut(),
            0,
        )
    } == -1
    {
        return Err(Error::IO(io::Error::last_os_error()));
    }
    if size != size_of::<libc::vmtotal>() {
        return Err(Error::Unknown);
    }
    // SAFETY: `sysctl` returned success and wrote one `vmtotal`.
    let vmt = unsafe { vmt.assume_init() };

    let page_size = page_size_bytes()?;
    info.free = bytes_to_kib(
        u128::from(vmt.t_free)
            .checked_mul(u128::from(page_size))
            .ok_or(Error::Unknown)?,
    )?;

    let mut swap_mib = [0; 3];
    let mut mib_size = swap_mib.len();
    // SAFETY: `swap_mib` has enough space for the name and its index. The
    // function writes the MIB length to `mib_size`.
    if unsafe {
        libc::sysctlnametomib(
            c"vm.swap_info".as_ptr(),
            swap_mib.as_mut_ptr(),
            &mut mib_size,
        )
    } == -1
    {
        return Err(Error::IO(io::Error::last_os_error()));
    }
    if mib_size != 2 {
        return Err(Error::Unknown);
    }

    let mut index = 0;
    let mut swap_total = 0_u128;
    let mut swap_free = 0_u128;
    while let Some((blocks, used)) = read_swap_info(&mut swap_mib, index)? {
        let free_blocks = blocks.checked_sub(used).ok_or(Error::Unknown)?;
        swap_total = swap_total
            .checked_add(
                u128::from(blocks)
                    .checked_mul(u128::from(page_size))
                    .ok_or(Error::Unknown)?,
            )
            .ok_or(Error::Unknown)?;
        swap_free = swap_free
            .checked_add(
                u128::from(free_blocks)
                    .checked_mul(u128::from(page_size))
                    .ok_or(Error::Unknown)?,
            )
            .ok_or(Error::Unknown)?;
        index = index.checked_add(1).ok_or(Error::Unknown)?;
    }

    info.swap_total = bytes_to_kib(swap_total)?;
    info.swap_free = bytes_to_kib(swap_free)?;
    Ok(info)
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
        .and_then(|size| libc::c_long::try_from(size).ok())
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
        if mount.f_flags & (libc::MNT_LOCAL | libc::MNT_IGNORE) != libc::MNT_LOCAL {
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

fn read_sysctl_ulong(name: &CStr) -> Result<libc::c_ulong, Error> {
    let mut value = MaybeUninit::<libc::c_ulong>::uninit();
    let mut size = size_of::<libc::c_ulong>();
    // SAFETY: `name` is a valid C string and `value` and `size` are valid
    // output pointers for the sysctl value.
    if unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            &mut size,
            null_mut(),
            0,
        )
    } == -1
    {
        return Err(Error::IO(io::Error::last_os_error()));
    }
    if size != size_of::<libc::c_ulong>() {
        return Err(Error::Unknown);
    }
    // SAFETY: sysctlbyname returned success and wrote one c_ulong.
    Ok(unsafe { value.assume_init() })
}

fn page_size_bytes() -> Result<u64, Error> {
    // SAFETY: `sysconf` takes a scalar name and does not dereference pointers.
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if page_size <= 0 {
        return Err(Error::IO(io::Error::last_os_error()));
    }
    u64::try_from(page_size).map_err(|_| Error::Unknown)
}

fn bytes_to_kib(bytes: u128) -> Result<u64, Error> {
    u64::try_from(bytes / 1024).map_err(|_| Error::Unknown)
}

fn read_swap_info(
    mib: &mut [libc::c_int; 3],
    index: libc::c_int,
) -> Result<Option<(u64, u64)>, Error> {
    let mut data = [0_u8; 32];
    let mut size = data.len();
    mib[2] = index;
    // SAFETY: `mib` contains the swap-info MIB and index, and `data` is a
    // writable output buffer large enough for the supported xswdev layouts.
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            data.as_mut_ptr().cast(),
            &mut size,
            null_mut(),
            0,
        )
    } == -1
    {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ENOENT) {
            return Ok(None);
        }
        return Err(Error::IO(error));
    }

    if size > data.len() {
        return Err(Error::Unknown);
    }
    parse_swap_info(&data[..size]).map(Some)
}

fn parse_swap_info(data: &[u8]) -> Result<(u64, u64), Error> {
    if data.len() < size_of::<libc::c_uint>() {
        return Err(Error::Unknown);
    }

    let version = libc::c_uint::from_ne_bytes([data[0], data[1], data[2], data[3]]);
    let (blocks_offset, used_offset, record_size) = match version {
        1 => (
            std::mem::offset_of!(SwapInfoV1, blocks),
            std::mem::offset_of!(SwapInfoV1, used),
            size_of::<SwapInfoV1>(),
        ),
        2 => (
            std::mem::offset_of!(SwapInfoV2, blocks),
            std::mem::offset_of!(SwapInfoV2, used),
            size_of::<SwapInfoV2>(),
        ),
        _ => return Err(Error::Unknown),
    };
    if data.len() < record_size {
        return Err(Error::Unknown);
    }

    let blocks = read_swap_count(data, blocks_offset)?;
    let used = read_swap_count(data, used_offset)?;
    let blocks = u64::try_from(blocks).map_err(|_| Error::Unknown)?;
    let used = u64::try_from(used).map_err(|_| Error::Unknown)?;
    Ok((blocks, used))
}

fn read_swap_count(data: &[u8], offset: usize) -> Result<libc::c_int, Error> {
    let end = offset
        .checked_add(size_of::<libc::c_int>())
        .ok_or(Error::Unknown)?;
    let bytes = data.get(offset..end).ok_or(Error::Unknown)?;
    let bytes = bytes.try_into().map_err(|_| Error::Unknown)?;
    Ok(libc::c_int::from_ne_bytes(bytes))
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

#[cfg(test)]
mod tests {
    use super::{SwapInfoV1, SwapInfoV2, parse_swap_info};
    use std::mem::size_of;

    fn write_count(data: &mut [u8], offset: usize, value: libc::c_int) {
        let end = offset + size_of::<libc::c_int>();
        data[offset..end].copy_from_slice(&value.to_ne_bytes());
    }

    #[test]
    fn parses_both_swap_info_layouts() {
        let mut v1 = vec![0; size_of::<SwapInfoV1>()];
        v1[..4].copy_from_slice(&1_u32.to_ne_bytes());
        write_count(&mut v1, std::mem::offset_of!(SwapInfoV1, blocks), 100);
        write_count(&mut v1, std::mem::offset_of!(SwapInfoV1, used), 25);
        assert_eq!(parse_swap_info(&v1).ok(), Some((100, 25)));

        let mut v2 = vec![0; size_of::<SwapInfoV2>()];
        v2[..4].copy_from_slice(&2_u32.to_ne_bytes());
        write_count(&mut v2, std::mem::offset_of!(SwapInfoV2, blocks), 200);
        write_count(&mut v2, std::mem::offset_of!(SwapInfoV2, used), 50);
        assert_eq!(parse_swap_info(&v2).ok(), Some((200, 50)));
    }

    #[test]
    fn rejects_unknown_or_truncated_swap_info() {
        assert!(parse_swap_info(&[0; 4]).is_err());
        assert!(parse_swap_info(&[1, 0, 0, 0]).is_err());
    }
}
