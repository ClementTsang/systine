#![cfg(any(target_os = "solaris", target_os = "illumos"))]

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const KSTAT_TYPE_IO: u8 = 3;
const KSTAT_DATA_UINT64: u8 = 4;
const CLASS_DISK: &[u8] = b"disk\0";

// There is presently no static CStr constructor, so use these constants with
// the c() wrapper below:
const MODULE_CPU_INFO: &[u8] = b"cpu_info\0";
const MODULE_CPU_STAT: &[u8] = b"cpu_stat\0";

const STAT_CLOCK_MHZ: &[u8] = b"clock_MHz\0";
const STAT_CPU_TICKS_USER: &[u8] = b"cpu_ticks_user\0";
const STAT_CPU_TICKS_KERNEL: &[u8] = b"cpu_ticks_kernel\0";
const STAT_CPU_TICKS_IDLE: &[u8] = b"cpu_ticks_idle\0";
const STAT_CPU_TICKS_WAIT: &[u8] = b"cpu_ticks_wait\0";

const MODULE_UNIX: &[u8] = b"unix\0";

const NAME_SYSTEM_MISC: &[u8] = b"system_misc\0";
const STAT_BOOT_TIME: &[u8] = b"boot_time\0";
const STAT_NPROC: &[u8] = b"nproc\0";

const NAME_SYSTEM_PAGES: &[u8] = b"system_pages\0";
const STAT_AVAILRMEM: &[u8] = b"availrmem\0";
const STAT_FREEMEM: &[u8] = b"freemem\0";
const STAT_PHYSMEM: &[u8] = b"physmem\0";

#[allow(clippy::expect_used)]
fn c(buf: &[u8]) -> &std::ffi::CStr {
    std::ffi::CStr::from_bytes_with_nul(buf).expect("invalid string constant")
}

mod wrapper {
    use std::ffi::CStr;
    use std::os::raw::c_char;
    use std::os::raw::c_int;
    use std::os::raw::c_long;
    use std::os::raw::c_longlong;
    use std::os::raw::c_uchar;
    use std::os::raw::c_uint;
    use std::os::raw::c_ulong;
    use std::os::raw::c_void;
    use std::ptr::{NonNull, null_mut};

    const KSTAT_TYPE_NAMED: c_uchar = 1;

    const KSTAT_STRLEN: usize = 31;

    #[repr(C)]
    struct Kstat {
        ks_crtime: c_longlong,
        ks_next: *mut Kstat,
        ks_kid: c_uint,
        ks_module: [c_char; KSTAT_STRLEN],
        ks_resv: c_uchar,
        ks_instance: c_int,
        ks_name: [c_char; KSTAT_STRLEN],
        ks_type: c_uchar,
        ks_class: [c_char; KSTAT_STRLEN],
        ks_flags: c_uchar,
        ks_data: *mut c_void,
        ks_ndata: c_uint,
        ks_data_size: usize,
        ks_snaptime: c_longlong,
    }

    impl Kstat {
        fn name(&self) -> &CStr {
            // SAFETY: `ks_name` is a null-terminated C string within the `Kstat` struct,
            // which is managed by libkstat(3LIB).
            unsafe { CStr::from_ptr(self.ks_name.as_ptr()) }
        }

        fn module(&self) -> &CStr {
            // SAFETY: `ks_module` is a null-terminated C string within the `Kstat` struct,
            // which is managed by libkstat(3LIB).
            unsafe { CStr::from_ptr(self.ks_module.as_ptr()) }
        }

        fn class(&self) -> &CStr {
            // SAFETY: `ks_class` is a null-terminated C string within the `Kstat` struct,
            // which is managed by libkstat(3LIB).
            unsafe { CStr::from_ptr(self.ks_class.as_ptr()) }
        }
    }

    #[repr(C)]
    struct KstatCtl {
        kc_chain_id: c_uint,
        kc_chain: *mut Kstat,
        kc_kd: c_int,
    }

    #[repr(C)]
    #[derive(Copy, Clone)]
    union KstatValue {
        c: [c_char; 16],
        l: c_long,
        ul: c_ulong,
        ui64: u64,
        ui32: u32,
    }

    #[repr(C)]
    struct KstatNamed {
        name: [c_char; KSTAT_STRLEN],
        data_type: c_uchar,
        value: KstatValue,
    }

    #[repr(C)]
    #[derive(Copy, Clone)]
    struct KstatIoPrefix {
        nread: u64,
        nwritten: u64,
    }

