//! A native window for Chorastra: it draws its own pixels and reads the data folder with the program's own code, so there is no
//! page, no browser and no server behind it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[path = "../../native/src/acts.rs"]
mod acts;
#[path = "../../native/src/afar.rs"]
mod afar;
#[path = "../../native/src/agenda.rs"]
mod agenda;
#[path = "../../native/src/ahead.rs"]
mod ahead;
#[path = "../../native/src/browser.rs"]
mod browser;
#[path = "../../native/src/channel.rs"]
mod channel;
#[path = "../../native/src/composer.rs"]
mod composer;
#[path = "../../native/src/crafts.rs"]
mod crafts;
#[path = "../../native/src/data.rs"]
mod data;
#[path = "../../native/src/deals.rs"]
mod deals;
#[path = "../../native/src/ear.rs"]
mod ear;
#[path = "../../native/src/elsewhere.rs"]
mod elsewhere;
#[path = "../../native/src/groups.rs"]
mod groups;
#[path = "../../native/src/home.rs"]
mod home;
#[path = "../../native/src/icons.rs"]
mod icons;
#[path = "../../native/src/kept.rs"]
mod kept;
#[path = "../../native/src/kit.rs"]
mod kit;
#[path = "../../native/src/land.rs"]
mod land;
#[path = "../../native/src/look.rs"]
mod look;
#[path = "../../native/src/menus.rs"]
mod menus;
#[path = "../../native/src/natural.rs"]
mod natural;
#[path = "../../native/src/numerals.rs"]
mod numerals;
#[path = "../../native/src/pages.rs"]
mod pages;
#[path = "../../native/src/palette.rs"]
mod palette;
#[path = "../../native/src/phone.rs"]
mod phone;
#[path = "../../native/src/planning.rs"]
mod planning;
#[path = "../../native/src/programs.rs"]
mod programs;
#[path = "../../native/src/project.rs"]
mod project;
#[path = "../../native/src/prose.rs"]
mod prose;
#[path = "../../native/src/quotas.rs"]
mod quotas;
#[path = "../../native/src/reviews.rs"]
mod reviews;
#[path = "../../native/src/score.rs"]
mod score;
#[path = "../../native/src/seals.rs"]
mod seals;
#[path = "../../native/src/settings.rs"]
mod settings;
#[path = "../../native/src/song.rs"]
mod song;
#[path = "../../native/src/starters.rs"]
mod starters;
#[path = "../../native/src/system.rs"]
mod system;
#[path = "../../native/src/threads.rs"]
mod threads;
#[path = "../../native/src/tray.rs"]
mod tray;
#[path = "../../native/src/voice.rs"]
mod voice;
#[path = "../../native/src/window.rs"]
mod window;
#[path = "../../native/src/zero.rs"]
mod zero;

// The program itself, compiled again here while this is a test: it is not a library yet, and this screen uses little of it.
// This file is here, and the rest of the window in `native/`, so that these modules find their own files.
#[allow(dead_code, unused_imports)]
mod agent;
#[allow(dead_code, unused_imports)]
mod api;
#[allow(dead_code, unused_imports)]
mod asked;
#[allow(dead_code, unused_imports)]
mod assets;
#[allow(dead_code, unused_imports)]
mod assistant;
#[allow(dead_code, unused_imports)]
mod atlas;
#[allow(dead_code, unused_imports)]
mod brief;
#[allow(dead_code, unused_imports)]
mod bring;
mod bundle;
#[allow(dead_code, unused_imports)]
mod chats;
#[allow(dead_code, unused_imports)]
mod clean;
#[allow(dead_code, unused_imports)]
mod clock;
#[allow(dead_code, unused_imports)]
mod code;
#[allow(dead_code, unused_imports)]
mod commands;
#[allow(dead_code, unused_imports)]
mod compaction;
#[allow(dead_code, unused_imports)]
mod compaction_run;
#[allow(dead_code, unused_imports)]
mod compare;
#[allow(dead_code, unused_imports)]
mod config;
#[allow(dead_code, unused_imports)]
mod connections;
#[allow(dead_code, unused_imports)]
mod console;
#[allow(dead_code, unused_imports)]
mod context;
#[allow(dead_code, unused_imports)]
mod copies;
#[allow(dead_code, unused_imports)]
mod db;
#[allow(dead_code, unused_imports)]
mod disk;
#[allow(dead_code, unused_imports)]
mod failures;
#[allow(dead_code, unused_imports)]
mod help;
#[allow(dead_code, unused_imports)]
mod json;
#[allow(dead_code, unused_imports)]
mod keeper;
#[allow(dead_code, unused_imports)]
mod knowledge;
#[allow(dead_code, unused_imports)]
mod map;
#[allow(dead_code, unused_imports)]
mod markdown;
#[allow(dead_code, unused_imports)]
mod memory;
#[allow(dead_code, unused_imports)]
mod messages;
#[allow(dead_code, unused_imports)]
mod outcome;
#[allow(dead_code, unused_imports)]
mod permissions;
#[allow(dead_code, unused_imports)]
mod place;
#[allow(dead_code, unused_imports)]
mod plan;
#[allow(dead_code, unused_imports)]
mod plans;
#[allow(dead_code, unused_imports)]
mod preferences;
#[allow(dead_code, unused_imports)]
mod program;
#[allow(dead_code, unused_imports)]
mod quality;
#[allow(dead_code, unused_imports)]
mod review;
#[allow(dead_code, unused_imports)]
mod seal;
#[allow(dead_code, unused_imports)]
mod send;
#[allow(dead_code, unused_imports)]
mod server;
#[allow(dead_code, unused_imports)]
mod session;
#[allow(dead_code, unused_imports)]
mod setup;
#[allow(dead_code, unused_imports)]
mod shorter;
#[allow(dead_code, unused_imports)]
mod skills;
#[allow(dead_code, unused_imports)]
mod source;
#[allow(dead_code, unused_imports)]
mod start;
#[allow(dead_code, unused_imports)]
mod statusline;
#[allow(dead_code, unused_imports)]
mod templates;
#[allow(dead_code, unused_imports)]
mod term;
#[allow(dead_code, unused_imports)]
mod text;
#[allow(dead_code, unused_imports)]
mod tui;
#[allow(dead_code, unused_imports)]
mod unicode_tables;
#[allow(dead_code, unused_imports)]
mod zip;

/// With arguments it is the program itself: a question that the window sends goes on in a process of its own.
fn main() -> std::process::ExitCode {
    if std::env::args_os().skip(1).eq([send::lookup::ARGUMENT]) {
        return pages::run();
    }
    if std::env::args_os().len() > 1 {
        return program::run();
    }
    if window::open().is_ok() { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE }
}
