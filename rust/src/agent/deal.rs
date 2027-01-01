//! A deal: before the work starts, a model writes the checks that will tell whether it is right. The user keeps the ones they
//! agree with, and whoever does the work has to pass them. A check can be wrong too, so a failed one informs and never decides.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use super::tests::{Tests, python};
use crate::messages::Texts;
use crate::send::client::native;
use crate::text::{first, is_space, length};

/// The checks that a deal may have.
const MOST: usize = 8;
/// The most that a check takes, in seconds.
const PATIENCE: u64 = 30;
/// How much of what a failed check says is kept, in characters.
const SAID: usize = 1500;

const RULE: &str = "Another agent will do the task above. Before it starts, write how to tell that its result is right: between 3 and 8 \
    checks of what the task says, and nothing that it does not say. Do not do the task, and do not edit files.

First write one line for each new thing that the checks use, so that the agent gives it the same name. Take the names from the task and \
    from the code when they are there:
USES: `name(arguments)` in `path/of/the/file`

Then write each check like this:
CHECK: what has to be true, as one short sentence for somebody who does not program, in the language of the task
```{first}
code
```

Each code is a complete script in {languages}. It runs alone from the folder of the project, and the check passes when it ends without \
    an error. Import the code of the project, use it and assert what it gives with literal values. Above each expected value write a \
    comment that works it out from the task, step by step. If the task leaves something open, do not check it. Check what the code \
    does, not how it is written.{helpers} To check a program, run it inside the same script and read what it prints. Do not start \
    other programs, use the network or delete files, and write only in a temporary folder.
At least one check has to fail now, before the work is done, and one should protect something near that already works.
If the task cannot be checked this way, answer only with NO CHECKS: and the reason.";
const PYTHON_HELP: &str = " In Python, `raises(SomeError, lambda: call())` says whether a call ends with that error.";
const SCRIPT_HELP: &str = " In JavaScript, `await load('path/of/the/file.js')` imports a module of the project, and `assert` is there.";

/// What a script in Python finds ready.
const PYTHON_START: &str = "import os, sys
sys.dont_write_bytecode = True
sys.path[:0] = [os.getcwd(), os.path.join(os.getcwd(), 'src')]
def raises(error, call):
    try:
        call()
    except error:
        return True
    return False
";
const SCRIPT_START: &str = "import assert from 'node:assert/strict';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
globalThis.assert = assert;
globalThis.load = (path) => import(pathToFileURL(resolve(process.cwd(), path)).href);
";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Language {
    Python,
    JavaScript,
}

impl Language {
    fn named(name: &str) -> Option<Self> {
        match name.to_lowercase().as_str() {
            "python" | "py" | "python3" => Some(Language::Python),
            "javascript" | "js" | "mjs" => Some(Language::JavaScript),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Language::Python => "python",
            Language::JavaScript => "javascript",
        }
    }

    /// The ones that this computer can run.
    fn ready(texts: &Texts) -> Vec<Self> {
        let is_ready = |language: &Self| match language {
            Language::Python => python().is_some(),
            Language::JavaScript => native("node", texts).is_ok(),
        };
        [Language::Python, Language::JavaScript].into_iter().filter(is_ready).collect()
    }
}

/// Something that has to be true when the work is done.
#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub says: String,
    language: Language,
    code: String,
    /// Whether it was already true before the work. Nothing when nobody looked.
    before: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Deal {
    /// The new names that the checks use.
    uses: Vec<String>,
    pub checks: Vec<Check>,
}

/// How a check ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    Kept,
    Broken,
    /// It failed, and whoever did the work says that the check is wrong.
    Doubted,
}

impl Mark {
    pub fn of(check: &Value) -> Self {
        match (check["passed"] == true, check["doubt"].is_string()) {
            (true, _) => Mark::Kept,
            (_, true) => Mark::Doubted,
            _ => Mark::Broken,
        }
    }
}

