//! Guided interactive prompts for `chorastra setup` (separated from the terminal so they can be tested directly).

use std::io::{BufRead, Write, stdin, stdout};
use std::path::Path;

use serde_json::Value;

use super::setup::{client_label, save_language, save_local, save_paid};
use crate::config::language;
use crate::engine;
use crate::json::is_set;
use crate::messages::Texts;
use crate::setup::OLLAMA;
use crate::text::is_space;

/// Run up to three guided setup prompts (language, detected Ollama model, explicit paid usage)
/// using caller-supplied line reader and output sink. Returns whether any setting changed.
pub fn interactive_steps(
    home: &Path,
    data: &Value,
    read_line: &mut impl FnMut(&str) -> Option<String>,
    say: &mut impl FnMut(&str),
    add_local: &impl Fn(&Path, &str) -> Option<String>,
) -> Option<bool> {
    let mut changed = false;
    let cur_lang = language(home);
    let mut texts = Texts::of(cur_lang);
    let cur_label = texts.get(if cur_lang == "es" { "spanish" } else { "english" });

    let Some(raw) = read_line(&texts.with("cli_setup_prompt_lang", &[("current", cur_label)])) else {
        return Some(changed);
    };
    let ans = raw.trim_matches(is_space).to_lowercase();
    match ans.as_str() {
        "1" | "en" | "english" => {
            if cur_lang != "en" {
                save_language(home, "en")?;
                texts = Texts::of("en");
                changed = true;
                say(&texts.with("cli_setup_saved_lang", &[("lang", texts.get("english"))]));
            }
        }
        "2" | "es" | "spanish" | "español" | "espanol" => {
            if cur_lang != "es" {
                save_language(home, "es")?;
                texts = Texts::of("es");
                changed = true;
                say(&texts.with("cli_setup_saved_lang", &[("lang", texts.get("spanish"))]));
            }
        }
        "" => {}
        _ => say(texts.get("cli_setup_invalid_choice")),
    }

    let extra_ollama = unconfigured_ollama(data);
    if !extra_ollama.is_empty() {
        for (idx, model) in extra_ollama.iter().enumerate() {
            say(&format!("  [{}] {model}", idx + 1));
        }
        let prompt = texts.with("cli_setup_prompt_local", &[("max", &extra_ollama.len().to_string())]);
        let raw_pick = read_line(&prompt).unwrap_or_default();
        let pick = raw_pick.trim_matches(is_space);
        if !pick.is_empty() {
            let valid = pick.bytes().all(|b| b.is_ascii_digit())
                && pick.parse::<usize>().ok().is_some_and(|n| (1..=extra_ollama.len()).contains(&n));
            if valid {
                let chosen = extra_ollama[pick.parse::<usize>().ok()? - 1];
                let provider = add_local(home, chosen)?;
                changed = true;
                say(&texts.with("cli_setup_saved_local", &[("provider", &provider), ("model", chosen)]));
            } else {
                say(texts.get("cli_setup_invalid_choice"));
            }
        }
    }

    let signed_in_off: Vec<&str> = data["clients"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|client| client["status"] == "ready" && !is_set(client.get("enabled")))
        .filter_map(|client| client["name"].as_str())
        .collect();
    if !signed_in_off.is_empty() && !is_set(data.get("allow_commercial")) {
        let names = signed_in_off.iter().map(|name| client_label(name)).collect::<Vec<_>>().join(", ");
        let prompt = texts.with("cli_setup_prompt_paid", &[("names", &names)]);
        let raw_yn = read_line(&prompt).unwrap_or_default();
        let yn = raw_yn.trim_matches(is_space).to_lowercase();
        if matches!(yn.as_str(), "y" | "yes" | "s" | "si" | "sí") {
            save_paid(home, true)?;
            changed = true;
            say(texts.get("cli_setup_saved_paid"));
        }
    }

    Some(changed)
}

/// Run the interactive steps connected to stdin/stdout.
pub fn run_on_terminal(home: &Path, data: &Value) -> Option<bool> {
    let mut read_line = |prompt: &str| -> Option<String> {
        let mut out = stdout().lock();
        out.write_all(prompt.as_bytes()).and_then(|()| out.flush()).ok()?;
        let mut line = String::new();
        match stdin().lock().read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(line.trim_end_matches(['\r', '\n']).to_owned()),
        }
    };
    let mut say = |line: &str| {
        let end = if cfg!(windows) { "\r\n" } else { "\n" };
        let mut out = stdout().lock();
        let _ = out.write_all(format!("{}{end}", line.replace('\n', end)).as_bytes()).and_then(|()| out.flush());
    };
    // Run `setup --add-local` natively first, falling back to Python only if it defers.
    let add_local = |home: &Path, model: &str| {
        save_local(home, model).or_else(|| {
            if crate::outcome::finish(super::setup::setup(&["--add-local", model], home, false), home, false).is_none() {
                engine::run_code("chorastra", &["setup".into(), "--add-local".into(), model.into()]);
            }
            None
        })
    };
    interactive_steps(home, data, &mut read_line, &mut say, &add_local)
}

