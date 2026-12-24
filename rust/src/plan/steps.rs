//! How a plan is asked for and how the answer is read: a line per step, with who does it, whether it changes files and
//! what has to be done.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::json::is_set;
use crate::text::{first, is_space, length, lines};

const MOST: usize = 8;
/// The most that a step tells the next one, in characters.
const HANDOFF: usize = 800;

const RULE: &str = "Return only a work plan. Do not execute anything, call tools, or run chorastra.
Use as few steps as the work needs, never more than eight. A small request, even across a few files, is one step. \
A request with several large parts, such as a database, an API, and an interface, is one step per part.
Each step runs as a separate call that reads the files it needs, so never add steps to open, locate, review, test, or save.
Write one line per step in this exact format:
STEP <number> | <executor> | <edit|text> | <self-contained task on one line>
Use 'edit' for steps that create, modify, translate, or delete files. Use 'text' only when the objective itself \
asks for an explanation, a review, or a summary.
Always include an executor from the list below as the second field. Example:
STEP 1 | ollama | edit | Add input validation to app.py and cover it in test_app.py
Choose each executor from the available executors below.
You may add a final line in this format:
RISKS: <main risks>";

/// The message that asks for a plan. `before` is what the project or the chat adds.
pub fn request(before: &str, objective: &str, executors: &[String]) -> String {
    let mut parts = vec![match executors.first() {
        Some(name) => RULE.replace("| ollama |", &format!("| {name} |")),
        None => RULE.to_owned(),
    }];
    if !before.is_empty() {
        parts.push(before.to_owned());
    }
    let list: Vec<String> = executors.iter().map(|name| format!("- {name}")).collect();
    parts.push(format!("## Available executors\n{}", list.join("\n")));
    parts.push(format!("## Objective\n{objective}"));
    parts.push("Write every task and risk in the same language as the objective.".to_owned());
    parts.join("\n\n")
}

/// Whether a step changes files or answers with a text, as it is stored.
fn kind_named(name: &str) -> Option<&'static str> {
    let mut name = name.trim_matches(is_space);
    loop {
        let mut inner = name.trim_matches(['*', '`', '_', '"', '\'', ':', ' ']);
        for (open, close) in [('<', '>'), ('[', ']'), ('(', ')')] {
            if let Some(text) = inner.strip_prefix(open).and_then(|text| text.strip_suffix(close)) {
                inner = text.trim_matches(is_space);
                break;
            }
        }
        if inner == name {
            break;
        }
        name = inner;
    }
    match name.to_lowercase().as_str() {
        "edit" | "editar" | "edicion" | "edición" | "code" | "codigo" | "código" => Some("edit"),
        "text" | "texto" => Some("text"),
        _ => None,
    }
}

/// The kind of a task that does not say it: one that orders a change needs the files.
fn kind_of_task(task: &str) -> &'static str {
    static ORDER: LazyLock<Regex> = LazyLock::new(|| {
        let verbs = "add|apply|change|create|delete|edit|fix|implement|migrate|modify|move|patch|refactor|remove|rename|replace|\
                     rewrite|update|write|actualiza(?:r)?|agrega(?:r)?|a[ñn]ade|a[ñn]adir|aplica(?:r)?|arregla(?:r)?|borra(?:r)?|\
                     cambia(?:r)?|corrige|corregir|crea(?:r)?|edita(?:r)?|elimina(?:r)?|escribe|escribir|implementa(?:r)?|\
                     migra(?:r)?|modifica(?:r)?|mueve|mover|parcha(?:r)?|refactoriza(?:r)?|reemplaza(?:r)?|renombra(?:r)?";
        let start =
            r"(?:^|[,;:][\s\x1c-\x1f]*|\b(?:and|then|please|first|next|now|y|luego|despu[eé]s|por favor|primero|ahora)[\s\x1c-\x1f]+)";
        Regex::new(&format!(r"(?i){start}(?:{verbs})\b")).expect("the pattern is checked by the tests")
    });
    if ORDER.is_match(task) { "edit" } else { "text" }
}

