//! `chorastra ui`, the server of the window, and `chorastra app`, the same with a window of its own.
//!
//! The window is a browser of the Chromium family without its bars and with its own profile, so it shares nothing with
//! the browser of the user. The server ends when the window closes.

use std::io::{Write, stdout};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::time::Duration;

use crate::config;
use crate::engine;
use crate::messages::Texts;
use crate::plans::program;
use crate::server::worker::without_window;
use crate::server::{FORBIDDEN_PORT, Server};

const DEFAULT_PORT: u16 = 18_800;
const WINDOW_SIZE: &str = "--window-size=1440,900";

/// The port in the arguments. Nothing for any other argument, or for a port that cannot be used.
pub fn port(args: &[&str]) -> Option<u16> {
    let port = match args {
        [] => DEFAULT_PORT,
        ["--port", port] if port.bytes().all(|b| b.is_ascii_digit()) => port.parse().ok()?,
        _ => return None,
    };
    (port != FORBIDDEN_PORT).then_some(port)
}

/// Nothing when it cannot start: the engine tries the same and explains why.
pub fn run(with_window: bool, port: u16) -> Option<ExitCode> {
    let root = engine::package_root()
        .and_then(|root| std::path::absolute(root).ok())
        .filter(|root| root.join("chorastra").join("ui_v2.html").is_file());
    let home = std::path::absolute(config::home()).ok()?;
    let browser = if with_window { Some(browser()?) } else { None };
    let (listener, server) = Server::open(root.as_deref(), &home, port).ok()?;
    let address = server.address().ok()?;
    let texts = Texts::of(config::language(&home));
    let Some(browser) = browser else {
        say(&texts.with("ui_server_listening", &[("url", &address)]));
        server.serve(&listener);
        return Some(ExitCode::SUCCESS);
    };
    let serving = Arc::clone(&server);
    std::thread::spawn(move || serving.serve(&listener));
    let profile = home.join("app-edge");
    let mut window = Command::new(browser);
    window.arg(format!("--app={address}")).arg(format!("--user-data-dir={}", profile.display()));
    window.args(["--no-first-run", "--no-default-browser-check", "--disable-sync"]);
    if !profile.exists() {
        window.arg(WINDOW_SIZE); // later the browser remembers the size the user chose
    }
    without_window(&mut window);
    let mut window = window.spawn().ok()?;
    say(&texts.with("app_window_opened", &[("profile", &profile.display().to_string())]));
    let _ = window.wait();
    // Another process of the same profile may hold the window; this file exists while it does.
    while cfg!(windows) && profile.join("lockfile").exists() {
        std::thread::sleep(Duration::from_secs(1));
    }
    server.stop();
    Some(ExitCode::SUCCESS)
}

fn say(text: &str) {
    let mut out = stdout().lock();
    let _ = writeln!(out, "{text}").and_then(|()| out.flush());
}

fn browser() -> Option<PathBuf> {
    let known: &[&str] = if cfg!(windows) {
        &[
            "Microsoft/Edge/Application/msedge.exe",
            "Google/Chrome/Application/chrome.exe",
            "BraveSoftware/Brave-Browser/Application/brave.exe",
            "Chromium/Application/chrome.exe",
        ]
    } else if cfg!(target_os = "macos") {
        &["Microsoft Edge", "Google Chrome", "Brave Browser", "Chromium"]
    } else {
        &[]
    };
    let in_folders = |file: &str, folders: &[PathBuf]| folders.iter().map(|folder| folder.join(file)).find(|path| path.is_file());
    if let Some(edge) = program("msedge") {
        return Some(edge);
    }
    if cfg!(windows) {
        let folders: Vec<PathBuf> =
            ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"].iter().filter_map(std::env::var_os).map(PathBuf::from).collect();
        return known
            .iter()
            .find_map(|file| in_folders(file, &folders))
            .or_else(|| ["chrome", "brave", "chromium"].into_iter().find_map(program));
    }
    let folders = [Path::new("/Applications").to_path_buf(), std::env::home_dir().unwrap_or_default().join("Applications")];
    let bundled = known.iter().find_map(|name| in_folders(&format!("{name}.app/Contents/MacOS/{name}"), &folders));
    let names = [
        "microsoft-edge",
        "microsoft-edge-stable",
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "brave-browser",
        "brave",
    ];
    bundled.or_else(|| names.into_iter().find_map(program))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_usable_port_starts_here() {
        assert_eq!((port(&[]), port(&["--port", "0"]), port(&["--port", "18801"])), (Some(18_800), Some(0), Some(18_801)));
        for args in
            [&["--port", "8080"][..], &["--port", "-1"], &["--port", "70000"], &["--port", ""], &["--port"], &["--open"], &["--shortcut"]]
        {
            assert_eq!(port(args), None, "{args:?}");
        }
    }
}
