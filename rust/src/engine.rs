//! The Python engine: where it is, and how to hand a request over to it.

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// The source checkout this program was built in, if it still runs from there.
pub fn checkout() -> Option<PathBuf> {
    let program = env::current_exe().ok()?;
    let root = program.ancestors().find(|dir| dir.join("pyproject.toml").is_file() && dir.join("chorastra").is_dir())?;
    Some(root.to_path_buf())
}

/// The folder that contains the `chorastra` Python package.
pub fn package_root() -> Option<PathBuf> {
    match env::var_os("CHORASTRA_ENGINE") {
        Some(dir) if !dir.is_empty() => Some(PathBuf::from(dir)),
        _ => checkout(),
    }
}

/// An existing working directory for server-launched commands and repo-optional checks.
pub fn work_dir(home: &Path) -> PathBuf {
    package_root()
        .filter(|dir| dir.is_dir())
        .or_else(|| env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)).filter(|dir| dir.is_dir()))
        .or_else(|| env::current_dir().ok().filter(|dir| dir.is_dir()))
        .unwrap_or_else(|| home.to_path_buf())
}

/// The version compiled from `rust/Cargo.toml` (tested to match `pyproject.toml`).
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// The interpreter that runs the engine.
pub fn python() -> OsString {
    env::var_os("CHORASTRA_PYTHON").filter(|p| !p.is_empty()).unwrap_or_else(|| if cfg!(windows) { "python" } else { "python3" }.into())
}

fn with_package(path: &Path) -> OsString {
    let mut dirs = vec![path.to_path_buf()];
    if let Some(present) = env::var_os("PYTHONPATH") {
        dirs.extend(env::split_paths(&present).filter(|p| !p.as_os_str().is_empty()));
    }
    env::join_paths(dirs).unwrap_or_else(|_| path.into())
}

/// Python, ready to run a module of the package.
pub fn python_command(package_root: &Path) -> Command {
    let mut command = Command::new(python());
    command.env("PYTHONPATH", with_package(package_root));
    command
}

/// Run the request in Python with the same input, output and exit code.
/// Without a Python engine, prints a catalogued refusal in the configured language and exits with code 2.
pub fn hand_over(args: &[OsString]) -> ExitCode {
    let plain = args.iter().take_while(|arg| *arg != "--").any(|arg| *arg == "--plain");
    let Some(root) = package_root() else {
        return missing_engine(plain);
    };
    let mut command = python_command(&root);
    command.args(["-B", "-m", "chorastra"]).args(args);
    launch(command, plain)
}

/// Run a module of the engine for one part of the work, and return its numeric exit status.
pub fn run_code(module: &str, args: &[String]) -> u8 {
    let plain = args.iter().take_while(|arg| arg.as_str() != "--").any(|arg| arg == "--plain");
    let Some(root) = package_root() else {
        let _ = missing_engine(plain);
        return 2;
    };
    let mut command = python_command(&root);
    match command.args(["-B", "-m", module]).args(args).status() {
        Ok(status) => status.code().and_then(|code| u8::try_from(code).ok()).unwrap_or(1),
        Err(_) => {
            let _ = missing_engine(plain);
            2
        }
    }
}

#[cfg(unix)]
fn launch(mut command: Command, plain: bool) -> ExitCode {
    use std::os::unix::process::CommandExt;
    let _ = command.exec();
    missing_engine(plain)
}

#[cfg(windows)]
fn launch(mut command: Command, plain: bool) -> ExitCode {
    // Ctrl+C reaches both programs. The engine decides what it means; this one waits for its answer.
    unsafe extern "system" fn keep_waiting(_event: u32) -> i32 {
        1
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(handler: Option<unsafe extern "system" fn(u32) -> i32>, add: i32) -> i32;
    }
    // SAFETY: the handler is a plain function that lives as long as the program and touches no shared state.
    unsafe { SetConsoleCtrlHandler(Some(keep_waiting), 1) };
    match command.status() {
        // Exit codes above 255 are Windows errors of the engine; any of them means failure.
        Ok(status) => ExitCode::from(u8::try_from(status.code().unwrap_or(1)).unwrap_or(1)),
        Err(_) => missing_engine(plain),
    }
}

fn missing_engine(plain: bool) -> ExitCode {
    let home = crate::config::home();
    let texts = crate::messages::Texts::of(crate::config::language(&home));
    crate::commands::refuse(texts.get("err_python_engine_missing"), texts, plain)
}