/// How to ask for the checks. Nothing when this computer cannot run any.
pub fn rule(texts: &Texts) -> Option<String> {
    let ready = Language::ready(texts);
    let names: Vec<&str> = ready.iter().map(|language| language.name()).collect();
    let help = |language: &Language| if *language == Language::Python { PYTHON_HELP } else { SCRIPT_HELP };
    let helpers: String = ready.iter().map(help).collect();
    let rule = RULE.replace("{first}", names.first()?).replace("{languages}", &names.join(" or ")).replace("{helpers}", &helpers);
    Some(rule)
}

/// A script that does more than look at the project is not run.
fn is_harmless(code: &str) -> bool {
    static FAR: LazyLock<Regex> = LazyLock::new(|| {
        let words = r"\b(subprocess|socket|urllib|requests|httpx|ctypes|child_process|worker_threads|rmtree|rmSync|unlinkSync|rmdirSync|__import__)\b";
        let calls = r"\b(os\.(system|popen|remove|unlink|rmdir|removedirs|kill|startfile|exec\w*|spawn\w*)|exec|eval|fetch|Function)\s*\(";
        let modules = r#"['"](node:)?(net|http|https|http2|dgram|tls|cluster|vm)['"]|\bimport\s+http\b|\bfrom\s+http\b"#;
        Regex::new(&format!("{words}|{calls}|{modules}")).expect("the pattern is checked by the tests")
    });
    !FAR.is_match(code)
}