    unsafe extern "C" {
        fn kstat_open() -> *mut KstatCtl;
        fn kstat_close(kc: *mut KstatCtl) -> c_int;
        fn kstat_lookup(
            kc: *mut KstatCtl,
            module: *const c_char,
            instance: c_int,
            name: *const c_char,
        ) -> *mut Kstat;
        fn kstat_read(kc: *mut KstatCtl, ksp: *mut Kstat, buf: *mut c_void) -> c_int;
        fn kstat_data_lookup(ksp: *mut Kstat, name: *const c_char) -> *mut c_void;
    }

    /// Minimal wrapper around libkstat(3LIB) on illumos and Solaris systems.
    pub struct KstatWrapper {
        kc: NonNull<KstatCtl>,
        ks: Option<NonNull<Kstat>>,
        stepping: bool,
    }

    /// Turn an optional CStr into a (const char *) for Some, or NULL for None.
    fn cp(p: &Option<&CStr>) -> *const c_char {
        p.map_or_else(std::ptr::null::<c_char>, |p| p.as_ptr())
    }

    impl KstatWrapper {
        pub fn open() -> super::Result<Self> {
            // SAFETY: `kstat_open` returns a non-null pointer on success, or NULL on
            // failure. NULL is handled below by returning an error.
            let kc = NonNull::new(unsafe { kstat_open() });
            if let Some(kc) = kc {
                Ok(KstatWrapper {
                    kc,
                    ks: None,
                    stepping: false,
                })
            } else {
                let e = std::io::Error::last_os_error();
                Err(format!("kstat_open(3KSTAT) failed: {}", e).into())
            }
        }

        /// Call kstat_lookup(3KSTAT) and store the result, if there is a match.
        pub fn lookup(&mut self, module: Option<&CStr>, name: Option<&CStr>) {
            // SAFETY: `kstat_lookup` is called with a valid `KstatCtl` pointer and
            // valid C string pointers (or NULL). Returns NULL on failure, handled by
            // `NonNull::new`.
            self.ks =
                NonNull::new(unsafe { kstat_lookup(self.kc.as_ptr(), cp(&module), -1, cp(&name)) });

            self.stepping = false;
        }

        /// Call once to start iterating, and then repeatedly for each
        /// additional kstat in the chain.  Returns false once there are no more
        /// kstat entries.
        pub fn step(&mut self) -> bool {
            if !self.stepping {
                self.stepping = true;
            } else {
                self.ks = self
                    .ks
                    // SAFETY: `ks_next` is a linked-list pointer within the `Kstat` struct,
                    // maintained by libkstat(3LIB). Accessing it is safe.
                    .and_then(|ks| NonNull::new(unsafe { ks.as_ref() }.ks_next));
            }

            if self.ks.is_none() {
                self.stepping = false;
                false
            } else {
                true
            }
        }

        /// Return the module name of the current kstat.  This routine will
        /// panic if step() has not returned true.
        #[allow(clippy::expect_used)]
        pub fn module(&self) -> &CStr {
            let ks = self.ks.as_ref().expect("step() must return true first");
            // SAFETY: `ks` is a valid pointer to a `Kstat` struct managed by libkstat.
            unsafe { ks.as_ref() }.module()
        }

        /// Return the name of the current kstat.  This routine will panic if
        /// step() has not returned true.
        #[allow(clippy::expect_used)]
        pub fn name(&self) -> &CStr {
            let ks = self.ks.as_ref().expect("step() must return true first");
            // SAFETY: `ks` is a valid pointer to a `Kstat` struct managed by libkstat.
            unsafe { ks.as_ref() }.name()
        }

        /// Return the class of the current kstat. This routine will panic if
        /// step() has not returned true.
        #[allow(clippy::expect_used)]
        pub fn class(&self) -> &CStr {
            let ks = self.ks.as_ref().expect("step() must return true first");
            // SAFETY: `ks` is a valid pointer to a `Kstat` struct managed by libkstat.
            unsafe { ks.as_ref() }.class()
        }

        /// Look up a named kstat value.  For internal use by typed accessors.
        fn data_value(&self, statistic: &CStr) -> Option<NonNull<KstatNamed>> {
            let (ks, ksp) = if let Some(ks) = &self.ks {
                // SAFETY: `ks` is a valid pointer to a `Kstat` struct managed by libkstat.
                (unsafe { ks.as_ref() }, ks.as_ptr())
            } else {
                return None;
            };

            // SAFETY: `kstat_read` reads fresh data into the `Kstat` struct from the
            // kernel. Returns -1 on failure, which is handled below.
            if unsafe { kstat_read(self.kc.as_ptr(), ksp, null_mut()) } == -1 {
                return None;
            }

            if ks.ks_type != KSTAT_TYPE_NAMED || ks.ks_ndata < 1 {
                // This is not a named kstat, or it has no data payload.
                return None;
            }

            // SAFETY: `kstat_data_lookup` returns a pointer to the named data within
            // the kstat, or NULL if not found. NULL is handled by `NonNull::new`.
            NonNull::new(unsafe { kstat_data_lookup(ksp, cp(&Some(statistic))) })
                .map(|voidp| voidp.cast())
        }

