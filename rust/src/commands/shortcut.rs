//! A shortcut that opens the window of the app: `.lnk` on Windows, `.desktop` on Linux and `.command` on macOS. It never
//! replaces a file that is already there.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::messages::Texts;
use crate::outcome::{Answer, Stop};
use crate::place;
use crate::plans::program;
use crate::send::process::without_window;
use crate::send::quota::wait_for;
use crate::text::is_space;

const ICON: &[u8] = include_bytes!("../../assets/chorastra.ico");
const PATIENCE: Duration = Duration::from_secs(60);
const LINK: &str = "$ErrorActionPreference = 'Stop'; \
    [Console]::OutputEncoding = [Text.UTF8Encoding]::new(); \
    $s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:CHORASTRA_LINK); \
    $s.TargetPath = $env:CHORASTRA_TARGET; $s.Arguments = $env:CHORASTRA_WORDS; $s.WorkingDirectory = $env:CHORASTRA_FOLDER; \
    $s.IconLocation = $env:CHORASTRA_ICON + ',0'; $s.Description = $env:CHORASTRA_ABOUT; $s.Save()";
const DESKTOP: &str = "[Console]::OutputEncoding = [Text.UTF8Encoding]::new(); [Environment]::GetFolderPath('Desktop')";

/// Create the shortcut in a folder, or on the desktop.
pub fn create(folder: Option<&str>, home: &Path, texts: &Texts) -> Answer<PathBuf> {
    let failed = |error: std::io::Error| Stop::refuse(texts, "app_err_shortcut_failed", &[("detail", &error.to_string())]);
    let folder = match folder {
        Some(folder) => PathBuf::from(folder),
        None => desktop(),
    };
    let folder = std::path::absolute(folder).map_err(failed)?;
    if !folder.is_dir() {
        return Err(Stop::refuse(texts, "app_err_folder_missing", &[("folder", &folder.to_string_lossy())]));
    }
    let shortcut = folder.join(match env::consts::OS {
        "windows" => "Chorastra.lnk",
        "macos" => "Chorastra.command",
        _ => "chorastra.desktop",
    });
    if shortcut.exists() {
        return Err(Stop::refuse(texts, "app_err_shortcut_exists", &[("path", &shortcut.to_string_lossy())]));
    }
    let own = env::current_exe().map_err(failed)?;
    std::fs::create_dir_all(home).map_err(failed)?;
    if cfg!(windows) {
        let image = home.join("chorastra.ico");
        std::fs::write(&image, ICON).map_err(failed)?;
        let folder = place::work_dir(home);
        // The installer leaves a program next to this one that opens the window without a console.
        let quiet = own.ancestors().skip(1).take(2).map(|folder| folder.join("chorastra-app.exe")).find(|path| path.is_file());
        let words = if quiet.is_some() { "" } else { "app" };
        let mut command = Command::new("powershell");
        command.args(["-NoProfile", "-NonInteractive", "-Command", LINK]);
        command.env("CHORASTRA_LINK", &shortcut).env("CHORASTRA_TARGET", quiet.unwrap_or(own)).env("CHORASTRA_WORDS", words);
        command.env("CHORASTRA_FOLDER", folder).env("CHORASTRA_ICON", image).env("CHORASTRA_ABOUT", texts.get("classic_title"));
        without_window(&mut command);
        let output = command.output().map_err(failed)?;
        if !output.status.success() || !shortcut.exists() {
            let said = String::from_utf8_lossy(if output.stderr.is_empty() { &output.stdout } else { &output.stderr }).into_owned();
            let said: String = said.trim_matches(is_space).chars().take(300).collect();
            return Err(Stop::refuse(texts, "app_err_shortcut_failed", &[("detail", &said)]));
        }
        return Ok(shortcut);
    }
    let folder = place::work_dir(home).to_string_lossy().into_owned();
    let own = quoted(&own.to_string_lossy());
    let body = if cfg!(target_os = "macos") {
        format!("#!/bin/sh\ncd {} || exit 1\nexec {own} app\n", quoted(&folder))
    } else {
        let image = home.join("chorastra.png");
        std::fs::write(&image, largest(ICON).unwrap_or_default()).map_err(failed)?;
        format!(
            "[Desktop Entry]\nType=Application\nName=Chorastra\nComment={}\nExec={own} app\nPath={folder}\nIcon={}\nTerminal=false\n\
             Categories=Development;Utility;\n",
            texts.get("classic_title"),
            image.display()
        )
    };
    std::fs::write(&shortcut, body).map_err(failed)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&shortcut, std::fs::Permissions::from_mode(0o755)).map_err(failed)?;
    }
    Ok(shortcut)
}

/// The first picture of an icon, which is the largest one.
fn largest(icon: &[u8]) -> Option<&[u8]> {
    let field = |at: usize| Some(u32::from_le_bytes(icon.get(at..at + 4)?.try_into().ok()?) as usize);
    let (size, start) = (field(14)?, field(18)?);
    icon.get(start..start + size)
}

/// A word for a shell, between quotes when it needs them.
fn quoted(word: &str) -> String {
    let is_plain = |ch: char| ch.is_ascii_alphanumeric() || "@%+=:,./-_".contains(ch);
    if !word.is_empty() && word.chars().all(is_plain) { word.to_owned() } else { format!("'{}'", word.replace('\'', "'\"'\"'")) }
}

/// The desktop of the user, wherever they keep it.
fn desktop() -> PathBuf {
    let user = env::home_dir().unwrap_or_default();
    if cfg!(windows) {
        let mut command = Command::new(program("powershell").unwrap_or_else(|| "powershell".into()));
        command.args(["-NoProfile", "-NonInteractive", "-Command", DESKTOP]);
        without_window(&mut command);
        let said = wait_for(command, PATIENCE, true).map(|answer| answer.output.trim_matches(is_space).to_owned());
        return said.filter(|said| !said.is_empty()).map_or_else(|| user.join("Desktop"), PathBuf::from);
    }
    if cfg!(target_os = "linux") {
        if let Some(folder) = env::var_os("XDG_DESKTOP_DIR").filter(|folder| !folder.is_empty()) {
            return folder.into();
        }
        let known = std::fs::read(user.join(".config/user-dirs.dirs")).unwrap_or_default();
        let known = String::from_utf8_lossy(&known).into_owned();
        if let Some(folder) = known.lines().find_map(|line| line.strip_prefix("XDG_DESKTOP_DIR=")) {
            return folder.trim_matches(is_space).trim_matches('"').replace("$HOME", &user.to_string_lossy()).into();
        }
    }
    user.join("Desktop")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_for_a_shell_are_quoted_when_they_need_it() {
        assert_eq!(["/a/b-c", "/a b", "it's", ""].map(quoted), ["/a/b-c", "'/a b'", "'it'\"'\"'s'", "''"]);
    }

    #[test]
    fn the_icon_starts_with_its_largest_picture() {
        let picture = largest(ICON).unwrap();
        assert_eq!((&picture[..8], &picture[16..20]), (b"\x89PNG\r\n\x1a\n".as_slice(), 256u32.to_be_bytes().as_slice()));
        assert!(picture.ends_with(b"IEND\xaeB`\x82"));
    }
}