impl Deal {
    /// The checks that an answer has, or why there are none.
    pub fn read(answer: &str) -> Result<(Self, usize), String> {
        static USES: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?m)^[ \t*>-]*USES:\**[ \t]*(.+?)[ \t\r]*$").expect("checked by the tests"));
        static CHECK: LazyLock<Regex> = LazyLock::new(|| {
            let check =
                r"(?ms)^[ \t#*>\d.)-]*CHECK(?:[ \t]*\d+)?:\**[ \t]*([^\r\n]+?)[ \t*]*\r?\n\s*```[ \t]*(\w+)[^\r\n]*\r?\n(.*?)^[ \t]*```";
            Regex::new(check).expect("checked by the tests")
        });
        static NONE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^[ \t*]*NO CHECKS:\**[ \t]*(.*)$").expect("checked by the tests"));
        let (mut checks, mut left_out) = (Vec::new(), 0);
        for found in CHECK.captures_iter(answer) {
            let code = found[3].replace("\r\n", "\n");
            match Language::named(&found[2]).filter(|_| is_harmless(&code) && !code.trim().is_empty()) {
                Some(language) if checks.len() < MOST => {
                    checks.push(Check { says: first(&found[1], 300).to_owned(), language, code, before: None })
                }
                _ => left_out += 1,
            }
        }
        if checks.is_empty() {
            return Err(NONE.captures(answer).map(|found| found[1].trim().to_owned()).unwrap_or_default());
        }
        let uses = USES.captures_iter(answer).map(|found| first(&found[1], 300).to_owned()).take(20).collect();
        Ok((Deal { uses, checks }, left_out))
    }

    pub fn of(meta: &Value) -> Option<Self> {
        let texts = |name: &str| Some(meta.get(name)?.as_array()?.iter().filter_map(Value::as_str).map(str::to_owned).collect());
        let check = |check: &Value| {
            let (says, code) = (check["says"].as_str()?.to_owned(), check["code"].as_str()?.to_owned());
            Some(Check { says, language: Language::named(check["language"].as_str()?)?, code, before: check["before"].as_bool() })
        };
        let checks: Vec<Check> = meta.get("checks")?.as_array()?.iter().map(check).collect::<Option<_>>()?;
        (!checks.is_empty()).then_some(Deal { uses: texts("uses")?, checks })
    }

    pub fn json(&self) -> Value {
        let check =
            |check: &Check| json!({"says": check.says, "language": check.language.name(), "code": check.code, "before": check.before});
        json!({"uses": self.uses, "checks": self.checks.iter().map(check).collect::<Vec<_>>()})
    }

    /// Whether another one looks at the same things.
    pub fn is_same(&self, other: &Self) -> bool {
        self.checks.iter().map(|check| &check.code).eq(other.checks.iter().map(|check| &check.code))
    }

    /// Only the checks that the user agrees with. Their numbers start at one.
    pub fn without(mut self, numbers: &[usize]) -> Self {
        let mut number = 0;
        self.checks.retain(|_| {
            number += 1;
            !numbers.contains(&number)
        });
        self
    }

    /// What whoever does the work knows. They see what has to be true, and not how it is looked at.
    pub fn told(&self) -> String {
        let says: Vec<String> = self.checks.iter().zip(1..).map(|(check, n)| format!("{n}. {}", check.says)).collect();
        let mut out =
            format!("The work is right when all of this is true. It is checked afterwards, by using the code:\n{}", says.join("\n"));
        if !self.uses.is_empty() {
            out += &format!("\nThe checks rely on these names, so use them as they are:\n- {}", self.uses.join("\n- "));
        }
        out
    }

    fn run(&self, folder: &Path, place: &Path, texts: &'static Texts) -> Vec<Value> {
        let run = |(check, n): (&Check, usize)| match check.script(place, n) {
            Ok(words) => {
                let tests = Tests::new(words, PATIENCE).expect("the words are sound");
                tests.run(folder, &place.join(format!("check-{n}.txt")), texts)
            }
            Err(error) => json!({"rc": null, "salida": error.to_string()}),
        };
        let all = std::fs::create_dir_all(place).map(|()| self.checks.iter().zip(1..).map(run).collect());
        let _ = std::fs::remove_dir_all(place);
        all.unwrap_or_else(|error: std::io::Error| vec![json!({"rc": null, "salida": error.to_string()}); self.checks.len()])
    }

    /// Whether somebody looked at it before the work.
    pub fn is_seen(&self) -> bool {
        self.checks.iter().all(|check| check.before.is_some())
    }

    /// Look at what is already true, before the work. `place` is a folder for the scripts, which is deleted at the end.
    pub fn look(&mut self, folder: &Path, place: &Path, texts: &'static Texts) {
        let found = self.run(folder, place, texts);
        for (check, found) in self.checks.iter_mut().zip(found) {
            check.before = Some(found["rc"] == 0);
        }
    }

    /// Look at the work. `said` is what whoever did it answered, who may say that a check is wrong.
    pub fn judge(&self, folder: &Path, place: &Path, said: &str, texts: &'static Texts) -> Value {
        let (mut out, doubts) = (self.json(), doubts(said));
        for (n, found) in self.run(folder, place, texts).into_iter().enumerate() {
            let is_kept = found["rc"] == 0;
            let doubt = doubts.iter().find(|(number, _)| *number == n + 1 && !is_kept).map(|(_, why)| why);
            let check = &mut out["checks"][n];
            check["passed"] = is_kept.into();
            check["doubt"] = json!(doubt);
            if !is_kept {
                check["said"] = last(found["salida"].as_str().unwrap_or_default(), SAID).into();
            }
        }
        out
    }
}

impl Check {
    /// Write the script, and tell how it is run.
    fn script(&self, place: &Path, n: usize) -> std::io::Result<Vec<String>> {
        let word = |path: PathBuf| path.to_string_lossy().into_owned();
        match self.language {
            Language::Python => {
                let path = place.join(format!("check_{n}.py"));
                std::fs::write(&path, format!("{PYTHON_START}{}", self.code))?;
                Ok(["python", "-B", "-X", "utf8"].map(str::to_owned).into_iter().chain([word(path)]).collect())
            }
            Language::JavaScript => {
                let (start, path) = (place.join("start.mjs"), place.join(format!("check_{n}.mjs")));
                std::fs::write(&start, SCRIPT_START)?;
                std::fs::write(&path, &self.code)?;
                // Node wants an address where Windows has a path with its drive.
                let start = word(start).replace('\\', "/").replace('%', "%25").replace(' ', "%20").replace('#', "%23");
                let start = format!("file://{}{start}", if start.starts_with('/') { "" } else { "/" });
                Ok(vec!["node".to_owned(), "--import".to_owned(), start, word(path)])
            }
        }
    }
}

