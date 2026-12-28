//! The map of a folder, on the screen or in a file.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use super::ask::Notes;
use super::{print, value};
use crate::config::language;
use crate::messages::Texts;
use crate::outcome::{Answer, Defer, Stop};
use crate::send::files::Rules;
use crate::term::{Theme, Tone};
use crate::text::length;

pub fn map(args: &[&str], home: &Path, plain: bool) -> Answer<ExitCode> {
    let (mut folder, mut target) = (".", None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match *arg {
            "--repo" => folder = value(args.next().defer()?).defer()?,
            "--write" => target = Some(value(args.next().defer()?).defer()?),
            _ => return Err(Stop::Defer),
        }
    }
    let rules = Rules::read_checked(home)?;
    let map = crate::map::map(&rules, Path::new(folder)).defer()?;
    let Some(target) = target else { return Ok(print(&map)) };
    let target: PathBuf = Path::new(target).components().collect();
    std::fs::write(&target, if cfg!(windows) { map.replace('\n', "\r\n") } else { map.clone() }).defer()?;
    let fields = [("path", target.to_str().defer()?), ("chars", &length(&map).to_string())];
    let said = Texts::of(language(home)).with("cli_map_written", &fields);
    let theme = Theme::for_stderr(plain);
    Notes { theme: &theme, lines: theme.summary(&said, Tone::Cyan) }.say();
    Ok(ExitCode::SUCCESS)
}
