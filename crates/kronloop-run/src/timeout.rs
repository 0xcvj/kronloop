use std::time::Duration;
use tokio::process::Child;
use tokio::time::{sleep, timeout};

pub const GROUP_KILL_WAIT: Duration = Duration::from_secs(1);

/// Stop all members of a CLI group before memory is committed or its lock freed.
#[cfg(unix)]
pub async fn stop_group(pgid: i32, grace: Duration) {
    use nix::sys::signal::kill;
    use nix::unistd::Pid;
    // Never signal the runner's own group or special kill(2) targets.
    if pgid <= 1 || pgid == nix::unistd::getpgrp().as_raw() {
        return;
    }
    let group = Pid::from_raw(-pgid);
    stop_group_with(
        grace,
        GROUP_KILL_WAIT,
        |signal| kill(group, signal),
        || group_alive(pgid),
    )
    .await;
}

#[cfg(unix)]
async fn stop_group_with(
    grace: Duration,
    kill_wait: Duration,
    mut send: impl FnMut(nix::sys::signal::Signal) -> Result<(), nix::errno::Errno>,
    mut alive: impl FnMut() -> bool,
) {
    use nix::sys::signal::Signal;
    // EPERM and any other signalling error mean this group is not ours to
    // manage. In particular, never wait for a group we cannot signal.
    if send(Signal::SIGTERM).is_err() {
        return;
    }
    let deadline = tokio::time::Instant::now() + grace;
    while tokio::time::Instant::now() < deadline && alive() {
        sleep(Duration::from_millis(25)).await;
    }
    if alive() {
        if send(Signal::SIGKILL).is_err() {
            return;
        }
        let deadline = tokio::time::Instant::now() + kill_wait;
        while tokio::time::Instant::now() < deadline && alive() {
            sleep(Duration::from_millis(10)).await;
        }
    }
}

#[cfg(unix)]
pub fn group_alive(pgid: i32) -> bool {
    use nix::sys::signal::kill;
    use nix::unistd::Pid;
    if pgid <= 1 || kill(Pid::from_raw(-pgid), None).is_err() {
        return false;
    }
    #[cfg(target_os = "linux")]
    if let Ok(entries) = std::fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
                continue;
            };
            if let Some((state, group, _)) = linux_process_stat(pid) {
                if group == pgid && state != "Z" && state != "X" {
                    return true;
                }
            }
        }
        return false;
    }
    #[cfg(target_os = "macos")]
    if let Some(members) = group_members(pgid) {
        return members.into_iter().any(|(pid, _)| {
            mac_process_info(pid).is_some_and(|info| {
                info.pbi_pgid == pgid as u32 && info.pbi_status != nix::libc::SZOMB
            })
        });
    }
    // Failure to inspect ownership is not evidence of a live group. In
    // particular, do not invoke an unbounded `ps` subprocess as a fallback.
    false
}

#[cfg(target_os = "linux")]
fn linux_process_stat(pid: u32) -> Option<(String, i32, i64)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // comm may itself contain spaces and closing parentheses.
    let fields: Vec<_> = stat.rsplit_once(") ")?.1.split_whitespace().collect();
    Some((
        fields.first()?.to_string(),
        fields.get(2)?.parse().ok()?,
        fields.get(19)?.parse().ok()?,
    ))
}

pub fn process_start_time(pid: u32) -> Option<i64> {
    #[cfg(target_os = "linux")]
    {
        linux_process_stat(pid).map(|(_, _, start)| start)
    }
    #[cfg(target_os = "macos")]
    {
        let info = mac_process_info(pid)?;
        info.pbi_start_tvsec
            .checked_mul(1_000_000)?
            .checked_add(info.pbi_start_tvusec)?
            .try_into()
            .ok()
    }
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    {
        let _ = pid;
        None
    }
    #[cfg(windows)]
    {
        windows_job::process_start_time(pid)
    }
}

