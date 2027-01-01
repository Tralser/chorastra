//! What the standard library does not offer about processes: ending one with everything it started, and knowing which
//! programs this one runs inside of.

use std::io;
use std::process::{Child, Command};
use std::sync::atomic::AtomicBool;

/// Set while the console waits for a line and nothing runs: Ctrl+C leaves then.
pub static IS_WAITING: AtomicBool = AtomicBool::new(false);

/// A program that has started, with a hold on everything it starts.
pub struct Started {
    pub child: Child,
    #[cfg(windows)]
    job: system::Job,
}

pub use system::{ancestors, attempt_around, prepare, start, started};

/// The name that marks the processes of an attempt, whichever engine started it.
#[cfg(windows)]
fn job_name(root: u32) -> Vec<u16> {
    format!("Local\\chorastra-intento-pid-{root}\0").encode_utf16().collect()
}

#[cfg(windows)]
mod system {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::ptr::{null, null_mut};

    use super::{Child, Command, Started, io, job_name};
    use crate::send::run::INTERRUPTED;

    type Handle = *mut c_void;

    #[repr(C)]
    struct Entry {
        size: u32,
        usage: u32,
        id: u32,
        heap: usize,
        module: u32,
        threads: u32,
        parent: u32,
        priority: i32,
        flags: u32,
        name: [u16; 260],
    }

    #[repr(C)]
    struct Members {
        assigned: u32,
        listed: u32,
        ids: [usize; 4096],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(security: *const c_void, name: *const u16) -> Handle;
        fn OpenJobObjectW(access: u32, inherit: i32, name: *const u16) -> Handle;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn TerminateJobObject(job: Handle, code: u32) -> i32;
        fn IsProcessInJob(process: Handle, job: Handle, result: *mut i32) -> i32;
        fn QueryInformationJobObject(job: Handle, class: i32, info: *mut c_void, length: u32, returned: *mut u32) -> i32;
        fn GetCurrentProcess() -> Handle;
        fn CloseHandle(handle: Handle) -> i32;
        fn CreateToolhelp32Snapshot(flags: u32, process: u32) -> Handle;
        fn Process32FirstW(snapshot: Handle, entry: *mut Entry) -> i32;
        fn Process32NextW(snapshot: Handle, entry: *mut Entry) -> i32;
        fn SetConsoleCtrlHandler(handler: Option<unsafe extern "system" fn(u32) -> i32>, add: i32) -> i32;
        fn GetStdHandle(stream: u32) -> Handle;
        fn SetHandleInformation(handle: Handle, mask: u32, flags: u32) -> i32;
        fn OpenProcess(access: u32, inherit: i32, id: u32) -> Handle;
        fn GetExitCodeProcess(process: Handle, code: *mut u32) -> i32;
        fn GetProcessTimes(process: Handle, created: *mut u64, ended: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
    }
    #[link(name = "ntdll", kind = "raw-dylib")]
    unsafe extern "system" {
        fn NtResumeProcess(process: Handle) -> i32;
    }

    const OWN_GROUP: u32 = 0x0000_0200;
    const SUSPENDED: u32 = 0x0000_0004;
    const NO_WINDOW: u32 = 0x0800_0000;

    /// Closes the handle at the end. The processes inside go on: a client may leave a shared service on purpose.
    pub struct Job(Handle);

    impl Drop for Job {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: the handle is open and belongs to this value.
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    /// Start a program that does not run until it is resumed, so nothing it starts can escape from its job.
    /// An attempt has a mark that keeps it from starting others.
    pub fn start(command: &mut Command, is_attempt: bool) -> io::Result<Started> {
        let child = command.creation_flags(OWN_GROUP | SUSPENDED | NO_WINDOW).spawn()?;
        // SAFETY: a name ends in zero and lives until the job has it, and the process handle is valid while `child` lives.
        let job = unsafe {
            let name = is_attempt.then(|| job_name(child.id()));
            let job = Job(CreateJobObjectW(null(), name.as_ref().map_or(null(), |name| name.as_ptr())));
            if !job.0.is_null() {
                AssignProcessToJobObject(job.0, child.as_raw_handle());
            }
            job
        };
        Ok(Started { child, job })
    }