/// The checks that whoever did the work says are wrong, with the reason.
pub fn doubts(answer: &str) -> Vec<(usize, String)> {
    static WRONG: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?m)^[ \t*>-]*WRONG CHECK[ \t]+(\d+):\**[ \t]*(.+?)[ \t\r]*$").expect("checked by the tests"));
    let doubt = |found: regex::Captures| Some((found[1].parse().ok()?, first(&found[2], 600).to_owned()));
    WRONG.captures_iter(answer).filter_map(doubt).collect()
}

/// Whether the work was already looked at.
pub fn is_judged(deal: &Value) -> bool {
    deal["checks"][0]["passed"].is_boolean()
}

/// What is not true yet, in words.
pub fn failed(judged: &Value) -> Vec<&str> {
    let failed = judged["checks"].as_array().into_iter().flatten().filter(|check| Mark::of(check) == Mark::Broken);
    failed.filter_map(|check| check["says"].as_str()).collect()
}

/// What to correct after a try, or nothing when there is nothing to do.
pub fn pending(judged: &Value) -> Option<String> {
    let failed = judged["checks"].as_array()?.iter().zip(1..).filter(|(check, _)| Mark::of(check) == Mark::Broken);
    let failed: Vec<String> = failed
        .map(|(check, n)| {
            let part = |name: &str| check[name].as_str().unwrap_or_default().trim_matches(is_space).to_owned();
            format!("Check {n}: {}\n```{}\n{}\n```\nIt says:\n{}", part("says"), part("language"), part("code"), part("said"))
        })
        .collect();
    (!failed.is_empty()).then(|| {
        format!(
            "The task was done once, and that work is in the files. These checks of it failed:\n\n{}\n\nCorrect the work so that it does \
             what the task says, and do not write code only for these values. A check can be wrong: when it contradicts the task, leave \
             the work as it is and write a line with WRONG CHECK, its number, a colon and the reason.",
            failed.join("\n\n")
        )
    })
}

/// How many are kept, broken and doubted.
pub fn count(judged: &Value) -> [usize; 3] {
    let marks: Vec<Mark> = judged["checks"].as_array().into_iter().flatten().map(Mark::of).collect();
    [Mark::Kept, Mark::Broken, Mark::Doubted].map(|wanted| marks.iter().filter(|mark| **mark == wanted).count())
}

/// The end of a text, which is where a program tells what went wrong.
fn last(text: &str, most: usize) -> String {
    text.chars().skip(length(text).saturating_sub(most)).collect()
}

#[cfg(test)]
mod reading {
    use super::*;

    const ANSWER: &str = "Here it is.\nUSES: `seconds(text)` in `dur.py`\n\nCHECK: One hour and a half is 5400 seconds\n```python\nfrom dur import \
                          seconds\n# 3600 + 1800\nassert seconds('1h30m') == 5400\n```\n\n**CHECK 2:** An empty text is refused\n\n```py\nfrom dur \
                          import seconds\nassert raises(ValueError, lambda: seconds(''))\n```\n### CHECK: It starts another program\n```python\nimport \
                          subprocess\n```\nCHECK: Another language\n```ruby\nputs 1\n```\n";

