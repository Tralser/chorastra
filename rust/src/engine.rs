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

/// The version that the source declares.
pub fn version() -> Option<String> {
    let project = std::fs::read_to_string(package_root()?.join("pyproject.toml")).ok()?;
    let table = project.split_once("[project]")?.1.split("\n[").next()?.to_owned();
    let field = |name: &str| {
        table.lines().find_map(|line| Some(line.strip_prefix(name)?.trim().strip_prefix('=')?.trim().trim_matches('"').to_owned()))
    };
    field("version").filter(|_| field("name").as_deref() == Some("chorastra"))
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

/// Python, ready to run the engine.
pub fn command() -> Command {
    package_root().map_or_else(|| Command::new(python()), |root| python_command(&root))
}

/// Run the request in Python with the same input, output and exit code.
pub fn hand_over(args: &[OsString]) -> ExitCode {
    let mut command = command();
    command.args(["-B", "-m", "chorastra"]).args(args);
    launch(command)
}

/// Run a module of the engine for one part of the work, and return its numeric exit status.
pub fn run_code(module: &str, args: &[String]) -> u8 {
    let mut command = command();
    match command.args(["-B", "-m", module]).args(args).status() {
        Ok(status) => status.code().and_then(|code| u8::try_from(code).ok()).unwrap_or(1),
        Err(error) => {
            let _ = failed(error);
            1
        }
    }
}

/// Run a module of the engine for one part of the work, and come back.
pub fn run(module: &str, args: &[String]) -> ExitCode {
    ExitCode::from(run_code(module, args))
}

#[cfg(unix)]
fn launch(mut command: Command) -> ExitCode {
    use std::os::unix::process::CommandExt;
    failed(command.exec())
}

#[cfg(windows)]
fn launch(mut command: Command) -> ExitCode {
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
        Err(error) => failed(error),
    }
}

fn failed(error: std::io::Error) -> ExitCode {
    eprintln!("Chorastra: Python could not start ({error}).");
    ExitCode::from(1)
}
