//! What a project from zero starts with: the fewest files that run and can be tested, and why each one is there.
//!
//! Each kind follows the custom of its own tools, so that nothing has to be explained to a model, and needs nothing installed
//! besides the language. The instructions for the models say only what they cannot see: a long file costs tokens in every task.

use crate::assistant::GITIGNORE_TEMPLATE;
use crate::messages::Texts;

/// What someone can make.
pub const KINDS: [&str; 7] = ["web", "python", "node", "rust", "data", "writing", "other"];

/// Names of the language, or of its own parts, that a package with the same name would hide.
const TAKEN: [&str; 24] = [
    "async",
    "calendar",
    "class",
    "code",
    "copy",
    "email",
    "for",
    "html",
    "http",
    "import",
    "in",
    "is",
    "json",
    "logging",
    "loop",
    "match",
    "platform",
    "queue",
    "random",
    "secrets",
    "site",
    "statistics",
    "time",
    "type",
];

/// A file to create, and the key of the text that says why.
pub struct Piece {
    pub path: String,
    pub content: String,
    pub why: &'static str,
}

/// The files of a new project. `about` is what it is for, in the words of its owner. Nothing for an unknown kind.
pub fn pieces(kind: &str, folder: &str, about: &str, texts: &Texts) -> Option<Vec<Piece>> {
    let title = folder.trim();
    let slug = slug(title);
    let mut module = slug.replace('-', "_");
    if TAKEN.contains(&module.as_str()) {
        module.push_str("_app");
    }
    let fill = |text: &str| text.replace("{title}", title).replace("{slug}", &slug).replace("{module}", &module);
    let word = |key: &str| texts.get(key).to_owned();

    // The files, how it runs, how it is tested and where things go.
    let (files, run, test, ignored): (Vec<(String, String, &'static str)>, &str, &str, &str) = match kind {
        "web" => (
            vec![
                (
                    "index.html".into(),
                    WEB_PAGE.replace("{lang}", &word("start_lang")).replace("{title}", &escaped(title)).replace("{about}", &escaped(about)),
                    "start_why_index",
                ),
                ("styles/main.css".into(), WEB_STYLE.into(), "start_why_styles"),
                ("scripts/main.js".into(), WEB_SCRIPT.into(), "start_why_scripts"),
            ],
            "",
            "",
            "",
        ),
        "python" => (
            vec![
                ("{module}/__init__.py".into(), String::new(), "start_why_py_package"),
                ("{module}/__main__.py".into(), PY_MAIN.into(), "start_why_py_main"),
                ("tests/test_{module}.py".into(), PY_TEST.into(), "start_why_tests"),
                ("pyproject.toml".into(), PY_PROJECT.into(), "start_why_manifest"),
            ],
            "python -m {module}",
            "python -m unittest discover tests",
            "*.egg-info/\ndist/\nbuild/\n",
        ),
        "node" => (
            vec![
                ("src/index.js".into(), NODE_MAIN.into(), "start_why_node_main"),
                ("src/greeting.js".into(), NODE_PART.into(), "start_why_part"),
                ("test/greeting.test.js".into(), NODE_TEST.into(), "start_why_tests"),
                ("package.json".into(), NODE_PROJECT.into(), "start_why_manifest"),
            ],
            "npm start",
            "npm test",
            "node_modules/\ndist/\n",
        ),
        "rust" => (
            vec![
                ("src/main.rs".into(), RUST_MAIN.into(), "start_why_rust_main"),
                ("src/lib.rs".into(), RUST_LIB.into(), "start_why_part"),
                ("tests/greeting.rs".into(), RUST_TEST.into(), "start_why_tests"),
                ("Cargo.toml".into(), RUST_PROJECT.into(), "start_why_manifest"),
            ],
            "cargo run",
            "cargo test",
            "target/\n",
        ),
        "data" => (
            vec![
                ("data/raw/.gitkeep".into(), String::new(), "start_why_data_raw"),
                ("data/clean/.gitkeep".into(), String::new(), "start_why_data_clean"),
                ("analysis/clean.py".into(), DATA_CLEAN.into(), "start_why_analysis"),
                ("results/.gitkeep".into(), String::new(), "start_why_results"),
            ],
            "python analysis/clean.py",
            "",
            "data/raw/*\ndata/clean/*\n!.gitkeep\n",
        ),
        "writing" => (
            vec![
                (format!("{}/01.md", word("start_folder_text")), format!("# {}\n", word("start_first_part")), "start_why_text"),
                (format!("{}/.gitkeep", word("start_folder_notes")), String::new(), "start_why_notes"),
                (format!("{}.md", word("start_file_sources")), format!("# {}\n", word("start_sources")), "start_why_sources"),
            ],
            "",
            "",
            "",
        ),
        "other" => (Vec::new(), "", "", ""),
        _ => return None,
    };

    let mut commands: Vec<(&str, String)> = Vec::new();
    for (key, command) in [("start_run", run), ("start_test", test)] {
        if !command.is_empty() {
            commands.push((key, fill(command)));
        }
    }
    let about = if about.trim().is_empty() { word("start_about_missing") } else { about.trim().to_owned() };
    let list: String = commands.iter().map(|(key, command)| format!("- {}: `{command}`\n", texts.get(key))).collect();
    let readme = format!("# {title}\n\n{about}\n{}", if list.is_empty() { String::new() } else { format!("\n{list}") });
    let rule = texts.get(&format!("start_rule_{kind}"));
    let agents = format!("# {title}\n\n{about}\n\n{list}- {rule}\n");

    let mut out = vec![
        Piece { path: "README.md".into(), content: readme, why: "start_why_readme" },
        Piece { path: "AGENTS.md".into(), content: agents, why: "start_why_agents" },
    ];
    out.extend(files.into_iter().map(|(path, content, why)| Piece { path: fill(&path), content: fill(&content), why }));
    out.push(Piece { path: ".gitignore".into(), content: format!("{GITIGNORE_TEMPLATE}{ignored}"), why: "start_why_gitignore" });
    Some(out)
}

/// The name of a folder as the tools of each language accept it: small letters, numbers and dashes, and a letter first.
fn slug(name: &str) -> String {
    const PLAIN: [(&str, char); 7] = [("áàäâã", 'a'), ("éèëê", 'e'), ("íìïî", 'i'), ("óòöôõ", 'o'), ("úùüû", 'u'), ("ñ", 'n'), ("ç", 'c')];
    let mut out = String::new();
    for ch in name.to_lowercase().chars() {
        let ch = PLAIN.iter().find(|(from, _)| from.contains(ch)).map_or(ch, |(_, plain)| *plain);
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    // `test` and `std` are names that the tools already use.
    if out.starts_with(|ch: char| ch.is_ascii_lowercase()) && !matches!(out, "test" | "tests" | "std" | "core" | "src") {
        out.to_owned()
    } else {
        format!("app-{out}").trim_end_matches('-').to_owned()
    }
}

fn escaped(text: &str) -> String {
    text.trim().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

const WEB_PAGE: &str = r#"<!doctype html>
<html lang="{lang}">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>{title}</title>
  <link rel="stylesheet" href="styles/main.css">
  <script type="module" src="scripts/main.js"></script>
</head>
<body>
  <main>
    <h1>{title}</h1>
    <p>{about}</p>
  </main>
</body>
</html>
"#;
const WEB_STYLE: &str = "body {\n  margin: 0;\n  font-family: system-ui, sans-serif;\n  line-height: 1.5;\n}\n\nmain {\n  max-width: 70ch;\n  margin: 0 auto;\n  padding: 2rem 1rem;\n}\n";
const WEB_SCRIPT: &str = "document.documentElement.classList.add(\"ready\");\n";

const PY_MAIN: &str =
    "def greeting(name: str) -> str:\n    return f\"Hello, {name}\"\n\n\nif __name__ == \"__main__\":\n    print(greeting(\"world\"))\n";
const PY_TEST: &str = "import unittest\n\nfrom {module}.__main__ import greeting\n\n\nclass Greeting(unittest.TestCase):\n    def test_says_the_name(self):\n        self.assertEqual(greeting(\"Ada\"), \"Hello, Ada\")\n\n\nif __name__ == \"__main__\":\n    unittest.main()\n";
const PY_PROJECT: &str = "[project]\nname = \"{slug}\"\nversion = \"0.1.0\"\nrequires-python = \">=3.10\"\ndependencies = []\n\n[build-system]\nrequires = [\"setuptools>=61\"]\nbuild-backend = \"setuptools.build_meta\"\n\n[tool.setuptools]\npackages = [\"{module}\"]\n";

const NODE_MAIN: &str = "import { greeting } from \"./greeting.js\";\n\nconsole.log(greeting(\"world\"));\n";
const NODE_PART: &str = "export function greeting(name) {\n  return `Hello, ${name}`;\n}\n";
const NODE_TEST: &str = "import assert from \"node:assert/strict\";\nimport { test } from \"node:test\";\n\nimport { greeting } from \"../src/greeting.js\";\n\ntest(\"says the name\", () => {\n  assert.equal(greeting(\"Ada\"), \"Hello, Ada\");\n});\n";
const NODE_PROJECT: &str = "{\n  \"name\": \"{slug}\",\n  \"version\": \"0.1.0\",\n  \"private\": true,\n  \"type\": \"module\",\n  \"scripts\": {\n    \"start\": \"node src/index.js\",\n    \"test\": \"node --test\"\n  }\n}\n";

const RUST_MAIN: &str = "fn main() {\n    println!(\"{}\", {module}::greeting(\"world\"));\n}\n";
const RUST_LIB: &str = "pub fn greeting(name: &str) -> String {\n    format!(\"Hello, {name}\")\n}\n";
const RUST_TEST: &str = "use {module}::greeting;\n\n#[test]\nfn says_the_name() {\n    assert_eq!(greeting(\"Ada\"), \"Hello, Ada\");\n}\n";
const RUST_PROJECT: &str = "[package]\nname = \"{slug}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\n";

const DATA_CLEAN: &str = r#""""Read the tables of data/raw and leave them in data/clean without empty rows. The originals never change."""
import csv
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent


def main() -> None:
    for source in sorted((HERE / "data" / "raw").glob("*.csv")):
        with source.open(newline="", encoding="utf-8-sig") as file:
            rows = [row for row in csv.reader(file) if any(cell.strip() for cell in row)]
        with (HERE / "data" / "clean" / source.name).open("w", newline="", encoding="utf-8") as file:
            csv.writer(file).writerows(rows)
        print(f"{source.name}: {len(rows)}")


if __name__ == "__main__":
    main()
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_name_becomes_one_that_every_tool_accepts() {
        for (name, wanted) in
            [("Mi Tienda", "mi-tienda"), ("Año_2027!", "ano-2027"), ("3 en raya", "app-3-en-raya"), ("test", "app-test"), ("日本", "app")]
        {
            assert_eq!(slug(name), wanted);
        }
    }

    #[test]
    fn every_kind_is_whole_and_its_instructions_are_short() {
        for texts in [Texts::of("en"), Texts::of("es")] {
            for kind in KINDS {
                let pieces = pieces(kind, "Mi \"Tienda\"", "Vende <té> & café", texts).unwrap();
                for piece in &pieces {
                    for left in ["{title}", "{slug}", "{module}", "{about}", "{lang}"] {
                        assert!(!piece.content.contains(left) && !piece.path.contains(left), "{kind} {}", piece.path);
                    }
                    assert_ne!(texts.get(piece.why), piece.why, "{kind}");
                }
                let agents = &pieces.iter().find(|piece| piece.path == "AGENTS.md").unwrap().content;
                assert!(agents.contains("Vende <té> & café") && agents.lines().count() <= 8, "{agents}");
            }
        }
        assert!(pieces("spaceship", "a", "", Texts::of("en")).is_none());
    }
}