    impl Started {
        pub fn resume(&self) -> bool {
            // SAFETY: the process handle is valid while `child` lives.
            unsafe { NtResumeProcess(self.child.as_raw_handle()) == 0 }
        }

        /// End it with everything it started, even what outlived the program that started it.
        pub fn end(&mut self) {
            // SAFETY: the handle is open.
            if !self.job.0.is_null() && unsafe { TerminateJobObject(self.job.0, 1) } != 0 {
                return;
            }
            end_by_number(&mut self.child);
        }
    }

    /// Where jobs cannot be used.
    fn end_by_number(child: &mut Child) {
        if matches!(child.try_wait(), Ok(None)) {
            let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &child.id().to_string()]).creation_flags(NO_WINDOW).output();
        }
    }

    /// The first process of the attempt this program belongs to, if any. It does not depend on the environment or the
    /// database. Fails when the system does not tell.
    pub fn attempt_around() -> io::Result<Option<u32>> {
        const PROCESS_LIST: i32 = 3;
        const MAY_QUERY: u32 = 4;
        let mut inside = 0;
        // SAFETY: every pointer is to a local value of the declared type and length, and each job is closed.
        unsafe {
            let own = GetCurrentProcess();
            if IsProcessInJob(own, null_mut(), &mut inside) == 0 || inside == 0 {
                return Ok(None);
            }
            let mut members = Box::new(Members { assigned: 0, listed: 0, ids: [0; 4096] });
            let length = size_of::<Members>() as u32;
            if QueryInformationJobObject(null_mut(), PROCESS_LIST, (&raw mut *members).cast(), length, null_mut()) == 0 {
                return Err(io::Error::last_os_error());
            }
            for &id in members.ids.iter().take(members.listed as usize) {
                let id = id as u32;
                let job = Job(OpenJobObjectW(MAY_QUERY, 0, job_name(id).as_ptr()));
                if !job.0.is_null() && IsProcessInJob(own, job.0, &mut inside) != 0 && inside != 0 {
                    return Ok(Some(id));
                }
            }
        }
        Ok(None)
    }

    pub fn processes() -> io::Result<Vec<super::Process>> {
        const PROCESSES: u32 = 2;
        let mut out = Vec::new();
        // SAFETY: `entry` declares its own size and lives during the calls. The snapshot is closed once.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(PROCESSES, 0);
            if snapshot.is_null() || snapshot as isize == -1 {
                return Err(io::Error::last_os_error());
            }
            let mut entry: Entry = std::mem::zeroed();
            entry.size = size_of::<Entry>() as u32;
            let mut more = Process32FirstW(snapshot, &mut entry);
            while more != 0 {
                let end = entry.name.iter().position(|&unit| unit == 0).unwrap_or(entry.name.len());
                let name = String::from_utf16_lossy(&entry.name[..end]).to_lowercase();
                out.push(super::Process { id: entry.id, parent: entry.parent, name });
                more = Process32NextW(snapshot, &mut entry);
            }
            CloseHandle(snapshot);
        }
        Ok(out)
    }

    pub fn ancestors() -> io::Result<Vec<super::Process>> {
        // Windows gives the number of a program that has ended to another one, which is then not the parent: it started later.
        let start = |id| started(id).flatten();
        super::chain(processes()?, std::process::id(), |parent, child| {
            start(parent).zip(start(child)).is_none_or(|(parent, child)| parent <= child)
        })
    }

    /// Nothing for a process that has ended. Inside, when it started, if the system tells.
    pub fn started(id: u32) -> Option<Option<f64>> {
        const MAY_LOOK: u32 = 0x1000;
        const RUNNING: u32 = 259;
        /// From 1601, where Windows starts to count, to 1970.
        const EPOCH: f64 = 11_644_473_600.0;
        let (mut code, mut times) = (0, [0u64; 4]);
        // SAFETY: the pointers are to local values of the declared types, and the handle is closed once.
        let is_known = unsafe {
            let process = OpenProcess(MAY_LOOK, 0, id);
            if process.is_null() {
                return None;
            }
            GetExitCodeProcess(process, &mut code);
            let [created, ended, kernel, user] = &mut times;
            let is_known = GetProcessTimes(process, created, ended, kernel, user) != 0;
            CloseHandle(process);
            is_known
        };
        (code == RUNNING).then(|| is_known.then(|| crate::clock::told(times[0] as f64 / 1e7 - EPOCH)))
    }

    /// Before the first attempt. Ctrl+C stops the ones in progress, which are closed properly, instead of leaving them
    /// behind. And they do not get the output of this program, which would stay open while anything they started lives.
    pub fn prepare() {
        unsafe extern "system" fn interrupted(event: u32) -> i32 {
            if event <= 1 && super::IS_WAITING.load(std::sync::atomic::Ordering::Relaxed) {
                std::process::exit(0);
            }
            INTERRUPTED.store(true, std::sync::atomic::Ordering::Relaxed);
            i32::from(event <= 1)
        }
        const STREAMS: [u32; 3] = [-10i32 as u32, -11i32 as u32, -12i32 as u32];
        const INHERITED: u32 = 1;
        // SAFETY: the handler is a plain function that only stores a flag, and a missing stream is only an error.
        unsafe {
            SetConsoleCtrlHandler(Some(interrupted), 1);
            for stream in STREAMS {
                SetHandleInformation(GetStdHandle(stream), INHERITED, 0);
            }
        }
    }
}

