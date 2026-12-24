//! Files that are replaced whole: whoever reads one finds what it had or the new content, never a part.

use std::fs::{OpenOptions, create_dir_all, remove_file, rename};
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use crate::server::socket::random;

/// Six hexadecimal digits that nobody else has.
pub fn unique() -> io::Result<String> {
    let mut bytes = [0; 3];
    random(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Write a file that only its owner can read, creating its folder.
pub fn replace(path: &Path, content: &[u8]) -> io::Result<()> {
    let folder = path.parent().unwrap_or(path);
    create_dir_all(folder)?;
    let new = folder.join(format!(".{}.{}.tmp", path.file_name().unwrap_or_default().to_string_lossy(), unique()?));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options.open(&new).and_then(|mut file| file.write_all(content).and_then(|()| file.sync_all()));
    let placed = written.and_then(|()| patiently(|| rename(&new, path)));
    if placed.is_err() {
        let _ = remove_file(&new);
    }
    placed
}

/// On Windows an antivirus, an indexer or a program that has just finished may hold a file for a moment.
pub fn patiently(mut work: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    for pause in if cfg!(windows) { [10, 30, 100, 300, 600, 1500].as_slice() } else { &[] } {
        match work() {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => std::thread::sleep(Duration::from_millis(*pause)),
            result => return result,
        }
    }
    work()
}

/// Keep a folder of the data for its owner. Windows already does.
pub fn keep_private(folder: &Path) {
    #[cfg(unix)]
    let _ = std::fs::set_permissions(folder, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    #[cfg(not(unix))]
    let _ = folder;
}
