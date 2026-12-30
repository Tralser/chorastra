//! The server of a local model that the user asked to start on demand, with the script and the Python of the user.

#[cfg(windows)]
mod job;

use std::path::Path;

use super::local::is_up;
use crate::outcome::{Answer, Stop};

#[cfg(windows)]
pub use job::Served;
/// Only Windows starts them.
#[cfg(not(windows))]
pub enum Served {}

/// Start a configured local server, only on Windows, if it is not already answering.
pub fn ensure_up(home: &Path, name: &str, url: &str, style: &str, script: &Path, profile: &str) -> Answer<Option<Served>> {
    if is_up(url, style) {
        return Ok(None);
    }
    if cfg!(not(windows)) {
        return Err(Stop::install(home, "err_launcher_windows", &[]));
    }
    if !script.is_file() {
        return Err(Stop::install(home, "err_launcher_offline", &[("name", name)]));
    }
    #[cfg(windows)]
    return job::start(home, name, url, style, script, profile).map(Some);
    #[cfg(not(windows))]
    unreachable!("nothing starts {profile} here")
}
