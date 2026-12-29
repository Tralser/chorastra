//! Static interface assets and JSON catalogs bundled into the executable.
//!
//! When running from a source checkout or with `CHORASTRA_ENGINE` set, files are read from disk so interface edits show
//! up without recompiling. Outside a checkout the bundled copy is served directly.

use std::borrow::Cow;
use std::path::Path;

use crate::engine;

macro_rules! bundle {
    ($($name:literal),+ $(,)?) => {
        #[cfg(test)]
        pub const ALL: &[&str] = &[$($name),+];

        pub fn embedded(name: &str) -> Option<&'static [u8]> {
            match name {
                $($name => Some(include_bytes!(concat!("../../chorastra/", $name))),)+
                _ => None,
            }
        }
    };
}

bundle!(
    "cli_commands.json",
    "commands.json",
    "messages_en.json",
    "messages_es.json",
    "ui_chat.js",
    "ui_compaction.js",
    "ui_core.js",
    "ui_drafts.js",
    "ui_duel.js",
    "ui_favicon.svg",
    "ui_later.js",
    "ui_md.js",
    "ui_model_preferences.js",
    "ui_modes.js",
    "ui_page.html",
    "ui_palette.js",
    "ui_panels.js",
    "ui_project.js",
    "ui_review.js",
    "ui_score.js",
    "ui_settings.js",
    "ui_sky.js",
    "ui_templates.js",
    "ui_today.js",
    "ui_v2.html",
    "ui_v2.js",
);

/// Read a bundled asset from `package` on disk when available, or fall back to the copy compiled into the binary.
pub fn bytes(package: Option<&Path>, name: &str) -> Option<Cow<'static, [u8]>> {
    if let Some(dir) = package {
        return std::fs::read(dir.join(name)).ok().map(Cow::Owned);
    }
    embedded(name).map(Cow::Borrowed)
}

/// Read a UTF-8 bundled text file, preferring the source checkout or `CHORASTRA_ENGINE` when the file exists there.
pub fn text(name: &str) -> Option<Cow<'static, str>> {
    if let Some(dir) = engine::package_root().map(|root| root.join("chorastra")).filter(|dir| dir.join(name).is_file())
        && let Ok(disk) = std::fs::read_to_string(dir.join(name))
    {
        return Some(Cow::Owned(disk));
    }
    embedded(name).and_then(|raw| std::str::from_utf8(raw).ok()).map(Cow::Borrowed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn every_package_asset_is_bundled() {
        let pkg = Path::new(env!("CARGO_MANIFEST_DIR")).join("../chorastra");
        let mut on_disk: Vec<String> = fs::read_dir(&pkg)
            .expect("chorastra package folder must exist during cargo test")
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                if !path.is_file() {
                    return None;
                }
                let ext = path.extension()?.to_str()?;
                matches!(ext, "html" | "js" | "json" | "svg").then(|| path.file_name()?.to_str().map(str::to_owned)).flatten()
            })
            .collect();
        on_disk.sort();
        let bundled: Vec<String> = ALL.iter().map(|&name| name.to_owned()).collect();
        assert_eq!(on_disk, bundled, "chorastra/*.{{html,js,json,svg}} must match rust/src/assets.rs");
    }

    #[test]
    fn cargo_version_matches_pyproject() {
        let pyproject = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../pyproject.toml"))
            .expect("pyproject.toml must exist during cargo test");
        let table = pyproject.split_once("[project]").expect("[project] section missing").1.split("\n[").next().unwrap_or("");
        let declared = table
            .lines()
            .find_map(|line| Some(line.strip_prefix("version")?.trim().strip_prefix('=')?.trim().trim_matches('"').to_owned()))
            .expect("version missing in pyproject.toml");
        assert_eq!(env!("CARGO_PKG_VERSION"), declared);
    }

    #[test]
    fn embedded_assets_are_nonempty_and_unknown_returns_none() {
        for &name in ALL {
            let raw = bytes(None, name).expect(name);
            assert!(!raw.is_empty(), "{name} should not be empty");
            assert!(std::str::from_utf8(&raw).is_ok(), "{name} should be valid UTF-8");
        }
        assert!(bytes(None, "unknown.js").is_none());
        assert!(bytes(None, "__init__.py").is_none());
    }
}