fn unconfigured_ollama(data: &Value) -> Vec<&str> {
    let configured: Vec<(&str, &str)> =
        data["local"].as_array().into_iter().flatten().filter_map(|row| Some((row["style"].as_str()?, row["model"].as_str()?))).collect();
    let is_configured = |style: &str, model: &str| configured.iter().any(|&(s, m)| s == style && m == model);
    if let Some(items) = data.get("detected_local").and_then(Value::as_array) {
        return items
            .iter()
            .filter(|item| item["engine"] == OLLAMA.name)
            .filter_map(|item| {
                let model = item["model"].as_str()?;
                let style = item["style"].as_str().unwrap_or(OLLAMA.style);
                (!is_configured(style, model)).then_some(model)
            })
            .collect();
    }
    data["detected"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|model| !is_configured(OLLAMA.style, model))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn interactive_steps_handles_language_local_paid_and_eof() {
        let dir = std::env::temp_dir().join(format!("chorastra_inter_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.json"), "{\"language\": \"en\", \"allow_commercial\": false, \"auto_commercial\": false}\n")
            .unwrap();
        let data = json!({
            "clients": [{"name": "codex", "status": "ready", "enabled": false}],
            "local": [],
            "detected": ["qwen3.5:9b"],
            "detected_local": [{"engine": "ollama", "label": "Ollama", "style": "ollama", "url": OLLAMA.url, "model": "qwen3.5:9b"}],
            "ready": [],
            "allow_commercial": false,
        });
        let mut answers = vec!["2", "1", "sí"].into_iter();
        let mut prompts = Vec::new();
        let mut lines = Vec::new();
        let add = |_home: &Path, model: &str| Some(format!("ollama-{}", &crate::send::hash::whole(model)[..10]));
        let changed = interactive_steps(
            &dir,
            &data,
            &mut |p| {
                prompts.push(p.to_owned());
                answers.next().map(str::to_owned)
            },
            &mut |l| lines.push(l.to_owned()),
            &add,
        )
        .unwrap();
        assert!(changed);
        assert_eq!(prompts.len(), 3);
        assert!(prompts[1].contains("Ollama") && prompts[1].contains("Añadir"));
        assert!(prompts[2].contains("Codex") && prompts[2].contains("[s/N]"));
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(saved["language"], "es");
        assert_eq!(saved["allow_commercial"], true);
        assert_eq!(saved["auto_commercial"], false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Test-only replay harness invoked by `tests/test_rust_setup.py` to compare Rust `interactive_steps`
    /// directly against Python `_interactive_steps(..., input_fn=...)` across 30+ sequences without a TTY.
    #[test]
    fn interactive_steps_replay_from_env() {
        let Ok(spec_path) = std::env::var("CHORASTRA_SETUP_REPLAY") else { return };
        let spec: Value = serde_json::from_slice(&std::fs::read(&spec_path).unwrap()).unwrap();
        let mut results = Vec::new();
        for case in spec["cases"].as_array().unwrap() {
            let home = Path::new(case["home"].as_str().unwrap());
            let data = &case["data"];
            let mut answers = case["answers"].as_array().unwrap().iter();
            let mut prompts = Vec::new();
            let mut lines = Vec::new();
            let add_local = |home: &Path, model: &str| -> Option<String> {
                let mut settings = crate::config::sound(home)?;
                let mut entries: Vec<Value> = settings.get("local_models").and_then(Value::as_array).cloned().unwrap_or_default();
                let name = format!("ollama-{}", &crate::send::hash::whole(model)[..10]);
                entries.push(json!({"name": name, "url": OLLAMA.url, "model": model, "style": OLLAMA.style, "vision": false}));
                let path = home.join("config.json");
                crate::commands::settings::keep_previous(&path)?;
                settings.insert("local_models".into(), entries.into());
                crate::commands::settings::save(&path, settings)?;
                Some(name)
            };
            let changed = interactive_steps(
                home,
                data,
                &mut |prompt| {
                    prompts.push(prompt.to_owned());
                    answers.next().and_then(Value::as_str).map(str::to_owned)
                },
                &mut |line| lines.push(line.to_owned()),
                &add_local,
            )
            .unwrap();
            results.push(json!({"prompts": prompts, "lines": lines, "changed": changed}));
        }
        std::fs::write(spec["out"].as_str().unwrap(), serde_json::to_vec(&results).unwrap()).unwrap();
    }
}
