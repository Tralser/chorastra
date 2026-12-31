//! `chorastra ui`, the server of the page, and `chorastra app`, a window of its own.
//!
//! The window is the native one when it is next to this program. Without it, or when a port is asked for, it is a browser of
//! the Chromium family without its bars and with its own profile, so it shares nothing with the browser of the user. Its
//! server ends when the window closes.

use std::io::{Write, stderr, stdout};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::time::Duration;

use super::given::Given;
use super::{print, shortcut};
use crate::config;
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::place;
use crate::plans::program;
use crate::send::process::without_window;
use crate::server::{FORBIDDEN_PORT, Server};
use crate::term::{Theme, Tone};
use crate::text::{is_space, parse_py_int};

const DEFAULT_PORT: u16 = 18_800;
const WINDOW_SIZE: &str = "--window-size=1440,900";

/// `chorastra ui`: the server alone, and the usual browser with it if they ask for it.
pub fn ui(args: &[&str], home: &Path) -> Answer<ExitCode> {
    let given = Given::parse(args, 0..=0, &[("--port", "port", true), ("--open", "open", false)]).or_unexpected()?;
    start(home, given.one("port"), None, given.has("open"))
}

/// `chorastra app`: the native window, or the server with a window of its own, or a shortcut that opens either.
pub fn app(args: &[&str], home: &Path, plain: bool) -> Answer<ExitCode> {
    let known = [("--port", "port", true), ("--shortcut", "shortcut", true), ("--acceso-directo", "shortcut", true)];
    let given = Given::parse(args, 0..=0, &known).or_unexpected()?;
    let texts = Texts::of(config::language(home));
    if let Some(folder) = given.one_or("shortcut", "") {
        let made = match shortcut::create(Some(folder).filter(|folder| !folder.is_empty()), home, texts) {
            Ok(made) => made,
            Err(stop) => return Ok(complain(&stop.why(texts))),
        };
        let theme = Theme::for_stdout(plain);
        let mut out = vec![theme.header(texts.get("cli_app_title"), ""), String::new()];
        out.extend(theme.summary(&texts.with("cli_shortcut_created", &[("path", &made.to_string_lossy())]), Tone::Cyan));
        return Ok(print(&out.join("\n")));
    }
    if given.one("port").is_none() && std::env::current_exe().is_ok_and(|own| native(&own, home)) {
        return Ok(ExitCode::SUCCESS);
    }
    let Some(browser) = browser() else { return Ok(complain(texts.get("app_err_no_edge"))) };
    start(home, given.one("port"), Some(browser), false)
}

/// Open the native window that is next to this program, and wait until it closes. It says whether there was one that could open:
/// a computer without OpenGL still has the page.
fn native(own: &Path, home: &Path) -> bool {
    let window = own.with_file_name(format!("chorastra-native{}", std::env::consts::EXE_SUFFIX));
    if !window.is_file() {
        return false;
    }
    let mut command = Command::new(window);
    command.env("CHORASTRA_HOME", home).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    without_window(&mut command);
    command.status().is_ok_and(|ended| ended.code() != Some(1))
}

/// Start the server, and the window if there is a browser for it.
fn start(home: &Path, port: Option<&str>, browser: Option<PathBuf>, opens: bool) -> Answer<ExitCode> {
    let home = std::path::absolute(home).or_unexpected()?;
    let texts = Texts::of(config::language(&home));
    let asked = port.map_or(Some(DEFAULT_PORT.into()), parse_py_int);
    let Some(port) = asked.and_then(|port| u16::try_from(port).ok()) else {
        let shown = port.unwrap_or_default().trim_matches(is_space);
        return Err(Stop::refuse(texts, "err_invalid_field", &[("field", "port"), ("value", shown)]));
    };
    if port == FORBIDDEN_PORT {
        return Ok(complain(&texts.with("err_port", &[("port", &port.to_string())])));
    }
    let root = place::checkout();
    let (listener, server) = match Server::open(root.as_deref(), &home, port) {
        Ok(open) => open,
        Err(error) => {
            return Ok(complain(&texts.with("app_err_port_busy", &[("port", &port.to_string()), ("error", &error.to_string())])));
        }
    };
    let address = server.address().or_unexpected()?;
    let Some(browser) = browser else {
        say(&texts.with("ui_server_listening", &[("url", &address)]));
        if opens {
            open(&address);
        }
        server.serve(&listener);
        return Ok(ExitCode::SUCCESS);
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
    // The browser may leave a process behind: with the outputs of this one, whoever reads them would wait for it.
    window.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    without_window(&mut window);
    let mut window = match window.spawn() {
        Ok(child) => child,
        Err(error) => {
            server.stop();
            return Ok(complain(&error.to_string()));
        }
    };
    say(&texts.with("app_window_opened", &[("profile", &profile.display().to_string())]));
    let _ = window.wait();
    // Another process of the same profile may hold the window; this file exists while it does.
    while cfg!(windows) && profile.join("lockfile").exists() {
        std::thread::sleep(Duration::from_secs(1));
    }
    server.stop();
    Ok(ExitCode::SUCCESS)
}

fn say(text: &str) {
    let mut out = stdout().lock();
    let _ = writeln!(out, "{text}").and_then(|()| out.flush());
}

/// Say what is wrong without any adornment: the program that opens the window shows it in a message.
fn complain(text: &str) -> ExitCode {
    let mut err = stderr().lock();
    let _ = writeln!(err, "{text}").and_then(|()| err.flush());
    ExitCode::from(1)
}

/// Open an address in the browser that `BROWSER` names, or in the usual one.
pub fn open(address: &str) {
    let named = std::env::var_os("BROWSER").filter(|named| !named.is_empty());
    let mut command = match named {
        Some(named) => Command::new(named),
        None if cfg!(windows) => {
            let mut command = Command::new("rundll32");
            command.arg("url.dll,FileProtocolHandler");
            command
        }
        None => Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" }),
    };
    command.arg(address).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    without_window(&mut command);
    let _ = command.spawn();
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
