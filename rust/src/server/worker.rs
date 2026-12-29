//! The Python server behind this one. It answers what is not ported yet and does the background work, and it can be
//! replaced while the window stays open.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::Duration;

use serde_json::{Value, json};

use super::http::{Request, Response};
use crate::config;
use crate::engine;
use crate::messages::Texts;

const START: Duration = Duration::from_secs(15);
const ANSWER: Duration = Duration::from_secs(3620);

#[derive(Default)]
struct State {
    child: Option<Child>,
    port: Option<u16>,
    error: String,
    starting: bool,
}

pub struct Worker {
    package_root: Option<PathBuf>,
    home: PathBuf,
    token: String,
    state: Mutex<State>,
    started: Condvar,
}

impl Worker {
    pub fn new(package_root: Option<PathBuf>, home: &Path, token: &str) -> Self {
        Worker { package_root, home: home.into(), token: token.into(), state: Mutex::default(), started: Condvar::new() }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wait for a start in progress.
    fn settled(&self) -> MutexGuard<'_, State> {
        self.started.wait_while(self.state(), |state| state.starting).unwrap_or_else(PoisonError::into_inner)
    }

    /// Start it, or replace it with a new one. No-op when running standalone without a Python package.
    pub fn start(&self) {
        if self.package_root.is_none() {
            return;
        }
        self.prepare();
        self.finish();
    }

    /// The first half of a start. From here on, requests wait for the second.
    fn prepare(&self) {
        let mut state = self.settled();
        *state = State { child: state.child.take(), starting: true, ..State::default() };
        if let Some(mut child) = state.child.take() {
            stop(&mut child);
        }
    }

    fn finish(&self) {
        let (child, result) = self.launch();
        let mut state = self.state();
        state.starting = false;
        state.child = child;
        match result {
            Ok(port) => state.port = Some(port),
            Err(error) => {
                state.error = error.chars().take(400).collect();
                if let Some(mut child) = state.child.take() {
                    stop(&mut child);
                }
            }
        }
        self.started.notify_all();
    }

