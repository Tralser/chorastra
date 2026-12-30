//! Where this program is, and which one it is.

use std::env;
use std::path::{Path, PathBuf};

/// The source checkout that this program is in, if it runs from one.
pub fn checkout() -> Option<PathBuf> {
    let program = env::current_exe().ok()?;
    let root = program.ancestors().find(|dir| dir.join("rust/Cargo.toml").is_file() && dir.join("rust/assets").is_dir())?;
    Some(root.to_path_buf())
}

/// Where the commands of the server run. Alone it is the data folder: a process that stays in the folder of the program
/// would keep it from being updated or removed.
pub fn work_dir(home: &Path) -> PathBuf {
    checkout().unwrap_or_else(|| home.to_path_buf())
}

/// The program that runs the commands of a window. The native window prefers the one next to it, which has a console to share
/// with the clients that it starts: without one, Windows opens a new console for each.
pub fn program() -> Option<PathBuf> {
    let own = env::current_exe().ok()?;
    let beside = own.with_file_name(format!("chorastra{}", env::consts::EXE_SUFFIX));
    let is_native = own.file_stem().is_some_and(|name| name == "chorastra-native");
    Some(if is_native && beside.is_file() { beside } else { own })
}

/// The version of `rust/Cargo.toml`.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
