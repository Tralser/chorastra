//! Chorastra: the commands of the terminal, the console, and the server of the window.

mod agent;
mod api;
mod asked;
mod assets;
mod assistant;
mod atlas;
mod brief;
mod bring;
mod bundle;
mod chats;
mod clean;
mod clock;
mod code;
mod commands;
mod compaction;
mod compaction_run;
mod compare;
mod config;
mod connections;
mod console;
mod context;
mod copies;
mod db;
mod disk;
mod failures;
mod help;
mod json;
mod keeper;
mod knowledge;
mod map;
mod markdown;
mod memory;
mod messages;
mod outcome;
mod permissions;
mod place;
mod plan;
mod plans;
mod preferences;
mod program;
mod quality;
mod review;
mod seal;
mod send;
mod server;
mod session;
mod setup;
mod shorter;
mod skills;
mod source;
mod start;
mod statusline;
mod templates;
mod term;
mod text;
mod tui;
mod unicode_tables;
mod zip;

fn main() -> std::process::ExitCode {
    program::run()
}
