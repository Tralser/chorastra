//! One question to a server on this computer, in a process of its own: ending the process ends the call. No proxy and
//! no redirect, so the message only reaches the port of the settings.

use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write, stdin, stdout};
use std::net::{TcpStream, ToSocketAddrs};
use std::process::ExitCode;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use super::store::three_decimals;
use crate::config;
use crate::connections::hands::Hands;
use crate::json::line;
use crate::messages::Texts;
use crate::text::{is_space, length};

/// The only argument of the process that makes the call. The question comes through its input.
pub const ARGUMENT: &str = "--local-call";
const PATIENCE: Duration = Duration::from_secs(600);
/// A server on this computer accepts at once, or is not there.
const REACH: Duration = Duration::from_millis(500);
const PROBE: Duration = Duration::from_millis(1500);
/// How many times a model can ask for tools before it has to answer.
const MOST_STEPS: usize = 16;
/// The tokens for what the tools say and for the answer, and the most that is asked for.
const STEPS_ROOM: usize = 12_000;
const MOST_CONTEXT: usize = 32_768;

pub struct Failure {
    pub class: &'static str,
    pub text: String,
}

pub fn run() -> ExitCode {
    let texts = Texts::of(config::language(&config::home()));
    let mut input = String::new();
    let request = stdin().read_to_string(&mut input).ok().and_then(|_| serde_json::from_str::<Value>(&input).ok()).unwrap_or_default();
    let tell = |told: Told| match told {
        Told::Piece(piece) => say(&json!({ "delta": piece })),
        Told::Used(event) => say(event),
    };
    match ask(&request, texts, tell) {
        Ok(answer) => {
            say(&answer);
            ExitCode::SUCCESS
        }
        Err(failure) => {
            say(&json!({"error": failure.text, "error_class": failure.class}));
            ExitCode::from(1)
        }
    }
}

