//! Files that are replaced whole: whoever reads one finds what it had or the new content, never a part.

use std::fs::{File, OpenOptions, create_dir_all, remove_file, rename};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::server::socket::random;

/// Six hexadecimal digits that nobody else has.
pub fn unique() -> io::Result<String> {
    let mut bytes = [0; 3];
    random(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// A new file that only its owner can read. It goes away unless it is put in its place.
pub struct Draft(PathBuf);

impl Draft {
    pub fn new(folder: &Path, name: &str) -> io::Result<(Self, File)> {
        let path = folder.join(format!(".{name}.{}.tmp", unique()?));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(&path)?;
        Ok((Draft(path), file))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Windows only does it once the file is closed.
    pub fn place(self, path: &Path) -> io::Result<()> {
        patiently(|| rename(&self.0, path))
    }
}

impl Drop for Draft {
    fn drop(&mut self) {
        let _ = remove_file(&self.0);
    }
}

/// Write a file that only its owner can read, creating its folder.
pub fn replace(path: &Path, content: &[u8]) -> io::Result<()> {
    let folder = path.parent().unwrap_or(path);
    create_dir_all(folder)?;
    let (new, mut file) = Draft::new(folder, &path.file_name().unwrap_or_default().to_string_lossy())?;
    file.write_all(content)?;
    file.sync_all()?;
    drop(file);
    new.place(path)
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

/// Whether a file can be run as a program. Windows decides it by its name.
pub fn runs(path: &Path) -> bool {
    #[cfg(unix)]
    return std::fs::metadata(path).is_ok_and(|about| std::os::unix::fs::PermissionsExt::mode(&about.permissions()) & 0o111 != 0);
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

/// Let a file be run by whoever can read it, or by nobody.
pub fn let_run(path: &Path, runs: bool) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut about = std::fs::metadata(path)?.permissions();
        let mode = about.mode();
        about.set_mode(if runs { mode | (mode & 0o444) >> 2 } else { mode & !0o111 });
        std::fs::set_permissions(path, about)
    }
    #[cfg(not(unix))]
    {
        let _ = (path, runs);
        Ok(())
    }
}

/// Keep a folder of the data for its owner. Windows already does.
pub fn keep_private(folder: &Path) {
    #[cfg(unix)]
    let _ = std::fs::set_permissions(folder, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    #[cfg(not(unix))]
    let _ = folder;
}
