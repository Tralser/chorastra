//! Deterministic extraction of failing lines and tracebacks from test output (0 tokens),
//! and execution of a project's user-approved test command.

use std::path::Path;

use crate::agent::tests::Tests;
use crate::assistant::expand_user;
use crate::clean::Cleaner;
use crate::disk::unique;
use crate::messages::Texts;
use crate::outcome::{Answer, Defer, Stop};
use crate::permissions;
use crate::review::copy::resolve_best;
use crate::send::files::{Rules, real};
use crate::text::{is_space, lines};

/// Default character limit for extracted failure summaries.
pub const MAX_CHARS: usize = 3500;

/// Result of running a project's approved `pruebas` command.
pub enum CheckRun {
    Unconfigured,
    Passed { command: String, duration_s: f64 },
    Failed { command: String, rc: Option<i64>, duration_s: f64, summary: String },
}

/// Checked version of `run_project_checks` matching `project_tests.project_failures` (`err_tests_folder`,
/// `err_project`, `err_permissions_*`).
pub fn run_project_checks_checked(home: &Path, project: &str, folder: &Path, texts: &'static Texts, rules: &Rules) -> Answer<CheckRun> {
    let expanded = folder.to_str().and_then(expand_user).unwrap_or_else(|| folder.to_path_buf());
    let cwd = resolve_best(&expanded).defer()?;
    if !cwd.is_dir() || !rules.allows(&cwd) {
        return Err(Stop::install(home, "err_tests_folder", &[]));
    }
    let project = permissions::check_project(home, project)?;
    let settings = permissions::of(&permissions::read_checked(home)?, project);
    let Some(tests) = Tests::of(&settings).defer()? else {
        return Ok(CheckRun::Unconfigured);
    };
    let kept = std::env::temp_dir().join(format!("chorastra-checks-{}.txt", unique().defer()?));
    let result = tests.run(&cwd, &kept, texts);
    let command = tests.command();
    let duration_s = result["duracion"].as_f64().unwrap_or(0.0);
    let rc = result.get("rc").and_then(serde_json::Value::as_i64);
    if rc == Some(0) {
        return Ok(CheckRun::Passed { command, duration_s });
    }
    let raw = extract(result["salida"].as_str().unwrap_or_default(), MAX_CHARS);
    let summary = Cleaner::new(home).defer()?.clean(&raw);
    Ok(CheckRun::Failed { command, rc, duration_s, summary })
}

/// Run only the approved `pruebas` command configured for `project` in `permisos.json`,
/// returning a sanitized failure summary when it exits non-zero.
pub fn run_project_checks(home: &Path, project: &str, folder: &Path, texts: &'static Texts, rules: &Rules) -> Option<CheckRun> {
    let cwd = real(folder)?;
    if !cwd.is_dir() || !rules.allows(&cwd) {
        return None;
    }
    let project = permissions::name(project)?;
    let settings = permissions::of(&permissions::read(home)?, project);
    let Some(tests) = Tests::of(&settings)? else {
        return Some(CheckRun::Unconfigured);
    };
    let kept = std::env::temp_dir().join(format!("chorastra-checks-{}.txt", unique().ok()?));
    let result = tests.run(&cwd, &kept, texts);
    let command = tests.command();
    let duration_s = result["duracion"].as_f64().unwrap_or(0.0);
    let rc = result.get("rc").and_then(serde_json::Value::as_i64);
    if rc == Some(0) {
        return Some(CheckRun::Passed { command, duration_s });
    }
    let raw = extract(result["salida"].as_str().unwrap_or_default(), MAX_CHARS);
    let summary = Cleaner::new(home)?.clean(&raw);
    Some(CheckRun::Failed { command, rc, duration_s, summary })
}

const FAILURE_MARKERS: [&str; 20] = [
    "FAIL:",
    "ERROR:",
    "FAILED",
    "Traceback (most recent call last):",
    "AssertionError",
    "SyntaxError",
    "TypeError",
    "NameError",
    "ImportError",
    "ModuleNotFoundError",
    "RuntimeError",
    "ValueError",
    "KeyError",
    "AttributeError",
    "Exception:",
    "error[",
    "error TS",
    "--- FAIL:",
    "::test_",
    "  File \"",
];

const FALLBACK_LINES: usize = 40;
const TRUNCATED_SUFFIX: &str = "\n... [truncated]";