/// What a call tells while it goes on: a piece of the answer, or that a tool is used.
pub enum Told<'a> {
    Piece(&'a str),
    Used(&'a Value),
}

/// Each piece goes out at once, on a line of its own, so that it can be shown as it arrives.
fn say(value: &Value) {
    let mut out = stdout().lock();
    let _ = writeln!(out, "{}", line(value)).and_then(|()| out.flush());
}

/// The question with its images, which each kind of server expects in its own place.
fn message(request: &Value, ollama: bool) -> Value {
    let (text, images) = (&request["prompt"], request["images"].as_array().map(Vec::as_slice).unwrap_or_default());
    if images.is_empty() {
        return json!({"role": "user", "content": text});
    }
    if ollama {
        return json!({"role": "user", "content": text, "images": images.iter().map(|image| &image["b64"]).collect::<Vec<_>>()});
    }
    let field = |image: &'_ Value, key: &str| image[key].as_str().unwrap_or_default().to_owned();
    let address = |image| format!("data:{};base64,{}", field(image, "mime"), field(image, "b64"));
    let mut parts: Vec<Value> = images.iter().map(|image| json!({"type": "image_url", "image_url": {"url": address(image)}})).collect();
    parts.push(json!({"type": "text", "text": text}));
    json!({"role": "user", "content": parts})
}

/// `told` receives each piece of the answer when it arrives.
pub fn ask(request: &Value, texts: &Texts, mut told: impl FnMut(Told)) -> Result<Value, Failure> {
    let field = |key: &str| request[key].as_str().unwrap_or_default();
    let started = Instant::now();
    let ollama = field("style") == "ollama";
    let mut body = json!({"model": field("model"), "messages": [message(request, ollama)], "stream": true});
    if ollama {
        body["think"] = false.into();
    } else {
        body["stream_options"] = json!({"include_usage": true});
    }
    // An answer with the form of a schema.
    if request["schema"].is_object() {
        let (schema, most) = (&request["schema"], &request["most"]);
        if ollama {
            body["format"] = schema.clone();
            body["options"] = json!({"num_ctx": request["context"], "num_predict": most, "temperature": 0});
        } else {
            body["response_format"] = json!({"type": "json_schema", "json_schema": {"name": "answer", "strict": true, "schema": schema}});
            body["max_tokens"] = most.clone();
            body["temperature"] = 0.into();
        }
    }
    let mut hands = Hands::open(&request["connections"]).map_err(|(command, why)| {
        let text = texts.with("connection_err_start", &[("command", &command), ("detail", &why)]);
        Failure { class: "provider_error", text }
    })?;
    if !hands.is_empty() {
        let tools = hands.told();
        body["messages"].as_array_mut().into_iter().for_each(|all| all.insert(0, json!({"role": "system", "content": request["rule"]})));
        if ollama {
            // What does not fit is left out without a word, and its usual size is smaller than some lists of tools.
            let own = (length(&line(&tools)) + length(field("prompt"))) / 3;
            body["options"] = json!({"num_ctx": (own + STEPS_ROOM).next_multiple_of(4096).min(MOST_CONTEXT)});
        }
        body["tools"] = tools;
    }
    let (mut said, mut used) = (Vec::<String>::new(), [None::<i64>; 2]);
    let mut coverage = "none";
    for step in 1.. {
        // At the end it has to answer with what it has.
        if step == MOST_STEPS {
            body.as_object_mut().map(|body| body.remove("tools"));
        }
        if said.last().is_some_and(|text| !text.is_empty()) {
            told(Told::Piece("\n\n"));
        }
        let Step { text, calls, last } = one_step(field("url"), &body, ollama, texts, &mut told)?;
        let counts = if ollama { Some(&last) } else { last.get("usage").and_then(Value::as_object) };
        let (read, written) = if ollama { ("prompt_eval_count", "eval_count") } else { ("prompt_tokens", "completion_tokens") };
        for (all, key) in used.iter_mut().zip([read, written]) {
            *all = counts.and_then(|counts| counts.get(key)?.as_i64()).map(|new| new + all.unwrap_or(0)).or(*all);
        }
        if counts.is_some_and(|counts| ollama || !counts.is_empty()) {
            coverage = "native";
        }
        let wanted = if hands.is_empty() || step == MOST_STEPS { Vec::new() } else { calls };
        if !wanted.is_empty() {
            let Some(messages) = body["messages"].as_array_mut() else { break };
            messages.push(json!({"role": "assistant", "content": text, "tool_calls": wanted}));
            for call in &wanted {
                let (name, given) = (call["function"]["name"].as_str().unwrap_or_default(), &call["function"]["arguments"]);
                // Ollama writes them as an object, and the others as the text of one.
                let given = given.as_str().map_or_else(|| given.clone(), |text| serde_json::from_str(text).unwrap_or_else(|_| json!({})));
                let content = hands.take(name, &given, |event| told(Told::Used(event)));
                messages.push(if ollama {
                    json!({"role": "tool", "tool_name": name, "content": content})
                } else {
                    json!({"role": "tool", "tool_call_id": call["id"], "content": content})
                });
            }
        }
        let is_last = wanted.is_empty();
        said.push(text);
        if is_last {
            break;
        }
    }
    said.retain(|text| !text.is_empty());
    let seconds = three_decimals(started.elapsed().as_secs_f64());
    let usage = json!({"input_total": used[0], "output": used[1], "local_seconds": seconds, "coverage": coverage});
    Ok(json!({"output": said.join("\n\n"), "usage": usage}))
}

/// What a server answers once.
#[derive(Default)]
struct Step {
    text: String,
    /// The tools that the model asks for, as they have to be told back.
    calls: Vec<Value>,
    /// The last object, which has the usage.
    last: Map<String, Value>,
}

fn one_step(url: &str, body: &Value, ollama: bool, texts: &Texts, told: &mut impl FnMut(Told)) -> Result<Step, Failure> {
    let failed = |error: io::Error| match error.kind() {
        ErrorKind::InvalidData | ErrorKind::UnexpectedEof => {
            let kind = format!("{:?}", error.kind());
            Failure { class: "parse_error", text: texts.with("err_http_answer", &[("kind", &kind), ("detail", &error.to_string())]) }
        }
        _ => Failure { class: "unavailable", text: texts.with("err_http_down", &[("detail", &error.to_string())]) },
    };
    let (status, mut answer) = post(url, &body.to_string(), PATIENCE).map_err(failed)?;
    if !(200..300).contains(&status) {
        let mut start = Vec::new();
        let _ = answer.take(500).read_to_end(&mut start);
        let class = if status == 429 { "rate_limited" } else { "provider_error" };
        return Err(Failure { class, text: format!("HTTP {status}: {}", String::from_utf8_lossy(&start)) });
    }
    read_pieces(&mut answer, ollama, |piece| told(Told::Piece(piece))).map_err(|error| match error {
        Interrupted::Reading(error) => failed(error),
        Interrupted::Server(detail) => {
            let detail = texts.with("err_http_server", &[("detail", &detail)]);
            let text = texts.with("err_http_answer", &[("kind", "HTTPException"), ("detail", &detail)]);
            Failure { class: "parse_error", text }
        }
    })
}

/// Whether a server of models answers at the address where the questions go.
pub fn is_up(url: &str, style: &str) -> bool {
    let server = ["/api/", "/v1/"].iter().fold(url, |url, part| url.split(part).next().unwrap_or(url));
    let path = if style == "ollama" { "/api/tags" } else { "/v1/models" };
    get(server, path, PROBE).is_ok_and(|(status, _)| status == 200)
}

/// Ask a server on this computer for something of its own.
pub fn get(server: &str, path: &str, patience: Duration) -> io::Result<(u16, Box<dyn BufRead>)> {
    let address = Address::of(server).ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "address"))?;
    let mut stream = address.connect(Some(REACH))?;
    stream.set_read_timeout(Some(patience))?;
    let (start, name) = (address.path, address.name());
    stream.write_all(format!("GET {start}{path} HTTP/1.1\r\nHost: {name}\r\nConnection: close\r\n\r\n").as_bytes())?;
    open_answer(BufReader::new(stream))
}

