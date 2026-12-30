//! The map of a folder, on the screen or in a file.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use super::ask::Notes;
use super::given::Given;
use super::print;
use crate::config::language;
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::send::files::Rules;
use crate::term::{Theme, Tone};
use crate::text::length;

pub fn map(args: &[&str], home: &Path, plain: bool) -> Answer<ExitCode> {
    let given = Given::parse(args, 0..=0, &[("--repo", "repo", true), ("--write", "write", true)]).or_unexpected()?;
    let folder = given.one("repo").filter(|s| !s.is_empty()).unwrap_or(".");
    let target = given.one("write").filter(|s| !s.is_empty());
    let rules = Rules::read_checked(home)?;
    let map = crate::map::map(&rules, Path::new(folder))?;
    let Some(target) = target else { return Ok(print(&map)) };
    let target: PathBuf = Path::new(target).components().collect();
    let texts = Texts::of(language(home));
    let written = std::fs::write(&target, if cfg!(windows) { map.replace('\n', "\r\n") } else { map.clone() });
    written.map_err(|error| Stop::failed(texts, error))?;
    let shown = target.to_string_lossy();
    let fields = [("path", shown.as_ref()), ("chars", &length(&map).to_string())];
    let said = texts.with("cli_map_written", &fields);
    let theme = Theme::for_stderr(plain);
    Notes { theme: &theme, lines: theme.summary(&said, Tone::Cyan) }.say();
    Ok(ExitCode::SUCCESS)
}
