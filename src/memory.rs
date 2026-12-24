//! 프로세스의 최대 메모리 사용량. 운영체제마다 묻는 방법이 달라 여기에 모은다.

/// 이 프로세스가 시작한 뒤 가장 많이 썼던 물리 메모리의 바이트 수. 운영체제가 알려 주지 않으면
/// `None`이다.
#[cfg(unix)]
pub fn peak_memory_bytes() -> Option<u64> {
    /// `getrusage`가 채우는 `struct rusage`. `ru_maxrss` 뒤의 필드는 쓰지 않는다.
    #[repr(C)]
    struct Rusage {
        /// `ru_utime`과 `ru_stime`. 64비트에서는 `timeval` 하나가 16바이트다.
        times: [i64; 4],
        max_rss: core::ffi::c_long,
        rest: [core::ffi::c_long; 13],
    }

    unsafe extern "C" {
        fn getrusage(who: core::ffi::c_int, usage: *mut Rusage) -> core::ffi::c_int;
    }

    const RUSAGE_SELF: core::ffi::c_int = 0;
    let mut usage = Rusage {
        times: [0; 4],
        max_rss: 0,
        rest: [0; 13],
    };
    // SAFETY: `usage`는 `struct rusage`와 크기와 배치가 같고 호출 동안 살아 있다.
    if unsafe { getrusage(RUSAGE_SELF, &mut usage) } != 0 {
        return None;
    }
    // `ru_maxrss`의 단위는 macOS는 바이트, 그 밖의 유닉스는 KiB다.
    let unit = if cfg!(target_vendor = "apple") {
        1
    } else {
        1024
    };
    u64::try_from(usage.max_rss).ok().map(|rss| rss * unit)
}

#[cfg(windows)]
pub fn peak_memory_bytes() -> Option<u64> {
    /// Windows의 `PROCESS_MEMORY_COUNTERS`.
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        size: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        rest: [usize; 7],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut core::ffi::c_void,
            counters: *mut Counters,
            size: u32,
        ) -> i32;
    }

    let size = size_of::<Counters>() as u32;
    let mut counters = Counters {
        size,
        ..Counters::default()
    };
    // SAFETY: `counters`는 `PROCESS_MEMORY_COUNTERS`와 배치가 같고 그 크기를 함께 넘긴다.
    // `GetCurrentProcess`의 핸들은 닫을 필요가 없다.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
    (ok != 0).then_some(counters.peak_working_set_size as u64)
}

#[cfg(not(any(unix, windows)))]
pub fn peak_memory_bytes() -> Option<u64> {
    None
}
