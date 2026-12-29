//! Windowless Windows launcher for Chorastra's desktop app.
//!
//! Keeps `chorastra.exe` as a normal console executable (colors, prompts, Ctrl+C, pipes and exit codes in terminals)
//! while desktop and Start Menu shortcuts launch `chorastra-app.exe` (`windows_subsystem = "windows"`) with zero
//! console window flashes. Any startup failure is shown in a native message box instead of failing silently.

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

const CLI_NAME: &str = if cfg!(windows) { "chorastra.exe" } else { "chorastra" };

fn main() -> ExitCode {
    let extra: Vec<OsString> = env::args_os().skip(1).collect();
    let Ok(launcher) = env::current_exe() else {
        alert(&missing_cli_message(None));
        return ExitCode::from(1);
    };
    let Some(cli) = find_cli(&launcher) else {
        alert(&missing_cli_message(launcher.parent()));
        return ExitCode::from(1);
    };
    let mut command = Command::new(&cli);
    command.args(spawn_args(&extra)).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    hide_console(&mut command);
    match command.output() {
        Ok(output) if output.status.success() => ExitCode::SUCCESS,
        Ok(output) => {
            let code = output.status.code().unwrap_or(1);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            alert(&extract_error(&stderr, &stdout, code, is_spanish()));
            ExitCode::from(u8::try_from(code).unwrap_or(1))
        }
        Err(error) => {
            alert(&spawn_error_message(&cli, &error.to_string(), is_spanish()));
            ExitCode::from(1)
        }
    }
}

/// Locate the sibling `chorastra` CLI executable: first under `bin/` (installed layout), then beside the launcher.
fn find_cli(launcher: &Path) -> Option<PathBuf> {
    let dir = launcher.parent()?;
    [dir.join("bin").join(CLI_NAME), dir.join(CLI_NAME)].into_iter().find(|candidate| candidate.is_file())
}

/// Arguments forwarded to the CLI so startup failures print clean plain text suitable for a dialog.
fn spawn_args(extra: &[OsString]) -> Vec<OsString> {
    let mut args = Vec::with_capacity(extra.len() + 2);
    args.push(OsString::from("--plain"));
    args.push(OsString::from("app"));
    args.extend(extra.iter().cloned());
    args
}

/// Extract a human-readable error message from the child process output.
fn extract_error(stderr: &str, stdout: &str, code: i32, spanish: bool) -> String {
    let pick = |raw: &str| {
        let cleaned = raw.replace("\r\n", "\n");
        let text = cleaned.trim();
        (!text.is_empty()).then(|| text.chars().take(1500).collect::<String>())
    };
    if let Some(msg) = pick(stderr).or_else(|| pick(stdout)) {
        return msg;
    }
    if spanish {
        format!("Chorastra no pudo abrir la ventana (código {code}).")
    } else {
        format!("Chorastra could not open the app window (exit code {code}).")
    }
}

fn missing_cli_message(dir: Option<&Path>) -> String {
    let where_str = dir.map(|p| p.display().to_string()).unwrap_or_default();
    if is_spanish() {
        format!("No se encontró {CLI_NAME} junto al lanzador ({where_str}). Vuelve a instalar Chorastra.")
    } else {
        format!("Could not find {CLI_NAME} next to the launcher ({where_str}). Please reinstall Chorastra.")
    }
}

fn spawn_error_message(cli: &Path, detail: &str, spanish: bool) -> String {
    if spanish {
        format!("No se pudo iniciar {} ({detail}).", cli.display())
    } else {
        format!("Could not start {} ({detail}).", cli.display())
    }
}

#[cfg(windows)]
fn hide_console(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console(_command: &mut Command) {}

#[cfg(windows)]
fn is_spanish() -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultLocaleName(name: *mut u16, size: i32) -> i32;
    }
    let mut name = [0u16; 85];
    // SAFETY: `name` holds 85 UTF-16 code units, matching the length passed to `GetUserDefaultLocaleName`.
    let len = unsafe { GetUserDefaultLocaleName(name.as_mut_ptr(), name.len() as i32) };
    String::from_utf16_lossy(&name[..(len.max(1) - 1) as usize]).to_ascii_lowercase().starts_with("es")
}

#[cfg(not(windows))]
fn is_spanish() -> bool {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .filter_map(|key| env::var(key).ok())
        .find(|value| !value.is_empty())
        .is_some_and(|value| value.to_ascii_lowercase().starts_with("es"))
}

#[cfg(windows)]
fn alert(message: &str) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(hwnd: *mut std::ffi::c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }
    const MB_OK_ERROR: u32 = 0x0000_0010;
    let wide = |text: &str| OsStr::new(text).encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let body = wide(message);
    let title = wide("Chorastra");
    // SAFETY: both buffers are valid NUL-terminated UTF-16 strings for the duration of the modal dialog call.
    unsafe {
        MessageBoxW(ptr::null_mut(), body.as_ptr(), title.as_ptr(), MB_OK_ERROR);
    }
}

#[cfg(not(windows))]
fn alert(message: &str) {
    eprintln!("Chorastra: {message}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = env::temp_dir().join(format!("chorastra-app-test-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn find_cli_prefers_bin_folder_then_sibling() {
        let dir = temp_dir("layout");
        let launcher = dir.join("chorastra-app.exe");
        assert_eq!(find_cli(&launcher), None);

        let sibling = dir.join(CLI_NAME);
        fs::write(&sibling, b"").unwrap();
        assert_eq!(find_cli(&launcher), Some(sibling.clone()));

        let bin_cli = dir.join("bin").join(CLI_NAME);
        fs::create_dir_all(bin_cli.parent().unwrap()).unwrap();
        fs::write(&bin_cli, b"").unwrap();
        assert_eq!(find_cli(&launcher), Some(bin_cli));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_error_prefers_stderr_then_stdout_then_localized_fallback() {
        assert_eq!(extract_error("  port busy\r\n", "ignored", 1, false), "port busy");
        assert_eq!(extract_error("   ", "stdout reason", 1, false), "stdout reason");
        assert!(extract_error("", "", 2, false).contains("exit code 2"));
        assert!(extract_error("", "", 2, true).contains("código 2"));
    }

    #[test]
    fn spawn_args_passes_plain_app_and_extra_flags() {
        let args = spawn_args(&[OsString::from("--port"), OsString::from("19000")]);
        assert_eq!(args, vec![OsString::from("--plain"), OsString::from("app"), OsString::from("--port"), OsString::from("19000")]);
    }
}
