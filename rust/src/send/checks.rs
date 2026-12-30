//! Shared pre-send checks, provider resolution, `--tool` validation, and local launcher guards.
//!
//! Used by `ask`, `agent`, `plan`, `duel`, `delegate`, `follow`, and `reassign` so every command
//! enforces the exact same safety barriers in the exact same order as Python.

use std::path::Path;
use std::time::Duration;

use super::client::local_model;
use super::files::Rules;
use super::guard::{Around, check_spend};
use super::launcher::{self, Served};
use super::quota::{self, Access};
use crate::assistant::is_link;
use crate::commands::model_name;
use crate::config::owner_rules_checked;
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected, Stop, py_repr_str};
use crate::plans::{self, Provider};
use crate::review::copy::resolve_best;
use crate::session::Session;
use crate::setup::{CLIENTS, ENGINES, served};

const DETECT_PATIENCE: Duration = Duration::from_secs(1);

/// Resolve a provider name into a `Provider` (including `fake[:behavior]` simulated providers),
/// matching `cli_common.resolve_adapters` and `_missing_local_hint`.
pub fn resolve_provider_checked(session: &Session, home: &Path, known: &[Provider], name: &str) -> Answer<Provider> {
    if name.starts_with("fake") {
        return Ok(Provider::unpaid(name, true));
    }
    if let Some(provider) = known.iter().find(|p| p.name == name) {
        return Ok(provider.clone());
    }
    let texts = session.texts;
    if name == "ollama" {
        let local_entries = crate::config::local_models_of(&session.settings);
        let existing: Vec<&str> = local_entries
            .iter()
            .filter(|m| m["style"] == "ollama")
            .filter_map(|m| m["name"].as_str())
            .filter(|n| known.iter().any(|p| p.name == *n))
            .collect();
        if let Some(&first) = existing.first() {
            let names = existing.join(", ");
            return Err(Stop::refuse(texts, "cli_err_ollama_existing_hint", &[("names", &names), ("first", first)]));
        }
        let excluded = owner_rules_checked(home, "excluded_local_models")?;
        let detected =
            served(ENGINES[0].url, ENGINES[0].style, DETECT_PATIENCE, &|m| excluded.contains(&m.to_lowercase())).unwrap_or_default();
        if let Some(first) = detected.first() {
            let models = detected.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
            return Err(Stop::refuse(texts, "cli_err_ollama_detected_hint", &[("models", &models), ("first", first)]));
        }
        return Err(Stop::refuse(texts, "cli_err_ollama_unconfigured", &[]));
    }
    if let Some(engine) = ENGINES.iter().find(|e| e.name == name) {
        let excluded = owner_rules_checked(home, "excluded_local_models")?;
        let detected = served(engine.url, engine.style, DETECT_PATIENCE, &|m| excluded.contains(&m.to_lowercase())).unwrap_or_default();
        if let Some(first) = detected.first() {
            let models = detected.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
            return Err(Stop::refuse(
                texts,
                "cli_err_local_engine_detected_hint",
                &[("engine", name), ("label", engine.label), ("models", &models), ("first", first)],
            ));
        }
        return Err(Stop::refuse(texts, "cli_err_local_engine_unconfigured", &[("engine", name)]));
    }
    Err(Stop::refuse(texts, "cli_err_unknown_provider", &[("name", name)]))
}

/// Pre-send checks for a single provider in the exact order of `cli_common.pre_send_checks`.
/// Any non-fatal refresh warning is pushed onto `warnings` before subsequent guards run.
#[allow(clippy::too_many_arguments)]
pub fn pre_send_checked(
    session: &Session,
    home: &Path,
    around: &Around,
    provider: &Provider,
    use_reserve: bool,
    allow_self: bool,
    planned: usize,
    est_tokens: usize,
    warnings: &mut Vec<String>,
) -> Answer<()> {
    if !provider.commercial || provider.name.starts_with("fake") {
        return Ok(());
    }
    let Some(client) = provider.client else { return Ok(()) };
    let texts = session.texts;
    let (_, login_cmd, install_url) = CLIENTS.iter().find(|(k, ..)| *k == client).copied().unwrap_or(("", "", "https://ollama.com"));
    if !plans::installed(client) {
        return Err(Stop::refuse(texts, "cli_err_client_missing", &[("provider", &provider.name), ("url", install_url)]));
    }
    around.check_self(home, provider, allow_self)?;
    if quota::access(client) == Access::SignedOut {
        return Err(Stop::refuse(texts, "cli_hint_auth", &[("provider", model_name(&provider.name)), ("cmd", login_cmd)]));
    }
    check_spend(session, home, provider, planned, est_tokens)?;
    if let Some(warn) = quota::refresh_checked(session, home, provider)? {
        warnings.push(warn);
    }
    quota::account_guard_checked(session, provider)?;
    quota::reserve_guard_checked(session, provider, use_reserve)?;
    Ok(())
}