/// Extract concise failing lines and tracebacks with 1 line of context around each hit,
/// matching `chorastra.project_tests.extract_failures`.
pub fn extract(output: &str, max_chars: usize) -> String {
    let all = lines(output);
    if all.is_empty() {
        return String::new();
    }
    let mut picked: Vec<&str> = Vec::new();
    let mut seen = vec![false; all.len()];
    let mut in_trace = false;
    for (idx, &line) in all.iter().enumerate() {
        let stripped = line.trim_matches(is_space);
        if line.contains("Traceback (most recent call last):") {
            in_trace = true;
        }
        let is_hit = in_trace || FAILURE_MARKERS.iter().any(|marker| line.contains(marker));
        if is_hit {
            let start = idx.saturating_sub(1);
            let end = (idx + 2).min(all.len());
            for j in start..end {
                if !seen[j] {
                    seen[j] = true;
                    picked.push(all[j]);
                }
            }
            if in_trace
                && !stripped.is_empty()
                && !line.starts_with(' ')
                && !line.starts_with('\t')
                && !line.starts_with("Traceback")
                && (line.contains("Error") || line.contains("Exception"))
            {
                in_trace = false;
            }
        }
    }
    let chosen: &[&str] = if picked.is_empty() { &all[all.len().saturating_sub(FALLBACK_LINES)..] } else { &picked };
    let joined = chosen.join("\n");
    let text = joined.trim_matches(is_space);
    if text.chars().count() > max_chars {
        let keep = max_chars.saturating_sub(TRUNCATED_SUFFIX.len());
        let cut = text.char_indices().nth(keep).map_or(text.len(), |(at, _)| at);
        let mut out = text[..cut].trim_end_matches(is_space).to_owned();
        out.push_str(TRUNCATED_SUFFIX);
        return out;
    }
    text.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn extracts_unittest_pytest_and_fallback_with_char_truncation() {
        assert_eq!(extract("", MAX_CHARS), "");

        let mut noise = String::new();
        for i in 0..60 {
            noise.push_str(&format!("noise line {i}\n"));
        }
        let sample = format!(
            "{noise}FAIL: test_sum (tests.test_math.MathTests)\n\
             Traceback (most recent call last):\n\
               File \"math.py\", line 4, in test_sum\n\
                 self.assertEqual(2 + 2, 5)\n\
             AssertionError: 4 != 5\n\
             ok line after\n\
             later unrelated line\n"
        );
        let got = extract(&sample, 2000);
        assert!(got.contains("FAIL: test_sum"));
        assert!(got.contains("AssertionError: 4 != 5"));
        assert!(got.contains("ok line after"));
        assert!(!got.contains("noise line 5\n"));
        assert!(!got.contains("later unrelated line"));

        // Accent-heavy truncation must slice by Unicode scalar count, never bytes.
        let accented = format!("FAILED módulo::test_ñ\n{}", "áéíóúñ ".repeat(600));
        let capped = extract(&accented, 300);
        assert!(capped.chars().count() <= 300);
        assert!(capped.ends_with(TRUNCATED_SUFFIX));

        // Arbitrary text without markers falls back to the last 40 lines.
        let plain: String = (0..55).map(|i| format!("plain line {i}\n")).collect();
        let fallback = extract(&plain, MAX_CHARS);
        assert!(!fallback.contains("plain line 14"));
        assert!(fallback.contains("plain line 15"));
        assert!(fallback.contains("plain line 54"));
    }

    /// Test-only replay harness invoked by `tests/test_rust_setup.py` to compare `extract`
    /// directly against `chorastra.project_tests.extract_failures` across 40+ outputs.
    #[test]
    fn extract_failures_replay_from_env() {
        let Ok(spec_path) = std::env::var("CHORASTRA_FAILURES_REPLAY") else { return };
        let spec: Value = serde_json::from_slice(&std::fs::read(&spec_path).unwrap()).unwrap();
        let mut results = Vec::new();
        for case in spec["cases"].as_array().unwrap() {
            let output = case["output"].as_str().unwrap();
            let max_chars = case["max_chars"].as_u64().unwrap() as usize;
            results.push(json!(extract(output, max_chars)));
        }
        std::fs::write(spec["out"].as_str().unwrap(), serde_json::to_vec(&results).unwrap()).unwrap();
    }
}
