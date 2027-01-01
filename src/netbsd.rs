//! NetBSD implementation.

use std::ffi::{CStr, c_void};
use std::io;
use std::mem::{MaybeUninit, size_of, size_of_val};
use std::ptr::null_mut;

use crate::{DiskInfo, Error, LoadAvg, MemInfo};

const VM_UVMEXP2: libc::c_int = 5;
const KVM_NO_FILES: libc::c_int = libc::c_int::MIN;
const KVM_ERRBUF_SIZE: usize = 2048;
const MNT_LOCAL: libc::c_ulong = 0x0000_1000;

// Preserve NetBSD's uvmexp_sysctl offsets through the memory page counters.
#[repr(C)]
struct UvmexpPrefix {
    _pagesize: i64,
    _pagemask: i64,
    _pageshift: i64,
    npages: i64,
    free: i64,
    _reserved_before_swap: [i64; 12],
    swpages: i64,
    swpginuse: i64,
    _reserved_before_page_counts: [i64; 52],
    anonpages: i64,
    filepages: i64,
    execpages: i64,
}

struct UvmexpValues {
    npages: i64,
    free: i64,
    swpages: i64,
    swpginuse: i64,
    anonpages: i64,
    filepages: i64,
    execpages: i64,
}

unsafe extern "C" {
    fn kvm_openfiles(
        execfile: *const libc::c_char,
        corefile: *const libc::c_char,
        swapfile: *const libc::c_char,
        flags: libc::c_int,
        errbuf: *mut libc::c_char,
    ) -> *mut c_void;
    fn kvm_getproc2(
        kd: *mut c_void,
        op: libc::c_int,
        arg: libc::c_int,
        elemsize: libc::size_t,
        count: *mut libc::c_int,
    ) -> *mut libc::kinfo_proc2;
    fn kvm_close(kd: *mut c_void) -> libc::c_int;
}

/// Get operation system type.
pub fn os_type() -> Result<String, Error> {
    Ok("netbsd".to_string())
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
        let frequency = read_sysctl_value::<u64>(c"machdep.tsc_freq")?;
        let speed = frequency / 1_000_000;
        if speed == 0 {
            Err(Error::IO(io::Error::last_os_error()))
        } else {
            Ok(speed)
        }
    }

    #[cfg(any(target_arch = "arm", target_arch = "aarch64"))]
    {
        let mut frequency = MaybeUninit::<u32>::uninit();
        let mut size = size_of::<u32>();
        // SAFETY: `frequency` and `size` are valid outputs for this sysctl.
        if unsafe {
            libc::sysctlbyname(
                c"machdep.cpu.frequency.current".as_ptr(),
                frequency.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null(),
                0,
            )
        } == -1
        {
            return Ok(1_000);
        }
        if size != size_of::<u32>() {
            return Err(Error::Unknown);
        }

        // SAFETY: `sysctlbyname` returned success and wrote one u32.
        let frequency = unsafe { frequency.assume_init() };
        if frequency == 0 {
            Err(Error::IO(io::Error::last_os_error()))
        } else {
            Ok(u64::from(frequency))
        }
    }

    #[cfg(not(any(
        target_arch = "x86",
        target_arch = "x86_64",
        target_arch = "arm",
        target_arch = "aarch64"
    )))]
    {
        Ok(1_000)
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
    let mut errbuf = [0; KVM_ERRBUF_SIZE];
    // SAFETY: Null file names request the running kernel, and `errbuf` has
    // enough space for the error message required by kvm_openfiles.
    let kd = unsafe {
        kvm_openfiles(
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            KVM_NO_FILES,
            errbuf.as_mut_ptr(),
        )
    };
    if kd.is_null() {
        return Err(Error::IO(io::Error::last_os_error()));
    }

    let mut count = 0;
    // SAFETY: `kd` is an open kvm handle and `count` is a valid output pointer.
    let processes = unsafe {
        kvm_getproc2(
            kd,
            libc::KERN_PROC_ALL,
            0,
            size_of::<libc::kinfo_proc2>(),
            &mut count,
        )
    };
    // SAFETY: `kd` is the handle returned by kvm_openfiles.
    let _ = unsafe { kvm_close(kd) };

    if processes.is_null() || count <= 0 {
        Err(Error::IO(io::Error::last_os_error()))
    } else {
        u64::try_from(count).map_err(|_| Error::Unknown)
    }
}