/// Validate `--tool` flags for one provider matching `tools.flags` and return `(cli_flags, cost_notice)`.
pub fn tools_flags_checked(home: &Path, rules: &Rules, provider: &str, requested: &[&str]) -> Answer<(Vec<String>, String)> {
    if !matches!(provider, "claude" | "codex") {
        if !requested.is_empty() {
            return Err(Stop::install(home, "err_tools_provider", &[("provider", provider)]));
        }
        return Ok((Vec::new(), String::new()));
    }
    let mut seen_web = false;
    let mut mcp_path: Option<&str> = None;
    let mut keys: Vec<&str> = Vec::new();
    for &item in requested {
        if item == "web" {
            if seen_web {
                return Err(Stop::install(home, "err_tool_repeated_web", &[]));
            }
            seen_web = true;
            keys.push("web");
        } else if let Some(path) = item.strip_prefix("mcp:") {
            if provider != "claude" {
                return Err(Stop::install(home, "err_tool_mcp", &[("provider", provider)]));
            }
            if mcp_path.is_some() {
                return Err(Stop::install(home, "err_tool_repeated_mcp", &[]));
            }
            if path.is_empty() || !path.ends_with(".json") {
                let shown = py_repr_str(path);
                return Err(Stop::install(home, "err_mcp_path", &[("path", &shown)]));
            }
            mcp_path = Some(path);
            keys.push("mcp");
        } else {
            let shown = py_repr_str(item);
            return Err(Stop::install(home, "err_tool_unknown", &[("name", &shown)]));
        }
    }
    let mut cli_flags: Vec<String> = Vec::new();
    if provider == "claude" {
        if seen_web {
            cli_flags.extend(
                ["--tools", "WebSearch,WebFetch", "--allowedTools", "WebSearch,WebFetch", "--strict-mcp-config"].map(str::to_owned),
            );
        } else {
            cli_flags.extend(["--tools", "", "--strict-mcp-config"].map(str::to_owned));
        }
        if let Some(raw_mcp) = mcp_path {
            if raw_mcp.contains('\0') || raw_mcp.trim_start().starts_with('-') || has_link_component(Path::new(raw_mcp)) {
                return Err(Stop::install(home, "sec_mcp_path_rejected", &[("path", raw_mcp)]));
            }
            let resolved = resolve_best(Path::new(raw_mcp)).or_unexpected()?;
            let ext_ok = resolved.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("json"));
            if !rules.allows(&resolved) || !ext_ok || !resolved.is_file() {
                return Err(Stop::install(home, "sec_mcp_path_rejected", &[("path", raw_mcp)]));
            }
            cli_flags.push("--mcp-config".into());
            cli_flags.push(resolved.to_string_lossy().into_owned());
        }
    } else if seen_web {
        cli_flags.extend(["-c", "web_search=\"live\""].map(str::to_owned));
    } else {
        cli_flags.extend(["-c", "web_search=\"disabled\""].map(str::to_owned));
    }
    let install_texts = Texts::of(crate::config::language(home));
    let mut notices = Vec::new();
    for key in keys {
        if provider == "codex" && key == "web" {
            let tokens = install_texts.number(1348);
            notices.push(install_texts.with("tools_cost", &[("tool", "web"), ("provider", "codex"), ("tokens:,", &tokens)]));
        } else {
            notices.push(install_texts.with("tools_cost_unknown", &[("tool", key), ("provider", provider)]));
        }
    }
    Ok((cli_flags, notices.join("\n")))
}

/// Validate `--tool` flags for one provider matching `tools.flags` and return the cost notice (`tools.aviso`).
pub fn tools_checked(home: &Path, rules: &Rules, provider: &str, requested: &[&str]) -> Answer<String> {
    if requested.is_empty() {
        return Ok(String::new());
    }
    Ok(tools_flags_checked(home, rules, provider, requested)?.1)
}

fn has_link_component(path: &Path) -> bool {
    let mut cur = std::path::PathBuf::new();
    for comp in path.components() {
        cur.push(comp);
        if !matches!(comp, std::path::Component::Prefix(_) | std::path::Component::RootDir) && is_link(&cur) {
            return true;
        }
    }
    false
}

/// Validate and start any needed on-demand local launchers (`cli_common.start_local` + `localserve.ensure_up`).
/// Returned `Served` guards shut down launched servers automatically when dropped.
pub fn start_local_checked(session: &Session, home: &Path, providers: &[Provider]) -> Answer<Vec<Served>> {
    let mut launchable = Vec::new();
    for provider in providers {
        if provider.commercial || provider.name.starts_with("fake") {
            continue;
        }
        if let Some((script, profile)) = plans::launcher_entry_checked(session, home, &provider.name)? {
            launchable.push((provider.name.as_str(), script, profile));
        }
    }
    if launchable.len() > 1 {
        let sep = session.texts.get("list_and");
        let joined = launchable.iter().map(|(n, ..)| *n).collect::<Vec<_>>().join(sep);
        return Err(Stop::refuse(session.texts, "cli_err_strata_conflict", &[("providers", &joined)]));
    }
    let mut started = Vec::new();
    for (name, script, profile) in launchable {
        let (url, style, _) = local_model(session, name).or_unexpected()?;
        if let Some(served) = launcher::ensure_up(home, name, &url, &style, &script, &profile)? {
            started.push(served);
        }
    }
    Ok(started)
}