/// An address on this computer, in its parts.
#[derive(Debug, PartialEq)]
pub struct Address<'a> {
    /// `http://`, the name and the port, as they were written.
    pub server: String,
    /// The usual one when the address has none.
    pub port: u16,
    pub path: &'a str,
    host: &'a str,
}

impl<'a> Address<'a> {
    /// Nothing for another computer, for an address with an account, a query or a fragment, and for port 8080.
    pub fn of(url: &'a str) -> Option<Self> {
        let scheme = url.get(..7).filter(|scheme| scheme.eq_ignore_ascii_case("http://"))?;
        if url.contains(is_space) {
            return None;
        }
        // A query or a fragment with nothing inside is the same as none.
        let rest = &url[scheme.len()..];
        let rest = rest.strip_suffix('#').unwrap_or(rest);
        let rest = rest.strip_suffix('?').unwrap_or(rest);
        let (place, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let (host, port) = match place.strip_prefix("[::1]") {
            Some(port) => ("::1", port),
            None => place.split_at(place.find(':').unwrap_or(place.len())),
        };
        let digits = if port.is_empty() { port } else { port.strip_prefix(':')? };
        let port = if digits.is_empty() { 80 } else { digits.bytes().all(|b| b.is_ascii_digit()).then(|| digits.parse().ok())?? };
        let is_here = ["127.0.0.1", "localhost", "::1"].iter().any(|name| host.eq_ignore_ascii_case(name));
        let is_sound = is_here && port != 8080 && !path.contains(['?', '#']);
        is_sound.then(|| Address { server: format!("http://{place}"), port, path, host })
    }

    fn connect(&self, patience: Option<Duration>) -> io::Result<TcpStream> {
        let mut last = ErrorKind::ConnectionRefused.into();
        for place in (self.host, real_port(self.port)).to_socket_addrs()? {
            let reached = patience.map_or_else(|| TcpStream::connect(place), |patience| TcpStream::connect_timeout(&place, patience));
            match reached {
                Ok(stream) => return Ok(stream),
                Err(error) => last = error,
            }
        }
        Err(last)
    }

    /// What the server is told about itself.
    fn name(&self) -> &str {
        &self.server["http://".len()..]
    }
}

/// The port to use for one of the usual ones. Only the tests move them, so that the models of the computer do not take part.
fn real_port(port: u16) -> u16 {
    static SHIFT: LazyLock<u16> = LazyLock::new(|| {
        let far = std::env::var("CHORASTRA_LOCAL_PORT_SHIFT").ok().and_then(|far| far.parse().ok());
        far.filter(|far| *far >= 10_000).unwrap_or(0)
    });
    if matches!(port, 11434 | 1234 | 8081) { port.saturating_add(*SHIFT) } else { port }
}

/// Send the question and read the answer up to its body.
pub fn post(url: &str, body: &str, patience: Duration) -> io::Result<(u16, Box<dyn BufRead>)> {
    let address = Address::of(url).ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "address"))?;
    let mut stream = address.connect(None)?;
    stream.set_read_timeout(Some(patience))?;
    stream.set_write_timeout(Some(patience))?;
    let head = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        if address.path.is_empty() { "/" } else { address.path },
        address.name(),
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    open_answer(BufReader::new(stream))
}

