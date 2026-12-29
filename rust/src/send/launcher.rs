//! On-demand startup for local Strata-style model servers (mirrors `chorastra/localserve.py`).
//!
//! Launches the user's configured launcher script via the user's Python inside a Windows Job Object with
//! `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` so the server shuts down automatically when the command finishes or exits.

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::local::is_up;
use crate::agent::tests::python;
use crate::config;
use crate::messages::Texts;
use crate::outcome::{Answer, Stop};

const DEFAULT_TIMEOUT_S: u64 = 200;

/// Running local server started on demand. Dropping it terminates the Job Object and waits for the child.
pub struct Served {
    child: Child,
    #[cfg(windows)]
    job: usize,
}

impl Served {
    #[cfg(windows)]
    pub fn close(&mut self) {
        if self.job != 0 {
            // SAFETY: `self.job` is a valid Win32 Job Object handle created in `start_on_windows`.
            unsafe {
                win::TerminateJobObject(self.job as *mut core::ffi::c_void, 0);
                win::CloseHandle(self.job as *mut core::ffi::c_void);
            }
            self.job = 0;
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_)) | Err(_)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    #[cfg(not(windows))]
    pub fn close(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        self.close();
    }
}

/// Start a configured local server on demand on Windows if it is not already answering.
pub fn ensure_up(home: &Path, name: &str, url: &str, style: &str, script: &Path, profile: &str) -> Answer<Option<Served>> {
    if is_up(url, style) {
        return Ok(None);
    }
    if cfg!(not(windows)) {
        return Err(Stop::install(home, "err_launcher_windows", &[]));
    }
    if !script.is_file() {
        return Err(Stop::install(home, "err_launcher_offline", &[("name", name)]));
    }
    #[cfg(windows)]
    {
        start_on_windows(home, name, url, style, script, profile).map(Some)
    }
    #[cfg(not(windows))]
    {
        let _ = (profile, DEFAULT_TIMEOUT_S);
        unreachable!()
    }
}

#[cfg(windows)]
fn start_on_windows(home: &Path, name: &str, url: &str, style: &str, script: &Path, profile: &str) -> Answer<Served> {
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;

    let texts = Texts::of(config::language(home));
    let Some(py) = python() else {
        return Err(Stop::refuse(texts, "cli_executable_missing", &[("name", "python")]));
    };
    let job = unsafe { win::CreateJobObjectW(core::ptr::null(), core::ptr::null()) };
    if job.is_null() {
        return Err(Stop::refuse(texts, "err_launcher_failed", &[("detail", "CreateJobObjectW failed")]));
    }
    let mut info = win::ExtendedLimits::default();
    info.basic.limit_flags = win::JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    unsafe {
        win::SetInformationJobObject(
            job,
            win::JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
            (&raw const info).cast(),
            core::mem::size_of::<win::ExtendedLimits>() as u32,
        );
    }
    let cwd = script.parent().and_then(Path::parent).unwrap_or(home);
    let mut cmd = Command::new(&py);
    cmd.args(["-B"])
        .arg(script)
        .args([profile, "--real", "--serve"])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(win::CREATE_NEW_PROCESS_GROUP | win::CREATE_SUSPENDED | win::CREATE_NO_WINDOW);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            unsafe { win::CloseHandle(job) };
            return Err(Stop::refuse(texts, "err_launcher_failed", &[("detail", &err.to_string())]));
        }
    };
    let handle = child.as_raw_handle();
    unsafe {
        win::AssignProcessToJobObject(job, handle);
        win::NtResumeProcess(handle);
    }

    let stdout_lines: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    if let Some(out) = child.stdout.take() {
        let sink = Arc::clone(&stdout_lines);
        let _ = std::thread::spawn(move || {
            let mut reader = BufReader::new(out);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                sink.lock().unwrap_or_else(PoisonError::into_inner).push(std::mem::take(&mut line));
            }
        });
    }
    let stderr_buf: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
    if let Some(mut err_pipe) = child.stderr.take() {
        let sink = Arc::clone(&stderr_buf);
        let _ = std::thread::spawn(move || {
            let mut raw = Vec::new();
            let _ = err_pipe.read_to_end(&mut raw);
            *sink.lock().unwrap_or_else(PoisonError::into_inner) = String::from_utf8_lossy(&raw).into_owned();
        });
    }

    let mut served = Served { child, job: job as usize };
    let started = Instant::now();
    eprintln!("{}", texts.with("local_starting", &[("name", name)]));
    let deadline = Duration::from_secs(DEFAULT_TIMEOUT_S);
    while started.elapsed() < deadline {
        let has_addr = stdout_lines.lock().unwrap_or_else(PoisonError::into_inner).iter().any(|l| l.starts_with("http://127.0.0.1"));
        if has_addr && is_up(url, style) {
            eprintln!("{name} ready in {} s", started.elapsed().as_secs_f64().round() as u64);
            return Ok(served);
        }
        if matches!(served.child.try_wait(), Ok(Some(_))) {
            std::thread::sleep(Duration::from_millis(50));
            let err_text = stderr_buf.lock().unwrap_or_else(PoisonError::into_inner).clone();
            let out_text = stdout_lines.lock().unwrap_or_else(PoisonError::into_inner).concat();
            let raw = if !err_text.trim().is_empty() { err_text } else { out_text };
            let trimmed = raw.trim();
            let skip = trimmed.chars().count().saturating_sub(400);
            let detail: String = trimmed.chars().skip(skip).collect();
            let detail = if detail.is_empty() { "no reason reported" } else { detail.as_str() };
            served.close();
            return Err(Stop::refuse(texts, "err_launcher_failed", &[("detail", detail)]));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    served.close();
    Err(Stop::refuse(texts, "err_launcher_slow", &[("seconds", &DEFAULT_TIMEOUT_S.to_string())]))
}

#[cfg(windows)]
mod win {
    use core::ffi::c_void;

    pub const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;
    pub const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;
    pub const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    pub const CREATE_SUSPENDED: u32 = 0x0000_0004;
    pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    #[repr(C)]
    #[derive(Default)]
    pub struct BasicLimits {
        pub per_process_user_time_limit: i64,
        pub per_job_user_time_limit: i64,
        pub limit_flags: u32,
        pub minimum_working_set_size: usize,
        pub maximum_working_set_size: usize,
        pub active_process_limit: u32,
        pub affinity: usize,
        pub priority_class: u32,
        pub scheduling_class: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    pub struct IoCounters {
        pub read_ops: u64,
        pub write_ops: u64,
        pub other_ops: u64,
        pub read_bytes: u64,
        pub write_bytes: u64,
        pub other_bytes: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    pub struct ExtendedLimits {
        pub basic: BasicLimits,
        pub io: IoCounters,
        pub process_memory_limit: usize,
        pub job_memory_limit: usize,
        pub peak_process_memory_used: usize,
        pub peak_job_memory_used: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn CreateJobObjectW(attrs: *const c_void, name: *const u16) -> *mut c_void;
        pub fn SetInformationJobObject(job: *mut c_void, class: i32, info: *const c_void, len: u32) -> i32;
        pub fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        pub fn TerminateJobObject(job: *mut c_void, exit_code: u32) -> i32;
        pub fn CloseHandle(handle: *mut c_void) -> i32;
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        pub fn NtResumeProcess(process: *mut c_void) -> i32;
    }
}
