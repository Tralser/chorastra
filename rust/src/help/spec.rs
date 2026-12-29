//! Typed representation of `chorastra/cli_commands.json` embedded at compile time.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde_json::{Map, Value};

use crate::assets;

pub(crate) struct Spec {
    pub help_groups: Vec<HelpGroup>,
    pub essential: HashSet<String>,
    pub spanish_aliases: HashMap<String, String>,
    pub examples: HashMap<String, Vec<ExampleSpec>>,
    pub argparse_es: HashMap<String, String>,
    pub root: ParserSpec,
}

pub(crate) struct HelpGroup {
    pub key: String,
    pub commands: Vec<String>,
}

pub(crate) struct ExampleSpec {
    pub command: String,
    pub help_key: String,
}

pub(crate) struct ParserSpec {
    pub prog: String,
    pub description_key: Option<String>,
    pub missing_prompt_key: Option<String>,
    pub mutex_groups: Vec<MutexGroup>,
    pub actions: Vec<ActionSpec>,
}

pub(crate) struct MutexGroup {
    pub required: bool,
    pub action_indices: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActionKind {
    Help,
    Version,
    Subparsers,
    Flag,
    Store,
    Append,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Nargs {
    Zero,
    One,
    Optional,
    ZeroOrMore,
    OneOrMore,
    Parser,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ValueType {
    Int,
    Float,
    ChoiceMap,
}

pub(crate) struct ChoiceMapSpec {
    pub allowed: Vec<String>,
    pub shown: String,
}

pub(crate) struct SubcommandSpec {
    pub name: String,
    pub help_key: Option<String>,
    pub parser: ParserSpec,
}

pub(crate) struct ActionSpec {
    pub kind: ActionKind,
    pub flags: Vec<String>,
    pub dest: String,
    pub nargs: Nargs,
    pub required: bool,
    pub suppressed: bool,
    pub help_key: Option<String>,
    pub help_literal: Option<String>,
    pub metavar: Option<String>,
    pub value_type: Option<ValueType>,
    pub choices: Option<Vec<String>>,
    pub choice_map: Option<ChoiceMapSpec>,
    pub subcommands: Option<Vec<SubcommandSpec>>,
}

impl Spec {
    pub(crate) fn load() -> &'static Self {
        static SPEC: OnceLock<Spec> = OnceLock::new();
        SPEC.get_or_init(|| {
            let raw = assets::text("cli_commands.json").expect("cli_commands.json is bundled at compile time");
            parse_spec(&raw)
        })
    }

    pub(crate) fn tr<'a>(&'a self, text: &'a str, spanish: bool) -> &'a str {
        if spanish { self.argparse_es.get(text).map_or(text, String::as_str) } else { text }
    }
}

fn parse_spec(raw: &str) -> Spec {
    let root: Value = serde_json::from_str(raw).expect("cli_commands.json is checked when the program is built");
    let obj = root.as_object().expect("cli_commands.json root must be an object");
    let help_groups = obj
        .get("help_groups")
        .and_then(Value::as_array)
        .expect("help_groups must be an array")
        .iter()
        .map(|entry| HelpGroup { key: str_field(entry, "key").to_owned(), commands: str_array(entry.get("commands")) })
        .collect();
    let essential = str_array(obj.get("essential_commands")).into_iter().collect();
    let spanish_aliases = str_map(obj.get("spanish_aliases"));
    let argparse_es = str_map(obj.get("argparse_es"));
    let mut examples = HashMap::new();
    if let Some(map) = obj.get("examples").and_then(Value::as_object) {
        for (cmd, list) in map {
            let rows = list
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .map(|row| ExampleSpec {
                            command: str_field(row, "command").to_owned(),
                            help_key: str_field(row, "help_key").to_owned(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            examples.insert(cmd.clone(), rows);
        }
    }
    let root_parser = parse_parser(obj.get("root").and_then(Value::as_object).expect("root parser must be an object"));
    Spec { help_groups, essential, spanish_aliases, examples, argparse_es, root: root_parser }
}

fn parse_parser(obj: &Map<String, Value>) -> ParserSpec {
    let prog = obj.get("prog").and_then(Value::as_str).unwrap_or("chorastra").to_owned();
    let description_key = obj.get("description_key").and_then(Value::as_str).map(str::to_owned);
    let missing_prompt_key = obj.get("missing_prompt_key").and_then(Value::as_str).map(str::to_owned);
    let mutex_groups = obj
        .get("mutex_groups")
        .and_then(Value::as_array)
        .map(|groups| {
            groups
                .iter()
                .map(|group| MutexGroup {
                    required: group.get("required").and_then(Value::as_bool).unwrap_or(false),
                    action_indices: group
                        .get("action_indices")
                        .and_then(Value::as_array)
                        .map(|arr| arr.iter().filter_map(|v| v.as_u64().and_then(|n| usize::try_from(n).ok())).collect())
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();
    let actions = obj
        .get("actions")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_object).map(parse_action).collect())
        .unwrap_or_default();
    ParserSpec { prog, description_key, missing_prompt_key, mutex_groups, actions }
}

fn parse_action(obj: &Map<String, Value>) -> ActionSpec {
    let kind = match obj.get("kind").and_then(Value::as_str).unwrap_or("store") {
        "help" => ActionKind::Help,
        "version" => ActionKind::Version,
        "subparsers" => ActionKind::Subparsers,
        "flag" => ActionKind::Flag,
        "append" => ActionKind::Append,
        _ => ActionKind::Store,
    };
    let nargs = match obj.get("nargs").and_then(Value::as_str).unwrap_or("1") {
        "0" => Nargs::Zero,
        "?" => Nargs::Optional,
        "*" => Nargs::ZeroOrMore,
        "+" => Nargs::OneOrMore,
        "A..." => Nargs::Parser,
        _ => Nargs::One,
    };
    let value_type = match obj.get("value_type").and_then(Value::as_str) {
        Some("int") => Some(ValueType::Int),
        Some("float") => Some(ValueType::Float),
        Some("choice_map") => Some(ValueType::ChoiceMap),
        _ => None,
    };
    let choice_map = obj.get("choice_map").and_then(Value::as_object).map(|cm| ChoiceMapSpec {
        allowed: str_array(cm.get("allowed")),
        shown: cm.get("shown").and_then(Value::as_str).unwrap_or_default().to_owned(),
    });
    let subcommands = obj.get("subcommands").and_then(Value::as_array).map(|subs| {
        subs.iter()
            .filter_map(Value::as_object)
            .map(|sub| SubcommandSpec {
                name: sub.get("name").and_then(Value::as_str).unwrap_or_default().to_owned(),
                help_key: sub.get("help_key").and_then(Value::as_str).map(str::to_owned),
                parser: parse_parser(sub.get("parser").and_then(Value::as_object).expect("subcommand parser must be an object")),
            })
            .collect()
    });
    ActionSpec {
        kind,
        flags: str_array(obj.get("flags")),
        dest: obj.get("dest").and_then(Value::as_str).unwrap_or_default().to_owned(),
        nargs,
        required: obj.get("required").and_then(Value::as_bool).unwrap_or(false),
        suppressed: obj.get("suppressed").and_then(Value::as_bool).unwrap_or(false),
        help_key: obj.get("help_key").and_then(Value::as_str).map(str::to_owned),
        help_literal: obj.get("help_literal").and_then(Value::as_str).map(str::to_owned),
        metavar: obj.get("metavar").and_then(Value::as_str).map(str::to_owned),
        value_type,
        choices: obj.get("choices").map(|v| str_array(Some(v))),
        choice_map,
        subcommands,
    }
}

fn str_field<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn str_array(value: Option<&Value>) -> Vec<String> {
    value.and_then(Value::as_array).map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default()
}

fn str_map(value: Option<&Value>) -> HashMap<String, String> {
    value
        .and_then(Value::as_object)
        .map(|obj| obj.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))).collect())
        .unwrap_or_default()
}