fn open_answer(mut input: impl BufRead + 'static) -> io::Result<(u16, Box<dyn BufRead>)> {
    let invalid = || io::Error::new(ErrorKind::InvalidData, "HTTP");
    let mut text = String::new();
    if input.read_line(&mut text)? == 0 {
        return Err(io::Error::new(ErrorKind::ConnectionReset, "Remote end closed connection without response"));
    }
    let status = text.split(' ').nth(1).and_then(|code| code.trim_end().parse().ok()).ok_or_else(invalid)?;
    let (mut length, mut chunked) = (None, false);
    loop {
        text.clear();
        if input.read_line(&mut text)? == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        let field = text.trim_end_matches(['\r', '\n']);
        if field.is_empty() {
            break;
        }
        let (name, value) = field.split_once(':').ok_or_else(invalid)?;
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.trim().parse::<u64>().ok(),
            "transfer-encoding" => chunked = value.trim().eq_ignore_ascii_case("chunked"),
            _ => {}
        }
    }
    let body: Box<dyn BufRead> = match length {
        _ if chunked => Box::new(BufReader::new(Chunks { input, left: 0, ended: false })),
        Some(length) => Box::new(input.take(length)),
        None => Box::new(input),
    };
    Ok((status, body))
}

/// A body sent in pieces, each one after its size.
struct Chunks<R> {
    input: R,
    left: u64,
    ended: bool,
}

impl<R: BufRead> Chunks<R> {
    fn next_size(&mut self) -> io::Result<u64> {
        let mut text = String::new();
        self.input.read_line(&mut text)?;
        if text == "\r\n" {
            text.clear();
            self.input.read_line(&mut text)?; // the end of the piece before
        }
        if text.is_empty() {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        let size = text.split(';').next().unwrap_or_default().trim();
        u64::from_str_radix(size, 16).map_err(|_| io::Error::new(ErrorKind::InvalidData, "chunk"))
    }
}

impl<R: BufRead> Read for Chunks<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.ended || out.is_empty() {
            return Ok(0);
        }
        if self.left == 0 {
            self.left = self.next_size()?;
            if self.left == 0 {
                self.ended = true;
                return Ok(0);
            }
        }
        let most = usize::try_from(self.left).unwrap_or(usize::MAX).min(out.len());
        let read = self.input.read(&mut out[..most])?;
        if read == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        self.left -= read as u64;
        Ok(read)
    }
}

#[derive(Debug)]
enum Interrupted {
    Reading(io::Error),
    Server(String),
}

/// Ollama sends one object per line; the others, events.
fn read_pieces(input: &mut dyn BufRead, ollama: bool, mut arrived: impl FnMut(&str)) -> Result<Step, Interrupted> {
    let (mut out, mut raw) = (Step::default(), Vec::new());
    loop {
        raw.clear();
        if input.read_until(b'\n', &mut raw).map_err(Interrupted::Reading)? == 0 {
            break;
        }
        let whole = String::from_utf8_lossy(&raw);
        let mut content = whole.trim();
        if !ollama {
            let Some(event) = content.strip_prefix("data:") else { continue };
            content = event.trim();
            if content == "[DONE]" {
                break;
            }
        }
        if content.is_empty() {
            continue;
        }
        let wrong = |error: serde_json::Error| Interrupted::Reading(io::Error::new(ErrorKind::InvalidData, error));
        let Value::Object(event) = serde_json::from_str(content).map_err(wrong)? else { continue };
        if let Some(error) = event.get("error").filter(|error| crate::json::is_set(Some(error))) {
            let detail = error.as_str().map_or_else(|| line(error), str::to_owned);
            return Err(Interrupted::Server(detail.chars().take(300).collect()));
        }
        let message = if ollama { event.get("message") } else { event.get("choices").and_then(|all| all.get(0)?.get("delta")) };
        for call in message.and_then(|message| message.get("tool_calls")?.as_array()).into_iter().flatten() {
            add_call(&mut out.calls, call, ollama);
        }
        let piece = message.and_then(|message| message.get("content")?.as_str()).unwrap_or_default().to_owned();
        if crate::json::is_set(event.get(if ollama { "done" } else { "usage" })) {
            out.last = event;
        }
        if !piece.is_empty() {
            out.text += &piece;
            arrived(&piece);
        }
    }
    Ok(out)
}

