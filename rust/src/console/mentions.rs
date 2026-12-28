//! Local autocomplete candidates for `@diff`, `@staged`, `@map`, and tracked `@file:` paths (0 tokens).
//!
//! Mirrors `chorastra.mentions.list_mention_candidates`: never traverses symlinks, protected folders, or credential
//! files, and launches `git ls-files` without opening a console window.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use crate::messages::Texts;
use crate::send::files::{Rules, git_command, real};
use crate::send::quota::wait_for;
use crate::tui::menu::Choice;

#[cfg_attr(not(test), expect(dead_code, reason = "used by the interactive console once wired"))]
const EXCLUDED_DIRS: [&str; 4] = [".git", ".state", "node_modules", "__pycache__"];
#[cfg_attr(not(test), expect(dead_code, reason = "used by the interactive console once wired"))]
const DEFAULT_LIMIT: usize = 15;

/// Return up to 15 `@` mention autocomplete candidates matching `query`.
#[cfg_attr(not(test), expect(dead_code, reason = "used by the interactive console once wired"))]
pub fn list_mention_candidates(repo: Option<&Path>, query: &str, texts: &Texts, rules: Option<&Rules>) -> Vec<Choice> {
    let q = query.trim().trim_start_matches('@').to_lowercase();
    let base = [
        ("@diff", "diff", texts.get("mention_desc_diff")),
        ("@staged", "staged", texts.get("mention_desc_staged")),
        ("@map", "map", texts.get("mention_desc_map")),
    ];
    let mut out: Vec<Choice> = base
        .into_iter()
        .filter(|&(val, kind, _)| q.is_empty() || val.contains(&q) || kind.starts_with(&q))
        .map(|(val, _, desc)| Choice { value: val.into(), label: val.into(), detail: desc.into(), more: false })
        .collect();

    let want_files = q.is_empty() || q.starts_with("file") || q.contains('/') || q.contains('.') || out.len() < DEFAULT_LIMIT;
    let Some(repo_raw) = repo.filter(|_| want_files && repo.is_some_and(Path::is_dir)) else {
        out.truncate(DEFAULT_LIMIT);
        return out;
    };
    let Some(repo_res) = real(repo_raw) else {
        out.truncate(DEFAULT_LIMIT);
        return out;
    };
    if let Some(rules) = rules
        && !rules.allows(&repo_res)
    {
        out.truncate(DEFAULT_LIMIT);
        return out;
    }

    let file_q = if let Some(rest) = q.strip_prefix("file:") {
        rest
    } else if q == "file" {
        ""
    } else {
        q.as_str()
    };

    let Some(mut cmd) = git_command(&repo_res) else {
        out.truncate(DEFAULT_LIMIT);
        return out;
    };
    cmd.args(["ls-files"]).stdin(Stdio::null());
    let Some(ans) = wait_for(cmd, Duration::from_secs(15), false) else {
        out.truncate(DEFAULT_LIMIT);
        return out;
    };
    if ans.code != Some(0) {
        out.truncate(DEFAULT_LIMIT);
        return out;
    }

    let file_desc = texts.get("mention_desc_file");
    for raw_rel in ans.output.lines() {
        if out.len() >= DEFAULT_LIMIT {
            break;
        }
        let rel = raw_rel.trim();
        if rel.is_empty() || (!file_q.is_empty() && !rel.to_lowercase().contains(file_q)) {
            continue;
        }
        let excluded = Path::new(rel).components().any(|part| {
            let name = part.as_os_str().to_string_lossy();
            let clean = name.trim_end_matches([' ', '.']).to_lowercase();
            EXCLUDED_DIRS.contains(&clean.as_str())
        });
        if excluded {
            continue;
        }
        let full = repo_res.join(rel);
        if full.symlink_metadata().is_ok_and(|meta| meta.file_type().is_symlink()) {
            continue;
        }
        if let Some(rules) = rules
            && (!rules.allows(&full) || rules.is_private(&full))
        {
            continue;
        }
        let value = format!("@file:{rel}");
        out.push(Choice { value: value.clone(), label: value, detail: file_desc.into(), more: false });
    }
    out.truncate(DEFAULT_LIMIT);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mention_candidates_filter_builtins_without_repo() {
        let texts = Texts::of("en");
        let all = list_mention_candidates(None, "@", texts, None);
        assert_eq!(all.iter().map(|c| c.value.as_str()).collect::<Vec<_>>(), ["@diff", "@staged", "@map"]);
        let diff = list_mention_candidates(None, "@di", texts, None);
        assert_eq!(diff.iter().map(|c| c.value.as_str()).collect::<Vec<_>>(), ["@diff"]);
    }
}