        /// Look up a named kstat value and interpret it as a "long_t".
        pub fn data_long(&self, statistic: &CStr) -> Option<i64> {
            self.data_value(statistic)
                // SAFETY: `kn` is a valid pointer to a `KstatNamed` struct returned by
                // `kstat_data_lookup`. The `value.l` field is safely read.
                .map(|kn| unsafe { kn.as_ref().value.l })
        }

        /// Look up a named kstat value and interpret it as a "ulong_t".
        pub fn data_ulong(&self, statistic: &CStr) -> Option<u64> {
            self.data_value(statistic)
                // SAFETY: `kn` is a valid pointer to a `KstatNamed` struct returned by
                // `kstat_data_lookup`. The `value.ul` field is safely read.
                .map(|kn| unsafe { kn.as_ref().value.ul })
        }

        /// Look up a named kstat value and interpret it as a `uint64_t`.
        pub fn data_u64(&self, statistic: &CStr) -> Option<u64> {
            self.data_value(statistic).and_then(|kn| {
                // SAFETY: `kn` is a valid pointer to a `KstatNamed` struct returned by
                // `kstat_data_lookup`.
                let kn = unsafe { kn.as_ref() };
                (kn.data_type == super::KSTAT_DATA_UINT64).then(|| {
                    // SAFETY: The data type check confirms this union member is active.
                    unsafe { kn.value.ui64 }
                })
            })
        }

        /// Look up a named kstat value and interpret it as a "uint32_t".
        pub fn data_u32(&self, statistic: &CStr) -> Option<u32> {
            self.data_value(statistic)
                // SAFETY: `kn` is a valid pointer to a `KstatNamed` struct returned by
                // `kstat_data_lookup`. The `value.ui32` field is safely read.
                .map(|kn| unsafe { kn.as_ref().value.ui32 })
        }

        pub fn data_io(&self) -> super::Result<Option<(u64, u64)>> {
            let Some(ks) = &self.ks else {
                return Ok(None);
            };
            let ksp = ks.as_ptr();
            // SAFETY: `kstat_read` reads fresh data into the `Kstat` struct from the
            // kernel. Returns -1 on failure, which is handled below.
            if unsafe { kstat_read(self.kc.as_ptr(), ksp, null_mut()) } == -1 {
                return Err(std::io::Error::last_os_error().into());
            }

            // SAFETY: `ks` is a valid pointer to a `Kstat` struct managed by libkstat.
            let ks = unsafe { ks.as_ref() };
            if ks.ks_type != super::KSTAT_TYPE_IO {
                return Ok(None);
            }
            if ks.ks_data.is_null() || ks.ks_data_size < std::mem::size_of::<KstatIoPrefix>() {
                return Err("invalid kstat I/O data".into());
            }

            // SAFETY: The kstat type and data size were checked above. This prefix
            // contains the byte counters at the start of kstat_io_t.
            let io = unsafe { std::ptr::read_unaligned(ks.ks_data.cast::<KstatIoPrefix>()) };
            Ok(Some((io.nread, io.nwritten)))
        }
    }

    impl Drop for KstatWrapper {
        fn drop(&mut self) {
            // SAFETY: `kstat_close` frees resources associated with the `KstatCtl`.
            // It is called exactly once when the wrapper is dropped.
            unsafe { kstat_close(self.kc.as_ptr()) };
        }
    }
}

pub fn cpu_mhz() -> Result<u64> {
    let mut k = wrapper::KstatWrapper::open()?;

    k.lookup(Some(c(MODULE_CPU_INFO)), None);
    while k.step() {
        if k.module() != c(MODULE_CPU_INFO) {
            continue;
        }

        if let Some(mhz) = k.data_long(c(STAT_CLOCK_MHZ)) {
            return Ok(mhz as u64);
        }
    }

    Err("cpu speed kstat not found".into())
}

pub fn boot_time() -> Result<u64> {
    let mut k = wrapper::KstatWrapper::open()?;

    k.lookup(Some(c(MODULE_UNIX)), Some(c(NAME_SYSTEM_MISC)));
    while k.step() {
        if k.module() != c(MODULE_UNIX) || k.name() != c(NAME_SYSTEM_MISC) {
            continue;
        }

        if let Some(boot_time) = k.data_u32(c(STAT_BOOT_TIME)) {
            return Ok(boot_time as u64);
        }
    }

    Err("boot time kstat not found".into())
}

