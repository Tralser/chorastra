//! The map of a folder, on the screen or in a file.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use super::ask::Notes;
use super::{print, value};
use crate::config::language;
use crate::messages::Texts;
use crate::send::files::Rules;
use crate::term::{Theme, Tone};
use crate::text::length;

pub fn map(args: &[&str], home: &Path, plain: bool) -> Option<ExitCode> {
    let (mut folder, mut target) = (".", None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match *arg {
            "--repo" => folder = value(args.next()?)?,
            "--write" => target = Some(value(args.next()?)?),
            _ => return None,
        }
    }
    let map = crate::map::map(&Rules::read(home)?, Path::new(folder))?;
    let Some(target) = target else { return Some(print(&map)) };
    let target: PathBuf = Path::new(target).components().collect();
    std::fs::write(&target, if cfg!(windows) { map.replace('\n', "\r\n") } else { map.clone() }).ok()?;
    let fields = [("path", target.to_str()?), ("chars", &length(&map).to_string())];
    let said = Texts::of(language(home)).with("cli_map_written", &fields);
    let theme = Theme::for_stderr(plain);
    Notes { theme: &theme, lines: theme.summary(&said, Tone::Cyan) }.say();
    Some(ExitCode::SUCCESS)
}
