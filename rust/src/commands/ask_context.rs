//! Project context attachment for `chorastra ask`: `--map`, `--find`, `--budget`, `-f`, and `@mentions`.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::ask::Notes;
use super::ask_args::AskArgs;
use crate::context::{self, Span};
use crate::failures::{CheckRun, run_project_checks};
use crate::json::float;
use crate::map;
use crate::messages::Texts;
use crate::send::files::{FILE_MAX, Rules, attach_file, attach_mentions, has_secret, real};
use crate::send::hash;
use crate::term::Tone;
use crate::text::{is_space, length, lines};

/// Everything attached under `if "files" not in excluded`, ready to embed once Rust commits.
pub struct Gathered {
    pub text: String,
    pub records: Vec<Value>,
    pub selection: Value,
    /// Whether any file, map, find match, or `@file:` mention is attached (for scoped project knowledge).
    pub names_files: bool,
    /// Deferred `maps/mapa.md` write, flushed only after every pre-send check succeeds.
    pending_map: Option<(PathBuf, Vec<u8>)>,
}

impl Default for Gathered {
    fn default() -> Self {
        Self { text: String::new(), records: Vec::new(), selection: Value::Null, names_files: false, pending_map: None }
    }
}

impl Gathered {
    /// Persist `maps/mapa.md` when `--map` (or `--find auto` fallback) generated a map.
    pub fn write_map(&self) -> io::Result<()> {
        if let Some((path, bytes)) = &self.pending_map {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, bytes)?;
        }
        Ok(())
    }
}