/// Get memory information.
pub fn mem_info() -> Result<MemInfo, Error> {
    let mut mib = [libc::CTL_VM, VM_UVMEXP2];
    let data = read_sysctl_record(&mut mib)?;
    let uvm = parse_uvmexp(&data)?;

    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if page_size < 0 {
        return Err(Error::IO(io::Error::last_os_error()));
    }
    if page_size == 0 {
        return Err(Error::Unknown);
    }
    let page_size = u64::try_from(page_size).map_err(|_| Error::Unknown)?;
    let total_pages = u64::try_from(uvm.npages).map_err(|_| Error::Unknown)?;
    let free_pages = u64::try_from(uvm.free).map_err(|_| Error::Unknown)?;
    let swap_pages = u64::try_from(uvm.swpages).map_err(|_| Error::Unknown)?;
    let swap_used_pages = u64::try_from(uvm.swpginuse).map_err(|_| Error::Unknown)?;
    let anon_pages = u64::try_from(uvm.anonpages).map_err(|_| Error::Unknown)?;
    let file_pages = u64::try_from(uvm.filepages).map_err(|_| Error::Unknown)?;
    let exec_pages = u64::try_from(uvm.execpages).map_err(|_| Error::Unknown)?;
    let cached_pages = anon_pages
        .checked_add(file_pages)
        .and_then(|pages| pages.checked_add(exec_pages))
        .ok_or(Error::Unknown)?;
    let swap_free_pages = swap_pages
        .checked_sub(swap_used_pages)
        .ok_or(Error::Unknown)?;

    Ok(MemInfo {
        total: pages_to_kib(total_pages, page_size)?,
        free: pages_to_kib(free_pages, page_size)?,
        avail: 0,
        buffers: pages_to_kib(file_pages, page_size)?,
        cached: pages_to_kib(cached_pages, page_size)?,
        swap_total: pages_to_kib(swap_pages, page_size)?,
        swap_free: pages_to_kib(swap_free_pages, page_size)?,
    })
}

