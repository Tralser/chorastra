//! Project context attachment for `chorastra ask`: `--map`, `--find`, `--budget`, `-f`, and `@mentions`.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::ask::Notes;
use super::ask_args::AskArgs;
use crate::assistant::is_link;
use crate::context::{self, Span};
use crate::failures::{CheckRun, run_project_checks_checked};
use crate::json::float;
use crate::map;
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::review::copy::resolve_best;
use crate::send::files::{FILE_MAX, Rules, attach_file_checked, attach_mentions_checked, has_secret, real};
use crate::send::hash;
use crate::term::Tone;
use crate::text::{is_space, length, lines};

/// Everything attached under `if "files" not in excluded`, ready to embed once Rust commits.
pub struct Gathered {
    pub text: String,
    pub records: Vec<Value>,
    pub selection: Value,
    /// Active file paths attached via map, `-f`, `--find`, or `@file:` mentions (for scoped project knowledge).
    pub active_paths: Vec<String>,
    /// The map to keep in `maps/mapa.md`, written once nothing before it can refuse the question.
    pending_map: Option<(PathBuf, Vec<u8>)>,
}

impl Default for Gathered {
    fn default() -> Self {
        Self { text: String::new(), records: Vec::new(), selection: Value::Null, active_paths: Vec::new(), pending_map: None }
    }
}

impl Gathered {
    /// Persist `maps/mapa.md` when `--map` (or `--find auto` fallback) generated a map.
    pub fn write_map(&self) -> io::Result<()> {
        if let Some((path, bytes)) = &self.pending_map {
            write_pending_map(path, bytes)?;
        }
        Ok(())
    }
}

pub fn write_pending_map(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)
}

