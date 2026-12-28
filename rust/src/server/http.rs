//! Just enough of HTTP for one window on the same computer: one request per connection, read and answered whole.

use std::io::{self, BufRead, Read, Write};

const HEAD_LIMIT: u64 = 65_536;

pub struct Request {
    pub method: String,
    pub target: String,
    headers: Vec<(String, String)>,
}

impl Request {
    /// Read everything before the body. Nothing when the connection closes without a request.
    pub fn read(input: &mut impl BufRead) -> io::Result<Option<Self>> {
        let mut head = input.take(HEAD_LIMIT);
        let mut line = || -> io::Result<Option<String>> {
            let mut bytes = Vec::new();
            head.read_until(b'\n', &mut bytes)?;
            if bytes.is_empty() {
                return Ok(None);
            }
            let bytes = bytes.strip_suffix(b"\n").ok_or(io::ErrorKind::InvalidData)?;
            let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
            if bytes.iter().any(|&b| b < b' ' && b != b'\t' || b == 0x7f) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(Some(bytes.iter().map(|&b| char::from(b)).collect()))
        };
        let Some(first) = line()? else { return Ok(None) };
        let words: Vec<&str> = first.split(' ').collect();
        let [method, target, version] = words[..] else { return Err(io::ErrorKind::InvalidData.into()) };
        if !version.starts_with("HTTP/1.") || !target.starts_with('/') || !target.is_ascii() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut headers = Vec::new();
        loop {
            let line = line()?.ok_or(io::ErrorKind::InvalidData)?;
            if line.is_empty() {
                return Ok(Some(Request { method: method.into(), target: target.into(), headers }));
            }
            let (name, value) = line.split_once(':').ok_or(io::ErrorKind::InvalidData)?;
            headers.push((name.to_ascii_lowercase(), value.trim_matches([' ', '\t']).to_owned()));
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(known, _)| known == name).map(|(_, value)| value.as_str())
    }

    /// The length announced for the body, or nothing when it is not a number.
    pub fn length(&self) -> Option<usize> {
        match self.header("content-length") {
            None | Some("") => Some(0),
            Some(digits) => digits.bytes().all(|b| b.is_ascii_digit()).then(|| digits.parse().ok())?,
        }
    }

    pub fn path(&self) -> &str {
        self.target.split(['?', '#']).next().unwrap_or_default()
    }

    /// The first value of a field in the address, unless it is empty.
    pub fn field(&self, name: &str) -> Option<String> {
        let query = self.target.split('#').next()?.split_once('?')?.1;
        let mut fields = query.split('&').filter_map(|field| field.split_once('='));
        fields.find(|(known, value)| !value.is_empty() && decode(known) == name).map(|(_, value)| decode(value))
    }
}

/// A piece of an address, where a space can also be a `+`.
fn decode(text: &str) -> String {
    unquote(&text.replace('+', " "))
}

