//! Illumos implementation.

use std::time::SystemTime;

use crate::{CpuTimeInfo, DiskInfo, DiskIoInfo, Error, LoadAvg, MemInfo};

#[path = "kstat.rs"]
mod kstat;

/// Get operation system type.
pub fn os_type() -> Result<String, Error> {
    Ok("illumos".to_string())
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
    Ok(kstat::cpu_mhz()?)
}

/// Get cumulative CPU time counters for each logical CPU.
pub fn cpu_times() -> Result<Vec<CpuTimeInfo>, Error> {
    Ok(kstat::cpu_times()?)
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
    Ok(kstat::nproc()?)
}

fn pagesize() -> Result<u32, Error> {
    // SAFETY: `libc::sysconf` returns the system page size, which is always
    // a positive value <= u32::MAX on supported platforms.
    let ret = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if ret < 1 || ret as i64 > u32::MAX as i64 {
        Err(Error::Unknown)
    } else {
        Ok(ret as u32)
    }
}

/// Get memory information.
pub fn mem_info() -> Result<MemInfo, Error> {
    let pagesize = pagesize()? as u64;
    let pages = kstat::pages()?;
    Ok(MemInfo {
        total: pages.physmem * pagesize / 1024,
        avail: pages.availrmem * pagesize / 1024,
        free: pages.freemem * pagesize / 1024,
        cached: 0,
        buffers: 0,
        swap_total: 0,
        swap_free: 0,
    })
}

/// Get disk information.
///
/// Not supported on Illumos.
pub fn disk_info() -> Result<DiskInfo, Error> {
    Err(Error::UnsupportedSystem)
}

/// Get cumulative read and write byte counts for each disk device.
pub fn disk_io() -> Result<Vec<DiskIoInfo>, Error> {
    Ok(kstat::disk_io()?)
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

    let start = kstat::boot_time()?;
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
    let now = now.as_secs();
    if now < start {
        return Err(Error::General("time went backwards".into()));
    }
    bt.tv_sec = (now - start) as i64;
    Ok(bt)
}
