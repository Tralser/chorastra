//! The server of the window. It listens on this computer only, answers what is already ported, and passes everything
//! else on to the Python worker.
//!
//! Every `/api` address needs the token of the session. The address of the window carries only a code that works once
//! and for a short time, and requests that come from another site or for another host are refused.

pub mod access;
pub mod commands;
pub mod http;
pub mod later;
mod live;
mod pages;
pub mod quotas;
pub mod readiness;
pub mod socket;
pub mod worker;

use std::collections::HashMap;
use std::io::{self, BufReader, Read};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::api::{self, requests};
use crate::compaction::CompactionState;
use crate::config;
use crate::db::Db;
use crate::keeper;
use crate::messages::Texts;
use access::AccessCache;
use http::{Request, Response};
use later::LaterSender;
use live::Live;
use readiness::LocalReadiness;
use worker::Worker;

/// Kept free for another program of the user.
pub const FORBIDDEN_PORT: u16 = 8080;
const CODE_LIFE: Duration = Duration::from_secs(30);
const IDLE: Duration = Duration::from_secs(30);
const BODY_LIMIT: usize = 100_000;
/// Files are checked again, each with its own limit, where they are stored.
const UPLOAD_LIMIT: usize = 20 * 1024 * 1024;

pub struct Server {
    package: PathBuf,
    home: PathBuf,
    port: u16,
    token: String,
    codes: Mutex<HashMap<String, Instant>>,
    worker: Arc<Worker>,
    live: Arc<Live>,
    access: Arc<AccessCache>,
    later: Arc<LaterSender>,
    compaction: Arc<CompactionState>,
    keeper: keeper::Stop,
}

impl Server {
    /// Listen on a port and start the worker, without waiting for it.
    pub fn open(package_root: &Path, home: &Path, port: u16) -> io::Result<(TcpListener, Arc<Self>)> {
        let listener = socket::listen(port)?;
        let token = socket::secret()?;
        commands::sweep_stale(home);
        let worker = Arc::new(Worker::new(package_root.into(), home, &token));
        let starting = Arc::clone(&worker);
        starting.prepare();
        std::thread::spawn(move || starting.finish());
        let keeper = keeper::keep(home.into());
        let readiness = Arc::new(LocalReadiness::default());
        let access = Arc::new(AccessCache::default());
        let later = LaterSender::start(home.into(), Arc::clone(&access));
        let server = Server {
            package: package_root.join("chorastra"),
            home: home.into(),
            port: listener.local_addr()?.port(),
            token,
            codes: Mutex::default(),
            worker,
            live: Arc::new(Live::new(home, Arc::clone(&readiness), Arc::clone(&access))),
            access,
            later,
            compaction: Arc::new(CompactionState::new(readiness)),
            keeper,
        };
        Ok((listener, Arc::new(server)))
    }

    /// Stop background threads cleanly when the server closes.
    pub fn stop(&self) {
        self.live.stop();
        self.later.stop();
        self.keeper.stop();
    }

    /// The address of the window, with a new code.
    pub fn address(&self) -> io::Result<String> {
        let code = socket::secret()?;
        self.codes.lock().unwrap_or_else(PoisonError::into_inner).insert(code.clone(), Instant::now() + CODE_LIFE);
        Ok(format!("http://127.0.0.1:{}/#code={code}", self.port))
    }