#[cfg(target_os = "macos")]
fn mac_process_info(pid: u32) -> Option<nix::libc::proc_bsdinfo> {
    let mut info = std::mem::MaybeUninit::<nix::libc::proc_bsdinfo>::uninit();
    let size = std::mem::size_of::<nix::libc::proc_bsdinfo>() as i32;
    // SAFETY: proc_pidinfo writes at most `size` bytes to the matching buffer.
    let written = unsafe {
        nix::libc::proc_pidinfo(
            pid.try_into().ok()?,
            nix::libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // SAFETY: the successful call initialized the full structure.
    Some(unsafe { info.assume_init() })
}

#[cfg(unix)]
fn process_group(pid: u32) -> Option<i32> {
    #[cfg(target_os = "linux")]
    {
        linux_process_stat(pid).map(|(_, group, _)| group)
    }
    #[cfg(target_os = "macos")]
    {
        mac_process_info(pid)?.pbi_pgid.try_into().ok()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = pid;
        None
    }
}

#[cfg(unix)]
fn group_members(pgid: i32) -> Option<Vec<(u32, i64)>> {
    #[cfg(target_os = "linux")]
    {
        let mut members = Vec::new();
        for entry in std::fs::read_dir("/proc").ok()?.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|s| s.parse::<u32>().ok())
            else {
                continue;
            };
            if let Some((_, group, start)) = linux_process_stat(pid) {
                if group == pgid {
                    members.push((pid, start));
                }
            }
        }
        Some(members)
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: a null buffer requests the required byte count only.
        let size = unsafe { nix::libc::proc_listpgrppids(pgid, std::ptr::null_mut(), 0) };
        if size <= 0 {
            return None;
        }
        let mut pids = vec![0_i32; size as usize / std::mem::size_of::<i32>() + 16];
        // SAFETY: the buffer is writable for the full reported byte length.
        let written = unsafe {
            nix::libc::proc_listpgrppids(
                pgid,
                pids.as_mut_ptr().cast(),
                std::mem::size_of_val(pids.as_slice()) as i32,
            )
        };
        if written <= 0 {
            return None;
        }
        Some(
            pids.into_iter()
                .take(written as usize / std::mem::size_of::<i32>())
                .filter_map(|pid| {
                    let pid = u32::try_from(pid).ok()?;
                    Some((pid, process_start_time(pid)?))
                })
                .collect(),
        )
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = pgid;
        None
    }
}

/// A legacy/bare PGID is never sufficient authority to signal a leftover group.
#[cfg(unix)]
pub async fn stop_recorded_group(record: &kronloop_core::lock::LockRecord, grace: Duration) {
    use nix::{sys::signal::kill, unistd::Pid};
    let (Some(pgid), Some(start)) = (record.child_pgid, record.child_started_at) else {
        return;
    };
    if pgid <= 1
        || pgid == nix::unistd::getpgrp().as_raw()
        || process_start_time(pgid as u32) != Some(start)
        || process_group(pgid as u32) != Some(pgid)
    {
        return;
    }
    let Some(members) = group_members(pgid) else {
        return;
    };
    if process_start_time(pgid as u32) != Some(start) {
        return;
    }
    // Keep creation identities for surviving members too: the verified leader
    // may exit on TERM while one of its children still needs KILL. Recheck
    // ownership before every signal so a reused group is never targeted.
    let still_ours = || {
        members.iter().any(|(pid, birth)| {
            process_start_time(*pid) == Some(*birth) && process_group(*pid) == Some(pgid)
        })
    };
    stop_group_with(
        grace,
        GROUP_KILL_WAIT,
        |signal| {
            if !still_ours() {
                return Err(nix::errno::Errno::ESRCH);
            }
            kill(Pid::from_raw(-pgid), signal)
        },
        || still_ours() && group_alive(pgid),
    )
    .await;
}

pub fn recorded_runner_is_dead(record: &kronloop_core::lock::LockRecord) -> bool {
    #[cfg(target_os = "linux")]
    if linux_process_stat(record.runner_pid)
        .is_some_and(|(state, _, _)| state == "Z" || state == "X")
    {
        return true;
    }
    match process_start_time(record.runner_pid) {
        Some(start) => record.runner_started_at != 0 && start != record.runner_started_at,
        None => {
            #[cfg(unix)]
            {
                use nix::{sys::signal::kill, unistd::Pid};
                matches!(
                    kill(Pid::from_raw(record.runner_pid as i32), None),
                    Err(nix::errno::Errno::ESRCH)
                )
            }
            #[cfg(windows)]
            {
                windows_job::process_is_dead(record.runner_pid)
            }
        }
    }
}