/// The kind of a stored step.
pub fn kind(step: &Value) -> &'static str {
    let given = ["tipo", "type"].iter().filter_map(|name| step.get(*name)).find(|kind| is_set(Some(kind)));
    let task = ["tarea", "task"].iter().filter_map(|name| step.get(*name)?.as_str()).find(|task| !task.is_empty());
    given.and_then(Value::as_str).and_then(kind_named).unwrap_or_else(|| kind_of_task(task.unwrap_or_default()))
}

pub fn is_valid(step: &Value) -> bool {
    is_set(step.get("valido"))
}

/// The number, the executor and the task of a stored step. Nothing for one that this program did not write that way.
pub fn parts(step: &Value) -> Option<(i64, &str, &str)> {
    Some((step.get("n")?.as_i64()?, step.get("ejecutor")?.as_str()?, step.get("tarea")?.as_str()?))
}

/// What a client answered, as it is stored.
pub fn read(answer: &str, executors: &[String]) -> Value {
    static STEP: LazyLock<Regex> = LazyLock::new(|| {
        let step = r"^(?i)(?P<bold>\*\*[\s\x1c-\x1f]*)?(?:step|paso)[\s\x1c-\x1f]+(?P<n>[0-9]{1,18})[\s\x1c-\x1f]*(?P<closed>\*\*)?[\s\x1c-\x1f]*\|(?P<rest>.*)$";
        Regex::new(step).expect("the pattern is checked by the tests")
    });
    static RISKS: LazyLock<Regex> = LazyLock::new(|| {
        let risks =
            r"^(?i)(?P<bold>\*\*[\s\x1c-\x1f]*)?(?:risks|riesgos)[\s\x1c-\x1f]*:(?P<closed>[\s\x1c-\x1f]*\*\*)?[\s\x1c-\x1f]*(?P<rest>.*)$";
        Regex::new(risks).expect("the pattern is checked by the tests")
    });
    // The bold of a whole line may end with it.
    fn rest<'a>(found: &regex::Captures<'a>) -> &'a str {
        let rest = found.name("rest").map_or("", |rest| rest.as_str());
        let is_open = found.name("bold").is_some() && found.name("closed").is_none();
        rest.trim_end_matches(is_space).strip_suffix("**").filter(|_| is_open).unwrap_or(rest)
    }
    let (mut steps, mut risks, mut total) = (Vec::new(), String::new(), 0);
    for line in lines(answer) {
        let line = line.trim_matches(is_space);
        let bare = line.strip_prefix(['-', '*', '•']).filter(|bare| bare.starts_with(is_space));
        let line = bare.map_or(line, |bare| bare.trim_start_matches(is_space));
        if let Some(found) = STEP.captures(line) {
            total += 1;
            if steps.len() < MOST
                && let Ok(n) = found["n"].parse()
            {
                steps.push(step(n, rest(&found), executors));
            }
        } else if let Some(found) = RISKS.captures(line) {
            let told = rest(&found).trim_matches(is_space);
            if !told.is_empty() {
                told.clone_into(&mut risks);
            }
        }
    }
    if total > MOST {
        let start = if risks.is_empty() { "" } else { " " };
        risks += &format!("{start}(plan trimmed to 8 steps)");
    }
    let named = [
        ("n", "number"),
        ("ejecutor", "executor"),
        ("ejecutor_asignado", "executor_assigned"),
        ("tipo", "type"),
        ("tarea", "task"),
        ("valido", "valid"),
        ("motivo", "reason"),
    ];
    let english = |step: &Value| -> Map<String, Value> {
        named.iter().filter_map(|(old, new)| Some(((*new).to_owned(), step.get(*old)?.clone()))).collect()
    };
    let also: Vec<_> = steps.iter().map(english).collect();
    json!({"pasos": steps, "riesgos": Some(risks).filter(|risks| !risks.is_empty()), "steps": also})
}