    fn launch(&self) -> (Option<Child>, Result<u16, String>) {
        let texts = Texts::of(config::language(&self.home));
        let Some(package_root) = &self.package_root else {
            return (None, Err(texts.get("err_python_engine_missing").to_owned()));
        };
        let mut command = engine::python_command(package_root);
        command.args(["-B", "-m", "chorastra.app_worker"]).current_dir(package_root);
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        without_window(&mut command);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(_) => return (None, Err(texts.get("err_python_engine_missing").to_owned())),
        };
        let complaints = Arc::new(Mutex::new(Vec::new()));
        if let Some(errors) = child.stderr.take() {
            let kept = Arc::clone(&complaints);
            std::thread::spawn(move || keep_end(errors, &kept));
        }
        // The worker leaves when this pipe closes, so it never outlives this program.
        let program = std::env::current_exe().ok().map(|program| program.to_string_lossy().into_owned());
        let setup = json!({"home": self.home.to_string_lossy(), "token": self.token, "attached": true, "program": program});
        let sent = child.stdin.as_mut().is_some_and(|input| writeln!(input, "{setup}").and_then(|()| input.flush()).is_ok());
        let (tell, told) = mpsc::channel();
        if let Some(output) = child.stdout.take().filter(|_| sent) {
            std::thread::spawn(move || {
                let mut line = String::new();
                let mut output = BufReader::new(output);
                let _ = output.read_line(&mut line);
                let _ = tell.send(line);
                let _ = std::io::copy(&mut output, &mut std::io::sink());
            });
        } else {
            drop(tell);
        }
        let texts = Texts::of(config::language(&self.home));
        let result = match told.recv_timeout(START) {
            Ok(line) => serde_json::from_str::<Value>(&line)
                .ok()
                .and_then(|ready| ready.get("port")?.as_u64())
                .and_then(|port| u16::try_from(port).ok())
                .filter(|&port| port != 0 && port != super::FORBIDDEN_PORT)
                .ok_or(texts.get("err_app_port")),
            Err(_) => Err(texts.get("err_app_timeout")),
        };
        let result = result.map_err(|why| {
            let written = complaints.lock().unwrap_or_else(PoisonError::into_inner);
            let last = String::from_utf8_lossy(&written).lines().rfind(|line| !line.trim().is_empty()).map(str::to_owned);
            last.unwrap_or_else(|| why.to_owned())
        });
        (Some(child), result)
    }

    /// Whether the app is ready, and any worker startup or crash error.
    /// An idle worker that has never been needed reports ready without starting Python.
    pub fn status(&self) -> Value {
        let state = self.state();
        json!({"ready": !state.starting && state.error.is_empty(), "error": state.error})
    }

    /// Start again only after a failure.
    pub fn retry(&self) {
        if self.package_root.is_none() {
            return;
        }
        let failed = {
            let state = self.settled();
            state.port.is_none() && !state.error.is_empty()
        };
        if failed {
            self.start();
        }
    }

    /// Ensure the Python worker is running, launching it at most once even under concurrent requests.
    /// In standalone mode (no package root), returns a catalogued error without ever spawning Python.
    fn ensure_port(&self) -> Result<u16, String> {
        if self.package_root.is_none() {
            return Err(Texts::of(config::language(&self.home)).get("err_python_engine_missing").to_owned());
        }
        let mut state = self.settled();
        if let Some(port) = state.port {
            return Ok(port);
        }
        if !state.error.is_empty() {
            return Err(state.error.clone());
        }
        state.starting = true;
        drop(state);
        self.finish();
        let state = self.settled();
        state.port.ok_or_else(|| state.error.clone())
    }

    /// Pass a request on, unchanged, and bring the answer back. Starts the worker lazily on first need.
    pub fn forward(&self, request: &Request, body: &[u8]) -> Response {
        let texts = Texts::of(config::language(&self.home));
        let port = match self.ensure_port() {
            Ok(port) => port,
            Err(error) => return Response::error(503, if error.is_empty() { texts.get("err_app_restarting") } else { &error }),
        };
        let headers: Vec<(&str, &str)> =
            ["content-type", "x-nombre"].iter().filter_map(|name| Some((*name, request.header(name)?))).collect();
        match self.ask(port, &request.method, &request.target, &headers, body, ANSWER) {
            Ok(answer) => answer,
            Err(_) => {
                let closed = self.has_closed(port);
                let mut state = self.state();
                if closed && state.port == Some(port) {
                    state.port = None;
                    state.error = texts.get("err_app_closed").into();
                }
                Response::error(503, if state.error.is_empty() { texts.get("err_server_down") } else { &state.error })
            }
        }
    }

    /// Whether the worker on this port has ended. Its connections close a moment before the system says so.
    fn has_closed(&self, port: u16) -> bool {
        for _ in 0..25 {
            let mut state = self.state();
            if state.port != Some(port) {
                return false;
            }
            if state.child.as_mut().is_none_or(|child| !matches!(child.try_wait(), Ok(None))) {
                return true;
            }
            drop(state);
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// Whether the Python worker has any launched commands still running.
    /// Returns `Some(false)` when no worker is running, and `None` when a running worker cannot confirm safely.
    pub fn has_children(&self) -> Option<bool> {
        let port = {
            let state = self.settled();
            state.port
        };
        let Some(port) = port else { return Some(false) };
        let answer = self.ask(port, "GET", "/api/children", &[], &[], Duration::from_secs(5)).ok()?;
        if answer.status != 200 {
            return None;
        }
        serde_json::from_slice::<Value>(&answer.body).ok()?.get("busy")?.as_bool()
    }

    fn ask(
        &self,
        port: u16,
        method: &str,
        target: &str,
        headers: &[(&str, &str)],
        body: &[u8],
        patience: Duration,
    ) -> std::io::Result<Response> {
        let mut stream = TcpStream::connect(("127.0.0.1", port))?;
        stream.set_read_timeout(Some(patience))?;
        let mut head = format!("{method} {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Chorastra-Token: {}\r\n", self.token);
        for (name, value) in headers {
            head += &format!("{name}: {value}\r\n");
        }
        head += &format!("Content-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        // The worker may refuse a request before reading all of it, and then its answer is what matters.
        let sent = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(body));
        Response::read(&mut BufReader::new(stream)).map_err(|error| sent.err().unwrap_or(error))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(mut child) = self.state().child.take() {
            stop(&mut child);
        }
    }
}

fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Keep only the last lines of what a program complains about.
fn keep_end(mut errors: impl Read, kept: &Mutex<Vec<u8>>) {
    let mut piece = [0; 1024];
    while let Ok(read @ 1..) = errors.read(&mut piece) {
        let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.extend_from_slice(&piece[..read]);
        let extra = kept.len().saturating_sub(4096);
        kept.drain(..extra);
    }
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