    #[test]
    fn the_checks_are_read_and_what_goes_too_far_is_left_out() {
        let (deal, left_out) = Deal::read(ANSWER).unwrap();
        assert_eq!((deal.checks.len(), left_out), (2, 2));
        assert_eq!(deal.checks[1].says, "An empty text is refused");
        assert_eq!(deal.uses, ["`seconds(text)` in `dur.py`"]);
        assert!(deal.told().contains("2. An empty text is refused") && !deal.told().contains("5400 ==") && !deal.told().contains("assert"));
        assert_eq!(Deal::of(&deal.json()).unwrap(), deal);
        let only = deal.without(&[1]);
        assert_eq!(only.checks.iter().map(|check| check.says.as_str()).collect::<Vec<_>>(), ["An empty text is refused"]);
        assert_eq!(Deal::read("NO CHECKS: it is a matter of taste"), Err("it is a matter of taste".to_owned()));
        assert_eq!(Deal::read("I did the task."), Err(String::new()));
    }

    #[test]
    fn a_script_only_looks_at_the_project() {
        for code in ["os.system('x')", "import shutil; shutil.rmtree('.')", "await fetch('http://x')", "import 'node:http'", "eval('1')"] {
            assert!(!is_harmless(code), "{code}");
        }
        for code in ["from net import weight", "assert evaluate(1) == 2", "import runpy", "assert parse('http://x').host == 'x'"] {
            assert!(is_harmless(code), "{code}");
        }
    }

    #[test]
    fn a_wrong_check_is_doubted_and_does_not_ask_for_more_work() {
        let said = "Done.\nWRONG CHECK 2: the task says 24 hours\n";
        assert_eq!(doubts(said), [(2, "the task says 24 hours".to_owned())]);
        let check = |passed: bool, doubt: Option<&str>| json!({"says": "a", "language": "python", "code": "b", "passed": passed, "doubt": doubt, "said": "c"});
        let judged = json!({"checks": [check(true, None), check(false, Some("no"))]});
        assert_eq!((pending(&judged), count(&judged)), (None, [1, 0, 1]));
        let judged = json!({"checks": [check(true, None), check(false, None)]});
        assert!(pending(&judged).unwrap().contains("Check 2: a"));
    }

    /// The scripts really run: one is true before the work, another only afterwards.
    #[test]
    fn the_work_is_looked_at_before_and_after() {
        let texts = Texts::of("en");
        if !Language::ready(texts).contains(&Language::Python) {
            return;
        }
        let root = std::env::temp_dir().join(format!("chorastra-deal {}", std::process::id()));
        let (folder, place) = (root.join("project"), root.join("checks"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("dur.py"), "def one():\n    return 1\n").unwrap();
        let answer = "CHECK: One is one\n```python\nfrom dur import one\nassert one() == 1\n```\nCHECK: Two is two\n```python\nfrom dur import \
                      two\nassert two() == 2\n```\nCHECK: Two is three\n```python\nfrom dur import two\nassert two() == 3\n```\n";
        let (mut deal, _) = Deal::read(answer).unwrap();
        deal.look(&folder, &place, texts);
        assert_eq!(deal.checks.iter().map(|check| check.before).collect::<Vec<_>>(), [Some(true), Some(false), Some(false)]);
        std::fs::write(folder.join("dur.py"), "def one():\n    return 1\ndef two():\n    return 2\n").unwrap();
        let judged = deal.judge(&folder, &place, "WRONG CHECK 3: two is not three", texts);
        assert_eq!(count(&judged), [2, 0, 1]);
        assert!(judged["checks"][2]["said"].as_str().unwrap().contains("AssertionError") && !place.exists());
        // Looking leaves nothing in the project.
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        if Language::ready(texts).contains(&Language::JavaScript) {
            std::fs::write(folder.join("a b.mjs"), "export const two = () => 2;\n").unwrap();
            let answer = "CHECK: Two\n```js\nconst { two } = await load('a b.mjs');\nassert.equal(two(), 2);\n```\nCHECK: No\n```js\nassert.equal(1, 2);\n```";
            let judged = Deal::read(answer).unwrap().0.judge(&folder, &place, "", texts);
            assert_eq!(count(&judged), [1, 1, 0], "{judged}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
