// SAFETY: This is a C binding, it's inherently unsafe.
// These declarations match the C functions compiled via build.rs.
unsafe extern "C" {
    #[cfg(target_os = "haiku")]
    pub fn get_cpu_num() -> u32;

    #[cfg(target_os = "haiku")]
    pub fn get_cpu_speed() -> u64;

    #[cfg(target_os = "haiku")]
    pub fn get_proc_total() -> u64;

    #[cfg(target_os = "haiku")]
    pub fn get_mem_info() -> super::MemInfo;

    #[cfg(target_os = "haiku")]
    pub fn get_disk_info() -> super::DiskInfo;
}