/// Gather map, `-f` files, `--find` matches, and `@mentions` in Python's exact order and budget rules.
/// Writes nothing to disk: `maps/mapa.md` is deferred to `Gathered::write_map`.
pub fn gather(
    args: &AskArgs,
    home: &Path,
    rules: &Rules,
    texts: &'static Texts,
    question: &str,
    room: usize,
    notes: &mut Notes,
) -> Option<Gathered> {
    if !args.has("files") {
        return Some(Gathered { names_files: !args.files.is_empty(), ..Gathered::default() });
    }
    let repo_arg = Path::new(args.repo.unwrap_or("."));
    let mut want_map = args.map;
    let mut selection = Value::Null;
    let mut found_specs: Vec<String> = Vec::new();
    let mut omitted_specs: Vec<String> = Vec::new();

    if let Some(raw_find) = args.find {
        let repo = real(repo_arg)?;
        let terms = resolve_find_terms(raw_find, question, &repo, texts, &mut want_map, notes)?;
        if let Some(terms) = terms {
            let select_budget = match args.budget {
                Some(b) if b > 0 => b.min(room),
                _ => room,
            };
            let choice = context::choose(rules, &repo, &terms, select_budget)?;
            let desc = |span: &Span| {
                let mut own: Vec<&str> = span.terms.iter().map(|&n| terms[n].as_str()).collect();
                own.sort_unstable();
                own.dedup();
                json!({"spec": span.place(), "label": span.label(), "terms": own, "hits": span.hits})
            };
            selection = json!({
                "repo": repo.to_str()?,
                "terms": terms,
                "chars": choice.chars,
                "budget": select_budget,
                "chosen": choice.chosen.iter().map(desc).collect::<Vec<_>>(),
                "omitted": choice.omitted.iter().map(desc).collect::<Vec<_>>(),
            });
            for span in &choice.chosen {
                found_specs.push(repo.join(span.place()).to_str()?.to_owned());
            }
            omitted_specs = choice.omitted.iter().map(Span::place).collect();
            if !omitted_specs.is_empty() {
                let specs = omitted_specs.join(", ");
                let count = omitted_specs.len().to_string();
                notes.lines.push(texts.with("cli_omitted_budget", &[("count", &count), ("specs", &specs)]));
            }
        }
    }

    let mut map_entry: Option<(String, Value, PathBuf, Vec<u8>)> = None;
    if want_map {
        let map_text = map::map(rules, repo_arg)?;
        let maps_dir = real(home)?.join("maps");
        let mp = maps_dir.join("mapa.md");
        if maps_dir.is_symlink() || mp.is_symlink() || !rules.allows(&mp) || rules.is_private(&mp) {
            return None;
        }
        let map_bytes = if cfg!(windows) { map_text.replace('\n', "\r\n") } else { map_text.clone() };
        if map_bytes.len() as u64 > FILE_MAX {
            return None;
        }
        let map_lines = lines(&map_text);
        if map_lines.is_empty() {
            return None;
        }
        let body = map_lines.join("\n");
        if has_secret(&body) {
            return None;
        }
        let print = hash::short(map_bytes.as_bytes());
        let block = format!("--- mapa.md (lines 1-{}, sha256:{print}) ---\n{body}", map_lines.len());
        let record = json!({"path": mp.to_str()?, "sha256_16": print, "lines": [1, map_lines.len()], "chars": length(&body)});
        map_entry = Some((block, record, mp, map_bytes.into_bytes()));
    }

    let mentions = attach_mentions(rules, question, repo_arg)?;
    let mention_chars = length(&mentions.text);
    if mention_chars > room {
        return None;
    }
    if let Some(said) = &mentions.said {
        notes.add(&texts.with("cli_mentions_attached", &[("items", said)]), Tone::Muted);
    }

    let mut checks_block = String::new();
    if args.with_checks {
        match run_project_checks(home, args.project(), repo_arg, texts, rules)? {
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
    let mut push_file = |block: String, record: Value| -> Option<()> {
        files_total += length(&block) + 2;
        if files_total > files_budget {
            return None;
        }
        file_blocks.push(block);
        records.push(record);
        Some(())
    };

    let mut pending_map = None;
    if let Some((block, record, mp, bytes)) = map_entry {
        push_file(block, record)?;
        pending_map = Some((mp, bytes));
    }
    for &spec in &args.files {
        let (block, record) = attach_file(rules, spec)?;
        push_file(block, record)?;
    }
    for spec in &found_specs {
        let (block, record) = attach_file(rules, spec)?;
        push_file(block, record)?;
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

    let names_files = pending_map.is_some() || !args.files.is_empty() || !found_specs.is_empty() || mentions.names_files;
    Some(Gathered { text, records, selection, names_files, pending_map })
}

/// Resolve `--find` into terms, or switch to `--map` when `--find auto` finds no clear symbols.
fn resolve_find_terms(
    raw_find: &str,
    question: &str,
    repo: &Path,
    texts: &'static Texts,
    want_map: &mut bool,
    notes: &mut Notes,
) -> Option<Option<Vec<String>>> {
    if raw_find.trim_matches(is_space).to_lowercase() != "auto" {
        let terms =
            raw_find.split(',').map(|term| term.trim_matches(is_space)).filter(|term| !term.is_empty()).map(str::to_owned).collect();
        return Some(Some(terms));
    }
    if !context::has_direct_names(question) {
        let symbols = context::matching_symbols(repo, question)?;
        if !symbols.is_empty() {
            let scored: Vec<String> = symbols.iter().map(|(name, score)| format!("{name}={score}")).collect();
            notes.lines.push(texts.with("cli_symbols_chosen", &[("scored", &scored.join(", "))]));
            return Some(Some(symbols.into_iter().map(|(name, _)| name).collect()));
        }
        notes.lines.push(texts.get("cli_no_clear_symbols").to_owned());
        *want_map = true;
        return Some(None);
    }
    let found = context::chosen_terms(repo, question)?;
    let shown = if found.terms.is_empty() { texts.get("cli_none_paren") } else { &found.told };
    notes.lines.push(texts.with("cli_terms_derived", &[("terms", shown)]));
    if found.terms.is_empty() {
        return None;
    }
    Some(Some(found.terms))
}