/// A text without its `%` codes.
pub fn unquote(text: &str) -> String {
    let (mut out, bytes, mut at) = (Vec::with_capacity(text.len()), text.as_bytes(), 0);
    while at < bytes.len() {
        let code = (bytes[at] == b'%')
            .then(|| bytes.get(at + 1..at + 3))
            .flatten()
            .filter(|pair| pair.iter().all(u8::is_ascii_hexdigit))
            .and_then(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok());
        out.push(code.unwrap_or(bytes[at]));
        at += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
    pub headers: Vec<(String, String)>,
}

pub const JSON: &str = "application/json; charset=utf-8";

impl Response {
    /// An answer of this program. `script_nonce` lets one script inside the page run.
    pub fn new(status: u16, kind: &str, body: Vec<u8>, script_nonce: Option<&str>) -> Self {
        let scripts = script_nonce.map(|nonce| format!(" 'nonce-{nonce}'")).unwrap_or_default();
        let policy = format!(
            "default-src 'self'; style-src 'self' 'unsafe-inline'; script-src 'self'{scripts}; connect-src 'self'; frame-ancestors 'none'"
        );
        let headers = [
            ("Content-Type", kind),
            ("Cache-Control", "no-store"),
            ("X-Content-Type-Options", "nosniff"),
            ("Cross-Origin-Resource-Policy", "same-origin"),
            ("Referrer-Policy", "no-referrer"),
            ("Content-Security-Policy", &policy),
        ];
        Response { status, body, headers: headers.map(|(name, value)| (name.to_owned(), value.to_owned())).into() }
    }

    pub fn json(status: u16, value: &serde_json::Value) -> Self {
        Self::new(status, JSON, crate::json::line(value).into_bytes(), None)
    }

    pub fn error(status: u16, text: &str) -> Self {
        Self::json(status, &serde_json::json!({ "error": text }))
    }

    /// An answer of another server, read to its end.
    pub fn read(input: &mut impl BufRead) -> io::Result<Self> {
        let invalid = || io::Error::from(io::ErrorKind::InvalidData);
        let mut line = String::new();
        input.read_line(&mut line)?;
        let status = line.split(' ').nth(1).and_then(|code| code.trim_end().parse().ok()).ok_or_else(invalid)?;
        let (mut headers, mut length) = (Vec::new(), None);
        loop {
            line.clear();
            input.read_line(&mut line)?;
            let field = line.trim_end_matches(['\r', '\n']);
            if field.is_empty() {
                break;
            }
            let (name, value) = field.split_once(':').ok_or_else(invalid)?;
            match name.to_ascii_lowercase().as_str() {
                "content-length" => length = value.trim().parse::<u64>().ok(),
                "server" | "date" | "connection" => {}
                _ => headers.push((name.to_owned(), value.trim().to_owned())),
            }
        }
        let length = length.ok_or_else(invalid)?;
        let mut body = Vec::new();
        input.take(length).read_to_end(&mut body)?;
        if body.len() as u64 == length { Ok(Response { status, body, headers }) } else { Err(io::ErrorKind::UnexpectedEof.into()) }
    }

    pub fn write(&self, out: &mut impl Write) -> io::Result<()> {
        let mut head = format!("HTTP/1.1 {} {}\r\n", self.status, reason(self.status));
        for (name, value) in &self.headers {
            head += &format!("{name}: {value}\r\n");
        }
        head += &format!("Content-Length: {}\r\nConnection: close\r\n\r\n", self.body.len());
        out.write_all(head.as_bytes())?;
        out.write_all(&self.body)?;
        out.flush()
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        421 => "Misdirected Request",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Answer",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> io::Result<Option<Request>> {
        Request::read(&mut text.as_bytes())
    }

    #[test]
    fn requests_are_read_with_their_fields() {
        let request = read("GET /api/x?a=&a=1+2&b=%C3%B1%zz&c HTTP/1.1\r\nHost: here\r\nContent-Length: 12\r\n\r\nbody").unwrap().unwrap();
        assert_eq!((request.method.as_str(), request.path(), request.length()), ("GET", "/api/x", Some(12)));
        assert_eq!((request.header("host"), request.header("origin")), (Some("here"), None));
        let field = |name| request.field(name);
        assert_eq!((field("a"), field("b"), field("c")), (Some("1 2".into()), Some("ñ%zz".into()), None));
        assert!(read("").unwrap().is_none());
    }

    #[test]
    fn malformed_requests_are_refused() {
        let long = format!("GET / HTTP/1.1\r\nx: {}\r\n\r\n", "a".repeat(70_000));
        for text in [
            "GET /\r\n\r\n",
            "GET x HTTP/1.1\r\n\r\n",
            "GET / HTTP/1.1\r\nhost here\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: a",
            "GET / HTTP/1.1\r\na: b\rc: d\r\n\r\n",
            &long,
        ] {
            assert!(read(text).is_err(), "{text:.40}");
        }
        let length = |value: &str| read(&format!("POST / HTTP/1.1\r\nContent-Length: {value}\r\n\r\n")).unwrap().unwrap().length();
        assert_eq!(["-1", "+1", "1x", "99999999999999999999999", "", "7"].map(length), [None, None, None, None, Some(0), Some(7)]);
    }

    #[test]
    fn answers_are_read_back_as_written() {
        let mut bytes = Vec::new();
        Response::error(404, "ñ").write(&mut bytes).unwrap();
        let answer = Response::read(&mut bytes.as_slice()).unwrap();
        assert_eq!((answer.status, answer.body.as_slice()), (404, "{\"error\": \"ñ\"}".as_bytes()));
        assert!(Response::read(&mut &bytes[..bytes.len() - 1]).is_err());
    }
}
