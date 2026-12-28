//! `/api/project-init` (GET and POST): folder diagnosis and confirmed setup for the window.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::assistant::{self, ApplyError, Diagnosis};
use crate::config;
use crate::messages::Texts;
use crate::send::files::{Rules, real};
use crate::server::http::Response;
use crate::text::is_space;

/// GET `/api/project-init?path=...`: diagnose an existing, non-protected folder.
pub fn diagnose(home: &Path, folder: &str) -> super::ApiAnswer<Value> {
    config::checked(home).map_err(super::ApiErr::from_stop)?;
    let texts = Texts::of(config::language(home));
    let (root, _rules) = allowed_folder_checked(home, folder, texts)?;
    let diag = assistant::diagnose(&root, texts).ok_or(super::ApiErr::Defer)?;
    Ok(payload(&diag, texts))
}

/// POST `/api/project-init`: re-diagnose, apply explicitly confirmed proposals, and return a fresh diagnosis.
pub fn apply(home: &Path, body: &[u8]) -> Option<Response> {
    config::sound(home)?;
    let texts = Texts::of(config::language(home));
    let asked: Map<String, Value> = serde_json::from_slice(body).ok()?;
    if asked.get("confirm") != Some(&Value::Bool(true)) {
        return None;
    }
    let folder = asked.get("path")?.as_str()?;
    let (root, rules) = allowed_folder(home, folder)?;
    let approved = parse_approved(asked.get("approved")?)?;

    // Never trust proposals sent by the client: diagnose fresh right before writing.
    let diag = assistant::diagnose(&root, texts)?;
    if approved.iter().any(|n| !diag.proposals.iter().any(|prop| prop.n == *n)) {
        return None;
    }

    let outcomes = match assistant::apply(&root, &diag, &approved, &rules, texts) {
        Ok(outcomes) => outcomes,
        Err(ApplyError::HandOver) => return None,
        Err(ApplyError::Policy(why)) => return Some(Response::error(400, &why)),
        Err(ApplyError::Io(why)) => return Some(Response::error(500, &texts.with("err_unexpected", &[("detail", &why)]))),
    };

    let results: Vec<Value> = outcomes.iter().map(|r| json!({"n": r.n, "done": r.done, "detail": r.detail})).collect();
    let Some(fresh) = assistant::diagnose(&root, texts) else {
        return Some(Response::error(500, &texts.with("err_unexpected", &[("detail", "diagnosis failed")])));
    };
    Some(Response::json(200, &json!({"results": results, "diagnosis": payload(&fresh, texts)})))
}

fn allowed_folder_checked(home: &Path, folder: &str, texts: &Texts) -> super::ApiAnswer<(PathBuf, Rules)> {
    let bad = || super::ApiErr::bad(texts, "init_err_path", &[]);
    if folder.trim_matches(is_space).is_empty() || folder.contains('\0') {
        return Err(bad());
    }
    let candidate = assistant::expand_user(folder).ok_or(super::ApiErr::Defer)?;
    let Some(root) = real(&candidate).filter(|p| p.is_dir()) else {
        return Err(bad());
    };
    let rules = Rules::read_checked(home).map_err(super::ApiErr::from_stop)?;
    if !rules.allows(&root) {
        return Err(bad());
    }
    Ok((root, rules))
}

fn allowed_folder(home: &Path, folder: &str) -> Option<(PathBuf, Rules)> {
    if folder.trim_matches(is_space).is_empty() || folder.contains('\0') {
        return None;
    }
    let candidate = assistant::expand_user(folder)?;
    let root = real(&candidate)?;
    if !root.is_dir() {
        return None;
    }
    let rules = Rules::read(home)?;
    if !rules.allows(&root) {
        return None;
    }
    Some((root, rules))
}

fn parse_approved(value: &Value) -> Option<BTreeSet<usize>> {
    let items = value.as_array()?;
    if items.is_empty() {
        return None;
    }
    let mut out = BTreeSet::new();
    for item in items {
        let n = item.as_u64().filter(|&n| n > 0)?;
        out.insert(usize::try_from(n).ok()?);
    }
    Some(out)
}

fn payload(diag: &Diagnosis, texts: &Texts) -> Value {
    let findings: Vec<Value> = diag.findings.iter().map(|f| json!({"ok": f.ok, "text": f.text})).collect();
    let proposals: Vec<Value> = diag
        .proposals
        .iter()
        .map(|p| {
            json!({
                "n": p.n,
                "type": p.kind.code(),
                "type_label": texts.get(p.kind.type_key()),
                "path": p.path,
                "reason": p.reason,
            })
        })
        .collect();
    json!({
        "folder": diag.folder,
        "status": diag.status,
        "status_label": texts.get(diag.status_key()),
        "findings": findings,
        "proposals": proposals,
    })
}
