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
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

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
/// How long the other side may take to close once it has its answer, and how much it may still send.
const FAREWELL: Duration = Duration::from_secs(1);
const LEFTOVER: u64 = 1024 * 1024;
const BODY_LIMIT: usize = 100_000;
const IMAGE_LIMIT: usize = 5_000_000;
const ATTACH_LIMIT: usize = 200_000;
const BUNDLE_LIMIT: usize = 5 * 1024 * 1024;

fn body_limit(path: &str) -> usize {
    match path {
        "/api/image" => IMAGE_LIMIT,
        "/api/attach" => ATTACH_LIMIT,
        "/api/project-bundle/import" => BUNDLE_LIMIT,
        _ => BODY_LIMIT,
    }
}

fn is_raw_upload(path: &str) -> bool {
    matches!(path, "/api/image" | "/api/attach" | "/api/project-bundle/import")
}

pub struct Server {
    package: Option<PathBuf>,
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
    /// Listen on a port and prepare local storage. The Python worker stays stopped until a request needs it.
    pub fn open(package_root: Option<&Path>, home: &Path, port: u16) -> io::Result<(TcpListener, Arc<Self>)> {
        let listener = socket::listen(port)?;
        let token = socket::secret()?;
        crate::db::prepare_home(home);
        commands::sweep_stale(home);
        let worker = Arc::new(Worker::new(package_root.map(Path::to_path_buf), home, &token));
        let keeper = keeper::keep(home.into());
        let readiness = Arc::new(LocalReadiness::default());
        let access = Arc::new(AccessCache::default());
        let later = LaterSender::start(home.into(), Arc::clone(&access));
        let server = Server {
            package: package_root.map(|root| root.join("chorastra")),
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
        let response = match Request::read(&mut input) {
            Ok(Some(request)) => self.answer(&request, &mut input)?,
            Ok(None) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::InvalidData => Response::error(400, "HTTP"),
            Err(error) => return Err(error),
        };
        response.write(&mut stream)?;
        // A connection closed at once can take with it what the other side has not read yet: say that nothing else
        // follows, and let the other side close.
        stream.shutdown(Shutdown::Write)?;
        stream.set_read_timeout(Some(FAREWELL))?;
        io::copy(&mut input.take(LEFTOVER), &mut io::sink()).map(drop)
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
                if let Some(page) = pages::serve(self.package.as_deref(), config::language(&self.home), path) {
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
                if let Some(response) = api::answer_get(self, path, &field) {
                    return Ok(response);
                }
                if let Some(response) = api::downloads::answer(&self.home, path, &field) {
                    return Ok(response);
                }
                if !api::is_known_get(path) {
                    return refuse(404, "err_route");
                }
                Ok(self.worker.forward(request, &[]))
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
                let limit = body_limit(path);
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
            _ => {
                if let Some(length) = request.length().filter(|&length| length <= 65_536) {
                    let _ = read_body(input, length);
                }
                Ok(Response::error(501, "HTTP"))
            }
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
        let texts = Texts::of(config::language(home));
        let done = if is_raw_upload(path) {
            match path {
                "/api/image" => api::uploads::image(home, body),
                "/api/attach" => api::uploads::attach(home, request.header("x-nombre"), request.field("project").as_deref(), body),
                "/api/project-bundle/import" => api::downloads::import(home, body, request.field("project").as_deref()),
                _ => None,
            }
        } else {
            if !request.header("content-type").is_some_and(|kind| kind.starts_with("application/json")) {
                return Response::error(415, texts.get("err_expect_json"));
            }
            let effective: &[u8] = if body.is_empty() { b"{}" } else { body };
            let asked = match std::str::from_utf8(effective).ok().and_then(|s| serde_json::from_str::<Value>(s).ok()) {
                Some(Value::Object(map)) => map,
                Some(_) => return Response::error(400, texts.get("err_expect_object")),
                None => return Response::error(400, texts.get("err_json")),
            };
            let with_cmd = |built: api::ApiAnswer<Vec<String>>, run: fn(&Path, &[String]) -> Option<Response>| match built {
                Ok(cmd) => run(home, &cmd),
                Err(err) => err.into_response(),
            };
            match path {
                "/api/ask" => with_cmd(requests::ask(home, &asked), commands::launch),
                "/api/agent" => with_cmd(requests::agent(home, &asked), commands::launch),
                "/api/approve-plan" => with_cmd(requests::approve_plan(home, &asked), commands::launch),
                "/api/verdict" => with_cmd(requests::verdict(home, &asked), commands::run),
                "/api/cancel" => with_cmd(requests::cancel(home, &asked), commands::run),
                "/api/memory" => match asked.get("action").and_then(Value::as_str) {
                    Some("budget") => api::settings::change_notes_budget(home, &asked),
                    _ => with_cmd(requests::memory(home, &asked), commands::run),
                },
                "/api/later" => api::later::act(home, effective, &self.later),
                "/api/run" => api::commands::run(home, effective),
                "/api/context" => api::context::context(home, effective),
                "/api/settings" => api::settings::write(home, effective),
                "/api/model-preference" => api::settings::prefer(home, effective),
                "/api/pruebas" => api::tests::run(home, effective),
                "/api/checks" => api::checks::run(home, effective),
                "/api/app-restart" => api::restart::act(home, effective, &self.worker),
                "/api/backup" => api::copies::act(home, effective),
                "/api/apply" => api::review::apply(home, effective),
                "/api/undo" => api::review::undo(home, effective),
                "/api/discard" => api::review::discard(home, effective),
                "/api/templates" => api::templates::act(home, effective),
                "/api/plan/edit" => api::plans::edit(home, effective),
                "/api/project" => api::projects::instruct(home, effective),
                "/api/chat" => api::projects::change_chat(home, effective),
                "/api/fork" => api::projects::fork(home, effective),
                "/api/today" => api::projects::dismiss(home, effective),
                "/api/ficha" => api::write_brief(home, effective),
                "/api/project-init" => api::init::apply(home, effective),
                "/api/provider-setup" => api::setup::act(home, effective, || self.live.retry_quotas()),
                "/api/compaction" => api::compaction::act(home, effective, &self.compaction),
                _ => return Response::error(404, texts.get("err_route")),
            }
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