#[cfg(not(windows))]
mod system {
    use std::ffi::{c_int, c_void};
    use std::os::unix::process::CommandExt;

    use super::{Command, Started, io};
    use crate::send::run::INTERRUPTED;

    unsafe extern "C" {
        fn setsid() -> c_int;
        fn _exit(code: c_int) -> !;
        fn killpg(group: c_int, signal: c_int) -> c_int;
        fn signal(sig: c_int, handler: *mut c_void) -> *mut c_void;
        fn kill(process: c_int, signal: c_int) -> c_int;
        fn sysconf(name: c_int) -> std::ffi::c_long;
    }

    pub fn start(command: &mut Command, _is_attempt: bool) -> io::Result<Started> {
        // SAFETY: `setsid` may be called between fork and exec, and nothing else happens there.
        unsafe {
            command.pre_exec(|| if setsid() == -1 { Err(io::Error::last_os_error()) } else { Ok(()) });
        }
        Ok(Started { child: command.spawn()? })
    }

    impl Started {
        pub fn resume(&self) -> bool {
            true
        }

        /// End it with everything in its group, even when the program itself has already ended. Only before collecting
        /// it: until then its number cannot name another group.
        pub fn end(&mut self) {
            const KILL: c_int = 9;
            // SAFETY: it only takes two numbers.
            unsafe { killpg(self.child.id() as c_int, KILL) };
        }
    }

    /// Only Windows groups processes in a way that survives everything.
    pub fn attempt_around() -> io::Result<Option<u32>> {
        Ok(None)
    }

