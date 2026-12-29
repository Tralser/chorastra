//! Standalone simulated provider for contract tests without Python (mirrors `chorastra/fake.py`).

use std::io::{Read, Write, stdin, stdout};
use std::process::ExitCode;
use std::thread::sleep;
use std::time::Duration;

use serde_json::json;

use crate::json::line;
use crate::text::length;

/// Internal flag used by standalone builds to emulate `chorastra.fake` without Python.
pub const ARGUMENT: &str = "--fake-call";

/// Whether `behavior` is supported natively without spawning Python subprocesses.
pub fn is_supported(behavior: &str) -> bool {
    !matches!(behavior, "orphan" | "nest" | "nest-orphan" | "nest-plan")
}

/// Run the simulated provider with stdin as prompt and print the same output as `chorastra/fake.py`.
pub fn run(behavior: &str) -> ExitCode {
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
        "plan" => {
            let plan = "Plan:\n- PASO 1 | fake | escribe la prueba\n**PASO 2 | codex | revisa**\nRIESGOS: ninguno";
            say(&json!({"output": plan, "id": "fake-native", "usage": {"input_total": input_total, "output": 9, "coverage": "simulated"}}));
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

fn say(value: &serde_json::Value) {
    let mut out = stdout().lock();
    let _ = writeln!(out, "{}", line(value)).and_then(|()| out.flush());
}
