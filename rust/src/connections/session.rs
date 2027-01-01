//! A program that is open, and what it answers.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{MOST_TOOLS, START_S, WORK_S};
use crate::json::line;
use crate::send::process::{self, Started};
use crate::text::{first, length};

const PROTOCOL: &str = "2025-06-18";

/// It is ended with everything it started when nobody needs it.
pub struct Session {
    started: Started,
    input: ChildStdin,
    told: Receiver<Result<Value, String>>,
    last: u32,
    /// What it calls itself.
    pub label: String,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.started.end();
        let _ = self.started.child.wait();
    }
}

impl Session {
    pub fn open(command: &[String]) -> Result<Self, String> {
        let (program, rest) = command.split_first().ok_or_else(String::new)?;
        let mut start = Command::new(program);
        start.args(rest).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut started = process::start(&mut start, false).map_err(|why| why.to_string())?;
        let child = &mut started.child;
        let (Some(input), Some(output), Some(errors)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
            return Err(String::new());
        };
        let (tell, told) = channel::<Result<Value, String>>();
        let complaints = std::thread::spawn(move || {
            let mut said = Vec::new();
            let _ = BufReader::new(errors).read_to_end(&mut said);
            String::from_utf8_lossy(&said).into_owned()
        });
        std::thread::spawn(move || {
            for line in BufReader::new(output).split(b'\n').map_while(Result::ok) {
                if let Ok(message) = serde_json::from_slice::<Value>(&line)
                    && tell.send(Ok(message)).is_err()
                {
                    return;
                }
            }
            // What it says of its troubles only matters when it ends without an answer.
            let _ = tell.send(Err(complaints.join().unwrap_or_default()));
        });
        let is_running = started.resume();
        let mut open = Self { started, input, told, last: 0, label: String::new() };
        if !is_running {
            return Err(String::new());
        }
        let client = json!({"name": "chorastra", "version": env!("CARGO_PKG_VERSION")});
        let hello = open.ask("initialize", json!({"protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": client}), START_S)?;
        let label = ["title", "name"].iter().find_map(|name| hello["serverInfo"][*name].as_str()).unwrap_or_default();
        open.label = first(label.trim(), 40).chars().filter(|ch| !ch.is_control()).collect();
        if open.label.is_empty() {
            open.label = "MCP".to_owned();
        }
        open.say(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        Ok(open)
    }

    /// If it has already ended, the reason is in what it wrote.
    fn say(&mut self, message: &Value) {
        let _ = self.input.write_all((line(message) + "\n").as_bytes()).and_then(|()| self.input.flush());
    }

    fn ask(&mut self, method: &str, params: Value, patience_s: u32) -> Result<Value, String> {
        self.last += 1;
        self.say(&json!({"jsonrpc": "2.0", "id": self.last, "method": method, "params": params}));
        let until = Instant::now() + Duration::from_secs(patience_s.into());
        loop {
            match self.told.recv_timeout(until.saturating_duration_since(Instant::now())) {
                // It asks for something of its own, and some wait for the answer.
                Ok(Ok(message)) if message["method"].is_string() && !message["id"].is_null() => {
                    let answer = if message["method"] == "ping" {
                        json!({"jsonrpc": "2.0", "id": message["id"], "result": {}})
                    } else {
                        json!({"jsonrpc": "2.0", "id": message["id"], "error": {"code": -32601, "message": "Method not found"}})
                    };
                    self.say(&answer);
                }
                Ok(Ok(message)) if message["id"] == self.last => {
                    return match message.get("result") {
                        Some(result) => Ok(result.clone()),
                        None => Err(message["error"]["message"].as_str().unwrap_or_default().to_owned()),
                    };
                }
                Ok(Ok(_)) => {}
                Ok(Err(said)) => {
                    let said = said.trim();
                    return Err(said.chars().skip(length(said).saturating_sub(400)).collect());
                }
                Err(RecvTimeoutError::Timeout) => return Err(format!("{patience_s} s")),
                Err(RecvTimeoutError::Disconnected) => return Err(String::new()),
            }
        }
    }

    /// Everything that it offers, as it describes it.
    pub fn tools(&mut self) -> Result<Vec<Value>, String> {
        let (mut tools, mut params) = (Vec::new(), json!({}));
        loop {
            let page = self.ask("tools/list", params, START_S)?;
            tools.extend(page["tools"].as_array().into_iter().flatten().cloned());
            params = json!({"cursor": page["nextCursor"]});
            if !page["nextCursor"].is_string() || tools.len() >= MOST_TOOLS {
                return Ok(tools);
            }
        }
    }

    /// Use a tool. Inside, whether it went well, and what it said in words.
    pub fn call(&mut self, tool: &str, given: &Value) -> (bool, String) {
        match self.ask("tools/call", json!({"name": tool, "arguments": given}), WORK_S) {
            Ok(result) => {
                let parts = result["content"].as_array().into_iter().flatten();
                let said = parts
                    .map(|part| part["text"].as_str().map_or_else(|| format!("[{}]", part["type"].as_str().unwrap_or("?")), str::to_owned));
                (result["isError"] != true, said.collect::<Vec<_>>().join("\n"))
            }
            Err(why) => (false, format!("It did not answer: {why}")),
        }
    }
}