/// Used for hooks, which do not own bot memory or a CLI process group.
pub async fn terminate_then_kill(child: &mut Child, grace: Duration) {
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        use nix::sys::signal::{kill, Signal};
        use nix::unistd::Pid;
        let _ = kill(Pid::from_raw(pid as i32), Signal::SIGTERM);
    }
    if timeout(grace, child.wait()).await.is_err() {
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
    sleep(Duration::from_millis(10)).await;
}

/// Win32 job objects, using the system ABI directly to avoid a new dependency.
#[cfg(windows)]
pub mod windows_job {
    use std::ffi::c_void;
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr::{null, null_mut};
    use std::time::Duration;

    type Handle = *mut c_void;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;
    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;
    const JOB_OBJECT_BASIC_ACCOUNTING_INFORMATION: i32 = 1;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;

    #[repr(C)]
    #[derive(Default)]
    struct BasicLimits {
        process_time: i64,
        job_time: i64,
        flags: u32,
        min_working_set: usize,
        max_working_set: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct ExtendedLimits {
        basic: BasicLimits,
        io_counters: [u64; 6],
        process_memory: usize,
        job_memory: usize,
        peak_process_memory: usize,
        peak_job_memory: usize,
    }
    #[repr(C)]
    #[derive(Default)]
    struct Accounting {
        times: [i64; 4],
        page_faults: u32,
        total_processes: u32,
        active_processes: u32,
        terminated_processes: u32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct ThreadEntry {
        size: u32,
        usage: u32,
        id: u32,
        owner_pid: u32,
        base_priority: i32,
        delta_priority: i32,
        flags: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> Handle;
        fn SetInformationJobObject(job: Handle, class: i32, info: *const c_void, size: u32) -> i32;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn TerminateJobObject(job: Handle, exit_code: u32) -> i32;
        fn QueryInformationJobObject(
            job: Handle,
            class: i32,
            info: *mut c_void,
            size: u32,
            returned: *mut u32,
        ) -> i32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn GetProcessTimes(
            process: Handle,
            created: *mut u64,
            exited: *mut u64,
            kernel: *mut u64,
            user: *mut u64,
        ) -> i32;
        fn GetExitCodeProcess(process: Handle, code: *mut u32) -> i32;
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> Handle;
        fn Thread32First(snapshot: Handle, entry: *mut ThreadEntry) -> i32;
        fn Thread32Next(snapshot: Handle, entry: *mut ThreadEntry) -> i32;
        fn OpenThread(access: u32, inherit: i32, tid: u32) -> Handle;
        fn ResumeThread(thread: Handle) -> u32;
    }

    pub struct Job(OwnedHandle);
    impl Job {
        pub fn new() -> io::Result<Self> {
            // SAFETY: null attributes/name request a private, non-inherited job.
            let handle = unsafe { CreateJobObjectW(null(), null()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: the newly created handle is owned by this guard.
            let job = Self(unsafe { OwnedHandle::from_raw_handle(handle) });
            let limits = ExtendedLimits {
                basic: BasicLimits {
                    flags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                    ..Default::default()
                },
                ..Default::default()
            };
            // SAFETY: the pointer and size describe an initialized Win32 struct.
            if unsafe {
                SetInformationJobObject(
                    job.0.as_raw_handle(),
                    JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                    (&limits as *const ExtendedLimits).cast(),
                    std::mem::size_of::<ExtendedLimits>() as u32,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }

        pub fn assign_and_resume(&self, child: &tokio::process::Child) -> io::Result<()> {
            let process = child
                .raw_handle()
                .ok_or_else(|| io::Error::other("child handle unavailable"))?;
            // SAFETY: both handles remain open during assignment.
            if unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), process) } == 0 {
                return Err(io::Error::last_os_error());
            }
            // The CLI was created suspended, so it cannot spawn a descendant
            // before assignment. Resume its initial thread only after joining.
            // SAFETY: the snapshot is a fresh owned kernel handle.
            let snapshot = unsafe { CreateToolhelp32Snapshot(4, 0) };
            if snapshot == -1isize as Handle {
                return Err(io::Error::last_os_error());
            }
            let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
            let mut entry = ThreadEntry {
                size: std::mem::size_of::<ThreadEntry>() as u32,
                ..Default::default()
            };
            // SAFETY: entry has the required size and remains valid for iteration.
            let mut found = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
            while found != 0 {
                if Some(entry.owner_pid) == child.id() {
                    // SAFETY: request only suspend/resume access to this thread.
                    let thread = unsafe { OpenThread(2, 0, entry.id) };
                    if thread.is_null() {
                        return Err(io::Error::last_os_error());
                    }
                    let thread = unsafe { OwnedHandle::from_raw_handle(thread) };
                    if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
                        return Err(io::Error::last_os_error());
                    }
                    return Ok(());
                }
                found = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
            }
            Err(io::Error::other("suspended CLI thread not found"))
        }

