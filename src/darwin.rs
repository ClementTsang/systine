//! Darwin (macOS/iOS) implementation.

use std::ffi;
use std::mem::size_of_val;
use std::ptr::null_mut;

use crate::c_helpers;
use crate::{DiskInfo, Error, MemInfo};

static OS_CTL_KERN: libc::c_int = 1;
static OS_KERN_BOOTTIME: libc::c_int = 21;

/// Get operation system type.
pub fn os_type() -> Result<String, Error> {
    // SAFETY: `get_os_type` returns a null-terminated UTF-8 C string.
    let typ =
        unsafe { ffi::CStr::from_ptr(c_helpers::get_os_type() as *const libc::c_char).to_bytes() };
    Ok(String::from_utf8_lossy(typ).into_owned())
}

/// Get operation system release version.
pub fn os_release() -> Result<String, Error> {
    // SAFETY: `get_os_release` returns a null-terminated UTF-8 C string, or NULL on failure.
    unsafe {
        let rp = c_helpers::get_os_release() as *const libc::c_char;
        if rp.is_null() {
            Err(Error::Unknown)
        } else {
            let typ = ffi::CStr::from_ptr(rp).to_bytes();
            Ok(String::from_utf8_lossy(typ).into_owned())
        }
    }
}

/// Get cpu num quantity.
///
/// Notice, it returns the logical cpu quantity.
pub fn cpu_num() -> Result<u32, Error> {
    // SAFETY: `get_cpu_num` is a C helper compiled via build.rs that returns the
    // logical CPU count, validated to be >= 1.
    unsafe { Ok(c_helpers::get_cpu_num()) }
}

/// Get cpu speed.
///
/// Such as 2500, that is 2500 MHz.
pub fn cpu_speed() -> Result<u64, Error> {
    #[cfg(not(any(target_arch = "aarch64", target_arch = "arm")))]
    {
        let mut speed = 0;
        // SAFETY: The C helper writes to this valid output pointer on success.
        let status = unsafe { c_helpers::get_cpu_speed(&mut speed) };
        if status != 0 {
            return Err(Error::IO(std::io::Error::last_os_error()));
        }
        Ok(speed)
    }

    #[cfg(any(target_arch = "aarch64", target_arch = "arm"))]
    Ok(0)
}

/// Get system load average value.
pub fn loadavg() -> Result<crate::LoadAvg, Error> {
    let mut l: [f64; 3] = [0f64; 3];
    // SAFETY: `l` has exactly 3 elements and `getloadavg` writes at most 3 f64s
    // into it. Returns < 3 on failure, which is handled below.
    if unsafe { libc::getloadavg(l.as_mut_ptr(), l.len() as libc::c_int) } < 3 {
        Err(Error::Unknown)
    } else {
        Ok(crate::LoadAvg {
            one: l[0],
            five: l[1],
            fifteen: l[2],
        })
    }
}

/// Get current processes quantity.
pub fn proc_total() -> Result<u64, Error> {
    // SAFETY: `get_proc_total` is a C helper compiled via build.rs that returns
    // the current process count, or 0 on failure.
    Ok(unsafe { c_helpers::get_proc_total() })
}

/// Get memory information.
///
/// The buffers and cached variables of the MemInfo returned are zero.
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
    // SAFETY: The C helper writes to this valid output pointer on success.
    let status = unsafe { c_helpers::get_mem_info(&mut info) };
    if status != 0 {
        Err(Error::General(format!(
            "Darwin memory query failed with status {status}"
        )))
    } else {
        Ok(info)
    }
}

/// Get disk information.
pub fn disk_info() -> Result<DiskInfo, Error> {
    // SAFETY: `get_disk_info` is a C helper compiled via build.rs that returns
    // a valid `DiskInfo` struct.
    Ok(unsafe { c_helpers::get_disk_info() })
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
            mib.as_ptr() as *mut _,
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
