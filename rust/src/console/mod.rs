//! Interactive Planetarium terminal console (`chorastra console`, alias `consola`, and bare TTY launch).
//!
//! Separated into pure state/banner/help modules, slash commands, sending & live streaming, post-run menus, and the
//! main loop. Reuses `crate::tui`, `crate::commands::run`, `crate::engine::run`, and `crate::send::*`.

pub mod banner;
pub mod state;

use crate::compare::likeness;

#[cfg_attr(not(test), expect(dead_code, reason = "used by console commands and mode cycling in the next step"))]
pub const MODES: [&str; 5] = ["chat", "council", "audit", "plan", "agent"];
#[expect(dead_code, reason = "used by console commands and suggestions in the next step")]
pub const DATA_LEVELS: [&str; 4] = ["public", "synthetic", "personal", "work"];

/// One slash command entry shown in `/help` and completion menus: `(command, arg_hint, desc_key, needs_free_text)`.
pub type CommandSpec = (&'static str, &'static str, &'static str, bool);
/// Grouped section of slash commands: `(section_key, entries)`.
pub type CommandGroup = (&'static str, &'static [CommandSpec]);

pub const COMMANDS: &[CommandGroup] = &[
    (
        "console_help_sec_talk",
        &[
            ("/mode", "", "console_help_mode", false),
            ("/p", "", "console_help_provider", false),
            ("/model", "", "console_help_model", false),
            ("/auditor", "", "console_help_auditor", false),
            ("/new", "", "console_help_new", false),
            ("/session", "", "console_help_session", false),
            ("/project", "", "console_help_project", false),
            ("/data", "", "console_help_data", false),
            ("/estimate", "<q>", "console_help_estimate", true),
        ],
    ),
    (
        "console_help_sec_agent",
        &[
            ("/folder", "", "console_help_folder", false),
            ("/run", "", "console_help_plan_run", false),
            ("/changes", "", "console_help_changes", false),
            ("/apply", "", "console_help_apply", false),
            ("/undo", "", "console_help_undo", false),
        ],
    ),
    (
        "console_help_sec_inspect",
        &[
            ("/check", "", "console_help_check", false),
            ("/models", "", "console_help_models", false),
            ("/quota", "", "console_help_quota", false),
            ("/usage", "", "console_help_usage", false),
            ("/brief", "", "console_help_brief", false),
            ("/memory", "", "console_help_memory", false),
            ("/list", "", "console_help_list", false),
            ("/show", "", "console_help_show", false),
        ],
    ),
    (
        "console_help_sec_ui",
        &[
            ("/help", "", "console_help_help", false),
            ("/setup", "", "console_help_setup", false),
            ("/lang", "", "console_help_lang", false),
            ("/clear", "", "console_help_clear", false),
            ("/exit", "", "console_help_exit", false),
        ],
    ),
];

pub const KEYS_HELP: &[(&str, &str)] = &[
    ("Shift+Tab", "console_key_mode"),
    ("/", "console_key_commands"),
    ("@", "console_key_mention"),
    ("Ctrl+Enter", "console_key_newline"),
    ("Esc", "console_key_esc"),
    ("Ctrl+C", "console_key_exit"),
];

#[expect(dead_code, reason = "used by console /mode command in the next step")]
pub fn mode_alias(raw: &str) -> &str {
    match raw {
        "agente" => "agent",
        "consilio" | "consejo" => "council",
        "auditoria" | "auditoría" => "audit",
        other => other,
    }
}

/// Closest match using Python `difflib.get_close_matches(word, possibilities, n=1, cutoff)` semantics.
#[cfg_attr(not(test), expect(dead_code, reason = "used by console unknown command and provider hints in the next step"))]
pub fn close_match<'a, I>(word: &str, candidates: I, cutoff: f64) -> Option<&'a str>
where
    I: IntoIterator<Item = &'a str>,
{
    let mut best: Option<(f64, &'a str)> = None;
    for candidate in candidates {
        let score = likeness(word, candidate);
        if score < cutoff {
            continue;
        }
        // Matches Python heapq.nlargest(1, [(score, x), ...]): higher score wins, ties broken by larger string.
        let better = match best {
            None => true,
            Some((prev_score, prev_word)) => score > prev_score || (score == prev_score && candidate > prev_word),
        };
        if better {
            best = Some((score, candidate));
        }
    }
    best.map(|(_, word)| word)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_match_suggests_misspelled_commands_and_providers() {
        let cmds = COMMANDS.iter().flat_map(|(_, group)| group.iter().map(|(cmd, ..)| *cmd));
        assert_eq!(close_match("/chek", cmds.clone(), 0.5), Some("/check"));
        assert_eq!(close_match("/zzzz", cmds, 0.5), None);
        assert_eq!(close_match("bgi", ["auto", "big", "small", "claude"], 0.4), Some("big"));
    }
}