/// Gather map, `-f` files, `--find` matches, and `@mentions`, in the order in which they share the budget.
/// Writes nothing to disk: `maps/mapa.md` is stored in `pending_map` so callers flush it only on commit or refusal.
#[allow(clippy::too_many_arguments)]
pub fn gather_checked(
    args: &AskArgs,
    home: &Path,
    rules: &Rules,
    texts: &'static Texts,
    question: &str,
    room: usize,
    quiet: bool,
    notes: &mut Notes,
    pending_map_out: &mut Option<(PathBuf, Vec<u8>)>,
) -> Answer<Gathered> {
    if !args.has("files") {
        let active_paths = collect_active_paths(Path::new(args.repo.unwrap_or(".")), None, &args.files, &[], &[]);
        return Ok(Gathered { active_paths, ..Gathered::default() });
    }
    let repo_arg = Path::new(args.repo.unwrap_or("."));
    let mut want_map = args.map;
    let mut selection = Value::Null;
    let mut found_specs: Vec<String> = Vec::new();
    let mut omitted_specs: Vec<String> = Vec::new();

    if let Some(raw_find) = args.find_spec() {
        let repo = resolve_best(repo_arg).or_unexpected()?;
        let terms = resolve_find_terms_checked(home, rules, raw_find, question, &repo, texts, &mut want_map, notes)?;
        if let Some(terms) = terms {
            let select_budget = match args.budget {
                Some(b) if b != 0 => b.min(room as i64),
                _ => room as i64,
            };
            let choice = context::choose(rules, &repo, &terms, usize::try_from(select_budget).unwrap_or(0))?;
            let desc = |span: &Span| {
                let mut own: Vec<&str> = span.terms.iter().map(|&n| terms[n].as_str()).collect();
                own.sort_unstable();
                own.dedup();
                json!({"spec": span.place(), "label": span.label(), "terms": own, "hits": span.hits})
            };
            selection = json!({
                "repo": repo.to_str().or_unexpected()?,
                "terms": terms,
                "chars": choice.chars,
                "budget": select_budget,
                "chosen": choice.chosen.iter().map(desc).collect::<Vec<_>>(),
                "omitted": choice.omitted.iter().map(desc).collect::<Vec<_>>(),
            });
            for span in &choice.chosen {
                found_specs.push(repo.join(span.place()).to_str().or_unexpected()?.to_owned());
            }
            omitted_specs = choice.omitted.iter().map(Span::place).collect();
            if !omitted_specs.is_empty() {
                let specs = omitted_specs.join(", ");
                let count = omitted_specs.len().to_string();
                notes.lines.push(texts.with("cli_omitted_budget", &[("count", &count), ("specs", &specs)]));
            }
        }
    }

    let mut map_payload: Option<(PathBuf, String, Vec<u8>)> = None;
    if want_map {
        let map_text = map::map(rules, repo_arg)?;
        let maps_dir = real(home).or_unexpected()?.join("maps");
        let mp = maps_dir.join("mapa.md");
        if is_link(&maps_dir) || is_link(&mp) {
            return Err(Stop::install(home, "sec_symlink_rejected", &[("path", &mp.to_string_lossy())]));
        }
        let map_bytes = if cfg!(windows) { map_text.replace('\n', "\r\n") } else { map_text.clone() };
        *pending_map_out = Some((mp.clone(), map_bytes.as_bytes().to_vec()));
        map_payload = Some((mp, map_text, map_bytes.into_bytes()));
    }

    let mentions = attach_mentions_checked(home, rules, texts, question, repo_arg, room)?;
    let mention_chars = length(&mentions.text);
    if let Some(said) = &mentions.said
        && !quiet
    {
        notes.add(&texts.with("cli_mentions_attached", &[("items", said)]), Tone::Muted);
    }

    let mut checks_block = String::new();
    if args.with_checks {
        match run_project_checks_checked(home, args.project(), repo_arg, texts, rules)? {
            CheckRun::Unconfigured => notes.lines.push(texts.get("checks_not_configured").to_owned()),
            CheckRun::Passed { duration_s, .. } => {
                notes.lines.push(texts.with("checks_all_passed", &[("duration", &float(duration_s))]));
            }
            CheckRun::Failed { command, rc, summary, .. } => {
                let rc_text = rc.map_or_else(|| "None".to_owned(), |code| code.to_string());
                checks_block = format!("## Current check failures ({command}, exit {rc_text})\n{summary}");
                let tokens = (length(&checks_block) / 4).to_string();
                notes.lines.push(texts.with("cli_checks_attached", &[("rc", &rc_text), ("tokens", &tokens)]));
            }
        }
    }
    let checks_chars = length(&checks_block);

    // Order of file blocks: map (first) -> explicit `-f` files -> `--find` matches.
    let files_budget = room.saturating_sub(mention_chars + checks_chars);
    let mut file_blocks = Vec::new();
    let mut records = Vec::new();
    let mut files_total = 0usize;

    let mut pending_map = None;
    if let Some((mp, map_text, map_bytes)) = map_payload {
        let shown = mp.to_str().or_unexpected()?;
        if !rules.allows(&mp) {
            return Err(Stop::install(home, "err_path_protected", &[("path", shown)]));
        }
        if rules.is_credential_for_context(&mp) {
            return Err(Stop::install(home, "sec_credential_file_rejected", &[("name", "mapa.md")]));
        }
        if map_bytes.len() as u64 > FILE_MAX {
            return Err(Stop::install(home, "err_file_big", &[("name", "mapa.md"), ("limit", &FILE_MAX.to_string())]));
        }
        let map_lines = lines(&map_text);
        if map_lines.is_empty() {
            return Err(Stop::install(home, "err_range", &[("start", "1"), ("end", "0"), ("name", "mapa.md"), ("lines", "0")]));
        }
        let body = map_lines.join("\n");
        if has_secret(&body) {
            return Err(Stop::install(home, "sec_secret_content_rejected", &[("name", "mapa.md")]));
        }
        let print = hash::short(&map_bytes);
        let block = format!("--- mapa.md (lines 1-{}, sha256:{print}) ---\n{body}", map_lines.len());
        files_total += length(&block) + 2;
        if files_total > files_budget {
            return Err(Stop::install(home, "err_context_budget", &[("limit", &files_budget.to_string()), ("name", "mapa.md")]));
        }
        let record = json!({"path": shown, "sha256_16": print, "lines": [1, map_lines.len()], "chars": length(&body)});
        file_blocks.push(block);
        records.push(record);
        pending_map = Some((mp, map_bytes));
    }
    for &spec in &args.files {
        let (block, record) = attach_file_checked(home, rules, spec, files_budget, &mut files_total)?;
        file_blocks.push(block);
        records.push(record);
    }
    for spec in &found_specs {
        let (block, record) = attach_file_checked(home, rules, spec, files_budget, &mut files_total)?;
        file_blocks.push(block);
        records.push(record);
    }

    let mut text = file_blocks.join("\n\n");
    if !mentions.text.is_empty() {
        if text.is_empty() {
            text = mentions.text;
        } else {
            text.push_str("\n\n");
            text.push_str(&mentions.text);
        }
        records.extend(mentions.records);
    }
    if !checks_block.is_empty() {
        if text.is_empty() {
            text = checks_block;
        } else {
            text.push_str("\n\n");
            text.push_str(&checks_block);
        }
        records.push(json!({"checks": true, "chars": checks_chars}));
    }
    if !omitted_specs.is_empty() {
        text.push_str("\n\nOmitted due to budget (ask if needed): ");
        text.push_str(&omitted_specs.join(", "));
    }

    let active_paths =
        collect_active_paths(repo_arg, pending_map.as_ref().map(|(p, _)| p.as_path()), &args.files, &found_specs, &mentions.paths);
    Ok(Gathered { text, records, selection, active_paths, pending_map })
}

