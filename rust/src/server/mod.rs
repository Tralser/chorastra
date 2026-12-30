//! The server of the window. It listens on this computer only.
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

use std::collections::HashMap;
use std::io::{self, BufReader, Read};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::api::{self, ApiAnswer, ApiErr, requests};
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
    live: Arc<Live>,
    access: Arc<AccessCache>,
    later: Arc<LaterSender>,
    compaction: Arc<CompactionState>,
    keeper: keeper::Stop,
}

impl Server {
    /// Listen on a port and prepare local storage.
    pub fn open(package_root: Option<&Path>, home: &Path, port: u16) -> io::Result<(TcpListener, Arc<Self>)> {
        let listener = socket::listen(port)?;
        let token = socket::secret()?;
        crate::db::prepare_home(home);
        commands::sweep_stale(home);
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
                self.live.heartbeat();
                let field = |name: &str| request.field(name);
                let answer = match path {
                    "/api/export" | "/api/project-bundle" => api::downloads::answer(&self.home, path, &field),
                    _ => api::read(self, path, &field).map(|found| Response::json(200, &found)),
                };
                Ok(answer.unwrap_or_else(|why| why.into_response(texts)))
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
        let texts = Texts::of(config::language(&self.home));
        let done = if is_raw_upload(request.path()) {
            self.receive(request, body)
        } else {
            if !request.header("content-type").is_some_and(|kind| kind.starts_with("application/json")) {
                return Response::error(415, texts.get("err_expect_json"));
            }
            match serde_json::from_slice(if body.is_empty() { b"{}" } else { body }) {
                Ok(Value::Object(asked)) => self.change(request.path(), &asked),
                Ok(_) => return Response::error(400, texts.get("err_expect_object")),
                Err(_) => return Response::error(400, texts.get("err_json")),
            }
        };
        done.unwrap_or_else(|why| why.into_response(texts))
    }

    /// Keep a file of the user.
    fn receive(&self, request: &Request, body: &[u8]) -> ApiAnswer<Response> {
        let (home, project) = (self.home.as_path(), request.field("project"));
        let kept = match request.path() {
            "/api/image" => api::uploads::image(home, body)?,
            "/api/attach" => api::uploads::attach(home, request.header("x-nombre"), project.as_deref(), body)?,
            _ => api::downloads::import(home, body, project.as_deref())?,
        };
        Ok(Response::json(200, &kept))
    }

    fn change(&self, path: &str, asked: &Map<String, Value>) -> ApiAnswer<Response> {
        let home = self.home.as_path();
        let done = match path {
            "/api/ask" => return commands::launch(home, &requests::ask(home, asked)?),
            "/api/agent" => return commands::launch(home, &requests::agent(home, asked)?),
            "/api/approve-plan" => return commands::launch(home, &requests::approve_plan(home, asked)?),
            "/api/verdict" => return commands::run(home, &requests::verdict(home, asked)?),
            "/api/cancel" => return commands::run(home, &requests::cancel(home, asked)?),
            "/api/memory" if asked.get("action").is_some_and(|action| action == "budget") => {
                api::settings::change_notes_budget(home, asked)
            }
            "/api/memory" => return commands::run(home, &requests::memory(home, asked)?),
            "/api/run" => return api::commands::run(home, asked),
            "/api/later" => api::later::act(home, asked, &self.later),
            "/api/context" => api::context::context(home, asked),
            "/api/settings" => api::settings::write(home, asked),
            "/api/model-preference" => api::settings::prefer(home, asked),
            "/api/pruebas" => api::tests::run(home, asked),
            "/api/checks" => api::checks::run(home, asked),
            "/api/backup" => api::copies::act(home, asked),
            "/api/apply" => api::review::apply(home, asked),
            "/api/undo" => api::review::undo(home, asked),
            "/api/discard" => api::review::discard(home, asked),
            "/api/templates" => api::templates::act(home, asked),
            "/api/plan/edit" => api::plans::edit(home, asked),
            "/api/project" => api::projects::instruct(home, asked),
            "/api/chat" => api::projects::change_chat(home, asked),
            "/api/fork" => api::projects::fork(home, asked),
            "/api/today" => api::projects::dismiss(home, asked),
            "/api/ficha" => api::write_brief(home, asked),
            "/api/project-init" => api::init::apply(home, asked),
            "/api/provider-setup" => api::setup::act(home, asked, || self.live.retry_quotas()),
            "/api/compaction" => api::compaction::act(home, asked, &self.compaction),
            _ => Err(ApiErr::not_found(Texts::of(config::language(home)), "err_route", &[])),
        };
        Ok(Response::json(200, &done?))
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