/// A step, from what follows its number: `executor | kind | task`, where the kind may be missing.
fn step(n: i64, rest: &str, executors: &[String]) -> Value {
    static WORD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"^[A-Za-zÀ-ÿ*`_<>\[\]()"':-]+$"#).expect("the pattern is checked by the tests"));
    let is_known = |name: &str| executors.iter().any(|known| known == name);
    let executor = |text: &str| {
        let text = text.trim_matches(is_space);
        let bare = text.trim_matches(['*', '`', '_', '"', '\'', '[', ']', '<', '>', '(', ')', ' ']);
        if !is_known(text) && is_known(bare) { bare.to_owned() } else { text.to_owned() }
    };
    let fields: Vec<&str> = rest.splitn(3, '|').map(|field| field.trim_matches(is_space)).collect();
    let after_first = rest.split_once('|').map_or("", |(_, after)| after.trim_matches(is_space));
    let mut name = executor(fields[0]);
    let (mut kind, mut wrong, mut is_assigned) = (None, None, false);
    let task = match (kind_named(fields[0]), executors.first()) {
        // The answer forgot who does it.
        (Some(own), Some(first)) if fields.len() > 1 && !is_known(&name) => {
            (name, kind, is_assigned) = (first.clone(), Some(own), true);
            after_first
        }
        _ if fields.len() < 3 => after_first,
        _ => {
            kind = kind_named(fields[1]);
            if kind.is_some() {
                fields[2]
            } else if WORD.is_match(fields[1]) {
                wrong = Some(format!("invalid step type: {}", fields[1]));
                fields[2]
            } else {
                after_first
            }
        }
    };
    let reason = if !is_known(&name) {
        Some(format!("disallowed executor: {name}"))
    } else if wrong.is_some() {
        wrong.clone()
    } else {
        task.is_empty().then(|| "empty task".to_owned())
    };
    let kind = kind.or_else(|| wrong.is_none().then(|| kind_of_task(task)));
    let mut step = json!({"n": n, "ejecutor": name, "tipo": kind, "tarea": task, "valido": reason.is_none(), "motivo": reason});
    if is_assigned {
        step["ejecutor_asignado"] = true.into();
    }
    step
}

/// What a step tells the next one, cut to a few lines.
pub fn handoff(n: i64, executor: &str, status: &str, answer: &str, task: Option<&str>) -> String {
    let mut head = format!("Step {n} ({executor}) — {status}");
    if let Some(task) = task {
        head += &format!(" [{task}]");
    }
    let said: Vec<&str> = lines(answer).into_iter().map(|line| line.trim_matches(is_space)).filter(|line| !line.is_empty()).collect();
    let mut said = said.join("\n");
    let room = HANDOFF.saturating_sub(length(&head) + 2).max(80);
    if length(&said) > room {
        said = first(&said, room - 16).trim_end_matches(is_space).to_owned() + "\n... [truncated]";
    }
    if said.is_empty() { head } else { format!("{head}\n{said}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_that_orders_a_change_needs_the_files() {
        for task in ["Fix it", "Look at it and then write a test", "Primero, corrige a.py", "por favor añade x", "a:edit"] {
            assert_eq!(kind_of_task(task), "edit", "{task}");
        }
        for task in ["", "Explain how to fix it", "Fixing it", "the update", "summary, updated"] {
            assert_eq!(kind_of_task(task), "text", "{task}");
        }
    }

    #[test]
    fn a_stored_step_may_not_say_its_kind() {
        for (step, expected) in [
            (json!({"tipo": "text", "tarea": "Fix it"}), "text"),
            (json!({"tipo": null, "type": "**<Código>**", "tarea": "x"}), "edit"),
            (json!({"tipo": "strange", "tarea": "", "task": "Fix it"}), "edit"),
            (json!({}), "text"),
        ] {
            assert_eq!(kind(&step), expected, "{step}");
        }
    }

    #[test]
    fn what_a_step_tells_is_short() {
        assert_eq!(handoff(2, "agy", "succeeded", " \n one \n\n two", Some("T-1")), "Step 2 (agy) — succeeded [T-1]\none\ntwo");
        assert_eq!(handoff(2, "agy", "failed", "", None), "Step 2 (agy) — failed");
        let long = handoff(1, "agy", "succeeded", &"word ".repeat(400), None);
        assert!(length(&long) <= HANDOFF && long.ends_with("\n... [truncated]"));
    }
}
