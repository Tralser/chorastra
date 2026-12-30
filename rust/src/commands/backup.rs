//! `chorastra backup`: the safety copies of the data, and going back to one of them.

use std::path::Path;
use std::process::ExitCode;

use serde_json::Value;

use super::given::Given;
use super::{print, said};
use crate::copies::{self, Copy};
use crate::json::pretty;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::session::Session;
use crate::term::{Icon, Row, Theme, Tone};

pub fn backup(words: &[&str], home: &Path, is_plain: bool) -> Answer<ExitCode> {
    let given = Given::parse(words, 0..=2, &[("--yes", "yes", false), ("--json", "json", false)]).or_unexpected()?;
    let action = given.places.first().copied().unwrap_or("list");
    if !matches!(action, "list" | "now" | "restore") {
        return Err(Stop::unexpected());
    }
    let session = Session::open_checked(home)?;
    let (texts, theme) = (session.texts, Theme::for_stdout(is_plain));
    let title = texts.get("backup_title");
    match action {
        "restore" => {
            let Some(name) = given.places.get(1).copied().filter(|s| !s.is_empty()) else {
                return Err(Stop::refuse(texts, "backup_err_missing", &[]));
            };
            if !given.has("yes") {
                return Ok(print(&said(&theme, title, name, texts.get("backup_restore_preview"), Tone::Warn)));
            }
            return match copies::restore_checked(&session.db, home, name, texts)? {
                Ok(undo) => Ok(print(&said(&theme, title, name, &texts.with("backup_restored_cli", &[("undo", &undo)]), Tone::Cyan))),
                Err(error) => Err(Stop::refuse(texts, "backup_err_failed", &[("error", &error.to_string())])),
            };
        }
        "now" => {
            copies::make(home, false).or_unexpected()?;
            // The new copy is made. The old ones can go the next time.
            let _ = copies::prune(home);
        }
        "list" => {}
        _ => return Err(Stop::unexpected()),
    }
    let copies = copies::all(home);
    if given.has("json") {
        return Ok(print(&pretty(&copies.iter().map(Copy::value).collect::<Value>())));
    }
    let look = Row { name_width: 12, name_tone: Tone::Cream, detail_tone: Tone::Cream };
    let mut out = vec![theme.header(title, texts.get("cli_zero_tokens")), String::new()];
    for copy in &copies {
        let note = if copy.is_before_restore { format!(" · {}", texts.get("backup_before_restore")) } else { String::new() };
        out.extend(theme.row(&theme.icon(Icon::Local), &copy.name, &(size(copy.bytes) + &note), &look));
    }
    out.push(String::new());
    out.extend(theme.summary(texts.get(if copies.is_empty() { "backup_none" } else { "backup_cli_next" }), Tone::Cream));
    Ok(print(&out.join("\n")))
}

fn size(bytes: u64) -> String {
    const MEGA: f64 = 1_048_576.0;
    let bytes = bytes as f64;
    if bytes >= MEGA { format!("{:.1} MB", bytes / MEGA) } else { format!("{} KB", (bytes / 1024.0).round_ties_even().max(1.0)) }
}