/// Get disk information.
pub fn disk_info() -> Result<DiskInfo, Error> {
    // SAFETY: A null buffer with a zero size asks getvfsstat for the mount count.
    let count = unsafe { libc::getvfsstat(null_mut(), 0, libc::MNT_WAIT) };
    if count == -1 {
        return Err(Error::IO(io::Error::last_os_error()));
    }

    let count = usize::try_from(count).map_err(|_| Error::Unknown)?;
    let mut mounts = Vec::<MaybeUninit<libc::statvfs>>::new();
    mounts
        .try_reserve_exact(count)
        .map_err(|error| Error::General(error.to_string()))?;
    mounts.resize_with(count, MaybeUninit::uninit);
    let buffer_size = count
        .checked_mul(size_of::<libc::statvfs>())
        .ok_or(Error::Unknown)?;

    // SAFETY: `mounts` has space for `count` statvfs records, and `buffer_size`
    // is the size of that storage in bytes.
    let written =
        unsafe { libc::getvfsstat(mounts.as_mut_ptr().cast(), buffer_size, libc::MNT_WAIT) };
    if written == -1 {
        return Err(Error::IO(io::Error::last_os_error()));
    }

    let written = usize::try_from(written).map_err(|_| Error::Unknown)?;
    if written > count {
        return Err(Error::Unknown);
    }
    // SAFETY: getvfsstat returned success and initialized each reported record.
    let mounts: &[libc::statvfs] =
        unsafe { std::slice::from_raw_parts(mounts.as_ptr().cast(), written) };

    let mut total_bytes = 0_u128;
    let mut free_bytes = 0_u128;
    for mount in mounts {
        if mount.f_flag & MNT_LOCAL == 0 {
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

fn parse_uvmexp(data: &[u8]) -> Result<UvmexpValues, Error> {
    if data.len() < size_of::<UvmexpPrefix>() {
        return Err(Error::Unknown);
    }

    Ok(UvmexpValues {
        npages: read_i64(data, std::mem::offset_of!(UvmexpPrefix, npages))?,
        free: read_i64(data, std::mem::offset_of!(UvmexpPrefix, free))?,
        swpages: read_i64(data, std::mem::offset_of!(UvmexpPrefix, swpages))?,
        swpginuse: read_i64(data, std::mem::offset_of!(UvmexpPrefix, swpginuse))?,
        anonpages: read_i64(data, std::mem::offset_of!(UvmexpPrefix, anonpages))?,
        filepages: read_i64(data, std::mem::offset_of!(UvmexpPrefix, filepages))?,
        execpages: read_i64(data, std::mem::offset_of!(UvmexpPrefix, execpages))?,
    })
}

fn read_i64(data: &[u8], offset: usize) -> Result<i64, Error> {
    let end = offset.checked_add(size_of::<i64>()).ok_or(Error::Unknown)?;
    let bytes = data.get(offset..end).ok_or(Error::Unknown)?;
    let bytes = bytes.try_into().map_err(|_| Error::Unknown)?;
    Ok(i64::from_ne_bytes(bytes))
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
fn read_sysctl_value<T>(name: &CStr) -> Result<T, Error> {
    let mut value = MaybeUninit::<T>::uninit();
    let mut size = size_of::<T>();
    // SAFETY: `name` is null terminated, and `value` and `size` are valid
    // output pointers for the named sysctl.
    if unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null(),
            0,
        )
    } == -1
    {
        return Err(Error::IO(io::Error::last_os_error()));
    }
    if size != size_of::<T>() {
        return Err(Error::Unknown);
    }

    // SAFETY: `sysctlbyname` returned success and wrote exactly one `T`.
    Ok(unsafe { value.assume_init() })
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

/// Get hostname.
pub fn hostname() -> Result<String, Error> {
    crate::get_hostname()
}

/// Get system boottime.
pub fn boottime() -> Result<libc::timeval, Error> {
    let mut mib = [0; 2];
    let mut mib_len = mib.len();
    if unsafe { libc::sysctlnametomib(c"kern.boottime".as_ptr(), mib.as_mut_ptr(), &mut mib_len) }
        == -1
    {
        return Err(Error::IO(std::io::Error::last_os_error()));
    }
    if mib_len != mib.len() {
        return Err(Error::Unknown);
    }

    let mut bt = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let mut size: libc::size_t = size_of_val(&bt) as libc::size_t;
    let ret = unsafe {
        // SAFETY: `mib` was resolved from the kern.boottime sysctl name. `bt`
        // is a valid timespec passed by reference, and `sysctl` writes at most
        // `size` bytes into it.
        libc::sysctl(
            mib.as_ptr(),
            2,
            &mut bt as *mut libc::timespec as *mut libc::c_void,
            &mut size,
            null_mut(),
            0,
        )
    };
    if ret == -1 {
        Err(Error::IO(std::io::Error::last_os_error()))
    } else if size != size_of_val(&bt) {
        Err(Error::Unknown)
    } else {
        timespec_to_timeval(bt)
    }
}

fn timespec_to_timeval(bt: libc::timespec) -> Result<libc::timeval, Error> {
    if !(0..1_000_000_000).contains(&bt.tv_nsec) {
        return Err(Error::Unknown);
    }

    Ok(libc::timeval {
        tv_sec: bt.tv_sec,
        tv_usec: libc::suseconds_t::try_from(bt.tv_nsec / 1_000).map_err(|_| Error::Unknown)?,
    })
}

#[cfg(test)]
mod tests {
    use super::{UvmexpPrefix, pages_to_kib, parse_uvmexp, timespec_to_timeval};
    use std::mem::{offset_of, size_of};

    fn write_i64(data: &mut [u8], offset: usize, value: i64) {
        let end = offset + size_of::<i64>();
        data[offset..end].copy_from_slice(&value.to_ne_bytes());
    }

    #[test]
    fn boottime_converts_nanoseconds_to_microseconds() {
        let Ok(value) = timespec_to_timeval(libc::timespec {
            tv_sec: 1_000,
            tv_nsec: 500_800_000,
        }) else {
            panic!("valid boot time was rejected");
        };

        assert_eq!(value.tv_sec, 1_000);
        assert_eq!(value.tv_usec, 500_800);
    }

    #[test]
    fn parses_netbsd_memory_counters() {
        let mut data = vec![0; size_of::<UvmexpPrefix>()];
        write_i64(&mut data, offset_of!(UvmexpPrefix, npages), 10_000);
        write_i64(&mut data, offset_of!(UvmexpPrefix, free), 2_000);
        write_i64(&mut data, offset_of!(UvmexpPrefix, swpages), 500);
        write_i64(&mut data, offset_of!(UvmexpPrefix, swpginuse), 100);
        write_i64(&mut data, offset_of!(UvmexpPrefix, anonpages), 300);
        write_i64(&mut data, offset_of!(UvmexpPrefix, filepages), 200);
        write_i64(&mut data, offset_of!(UvmexpPrefix, execpages), 50);

        let Ok(value) = parse_uvmexp(&data) else {
            panic!("valid UVM counters were rejected");
        };
        assert_eq!(value.npages, 10_000);
        assert_eq!(value.free, 2_000);
        assert_eq!(value.swpages, 500);
        assert_eq!(value.swpginuse, 100);
        assert_eq!(value.anonpages, 300);
        assert_eq!(value.filepages, 200);
        assert_eq!(value.execpages, 50);
    }

    #[test]
    fn converts_pages_to_kib_with_checked_arithmetic() {
        assert_eq!(pages_to_kib(64, 4_096).ok(), Some(256));
        assert!(pages_to_kib(u64::MAX, u64::MAX).is_err());
    }
}