fn collect_active_paths(
    repo_arg: &Path,
    map_path: Option<&Path>,
    explicit_files: &[&str],
    found_specs: &[String],
    mention_paths: &[String],
) -> Vec<String> {
    let repo_root = real(repo_arg).or_else(|| resolve_best(repo_arg));
    let mut out = Vec::new();
    let mut push_spec = |spec: &str| {
        let stripped = strip_line_suffix(spec);
        let candidate = Path::new(stripped);
        let resolved = real(candidate).or_else(|| resolve_best(candidate));
        if let (Some(root), Some(res)) = (&repo_root, &resolved)
            && let Ok(rel) = res.strip_prefix(root)
        {
            out.push(rel.to_string_lossy().replace('\\', "/"));
            return;
        }
        let name = candidate.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| stripped.to_owned());
        if !name.is_empty() {
            out.push(name);
        }
    };
    if let Some(mp) = map_path {
        push_spec(&mp.to_string_lossy());
    }
    for &spec in explicit_files {
        push_spec(spec);
    }
    for spec in found_specs {
        push_spec(spec);
    }
    for mp in mention_paths {
        if !mp.is_empty() {
            out.push(mp.clone());
        }
    }
    out
}

fn strip_line_suffix(spec: &str) -> &str {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let Some((path, suffix)) = spec.rsplit_once(':') else { return spec };
    let is_range = match suffix.split_once('-') {
        Some((a, b)) => digits(a) && digits(b),
        None => digits(suffix),
    };
    if is_range && path.chars().nth(1).is_some() { path } else { spec }
}

/// Resolve `--find` into terms, or switch to `--map` when `--find auto` finds no clear symbols.
#[allow(clippy::too_many_arguments)]
fn resolve_find_terms_checked(
    home: &Path,
    rules: &Rules,
    raw_find: &str,
    question: &str,
    repo: &Path,
    texts: &'static Texts,
    want_map: &mut bool,
    notes: &mut Notes,
) -> Answer<Option<Vec<String>>> {
    if raw_find.trim_matches(is_space).to_lowercase() != "auto" {
        let terms =
            raw_find.split(',').map(|term| term.trim_matches(is_space)).filter(|term| !term.is_empty()).map(str::to_owned).collect();
        return Ok(Some(terms));
    }
    if !context::has_direct_names(question) {
        let symbols = context::matching_symbols(rules, repo, question)?;
        if !symbols.is_empty() {
            let scored: Vec<String> = symbols.iter().map(|(name, score)| format!("{name}={score}")).collect();
            notes.lines.push(texts.with("cli_symbols_chosen", &[("scored", &scored.join(", "))]));
            return Ok(Some(symbols.into_iter().map(|(name, _)| name).collect()));
        }
        notes.lines.push(texts.get("cli_no_clear_symbols").to_owned());
        *want_map = true;
        return Ok(None);
    }
    let found = context::chosen_terms(rules, repo, question)?;
    let shown = if found.terms.is_empty() { texts.get("cli_none_paren") } else { &found.told };
    notes.lines.push(texts.with("cli_terms_derived", &[("terms", shown)]));
    if found.terms.is_empty() {
        return Err(Stop::install(home, "cli_err_no_terms_found", &[]));
    }
    Ok(Some(found.terms))
}
