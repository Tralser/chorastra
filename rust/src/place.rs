//! Where this program is, and which one it is.

use std::env;
use std::path::{Path, PathBuf};

/// The source checkout this program was built in, if it still runs from there.
pub fn checkout() -> Option<PathBuf> {
    let program = env::current_exe().ok()?;
    let root = program.ancestors().find(|dir| dir.join("pyproject.toml").is_file() && dir.join("chorastra").is_dir())?;
    Some(root.to_path_buf())
}

/// Where the commands of the server run. Alone it is the data folder: a process that stays in the folder of the program
/// would keep it from being updated or removed.
pub fn work_dir(home: &Path) -> PathBuf {
    checkout().unwrap_or_else(|| home.to_path_buf())
}

/// The version compiled from `rust/Cargo.toml` (tested to match `pyproject.toml`).
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
