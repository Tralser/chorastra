//! Static interface assets and JSON catalogs bundled into the executable.
//!
//! From a source checkout they are read from disk, so that a change of the interface shows up without compiling again.

use std::borrow::Cow;
use std::path::Path;

use crate::place;

macro_rules! bundle {
    ($($name:literal),+ $(,)?) => {
        #[cfg(test)]
        pub const ALL: &[&str] = &[$($name),+];

        pub fn embedded(name: &str) -> Option<&'static [u8]> {
            match name {
                $($name => Some(include_bytes!(concat!("../assets/", $name))),)+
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

/// Read a bundled asset from `folder` on disk when available, or fall back to the copy compiled into the binary.
pub fn bytes(folder: Option<&Path>, name: &str) -> Option<Cow<'static, [u8]>> {
    if let Some(dir) = folder {
        return std::fs::read(dir.join(name)).ok().map(Cow::Owned);
    }
    embedded(name).map(Cow::Borrowed)
}

/// Read a UTF-8 bundled text file, preferring the one of the source checkout.
pub fn text(name: &str) -> Option<Cow<'static, str>> {
    if let Some(dir) = place::checkout().map(|root| root.join("rust/assets")).filter(|dir| dir.join(name).is_file())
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
    fn every_asset_is_bundled() {
        let mut on_disk: Vec<String> = fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../rust/assets"))
            .expect("the folder of the assets")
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
        assert_eq!(on_disk, bundled, "rust/assets/*.{{html,js,json,svg}} must match rust/src/assets.rs");
    }

    #[test]
    fn embedded_assets_are_nonempty_and_unknown_returns_none() {
        for &name in ALL {
            let raw = bytes(None, name).expect(name);
            assert!(!raw.is_empty(), "{name} should not be empty");
            assert!(std::str::from_utf8(&raw).is_ok(), "{name} should be valid UTF-8");
        }
        assert!(bytes(None, "unknown.js").is_none());
        assert!(bytes(None, "chorastra.ico").is_none());
    }
}
