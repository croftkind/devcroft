use std::time::{Duration, Instant};

/// Returns the process start timestamp in Unix milliseconds when supported by the OS.
/// Used together with `process_pid` to distinguish a live attempt process from a reused PID.
pub fn process_start_time_ms(pid: u32) -> Option<i64> {
    #[cfg(target_os = "macos")]
    {
        macos_process_start_time_ms(pid)
    }
    #[cfg(target_os = "linux")]
    {
        linux_process_start_time_ms(pid)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = pid;
        None
    }
}

/// Checks whether `pid` is still alive and (when `expected_start_ms` is available on both sides)
/// refers to the same process instance rather than an OS-recycled PID.
pub fn is_process_alive(pid: u32, expected_start_ms: Option<i64>) -> bool {
    if pid == 0 {
        return false;
    }
    let alive = unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
        || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
    if !alive {
        return false;
    }
    if let (Some(expected), Some(actual)) = (expected_start_ms, process_start_time_ms(pid)) {
        // Allow up to 2 seconds of clock/jiffies rounding tolerance between capture and inspection.
        return (actual - expected).abs() <= 2_000;
    }
    true
}

/// Returns `true` if any process remains alive in process group `-pgid`.
pub fn is_process_group_alive(pgid: u32) -> bool {
    if pgid == 0 {
        return false;
    }
    let pg = pgid as libc::pid_t;
    (unsafe { libc::kill(-pg, 0) == 0 })
        || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Sends `signal` to every process in process group `-pgid`.
pub fn signal_process_group(pgid: u32, signal: libc::c_int) {
    if pgid == 0 {
        return;
    }
    unsafe {
        let _ = libc::kill(-(pgid as libc::pid_t), signal);
    }
}

/// Sends `SIGKILL` to process group `-pgid` (and optionally to `pgid` directly when
/// `include_leader` is true) and polls up to `wait_timeout` until the entire group has exited.
pub fn terminate_process_group(pid: u32, wait_timeout: Duration) -> bool {
    terminate_process_group_opts(pid, true, wait_timeout)
}

/// Sends `SIGKILL` strictly to process group `-pgid` (without touching `pgid` directly, safe
/// after the group leader has already been reaped) and polls up to `wait_timeout` until the
/// group is confirmed empty.
pub fn terminate_remaining_process_group(pgid: u32, wait_timeout: Duration) -> bool {
    terminate_process_group_opts(pgid, false, wait_timeout)
}

fn terminate_process_group_opts(pid: u32, include_leader: bool, wait_timeout: Duration) -> bool {
    if pid == 0 {
        return true;
    }
    let pgid = pid as libc::pid_t;
    if is_process_group_alive(pid) {
        unsafe {
            let _ = libc::kill(-pgid, libc::SIGKILL);
        }
    }
    if include_leader {
        unsafe {
            let _ = libc::kill(pgid, libc::SIGKILL);
        }
    }
    let deadline = Instant::now() + wait_timeout;
    loop {
        let pg_alive = is_process_group_alive(pid);
        let pid_alive = include_leader
            && (unsafe { libc::kill(pgid, 0) == 0 }
                || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM));
        if !pg_alive && !pid_alive {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        // Re-signal in case a descendant forked right around the initial SIGKILL.
        if pg_alive {
            unsafe {
                let _ = libc::kill(-pgid, libc::SIGKILL);
            }
        }
        if pid_alive {
            unsafe {
                let _ = libc::kill(pgid, libc::SIGKILL);
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(target_os = "macos")]
fn macos_process_start_time_ms(pid: u32) -> Option<i64> {
    use std::mem::{MaybeUninit, size_of};
    let mut info = MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let ret = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if ret != size {
        return None;
    }
    let info = unsafe { info.assume_init() };
    let secs = info.pbi_start_tvsec as i128;
    let usecs = info.pbi_start_tvusec as i128;
    let ms = secs * 1_000 + (usecs / 1_000);
    i64::try_from(ms).ok()
}

#[cfg(target_os = "linux")]
fn linux_process_start_time_ms(pid: u32) -> Option<i64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rparen = stat.rfind(')')?;
    let fields: Vec<&str> = stat.get(rparen + 2..)?.split_whitespace().collect();
    // Field 22 in /proc/[pid]/stat is starttime (1-indexed); after ')' field 3 is index 0, so 22 - 3 = 19.
    let start_ticks: u64 = fields.get(19)?.parse().ok()?;
    let ticks_per_sec = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if ticks_per_sec <= 0 {
        return None;
    }
    let boot_secs = linux_boot_time_secs()?;
    let offset_ms = (start_ticks as u128 * 1_000) / (ticks_per_sec as u128);
    let total_ms = (boot_secs as u128) * 1_000 + offset_ms;
    i64::try_from(total_ms).ok()
}

#[cfg(target_os = "linux")]
fn linux_boot_time_secs() -> Option<u64> {
    let content = std::fs::read_to_string("/proc/stat").ok()?;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("btime ") {
            return rest.trim().parse().ok();
        }
    }
    None
}
