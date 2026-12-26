use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tokio::process::{Child, ChildStdin};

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

pub(crate) fn is_reap_confirmed(
    wait_result: std::result::Result<
        std::io::Result<std::process::ExitStatus>,
        tokio::time::error::Elapsed,
    >,
) -> bool {
    matches!(wait_result, Ok(Ok(_)))
}

async fn try_reap_child(child: &mut Child, timeout: Duration) -> bool {
    is_reap_confirmed(tokio::time::timeout(timeout, child.wait()).await)
}

/// Terminates and reaps a provider process group leader AND confirms every process in its process
/// group (`-pid`) has exited before clearing `group_alive`. Returns `true` only when both leader
/// reaping (`Ok(Ok(ExitStatus))`) and process-group exit are confirmed.
pub(crate) async fn shutdown_child(
    stdin: Option<ChildStdin>,
    child: &mut Child,
    pid: u32,
    leader_reaped: &AtomicBool,
    group_alive: &AtomicBool,
    force: bool,
) -> bool {
    drop(stdin);
    let mut reaped = leader_reaped.load(Ordering::Acquire);

    if !force {
        if !reaped && try_reap_child(child, Duration::from_millis(750)).await {
            reaped = true;
            leader_reaped.store(true, Ordering::Release);
        }

        if reaped && (pid == 0 || !is_process_group_alive(pid)) {
            group_alive.store(false, Ordering::Release);
            return true;
        }

        // Either the leader did not exit on stdin EOF, or descendant subprocesses survived leader
        // exit in process group `-pid`. Send SIGTERM to the group first.
        if pid != 0 {
            signal_process_group(pid, libc::SIGTERM);
            if !reaped {
                unsafe {
                    let _ = libc::kill(pid as libc::pid_t, libc::SIGTERM);
                }
            }
        }

        let term_deadline = tokio::time::Instant::now() + Duration::from_millis(500);
        loop {
            if !reaped {
                let remaining =
                    term_deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    break;
                }
                if try_reap_child(child, remaining.min(Duration::from_millis(25))).await {
                    reaped = true;
                    leader_reaped.store(true, Ordering::Release);
                }
            }
            if reaped && (pid == 0 || !is_process_group_alive(pid)) {
                group_alive.store(false, Ordering::Release);
                return true;
            }
            if tokio::time::Instant::now() >= term_deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }

    // Escalate to SIGKILL across the process group using non-blocking `start_kill` so leader
    // termination stays strictly bounded even if the leader cannot promptly exit.
    if !reaped {
        if pid != 0 {
            signal_process_group(pid, libc::SIGKILL);
        }
        let _ = child.start_kill();
        if try_reap_child(child, Duration::from_millis(500)).await {
            reaped = true;
            leader_reaped.store(true, Ordering::Release);
        }
    }

    let group_stopped = if pid == 0 {
        true
    } else if !is_process_group_alive(pid) {
        true
    } else if reaped {
        tokio::task::spawn_blocking(move || {
            terminate_remaining_process_group(pid, Duration::from_millis(1_000))
        })
        .await
        .unwrap_or(false)
    } else {
        tokio::task::spawn_blocking(move || {
            terminate_process_group(pid, Duration::from_millis(1_000))
        })
        .await
        .unwrap_or(false)
    };

    if !reaped && try_reap_child(child, Duration::from_millis(250)).await {
        reaped = true;
        leader_reaped.store(true, Ordering::Release);
    }

    let confirmed = reaped && group_stopped && (pid == 0 || !is_process_group_alive(pid));
    if confirmed {
        group_alive.store(false, Ordering::Release);
    }
    confirmed
}