    /// Answer every connection until the program ends.
    pub fn serve(self: Arc<Self>, listener: &TcpListener) {
        for stream in listener.incoming() {
            let Ok(stream) = stream else {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            let server = Arc::clone(&self);
            // A connection that cannot be answered is closed; the window asks again.
            let _ = std::thread::Builder::new().spawn(move || server.attend(stream));
        }
    }

    fn attend(&self, mut stream: TcpStream) -> io::Result<()> {
        stream.set_read_timeout(Some(IDLE))?;
        stream.set_write_timeout(Some(IDLE))?;
        let mut input = BufReader::new(stream.try_clone()?);
        let request = match Request::read(&mut input) {
            Ok(Some(request)) => request,
            Ok(None) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::InvalidData => return Response::error(400, "HTTP").write(&mut stream),
            Err(error) => return Err(error),
        };
        self.answer(&request, &mut input)?.write(&mut stream)
    }

    fn answer(&self, request: &Request, input: &mut impl Read) -> io::Result<Response> {
        let texts = Texts::of(config::language(&self.home));
        let refuse = |status: u16, key: &str| Ok(Response::error(status, texts.get(key)));
        if !self.is_own_host(request.header("host").unwrap_or_default()) {
            return refuse(421, "err_host");
        }
        let path = request.path();
        match request.method.as_str() {
            "GET" => {
                if !self.is_own_origin(request) {
                    return refuse(403, "sec_origin_rejected");
                }
                if let Some(page) = pages::serve(&self.package, config::language(&self.home), path) {
                    return Ok(page);
                }
                if !self.has_token(request) {
                    return refuse(403, "err_token_open");
                }
                if path == "/api/app-status" {
                    return Ok(Response::json(200, &self.worker.status()));
                }
                self.live.heartbeat();
                let field = |name: &str| request.field(name);
                Ok(api::answer(self, path, &field)
                    .map(|value| Response::json(200, &value))
                    .or_else(|| api::downloads::answer(&self.home, path, &field))
                    .unwrap_or_else(|| self.worker.forward(request, &[])))
            }
            "POST" => {
                let own = self.is_own_origin(request);
                if own && path == "/api/auth/exchange" {
                    return self.exchange(request, input);
                }
                if !own || !self.has_token(request) {
                    // Windows drops the answer when part of the request is left unread, so a small one is read first.
                    if let Some(length) = request.length().filter(|&length| length <= 65_536) {
                        let _ = read_body(input, length);
                    }
                    return refuse(403, if own { "err_token" } else { "sec_origin_rejected" });
                }
                let upload = matches!(path, "/api/image" | "/api/attach" | "/api/project-bundle/import");
                let limit = if upload { UPLOAD_LIMIT } else { BODY_LIMIT };
                match request.length() {
                    Some(length) if length <= limit => Ok(self.act(request, &read_body(input, length)?)),
                    Some(length) => {
                        if length <= limit + 262_144 {
                            let _ = read_body(input, length);
                        }
                        refuse(413, "err_length")
                    }
                    None => refuse(400, "err_length"),
                }
            }
            _ => Ok(Response::error(501, "HTTP")),
        }
    }

    /// Something the window asks to do.
    fn act(&self, request: &Request, body: &[u8]) -> Response {
        let path = request.path();
        if path == "/api/app-retry" {
            self.worker.retry();
            return Response::json(200, &self.worker.status());
        }
        let home = self.home.as_path();
        let asked = || serde_json::from_slice::<Map<String, Value>>(body).ok();
        let done = match path {
            "/api/ask" => asked().and_then(|asked| commands::launch(home, &requests::ask(home, &asked)?)),
            "/api/agent" => asked().and_then(|asked| commands::launch(home, &requests::agent(home, &asked)?)),
            "/api/approve-plan" => asked().and_then(|asked| commands::launch(home, &requests::approve_plan(&asked)?)),
            "/api/verdict" => asked().and_then(|asked| commands::run(home, &requests::verdict(&asked)?)),
            "/api/cancel" => asked().and_then(|asked| commands::run(home, &requests::cancel(&asked)?)),
            "/api/memory" => asked().and_then(|asked| match asked.get("action")? {
                Value::String(action) if action == "budget" => api::settings::change_notes_budget(home, &asked),
                _ => commands::run(home, &requests::memory(&asked)?),
            }),
            "/api/later" => api::later::act(home, body, &self.later),
            "/api/run" => api::commands::run(home, body),
            "/api/context" => api::context::context(home, body),
            "/api/settings" => api::settings::write(home, body),
            "/api/model-preference" => api::settings::prefer(home, body),
            "/api/pruebas" => api::tests::run(home, body).map(|answer| Response::json(200, &answer)),
            "/api/checks" => api::checks::run(home, body),
            "/api/app-restart" => api::restart::act(home, body, &self.worker),
            "/api/backup" => api::copies::act(home, body),
            "/api/apply" => api::review::apply(home, body),
            "/api/undo" => api::review::undo(home, body),
            "/api/discard" => api::review::discard(home, body),
            "/api/templates" => api::templates::act(home, body),
            "/api/plan/edit" => api::plans::edit(home, body),
            "/api/project" => api::projects::instruct(home, body),
            "/api/chat" => api::projects::change_chat(home, body),
            "/api/fork" => api::projects::fork(home, body),
            "/api/today" => api::projects::dismiss(home, body),
            "/api/image" => api::uploads::image(home, body),
            "/api/attach" => api::uploads::attach(home, request.header("x-nombre"), request.field("project").as_deref(), body),
            "/api/ficha" => api::write_brief(home, body),
            "/api/project-init" => api::init::apply(home, body),
            "/api/provider-setup" => api::setup::act(home, body, || self.live.retry_quotas()),
            "/api/compaction" => api::compaction::act(home, body, &self.compaction),
            "/api/project-bundle/import" => api::downloads::import(home, body, request.field("project").as_deref()),
            _ => None,
        };
        if let Some(done) = done {
            return done;
        }
        let answer = self.worker.forward(request, body);
        let restart = |answer: &Response| serde_json::from_slice::<Value>(&answer.body).is_ok_and(|answer| answer["restart"] == true);
        if path == "/api/app-restart" && answer.status == 200 && restart(&answer) {
            self.worker.start();
            return Response::json(200, &self.worker.status());
        }
        answer
    }

    fn is_own_host(&self, host: &str) -> bool {
        let port = self.port;
        [format!("127.0.0.1:{port}"), format!("localhost:{port}")].iter().any(|own| host.eq_ignore_ascii_case(own))
    }

    /// Whether the request comes from this window, or from no page at all.
    fn is_own_origin(&self, request: &Request) -> bool {
        let site = request.header("sec-fetch-site").unwrap_or_default().to_ascii_lowercase();
        let origin = request.header("origin").unwrap_or_default();
        let own_page = |origin: &str| {
            let host = ["http://", "https://"].iter().find_map(|scheme| origin.strip_prefix(scheme)).unwrap_or_default();
            self.is_own_host(host.split('/').next().unwrap_or_default())
        };
        matches!(site.as_str(), "" | "same-origin" | "none") && (origin.is_empty() || own_page(origin))
    }

    fn has_token(&self, request: &Request) -> bool {
        socket::same(request.header("x-chorastra-token").unwrap_or_default(), &self.token)
    }

    /// Give the token once for a code that has not expired.
    fn exchange(&self, request: &Request, input: &mut impl Read) -> io::Result<Response> {
        let invalid = |status| Ok(Response::error(status, Texts::of(config::language(&self.home)).get("sec_auth_code_invalid")));
        let Some(length) = request.length().filter(|length| (1..=4096).contains(length)) else { return invalid(400) };
        let Ok(body) = serde_json::from_slice::<Value>(&read_body(input, length)?) else { return invalid(400) };
        let mut codes = self.codes.lock().unwrap_or_else(PoisonError::into_inner);
        codes.retain(|_, expires| *expires > Instant::now());
        let known = body["code"].as_str().and_then(|code| codes.keys().find(|known| socket::same(code, known)).cloned());
        let Some(known) = known else { return invalid(403) };
        codes.remove(&known);
        Ok(Response::json(200, &json!({"token": self.token})))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

impl api::Surroundings for Server {
    fn home(&self) -> &Path {
        &self.home
    }

    fn news(&self) -> Arc<Value> {
        self.live.news(&self.home)
    }

    fn changed(&self, db: &Db, task: &str, updated_at: f64) -> Option<bool> {
        self.live.changed(db, &self.home, task, updated_at)
    }

    fn access(&self) -> &AccessCache {
        &self.access
    }
}

fn read_body(input: &mut impl Read, length: usize) -> io::Result<Vec<u8>> {
    let mut body = Vec::new();
    input.take(length as u64).read_to_end(&mut body)?;
    if body.len() == length { Ok(body) } else { Err(io::ErrorKind::UnexpectedEof.into()) }
}