        pub async fn stop(&self) -> io::Result<()> {
            // SAFETY: the guard keeps the job alive until all members stop.
            if unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) } == 0 {
                return Err(io::Error::last_os_error());
            }
            let deadline = tokio::time::Instant::now() + super::GROUP_KILL_WAIT;
            loop {
                let mut accounting = Accounting::default();
                // SAFETY: accounting is a valid output buffer of the stated size.
                if unsafe {
                    QueryInformationJobObject(
                        self.0.as_raw_handle(),
                        JOB_OBJECT_BASIC_ACCOUNTING_INFORMATION,
                        (&mut accounting as *mut Accounting).cast(),
                        std::mem::size_of::<Accounting>() as u32,
                        null_mut(),
                    )
                } == 0
                {
                    return Err(io::Error::last_os_error());
                }
                if accounting.active_processes == 0 || tokio::time::Instant::now() >= deadline {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }

    fn open_process(pid: u32) -> Option<OwnedHandle> {
        // SAFETY: query-only handle, never inherited by a child.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            None
        } else {
            Some(unsafe { OwnedHandle::from_raw_handle(handle) })
        }
    }
    pub fn process_start_time(pid: u32) -> Option<i64> {
        let process = open_process(pid)?;
        let (mut created, mut exited, mut kernel, mut user) = (0, 0, 0, 0);
        // SAFETY: each pointer is a distinct valid FILETIME-sized output buffer.
        let ok = unsafe {
            GetProcessTimes(
                process.as_raw_handle(),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            )
        };
        (ok != 0).then_some(created as i64)
    }
    pub fn process_is_dead(pid: u32) -> bool {
        let Some(process) = open_process(pid) else {
            return true;
        };
        let mut code = 0;
        // SAFETY: query-only handle and valid output buffer.
        unsafe {
            GetExitCodeProcess(process.as_raw_handle(), &mut code) != 0 && code != STILL_ACTIVE
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, BufReader};

    #[tokio::test]
    async fn term_ignoring_group_is_killed_before_return() {
        let mut child = tokio::process::Command::new("/bin/sh")
            .args([
                "-c",
                "trap '' TERM; printf 'ready\\n'; while :; do sleep 1; done",
            ])
            .stdout(std::process::Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pgid = child.id().unwrap() as i32;
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("ready"));
        stop_group(pgid, Duration::from_millis(30)).await;
        let status = child.wait().await.unwrap();
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(), Some(9));
        assert!(!group_alive(pgid));
    }

    #[tokio::test]
    async fn post_sigkill_wait_is_bounded() {
        let result = timeout(
            Duration::from_millis(200),
            stop_group_with(
                Duration::ZERO,
                Duration::from_millis(30),
                |_| Ok(()),
                || true,
            ),
        )
        .await;
        assert!(
            result.is_ok(),
            "post-SIGKILL wait did not reach its deadline"
        );
    }

    #[tokio::test]
    async fn eperm_stops_group_cleanup_immediately() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = AtomicUsize::new(0);
        let result = timeout(
            Duration::from_millis(200),
            stop_group_with(
                Duration::ZERO,
                Duration::from_millis(30),
                |_| Err(nix::errno::Errno::EPERM),
                || {
                    calls.fetch_add(1, Ordering::Relaxed);
                    true
                },
            ),
        )
        .await;
        assert!(result.is_ok(), "EPERM caused cleanup to keep waiting");
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn runner_start_identity_detects_pid_reuse() {
        let pid = std::process::id();
        let start = process_start_time(pid).unwrap();
        let mut record = kronloop_core::lock::LockRecord {
            runner_pid: pid,
            runner_started_at: start,
            child_pgid: None,
            child_started_at: None,
            run_id: None,
        };
        assert!(!recorded_runner_is_dead(&record));
        record.runner_started_at = start.wrapping_add(1);
        assert!(recorded_runner_is_dead(&record));
    }
}