pub fn nproc() -> Result<u64> {
    let mut k = wrapper::KstatWrapper::open()?;

    k.lookup(Some(c(MODULE_UNIX)), Some(c(NAME_SYSTEM_MISC)));
    while k.step() {
        if k.module() != c(MODULE_UNIX) || k.name() != c(NAME_SYSTEM_MISC) {
            continue;
        }

        if let Some(nproc) = k.data_u32(c(STAT_NPROC)) {
            return Ok(nproc as u64);
        }
    }

    Err("process count kstat not found".into())
}

pub fn disk_io() -> Result<Vec<crate::DiskIoInfo>> {
    let mut k = wrapper::KstatWrapper::open()?;
    k.lookup(None, None);

    let mut disks = Vec::new();
    while k.step() {
        if k.class() != c(CLASS_DISK) {
            continue;
        }
        let Some((read_bytes, write_bytes)) = k.data_io()? else {
            continue;
        };
        disks.try_reserve(1).map_err(|error| error.to_string())?;
        disks.push(crate::DiskIoInfo {
            name: k.name().to_string_lossy().into_owned(),
            read_bytes,
            write_bytes,
        });
    }

    Ok(disks)
}

pub fn cpu_times() -> Result<Vec<crate::CpuTimeInfo>> {
    let mut k = wrapper::KstatWrapper::open()?;
    k.lookup(Some(c(MODULE_CPU_STAT)), None);

    let mut cpus = Vec::new();
    while k.step() {
        if k.module() != c(MODULE_CPU_STAT) {
            continue;
        }

        let name = k.name().to_string_lossy().into_owned();
        let Some(user) = k.data_u64(c(STAT_CPU_TICKS_USER)) else {
            return Err(format!("CPU kstat {name} has no user tick counter").into());
        };
        let Some(kernel) = k.data_u64(c(STAT_CPU_TICKS_KERNEL)) else {
            return Err(format!("CPU kstat {name} has no kernel tick counter").into());
        };
        let Some(idle) = k.data_u64(c(STAT_CPU_TICKS_IDLE)) else {
            return Err(format!("CPU kstat {name} has no idle tick counter").into());
        };
        let Some(wait) = k.data_u64(c(STAT_CPU_TICKS_WAIT)) else {
            return Err(format!("CPU kstat {name} has no wait tick counter").into());
        };

        cpus.try_reserve(1).map_err(|error| error.to_string())?;
        cpus.push(cpu_time_info(name, user, kernel, idle, wait)?);
    }

    if cpus.is_empty() {
        return Err("CPU time kstats not found".into());
    }
    Ok(cpus)
}

fn cpu_time_info(
    name: String,
    user: u64,
    kernel: u64,
    idle: u64,
    wait: u64,
) -> Result<crate::CpuTimeInfo> {
    let active_time = user
        .checked_add(kernel)
        .ok_or_else(|| "CPU time counter overflow".to_string())?;
    let total_time = active_time
        .checked_add(idle)
        .and_then(|total| total.checked_add(wait))
        .ok_or_else(|| "CPU time counter overflow".to_string())?;

    Ok(crate::CpuTimeInfo {
        name,
        active_time,
        total_time,
    })
}

pub struct Pages {
    pub availrmem: u64,
    pub freemem: u64,
    pub physmem: u64,
}

#[allow(clippy::unwrap_used)]
pub fn pages() -> Result<Pages> {
    let mut k = wrapper::KstatWrapper::open()?;

    k.lookup(Some(c(MODULE_UNIX)), Some(c(NAME_SYSTEM_PAGES)));
    while k.step() {
        if k.module() != c(MODULE_UNIX) || k.name() != c(NAME_SYSTEM_PAGES) {
            continue;
        }

        let Some(availrmem) = k.data_ulong(c(STAT_AVAILRMEM)) else {
            continue;
        };
        let Some(freemem) = k.data_ulong(c(STAT_FREEMEM)) else {
            continue;
        };
        let Some(physmem) = k.data_ulong(c(STAT_PHYSMEM)) else {
            continue;
        };

        return Ok(Pages {
            availrmem,
            freemem,
            physmem,
        });
    }

    Err("system pages kstat not available".into())
}

#[cfg(test)]
mod tests {
    use super::cpu_time_info;

    #[test]
    fn computes_active_and_total_cpu_ticks() {
        let Ok(cpu) = cpu_time_info("cpu_stat0".into(), 10, 20, 50, 5) else {
            panic!("CPU time conversion failed");
        };
        assert_eq!(cpu.name, "cpu_stat0");
        assert_eq!(cpu.active_time, 30);
        assert_eq!(cpu.total_time, 85);
    }

    #[test]
    fn rejects_cpu_tick_overflow() {
        assert!(cpu_time_info("cpu_stat0".into(), u64::MAX, 1, 0, 0).is_err());
    }
}
