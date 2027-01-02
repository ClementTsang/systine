use crate::{DiskInfo, Error, LoadAvg, MemInfo};

#[cfg(unix)]
pub fn boottime() -> Result<libc::timeval, Error> {
    Err(Error::UnsupportedSystem)
}

pub fn cpu_num() -> Result<u32, Error> {
    Err(Error::UnsupportedSystem)
}

pub fn cpu_speed() -> Result<u64, Error> {
    Err(Error::UnsupportedSystem)
}

pub fn cpu_times() -> Result<Vec<crate::CpuTimeInfo>, Error> {
    Err(Error::UnsupportedSystem)
}

pub fn disk_info() -> Result<DiskInfo, Error> {
    Err(Error::UnsupportedSystem)
}

pub fn hostname() -> Result<String, Error> {
    Err(Error::UnsupportedSystem)
}

pub fn loadavg() -> Result<LoadAvg, Error> {
    Err(Error::UnsupportedSystem)
}

pub fn mem_info() -> Result<MemInfo, Error> {
    Err(Error::UnsupportedSystem)
}

pub fn os_release() -> Result<String, Error> {
    Err(Error::UnsupportedSystem)
}

pub fn os_type() -> Result<String, Error> {
    Err(Error::UnsupportedSystem)
}

pub fn proc_total() -> Result<u64, Error> {
    Err(Error::UnsupportedSystem)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_return_unsupported_system() {
        assert!(matches!(cpu_num(), Err(Error::UnsupportedSystem)));
        assert!(matches!(cpu_speed(), Err(Error::UnsupportedSystem)));
        assert!(matches!(cpu_times(), Err(Error::UnsupportedSystem)));
        assert!(matches!(disk_info(), Err(Error::UnsupportedSystem)));
        assert!(matches!(crate::disk_io(), Err(Error::UnsupportedSystem)));
        assert!(matches!(hostname(), Err(Error::UnsupportedSystem)));
        assert!(matches!(loadavg(), Err(Error::UnsupportedSystem)));
        assert!(matches!(mem_info(), Err(Error::UnsupportedSystem)));
        assert!(matches!(os_release(), Err(Error::UnsupportedSystem)));
        assert!(matches!(os_type(), Err(Error::UnsupportedSystem)));
        assert!(matches!(proc_total(), Err(Error::UnsupportedSystem)));

        #[cfg(unix)]
        assert!(matches!(boottime(), Err(Error::UnsupportedSystem)));
    }
}