/// Ollama sends each call whole. The others send its start, and then its arguments in pieces.
fn add_call(calls: &mut Vec<Value>, call: &Value, ollama: bool) {
    let asked = &call["function"];
    if ollama {
        calls.push(json!({"function": {"name": asked["name"], "arguments": asked["arguments"]}}));
        return;
    }
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let known = calls.iter_mut().find(|one| !call["index"].is_null() && one["index"] == call["index"]);
    match known {
        Some(one) => one["function"]["arguments"] = (text(&one["function"]["arguments"]) + &text(&asked["arguments"])).into(),
        None => {
            let id = call["id"].as_str().map_or_else(|| format!("call-{}", calls.len()), str::to_owned);
            let asked = json!({"name": asked["name"], "arguments": text(&asked["arguments"])});
            calls.push(json!({"index": call["index"], "id": id, "type": "function", "function": asked}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(raw: &'static str) -> io::Result<(u16, String)> {
        let (status, mut body) = open_answer(raw.as_bytes())?;
        let mut text = String::new();
        body.read_to_string(&mut text)?;
        Ok((status, text))
    }

    #[test]
    fn bodies_come_whole_in_pieces_or_until_the_end() {
        let pieces = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"a\"\r\n4;x=1\r\n: 1}\r\n0\r\n\r\n";
        assert_eq!(answer(pieces).unwrap(), (200, "{\"a\": 1}".into()));
        assert_eq!(answer("HTTP/1.1 404 No\r\nContent-Length: 2\r\n\r\nabcd").unwrap(), (404, "ab".into()));
        assert_eq!(answer("HTTP/1.0 200 OK\r\n\r\nabcd").unwrap(), (200, "abcd".into()));
        for broken in ["", "hello\r\n\r\n", "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n9\r\nabc", "HTTP/1.1 200 OK\r\nA: b\r\n"]
        {
            assert!(answer(broken).is_err(), "{broken}");
        }
    }

    #[test]
    fn both_kinds_of_servers_are_read() {
        let read = |text: &'static str, ollama| {
            let mut pieces = Vec::new();
            let result = read_pieces(&mut text.as_bytes(), ollama, |piece| pieces.push(piece.to_owned()));
            result.map(|step| (step.text, step.last, pieces))
        };
        let (text, last, pieces) =
            read("{\"message\":{\"content\":\"a\"}}\n\n{\"message\":{\"content\":\"ñ\"},\"done\":true,\"eval_count\":2}\n", true).unwrap();
        assert_eq!((text.as_str(), &last["eval_count"], pieces.len()), ("añ", &json!(2), 2));
        let events = ": hi\ndata: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":1}}\ndata: [DONE]\ndata: {";
        let (text, last, _) = read(events, false).unwrap();
        assert_eq!((text.as_str(), &last["usage"]["prompt_tokens"]), ("x", &json!(1)));
        assert!(matches!(read("{\"error\":\"no model\"}\n", true), Err(Interrupted::Server(why)) if why == "no model"));
        let asks = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"a\",\"function\":{\"name\":\"look\",\"arguments\":\"{\\\"p\"}}]}}]}\n\
                    data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\":1}\"}}]}}]}\n";
        let step = read_pieces(&mut asks.as_bytes(), false, |_| ()).unwrap();
        assert_eq!((step.calls.len(), &step.calls[0]["function"]), (1, &json!({"name": "look", "arguments": "{\"p\":1}"})));
        assert!(matches!(read("{\"mess", true), Err(Interrupted::Reading(_))));
    }

    #[test]
    fn only_this_computer_is_asked() {
        for url in ["http://example.org:80/x", "https://127.0.0.1:1/x", "http://127.0.0.1:8080/x"] {
            assert_eq!(post(url, "{}", PATIENCE).err().unwrap().kind(), ErrorKind::InvalidData);
        }
    }

    #[test]
    fn addresses_are_read_like_python_does() {
        let seen = |url| Address::of(url).map(|address| (address.server, address.port, address.path));
        for (url, server, port, path) in [
            ("http://127.0.0.1:11434", "http://127.0.0.1:11434", 11434, ""),
            ("HTTP://LocalHost:5/a@b", "http://LocalHost:5", 5, "/a@b"),
            ("http://[::1]:5000/v1", "http://[::1]:5000", 5000, "/v1"),
            ("http://[::1]", "http://[::1]", 80, ""),
            ("http://localhost:/x?#", "http://localhost:", 80, "/x"),
            ("http://localhost:00005//x", "http://localhost:00005", 5, "//x"),
        ] {
            assert_eq!(seen(url), Some((server.to_owned(), port, path)), "{url}");
        }
        for url in [
            "",
            "http://",
            "http:///x",
            "http:localhost:5",
            "https://localhost:5",
            "http://localhost:08080",
            "http://localhost:65536",
            "http://localhost:+5",
            "http://localhost:1:2",
            "http://localhost:1/x?y",
            "http://localhost:1/#y",
            "http://localhost:1/#?",
            "http://a@localhost:1",
            "http://localhost.org:1",
            "http://[localhost]:5",
            "http://[::1]x:5",
            "http://[::1",
            "http://localhost:1/a b",
            "http://é",
        ] {
            assert_eq!(seen(url), None, "{url}");
        }
    }
}