    pub fn ancestors() -> io::Result<Vec<super::Process>> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
            let Some(id) = entry.file_name().to_str().and_then(|name| name.parse().ok()) else { continue };
            let Ok(about) = std::fs::read(entry.path().join("stat")) else { continue };
            let about = String::from_utf8_lossy(&about).into_owned();
            let named = about.split_once('(').and_then(|(_, rest)| rest.rsplit_once(')'));
            let Some((name, rest)) = named else { continue };
            let Some(parent) = rest.split_whitespace().nth(1).and_then(|parent| parent.parse().ok()) else { continue };
            out.push(super::Process { id, parent, name: name.to_lowercase() });
        }
        // Here a program whose parent has ended is given another one.
        super::chain(out, std::process::id(), |_, _| true)
    }

    /// Nothing for a process that has ended. Inside, when it started, if the system tells.
    pub fn started(id: u32) -> Option<Option<f64>> {
        const TICKS: c_int = 2;
        let id = c_int::try_from(id).ok().filter(|&id| id > 0)?;
        // SAFETY: both only take numbers, and the signal 0 is only a question.
        let (lives, ticks) = unsafe { (kill(id, 0) == 0, sysconf(TICKS)) };
        let start = || {
            let about = String::from_utf8_lossy(&std::fs::read(format!("/proc/{id}/stat")).ok()?).into_owned();
            let after: f64 = about.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse().ok()?;
            let system = std::fs::read_to_string("/proc/stat").ok()?;
            let boot: f64 = system.lines().find_map(|line| line.strip_prefix("btime"))?.trim().parse().ok()?;
            (ticks > 0).then(|| crate::clock::told(boot + after / ticks as f64))
        };
        lives.then(start)
    }

    pub fn prepare() {
        extern "C" fn interrupted(_signal: c_int) {
            if super::IS_WAITING.load(std::sync::atomic::Ordering::Relaxed) {
                // SAFETY: `_exit` may be called inside a signal.
                unsafe { _exit(0) };
            }
            INTERRUPTED.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        const INTERRUPT: c_int = 2;
        let handler: extern "C" fn(c_int) = interrupted;
        // SAFETY: the handler has the C ABI and only does what is allowed inside a signal.
        unsafe { signal(INTERRUPT, handler as *const () as *mut c_void) };
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Process {
    pub id: u32,
    pub parent: u32,
    pub name: String,
}

/// The programs above one, the nearest first. Numbers are reused, so a loop ends the chain, and so does a parent that cannot be
/// the one of its child.
fn chain(all: Vec<Process>, from: u32, may_be_parent: impl Fn(u32, u32) -> bool) -> io::Result<Vec<Process>> {
    let find = |id: u32| all.iter().find(|process| process.id == id);
    let mut out: Vec<Process> = Vec::new();
    let mut parent = find(from).map(|process| process.parent);
    while let Some(process) = parent.and_then(find) {
        let child = out.last().map_or(from, |process| process.id);
        if process.id == from || out.iter().any(|known| known.id == process.id) || !may_be_parent(process.id, child) {
            break;
        }
        if out.len() >= 256 {
            return Err(io::Error::other("too many processes"));
        }
        out.push(process.clone());
        parent = Some(process.parent);
    }
    Ok(out)
}

/// Programs without a console of their own must not open one.
pub fn without_window(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chain_ends_at_the_top_or_in_a_loop() {
        let all = |pairs: &[(u32, u32)]| pairs.iter().map(|&(id, parent)| Process { id, parent, name: String::new() }).collect::<Vec<_>>();
        let ids = |pairs, from| {
            chain(all(pairs), from, |parent, child| (parent, child) != (8, 4)).unwrap().iter().map(|process| process.id).collect::<Vec<_>>()
        };
        assert_eq!(ids(&[(1, 0), (2, 1), (3, 2), (9, 1)], 3), [2, 1]);
        assert_eq!(ids(&[(1, 3), (2, 1), (3, 2)], 3), [2, 1]);
        assert_eq!(ids(&[(0, 0), (5, 0)], 5), [0]);
        assert!(ids(&[(1, 0)], 7).is_empty());
        // The number of the parent of 4 belongs to another program now.
        assert_eq!(ids(&[(1, 0), (8, 1), (4, 8), (5, 4)], 5), [4]);
    }

    #[test]
    fn a_process_that_has_ended_is_not_running() {
        let now = crate::clock::now();
        let start = started(std::process::id()).unwrap();
        assert!(cfg!(target_os = "macos") || start.is_some_and(|start| (now - 600.0..now + 1.0).contains(&start)), "{start:?}");
        assert_eq!(started(u32::MAX - 1), None);
    }

    #[test]
    fn this_program_has_a_parent() {
        assert!(!ancestors().unwrap().is_empty());
    }
}
