//! What a part of the window needs and is not in it: an engine and a model that are downloaded the first time that somebody wants
//! them. Each one is the exact file that was tried, and only what is needed of it is kept.

use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sha2::{Digest as _, Sha256};

use crate::disk::patiently;
use crate::send::process::without_window;

/// Something that is downloaded, and what is kept of it.
#[derive(Clone, Copy)]
pub struct Part {
    pub name: &'static str,
    pub url: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
    /// The folder of the files inside it, and how many folders that is.
    pub inside: (&'static str, usize),
    pub files: &'static [&'static str],
    /// Where they go.
    pub to: &'static str,
}

/// Where the files of a model go.
pub const MODEL: &str = "model";

/// What runs the models of speech. Each one says which of its programs it needs.
pub const ENGINE: Part = Part {
    name: "engine.tar.bz2",
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.4/sherpa-onnx-v2.0.4-win-x64-shared-MT-Release.tar.bz2",
    bytes: 33_731_595,
    sha256: "111d4a471e049b65137bef589837f4fdcab4d4732cc4e4a7f2412f16063d41bc",
    inside: ("sherpa-onnx-v2.0.4-win-x64-shared-MT-Release/bin", 2),
    files: &[],
    to: "",
};

/// All that one of them needs.
pub struct Kit {
    /// Its folder, inside the one of the data.
    pub folder: &'static str,
    pub parts: &'static [Part],
    /// The room that it takes once it is here.
    pub needs: u64,
}

impl Kit {
    /// How much is downloaded.
    pub fn weight(&self) -> u64 {
        self.parts.iter().map(|part| part.bytes).sum()
    }

    pub fn place(&self, home: &Path) -> PathBuf {
        home.join(self.folder)
    }

    pub fn is_ready(&self, home: &Path) -> bool {
        self.place(home).join(MODEL).is_dir()
    }

    /// Take it away from this computer.
    pub fn forget(&self, home: &Path) -> Result<(), &'static str> {
        fs::remove_dir_all(self.place(home)).map_err(|_| "kit_not_saved")
    }

    /// Bring it, telling how much of it is here, from 0 to 1. What was already downloaded another time is kept. It gives false when
    /// the user leaves it.
    pub fn fetch(&self, home: &Path, tell: &dyn Fn(f32), is_left: &dyn Fn() -> bool) -> Result<bool, &'static str> {
        let new = home.join(format!("{}.new", self.folder));
        fs::create_dir_all(&new).map_err(|_| "kit_not_saved")?;
        let mut before = 0;
        for part in self.parts {
            if !download(part, &new, &|here| tell((before + here) as f32 / self.weight() as f32), is_left)? {
                return Ok(false);
            }
            before += part.bytes;
        }
        tell(1.0);
        for part in self.parts {
            unpack(part, &new).map_err(|_| "kit_not_saved")?;
        }
        for part in self.parts {
            let _ = fs::remove_file(new.join(part.name));
        }
        // An antivirus may still be looking at what is new.
        patiently(|| fs::rename(&new, self.place(home))).map(|()| true).map_err(|_| "kit_not_saved")
    }
}

/// A program of the system, and never another one with its name.
fn tool(name: &str) -> Command {
    let path = match std::env::var_os("SystemRoot").filter(|_| cfg!(windows)) {
        Some(root) => Path::new(&root).join("System32").join(format!("{name}.exe")),
        None => name.into(),
    };
    let mut command = Command::new(path);
    without_window(&mut command);
    command.stdin(Stdio::null()).stderr(Stdio::null());
    command
}

/// Download one of the parts, or the rest of it. It gives false when the user leaves it.
fn download(part: &Part, to: &Path, tell: &dyn Fn(u64), is_left: &dyn Fn() -> bool) -> Result<bool, &'static str> {
    let path = to.join(part.name);
    let mut here = fs::metadata(&path).map_or(0, |file| file.len());
    if here < part.bytes {
        let mut command = tool("curl");
        command.args(["--fail", "--location", "--silent", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "20"]);
        command.args(["--speed-limit", "1", "--speed-time", "30", "--continue-at", &here.to_string(), "--output", "-", part.url]);
        // It gives what it downloads to this program, so it ends with it.
        let mut curl = command.stdout(Stdio::piped()).spawn().map_err(|_| "kit_cut")?;
        let mut file = File::options().create(true).append(true).open(&path).map_err(|_| "kit_not_saved")?;
        let mut piece = vec![0; 1 << 16];
        let mut trouble = None;
        while let Some(size) = curl.stdout.as_mut().and_then(|out| out.read(&mut piece).ok()).filter(|size| *size > 0) {
            if is_left() || here + size as u64 > part.bytes {
                break;
            }
            if file.write_all(&piece[..size]).is_err() {
                trouble = Some("kit_not_saved");
                break;
            }
            here += size as u64;
            tell(here);
        }
        let _ = curl.kill();
        let _ = curl.wait();
        if let Some(trouble) = trouble {
            return Err(trouble);
        }
        if is_left() {
            return Ok(false);
        }
        if here < part.bytes {
            return Err("kit_cut");
        }
    }
    if hash(&path).map_err(|_| "kit_not_saved")? != part.sha256 {
        let _ = fs::remove_file(&path);
        return Err("kit_damaged");
    }
    Ok(true)
}

fn hash(path: &Path) -> io::Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Take out of a part only what is needed.
fn unpack(part: &Part, new: &Path) -> io::Result<()> {
    let to = new.join(part.to);
    fs::create_dir_all(&to)?;
    let mut command = tool("tar");
    command.arg("-xf").arg(new.join(part.name)).arg("-C").arg(&to).args(["--strip-components", &part.inside.1.to_string()]);
    command.args(part.files.iter().map(|file| format!("{}/{file}", part.inside.0)));
    let is_done = command.stdout(Stdio::null()).status()?.success() && part.files.iter().all(|file| to.join(file).is_file());
    if is_done { Ok(()) } else { Err(io::Error::other("it could not be unpacked")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_that_is_not_the_one_expected_is_thrown_away() {
        let folder = std::env::temp_dir().join(format!("chorastra-kit-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let part = Part { bytes: 3, ..ENGINE };
        fs::write(folder.join(part.name), "abc").unwrap();
        assert_eq!(download(&part, &folder, &|_| {}, &|| false), Err("kit_damaged"));
        assert!(!folder.join(part.name).exists());
        fs::write(folder.join(part.name), "abc").unwrap();
        let part = Part { sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", ..part };
        assert_eq!(download(&part, &folder, &|_| {}, &|| false), Ok(true));
        fs::remove_dir_all(&folder).unwrap();
    }
}
