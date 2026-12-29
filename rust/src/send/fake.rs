//! Standalone simulated provider for contract tests without Python (mirrors `chorastra/fake.py`).

use std::fs::{self, File};
use std::io::{Read, Write, stdin, stdout};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::thread::sleep;
use std::time::Duration;

use serde_json::json;

use crate::json::ascii_line;
use crate::server::worker::without_window;
use crate::text::{first, is_space, length};

/// Internal flag used to emulate `chorastra.fake` natively without Python.
pub const ARGUMENT: &str = "--fake-call";

fn self_exe() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("chorastra"))
}

/// Run the simulated provider with stdin as prompt and print the same output as `chorastra/fake.py`.
pub fn run(behavior: &str) -> ExitCode {
    if behavior == "sleep60" {
        sleep(Duration::from_secs(60));
        return ExitCode::SUCCESS;
    }
    if behavior == "nest-orphan-inner" {
        return run_nest_orphan_inner();
    }
    let mut raw = Vec::new();
    let _ = stdin().read_to_end(&mut raw);
    let prompt = String::from_utf8_lossy(&raw).replace("\r\n", "\n");
    let input_total = length(&prompt);
    match behavior {
        "fail" => {
            eprintln!("error interno simulado");
            return ExitCode::from(1);
        }
        "ratelimit" => {
            eprintln!("HTTP 429: usage limit reached (simulado)");
            return ExitCode::from(1);
        }
        "refusal" => {
            eprintln!("Request refused due to usage policy violation (simulated)");
            return ExitCode::from(1);
        }
        "orphan" => {
            let mut cmd = Command::new(self_exe());
            cmd.args([ARGUMENT, "sleep60"]).stdin(Stdio::null());
            without_window(&mut cmd);
            if let Ok(child) = cmd.spawn() {
                let _ = fs::write("nieto.pid", child.id().to_string());
            }
            return ExitCode::SUCCESS;
        }
        "nest" => {
            let output = run_nested(&["ask", "hola", "-p", "fake"]);
            say(&json!({"output": output, "id": "fake-native", "usage": {"input_total": 0, "output": 0, "coverage": "simulated"}}));
            return ExitCode::SUCCESS;
        }
        "nest-orphan" => {
            let mut cmd = Command::new(self_exe());
            cmd.args([ARGUMENT, "nest-orphan-inner"]).stdin(Stdio::null());
            for key in ["CHORASTRA_DEPTH", "CHORASTRA_TASK", "CHORASTRA_ATTEMPT"] {
                cmd.env_remove(key);
            }
            without_window(&mut cmd);
            let _ = cmd.status();
            let mut out = String::new();
            for _ in 0..100 {
                sleep(Duration::from_millis(200));
                if let Ok(bytes) = fs::read("salida.txt") {
                    out = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
                    if out.contains("rechazado") || out.contains("rejected") || out.contains("==") {
                        break;
                    }
                }
            }
            let shown = first(out.trim_matches(is_space), 300);
            say(&json!({"output": shown, "id": "fake-native", "usage": {"input_total": 0, "output": 0, "coverage": "simulated"}}));
            return ExitCode::SUCCESS;
        }
        "plan" => {
            let plan = "Plan:\n- PASO 1 | fake | escribe la prueba\n**PASO 2 | codex | revisa**\nRIESGOS: ninguno";
            say(&json!({"output": plan, "id": "fake-native", "usage": {"input_total": input_total, "output": 9, "coverage": "simulated"}}));
            return ExitCode::SUCCESS;
        }
        "nest-plan" => {
            let output = run_nested(&["plan", "hola", "--cadena", "fake"]);
            say(&json!({"output": output, "id": "fake-native", "usage": {"input_total": 0, "output": 0, "coverage": "simulated"}}));
            return ExitCode::SUCCESS;
        }
        "stream" => {
            for piece in ["Hola", " desde", " el", " stream"] {
                say(&json!({"delta": piece}));
                sleep(Duration::from_millis(400));
            }
            say(&json!({
                "output": "Hola desde el stream",
                "id": "fake-native",
                "usage": {"input_total": input_total, "output": 4, "coverage": "simulated"},
            }));
            return ExitCode::SUCCESS;
        }
        "slow" => sleep(Duration::from_secs(60)),
        "slow-ok" => sleep(Duration::from_millis(1500)),
        _ => {}
    }
    let head: String = prompt.chars().take(40).collect();
    say(&json!({
        "output": format!("eco:{head}"),
        "id": "fake-native",
        "usage": {"input_total": input_total, "output": 3, "coverage": "simulated"},
    }));
    ExitCode::SUCCESS
}

fn run_nested(args: &[&str]) -> String {
    let mut cmd = Command::new(self_exe());
    cmd.args(args).stdin(Stdio::null());
    without_window(&mut cmd);
    match cmd.output() {
        Ok(out) => {
            let code = out.status.code().unwrap_or(1);
            let err = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
            format!("rc={code} {}", first(err.trim_matches(is_space), 300))
        }
        Err(err) => format!("rc=1 {err}"),
    }
}

fn run_nest_orphan_inner() -> ExitCode {
    let Ok(file) = File::create("salida.txt") else {
        return ExitCode::from(1);
    };
    let Ok(err_file) = file.try_clone() else {
        return ExitCode::from(1);
    };
    let mut cmd = Command::new(self_exe());
    cmd.args(["ask", "hola", "-p", "fake"]).stdin(Stdio::null()).stdout(Stdio::from(file)).stderr(Stdio::from(err_file));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        cmd.creation_flags(DETACHED_PROCESS);
    }
    let _ = cmd.spawn();
    ExitCode::SUCCESS
}

fn say(value: &serde_json::Value) {
    let mut out = stdout().lock();
    let _ = writeln!(out, "{}", ascii_line(value)).and_then(|()| out.flush());
}
