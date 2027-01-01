//! The programs of this computer that the models of a project can use, such as Roblox Studio, through the Model Context
//! Protocol (MCP). The user adds each one, a message takes the ones it names and no other, and without more leave a model only
//! gets the tools that look.
//!
//! What a model changes in one of these programs is done there at once: no copy is reviewed first. So every use is recorded.

pub mod antigravity;

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::agent::events::short;
use crate::config;
use crate::disk;
use crate::json::{line, pretty};
use crate::messages::Texts;
use crate::permissions::check_project;
use crate::plans::program;
use crate::send::hash;
use crate::send::process;
use crate::text::{first, length, line_of};

/// How long a program may take to say what it offers. One that is not installed may be brought first.
const PATIENCE: Duration = Duration::from_secs(90);
/// The same for the clients, and how long a tool may work.
const START_S: u32 = 90;
const WORK_S: u32 = 900;
const PROTOCOL: &str = "2025-06-18";
const LONGEST_NAME: usize = 32;
const MOST_TOOLS: usize = 400;
/// The uses of one answer that are kept.
const MOST_CALLS: usize = 300;
/// The clients that can use a connection. Antigravity starts only the programs of its own settings, which are for the whole
/// computer, and each call says which of their tools it may use.
const CLIENTS: [&str; 3] = ["claude", "codex", ANTIGRAVITY];
const ANTIGRAVITY: &str = "agy";

/// Whether somebody can use them. Two providers go through Antigravity.
pub fn can(provider: &str) -> bool {
    CLIENTS.contains(&provider) || provider == "agy-claude"
}

/// Something that a program can do for a model.
#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    pub name: String,
    pub title: String,
    /// It says of itself that it changes nothing.
    pub reads: bool,
    /// The letters that its description adds to every step of an answer.
    pub size: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Connection {
    /// The name that the clients use: small letters, numbers and dashes.
    pub name: String,
    pub label: String,
    pub command: Vec<String>,
    /// Whether the tools that change something are given too.
    pub changes: bool,
    /// The tools that are wanted. One that the program adds later is not, until the user says so.
    pub chosen: Vec<String>,
    pub tools: Vec<Tool>,
}

/// A program that is known, so that nothing has to be written to use it.
pub struct Known {
    pub name: &'static str,
    pub label: &'static str,
    /// What the user has to do in the program itself, as a text.
    pub help: &'static str,
    /// The tools for the usual work. The rest can be added by hand: all of them would weigh more than most messages.
    tools: &'static [&'static str],
    find: fn() -> Option<Vec<String>>,
}

pub const KNOWN: [Known; 1] = [Known {
    name: "roblox-studio",
    label: "Roblox Studio",
    help: "connection_help_roblox",
    tools: &[
        "execute_luau",
        "get_console_output",
        "get_roblox_skill",
        "get_studio_state",
        "insert_asset",
        "inspect_instance",
        "list_roblox_skills",
        "list_roblox_studios",
        "multi_edit",
        "screen_capture",
        "script_grep",
        "script_read",
        "script_search",
        "search_asset",
        "search_game_tree",
        "start_stop_play",
    ],
    find: roblox,
}];

/// Roblox Studio leaves this file where it is installed.
fn roblox() -> Option<Vec<String>> {
    let file = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Roblox").join("mcp.bat");
    (cfg!(windows) && file.is_file()).then(|| vec!["cmd.exe".to_owned(), "/c".to_owned(), file.to_string_lossy().into_owned()])
}

impl Known {
    /// How to start it. Nothing when it is not in this computer.
    pub fn command(&self) -> Option<Vec<String>> {
        (self.find)()
    }
}

impl Connection {
    /// What a model gets.
    pub fn offered(&self) -> impl Iterator<Item = &Tool> {
        self.tools.iter().filter(|tool| (self.changes || tool.reads) && self.chosen.contains(&tool.name))
    }

    /// About how many tokens its tools add to every step of an answer.
    pub fn tokens(&self) -> usize {
        self.offered().map(|tool| tool.size).sum::<usize>() / 4
    }

    /// What is recorded with a message that takes it.
    pub fn record(&self) -> Value {
        json!({"name": self.name, "label": self.label, "changes": self.changes})
    }

    fn of(value: &Value) -> Option<Self> {
        let text = |value: &Value| value.as_str().map(str::to_owned);
        let texts = |value: &Value| value.as_array()?.iter().map(text).collect::<Option<Vec<_>>>();
        let tool = |tool: &Value| {
            let size = tool["size"].as_u64()? as usize;
            Some(Tool { name: text(&tool["name"])?, title: text(&tool["title"])?, reads: tool["reads"].as_bool()?, size })
        };
        let found = Connection {
            name: text(&value["name"])?,
            label: text(&value["label"])?,
            command: texts(&value["command"])?,
            changes: value["changes"].as_bool()?,
            chosen: texts(&value["chosen"])?,
            tools: value["tools"].as_array()?.iter().map(tool).collect::<Option<_>>()?,
        };
        (is_name(&found.name) && is_command(&found.command)).then_some(found)
    }

    fn stored(&self) -> Value {
        let tool = |tool: &Tool| json!({"name": tool.name, "title": tool.title, "reads": tool.reads, "size": tool.size});
        json!({
            "name": self.name, "label": self.label, "command": self.command, "changes": self.changes, "chosen": self.chosen,
            "tools": self.tools.iter().map(tool).collect::<Vec<_>>(),
        })
    }
}

fn is_name(name: &str) -> bool {
    let fits = |ch: char| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-';
    !name.is_empty() && name.len() <= LONGEST_NAME && name.chars().all(fits) && name != "web"
}

/// The name of a tool goes in an option of the clients, next to others.
fn is_tool(name: &str) -> bool {
    !name.is_empty() && name.len() <= 128 && name.chars().all(|ch| ch.is_ascii_alphanumeric() || "_-.".contains(ch))
}

fn is_command(command: &[String]) -> bool {
    command.first().is_some_and(|program| !program.trim().is_empty()) && !command.iter().flat_map(|word| word.chars()).any(char::is_control)
}

/// A name for the clients, from what a program calls itself.
fn name_from(label: &str) -> String {
    let mut name = String::new();
    for ch in label.chars() {
        if ch.is_ascii_alphanumeric() {
            name.push(ch.to_ascii_lowercase());
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    let name = first(&name, LONGEST_NAME).trim_end_matches('-').to_owned();
    if is_name(&name) { name } else { "program".to_owned() }
}

fn file(home: &Path) -> PathBuf {
    home.join("connections.json")
}

fn texts(home: &Path) -> &'static Texts {
    Texts::of(config::language(home))
}

fn all(home: &Path) -> Result<Map<String, Value>, String> {
    let path = file(home);
    let trouble = |why: &str| texts(home).with("err_read", &[("path", &path.to_string_lossy()), ("detail", why)]);
    match std::fs::read(&path) {
        Ok(raw) => serde_json::from_slice(&raw).map_err(|why| trouble(&why.to_string())),
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(why) => Err(trouble(&why.to_string())),
    }
}

/// The connections of a project.
pub fn list(home: &Path, project: &str) -> Result<Vec<Connection>, String> {
    let all = all(home)?;
    let own = all.get(project).map_or(&[][..], |own| own.as_array().map(Vec::as_slice).unwrap_or_default());
    let found: Option<Vec<_>> = own.iter().map(Connection::of).collect();
    found.ok_or_else(|| texts(home).with("connection_err_file", &[("path", &file(home).to_string_lossy())]))
}

fn keep(home: &Path, project: &str, own: &[Connection]) -> Result<(), String> {
    check_project(home, project).map_err(|stop| stop.why(texts(home)))?;
    let mut all = all(home)?;
    if own.is_empty() {
        all.remove(project);
    } else {
        all.insert(project.to_owned(), own.iter().map(Connection::stored).collect());
    }
    disk::replace(&file(home), (pretty(&Value::Object(all)) + "\n").as_bytes())
        .map_err(|why| texts(home).with("err_unexpected", &[("detail", &why.to_string())]))
}

/// What starts a command. On Windows, one that is a script needs the program that reads it.
fn startable(mut command: Vec<String>) -> Vec<String> {
    let is_script = |path: PathBuf| path.extension().is_some_and(|end| end.eq_ignore_ascii_case("cmd") || end.eq_ignore_ascii_case("bat"));
    if cfg!(windows) && command.first().and_then(|name| program(name)).is_some_and(is_script) {
        command.splice(0..0, ["cmd.exe".to_owned(), "/c".to_owned()]);
    }
    command
}

/// What the user does with the connections of a project.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// Add a known program, by its name.
    Known(String),
    /// Add any other, by the command that starts it.
    Command(Vec<String>),
    Remove(String),
    /// Let the models change things with it, or only look.
    Changes(String, bool),
    /// Give one of its tools, or keep it.
    Tool(String, String, bool),
    /// Ask it again what it offers.
    Renew(String),
}

/// Do it, and give the connections as they are left.
pub fn change(home: &Path, project: &str, change: Change) -> Result<Vec<Connection>, String> {
    let texts = texts(home);
    let mut own = list(home, project)?;
    let unknown = |name: &str| texts.with("connection_err_unknown", &[("name", name), ("project", project)]);
    let of = |own: &[Connection], name: &str| own.iter().position(|one| one.name == name).ok_or_else(|| unknown(name));
    match change {
        Change::Known(name) => {
            let known = KNOWN.iter().find(|known| known.name == name).ok_or_else(|| unknown(&name))?;
            let command = known.command().ok_or_else(|| texts.with("connection_err_absent", &[("name", known.label)]))?;
            let (_, tools) = ask(&command, texts)?;
            let chosen = tools.iter().map(|tool| tool.name.clone()).filter(|name| known.tools.contains(&name.as_str())).collect();
            own.retain(|one| one.name != known.name);
            own.push(Connection { name, label: known.label.to_owned(), command, changes: false, chosen, tools });
        }
        Change::Command(command) => {
            if !is_command(&command) {
                return Err(texts.get("connection_err_command").to_owned());
            }
            let command = startable(command);
            let (label, tools) = ask(&command, texts)?;
            let base = name_from(&label);
            let is_taken = |name: &String| own.iter().any(|one| one.name == *name && one.command != command);
            let numbered = (2..).map(|at| format!("{}-{at}", first(&base, LONGEST_NAME - 4)));
            let name = std::iter::once(base.clone()).chain(numbered).find(|name| !is_taken(name)).unwrap_or(base);
            own.retain(|one| one.name != name);
            let chosen = tools.iter().map(|tool| tool.name.clone()).collect();
            own.push(Connection { name, label, command, changes: false, chosen, tools });
        }
        Change::Remove(name) => {
            let at = of(&own, &name)?;
            own.remove(at);
        }
        Change::Changes(name, changes) => {
            let at = of(&own, &name)?;
            own[at].changes = changes;
        }
        Change::Tool(name, tool, is_wanted) => {
            let at = of(&own, &name)?;
            if !own[at].tools.iter().any(|known| known.name == tool) {
                return Err(texts.with("connection_err_tool", &[("name", &own[at].label), ("tool", &tool)]));
            }
            own[at].chosen.retain(|chosen| *chosen != tool);
            if is_wanted {
                own[at].chosen.push(tool);
            }
        }
        Change::Renew(name) => {
            let at = of(&own, &name)?;
            let known = KNOWN.iter().find(|known| known.name == name).and_then(Known::command);
            // A known program may have moved with its last version.
            own[at].command = known.unwrap_or_else(|| own[at].command.clone());
            own[at].tools = ask(&own[at].command, texts)?.1;
        }
    }
    keep(home, project, &own)?;
    Ok(own)
}

/// Whether a client can use all of these on this computer.
pub fn reach(chosen: &[Connection], client: &str) -> bool {
    let known = if client == ANTIGRAVITY { antigravity::servers() } else { Vec::new() };
    can(client) && (client != ANTIGRAVITY || chosen.iter().all(|one| antigravity::name_of(one, &known).is_some()))
}

/// Whether a message can go out with these connections to this many models, and the reason when it cannot.
pub fn check(chosen: &[Connection], clients: &[Option<&str>], texts: &Texts) -> Result<(), String> {
    let Some(first) = chosen.first() else { return Ok(()) };
    if let Some(empty) = chosen.iter().find(|one| one.offered().next().is_none()) {
        return Err(texts.with("connection_err_empty", &[("name", &empty.label)]));
    }
    if !clients.iter().all(|client| client.is_some_and(|client| CLIENTS.contains(&client))) {
        return Err(texts.with("connection_err_client", &[("name", &first.label)]));
    }
    if clients.contains(&Some(ANTIGRAVITY)) {
        let known = antigravity::servers();
        if let Some(one) = chosen.iter().find(|one| antigravity::name_of(one, &known).is_none()) {
            let add = format!("agy mcp add {} -- {}", one.name, line_of(&one.command));
            return Err(texts.with("connection_err_antigravity", &[("name", &one.label), ("command", &add)]));
        }
    }
    // Two models that change the same place at once would undo each other.
    if let Some(one) = chosen.iter().find(|one| one.changes).filter(|_| clients.len() > 1) {
        return Err(texts.with("connection_err_several", &[("name", &one.label)]));
    }
    Ok(())
}

/// What a model is told about them.
pub fn rule(chosen: &[Connection]) -> Option<String> {
    let names = |changes: bool| chosen.iter().filter(|one| one.changes == changes).map(|one| one.label.as_str()).collect::<Vec<_>>();
    let (looks, changes) = (names(false), names(true));
    let mut told = Vec::new();
    if !looks.is_empty() {
        told.push(format!(
            "You have tools of {}, open on the computer of the person. Use them to see what you need instead of asking for it. They \
             only look: when something has to change, give the change for the person to make.",
            looks.join(" and ")
        ));
    }
    if !changes.is_empty() {
        told.push(format!(
            "You have tools of {}, open on the computer of the person, and with them you do the work there yourself. What you change \
             is done at once and nobody reviews it first: look before you change something, change only what was asked, never delete, \
             close or publish anything that the person did not name, and check the result. End with what you changed and where.",
            changes.join(" and ")
        ));
    }
    (!told.is_empty()).then(|| told.join("\n"))
}

/// A text as the settings of Codex write it. The marks of JSON are a part of theirs.
fn quoted(text: &str) -> String {
    Value::from(text).to_string()
}

fn list_of<'a>(texts: impl Iterator<Item = &'a str>) -> String {
    format!("[{}]", texts.map(quoted).collect::<Vec<_>>().join(","))
}

/// The options that give them to Codex for one call.
pub fn for_codex(chosen: &[Connection]) -> Vec<String> {
    let mut args = Vec::new();
    for one in chosen {
        let (program, rest) = (one.command.first().map(String::as_str).unwrap_or_default(), one.command.iter().skip(1));
        let settings = [
            ("command", quoted(program)),
            ("args", list_of(rest.map(String::as_str))),
            ("enabled_tools", list_of(one.offered().map(|tool| tool.name.as_str()))),
            // Nobody can be asked during the call, and it only has the tools that the user chose.
            ("default_tools_approval_mode", quoted("approve")),
            ("startup_timeout_sec", START_S.to_string()),
            ("tool_timeout_sec", WORK_S.to_string()),
        ];
        args.extend(settings.into_iter().flat_map(|(name, value)| ["-c".to_owned(), format!("mcp_servers.{}.{name}={value}", one.name)]));
    }
    args.extend(rule(chosen).into_iter().flat_map(|rule| ["-c".to_owned(), format!("developer_instructions={}", quoted(&rule))]));
    args
}

/// Whether a call of Codex has any.
pub fn is_in(args: &[String]) -> bool {
    let is_one = |arg: &String| arg.starts_with("mcp_servers.") || arg == "--mcp-config" || arg.starts_with('{') && arg.contains("\"mcp(");
    args.iter().any(is_one)
}

/// What Antigravity needs: the rules of the call, which are never saved, and what its model is told.
pub fn for_antigravity(chosen: &[Connection]) -> Option<(Value, String)> {
    let known = antigravity::servers();
    let (mut allowed, mut told) = (Vec::new(), rule(chosen)?);
    let mut denied = ["command(*)", "write_file(*)"].map(str::to_owned).to_vec();
    for one in chosen {
        let server = antigravity::name_of(one, &known)?;
        let tools: Vec<&str> = one.offered().map(|tool| tool.name.as_str()).collect();
        allowed.extend(tools.iter().map(|tool| format!("mcp({server}/{tool})")));
        // The user may allow more in Antigravity, and this message does not.
        let rest = one.tools.iter().map(|tool| tool.name.as_str()).filter(|name| !tools.contains(name));
        denied.extend(rest.map(|tool| format!("mcp({server}/{tool})")));
        // A tool that is denied ends the call without an answer.
        let tools = tools.join(", ");
        told +=
            &format!("\nThe ones of {} are in the MCP server {server}. Calling any other than these ends your answer: {tools}.", one.label);
    }
    Some((json!({"allow": allowed, "deny": denied}), told))
}

/// The options that give them to Claude Code for one call, whose own tools are these. What starts each program goes in a file.
pub fn for_claude(home: &Path, chosen: &[Connection], own: &[&str]) -> std::io::Result<Vec<String>> {
    let start = |one: &Connection| {
        let (program, rest) = (one.command.first(), one.command.iter().skip(1).collect::<Vec<_>>());
        (one.name.clone(), json!({"type": "stdio", "command": program, "args": rest, "timeout": WORK_S * 1000}))
    };
    let servers = line(&json!({"mcpServers": chosen.iter().map(start).collect::<Map<_, _>>()}));
    let path = std::path::absolute(home.join("connections").join(format!("{}.json", hash::short(&servers))))?;
    if std::fs::read(&path).ok().is_none_or(|kept| kept != servers.as_bytes()) {
        disk::replace(&path, servers.as_bytes())?;
    }
    let (mut allowed, mut denied) = (own.iter().map(|&tool| tool.to_owned()).collect::<Vec<_>>(), Vec::new());
    for one in chosen {
        for tool in &one.tools {
            let is_offered = one.offered().any(|offered| offered.name == tool.name);
            if is_offered { &mut allowed } else { &mut denied }.push(format!("mcp__{}__{}", one.name, tool.name));
        }
    }
    let mut args = ["--tools", &own.join(","), "--strict-mcp-config", "--mcp-config"].map(str::to_owned).to_vec();
    args.extend([path.to_string_lossy().into_owned(), "--allowedTools".to_owned(), allowed.join(",")]);
    if !denied.is_empty() {
        args.extend(["--disallowedTools".to_owned(), denied.join(",")]);
    }
    Ok(args)
}

/// The tool of a program that Claude Code names as its own, with the program.
pub fn named(tool: &str) -> Option<(&str, &str)> {
    tool.strip_prefix("mcp__")?.split_once("__")
}

/// On what a tool was used, in a few words.
pub fn target(given: &Value) -> String {
    const SAYS: [&str; 8] = ["file_path", "target_file", "path", "instance_path", "name", "query", "url", "code"];
    let Some(given) = given.as_object() else { return String::new() };
    let said = SAYS.iter().filter_map(|name| given.get(*name)).chain(given.values()).find_map(Value::as_str);
    said.map(short).unwrap_or_default()
}

/// What a client did with the connections, from the events that it wrote, in order.
pub fn calls(output: &str) -> Vec<Value> {
    let mut found: Vec<Value> = Vec::new();
    for event in output.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()) {
        let step = &event["step_update"];
        if let Some((server, tool, given)) = antigravity::used(step) {
            let is_well = step["state"] == "DONE";
            match found.iter_mut().rfind(|one| one["id"] == step["step_index"]) {
                Some(one) => one["ok"] = is_well.into(),
                None => found.push(json!({
                    "id": step["step_index"], "connection": name_from(server), "tool": tool, "on": target(given), "ok": is_well,
                })),
            }
        }
        let parts = event["message"]["content"].as_array().map(Vec::as_slice).unwrap_or_default();
        match event["type"].as_str() {
            Some("item.started" | "item.completed") if event["item"]["type"] == "mcp_tool_call" => {
                let item = &event["item"];
                let is_well = item["status"] == "completed" && item["error"].is_null();
                // Until it ends, nobody knows whether it was done.
                match found.iter_mut().rfind(|one| one["id"] == item["id"]) {
                    Some(one) => one["ok"] = is_well.into(),
                    None => found.push(json!({
                        "id": item["id"], "connection": item["server"], "tool": item["tool"], "on": target(&item["arguments"]), "ok": is_well,
                    })),
                }
            }
            Some("assistant") => {
                for part in parts.iter().filter(|part| part["type"] == "tool_use") {
                    let Some((connection, tool)) = part["name"].as_str().and_then(named) else { continue };
                    found
                        .push(json!({"id": part["id"], "connection": connection, "tool": tool, "on": target(&part["input"]), "ok": false}));
                }
            }
            Some("user") => {
                for part in parts.iter().filter(|part| part["type"] == "tool_result") {
                    if let Some(one) = found.iter_mut().rfind(|one| one["id"] == part["tool_use_id"]) {
                        one["ok"] = (part["is_error"] != true).into();
                    }
                }
            }
            _ => {}
        }
    }
    found.truncate(MOST_CALLS);
    found.iter_mut().filter_map(Value::as_object_mut).for_each(|one| drop(one.remove("id")));
    found
}

/// A tool, how many times it was used, and how many of them went wrong.
type Used<'a> = (&'a str, usize, usize);

/// What was used of each program.
fn summary(calls: &[Value]) -> Vec<(&str, Vec<Used<'_>>)> {
    let mut all: Vec<(&str, Vec<Used>)> = Vec::new();
    for call in calls {
        let (Some(of), Some(tool)) = (call["connection"].as_str(), call["tool"].as_str()) else { continue };
        let at = all.iter().position(|(known, _)| *known == of).unwrap_or_else(|| {
            all.push((of, Vec::new()));
            all.len() - 1
        });
        let tools = &mut all[at].1;
        let at = tools.iter().position(|(known, ..)| *known == tool).unwrap_or_else(|| {
            tools.push((tool, 0, 0));
            tools.len() - 1
        });
        tools[at].1 += 1;
        tools[at].2 += usize::from(call["ok"] != true);
    }
    all
}

/// The same in words, for each program.
pub fn told(calls: &[Value], taken: &Value, texts: &Texts) -> Vec<String> {
    let label = |name: &str| {
        let taken = taken.as_array().map(Vec::as_slice).unwrap_or_default();
        // Antigravity calls them by the name that its own settings give them.
        let only = || if let [one] = taken { Some(one) } else { None };
        let known = taken.iter().find(|one| one["name"] == name).or_else(only);
        known.and_then(|one| one["label"].as_str()).unwrap_or(name).to_owned()
    };
    let one = |&(tool, times, wrong): &Used| {
        let times = if times > 1 { format!(" ×{times}") } else { String::new() };
        let wrong = if wrong > 0 { texts.with("connection_wrong", &[("count", &wrong.to_string())]) } else { String::new() };
        format!("{tool}{times}{wrong}")
    };
    let all = summary(calls);
    let tools = |tools: &[Used]| tools.iter().map(one).collect::<Vec<_>>().join(", ");
    all.iter().map(|(of, used)| texts.with("connection_used", &[("name", &label(of)), ("tools", &tools(used))])).collect()
}

/// Start a program, and ask it what it is called and what it offers. It is ended as soon as it says so.
fn ask(command: &[String], texts: &Texts) -> Result<(String, Vec<Tool>), String> {
    let (program, rest) = command.split_first().ok_or_else(|| texts.get("connection_err_command").to_owned())?;
    let whole = command.join(" ");
    let shown = first(&whole, 200);
    let trouble = |why: &str| texts.with("connection_err_start", &[("command", shown), ("detail", why)]);
    let mut start = Command::new(program);
    start.args(rest).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut started = process::start(&mut start, false).map_err(|why| trouble(&why.to_string()))?;
    let told = if started.resume() { talk(&mut started.child) } else { Err(String::new()) };
    started.end();
    let _ = started.child.wait();
    told.map_err(|why| trouble(&why))
}

fn talk(child: &mut std::process::Child) -> Result<(String, Vec<Tool>), String> {
    let (Some(mut input), Some(output), Some(errors)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
        return Err(String::new());
    };
    let (tell, told) = channel::<Result<Value, String>>();
    let complaints = std::thread::spawn(move || {
        let mut said = Vec::new();
        let _ = BufReader::new(errors).read_to_end(&mut said);
        String::from_utf8_lossy(&said).into_owned()
    });
    std::thread::spawn(move || {
        for line in BufReader::new(output).split(b'\n').map_while(Result::ok) {
            if let Ok(message) = serde_json::from_slice::<Value>(&line)
                && tell.send(Ok(message)).is_err()
            {
                return;
            }
        }
        // What it says of its troubles only matters when it ends without an answer.
        let _ = tell.send(Err(complaints.join().unwrap_or_default()));
    });
    let until = Instant::now() + PATIENCE;
    let mut say = |message: Value| input.write_all((line(&message) + "\n").as_bytes()).and_then(|()| input.flush());
    let answer = |id: u32| loop {
        match told.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(Ok(message)) if message["id"] == id => {
                return match message.get("result") {
                    Some(result) => Ok(result.clone()),
                    None => Err(message["error"]["message"].as_str().unwrap_or_default().to_owned()),
                };
            }
            Ok(Ok(_)) => {}
            Ok(Err(said)) => {
                let said = said.trim();
                return Err(said.chars().skip(length(said).saturating_sub(400)).collect());
            }
            Err(RecvTimeoutError::Timeout) => return Err(format!("{} s", PATIENCE.as_secs())),
            Err(RecvTimeoutError::Disconnected) => return Err(String::new()),
        }
    };
    let about =
        json!({"protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": {"name": "chorastra", "version": env!("CARGO_PKG_VERSION")}});
    // If it has already ended, the reason is in what it wrote.
    let _ = say(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": about}));
    let hello = answer(1)?;
    let label = ["title", "name"].iter().find_map(|name| hello["serverInfo"][*name].as_str()).unwrap_or_default();
    let label: String = first(label.trim(), 40).chars().filter(|ch| !ch.is_control()).collect();
    let _ = say(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let (mut tools, mut next, mut id) = (Vec::new(), None, 2);
    loop {
        let params = next.as_ref().map_or(json!({}), |cursor: &Value| json!({"cursor": cursor}));
        let _ = say(json!({"jsonrpc": "2.0", "id": id, "method": "tools/list", "params": params}));
        let page = answer(id)?;
        tools.extend(page["tools"].as_array().into_iter().flatten().filter_map(tool_of));
        next = page.get("nextCursor").filter(|cursor| cursor.is_string()).cloned();
        id += 1;
        if next.is_none() || tools.len() >= MOST_TOOLS {
            break;
        }
    }
    tools.truncate(MOST_TOOLS);
    tools.sort_by(|one, other| other.reads.cmp(&one.reads).then_with(|| one.name.cmp(&other.name)));
    Ok((if label.is_empty() { "MCP".to_owned() } else { label }, tools))
}

fn tool_of(tool: &Value) -> Option<Tool> {
    let name = tool["name"].as_str().filter(|name| is_tool(name))?;
    let about = &tool["annotations"];
    let title = [&tool["title"], &about["title"]].into_iter().find_map(Value::as_str).unwrap_or(name);
    // One that does not say that it only looks may change something.
    let reads = about["readOnlyHint"] == true && about["destructiveHint"] != true;
    let told = json!({"name": name, "description": tool["description"], "inputSchema": tool["inputSchema"]});
    Some(Tool { name: name.to_owned(), title: first(title, 80).to_owned(), reads, size: length(&line(&told)) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, reads: bool) -> Tool {
        Tool { name: name.to_owned(), title: name.to_owned(), reads, size: 400 }
    }

    fn studio(changes: bool) -> Connection {
        let chosen = ["look", "write"].map(str::to_owned).to_vec();
        let tools = vec![tool("look", true), tool("other", true), tool("write", false)];
        let command = ["cmd.exe", "/c", r"C:\A b\mcp.bat"].map(str::to_owned).to_vec();
        Connection { name: "studio".into(), label: "My Studio".into(), command, changes, chosen, tools }
    }

    #[test]
    fn without_leave_a_model_only_looks() {
        let names = |one: &Connection| one.offered().map(|tool| tool.name.clone()).collect::<Vec<_>>();
        assert_eq!((names(&studio(false)), studio(false).tokens()), (vec!["look".to_owned()], 100));
        assert_eq!((names(&studio(true)), studio(true).tokens()), (vec!["look".to_owned(), "write".to_owned()], 200));
        assert!(rule(&[studio(false)]).unwrap().contains("only look"));
        assert!(rule(&[studio(true)]).unwrap().contains("nobody reviews"));
        assert_eq!(rule(&[]), None);
    }

    #[test]
    fn a_connection_is_read_as_it_was_kept() {
        let one = studio(true);
        assert_eq!(Connection::of(&one.stored()), Some(one.clone()));
        for (key, wrong) in [("name", json!("A.b")), ("name", json!("web")), ("command", json!([])), ("command", json!(["a\nb"]))] {
            let mut kept = one.stored();
            kept[key] = wrong;
            assert_eq!(Connection::of(&kept), None);
        }
    }

    #[test]
    fn codex_gets_only_the_tools_that_were_chosen() {
        let args = for_codex(&[studio(false)]);
        assert!(args.contains(&r#"mcp_servers.studio.args=["/c","C:\\A b\\mcp.bat"]"#.to_owned()), "{args:?}");
        assert!(args.contains(&r#"mcp_servers.studio.enabled_tools=["look"]"#.to_owned()));
        assert!(args.iter().any(|arg| arg.starts_with("developer_instructions=\"You have tools of My Studio")));
        assert!(is_in(&args) && !is_in(&["-c".to_owned()]));
        assert!(for_codex(&[]).is_empty());
    }

    #[test]
    fn claude_is_denied_the_rest() {
        let home = std::env::temp_dir().join(format!("chorastra-connections-{}", std::process::id()));
        let args = for_claude(&home, &[studio(false)], &["WebSearch"]).unwrap();
        let after = |name: &str| args.iter().position(|arg| arg == name).map(|at| args[at + 1].as_str()).unwrap();
        assert_eq!(after("--allowedTools"), "WebSearch,mcp__studio__look");
        assert_eq!(after("--disallowedTools"), "mcp__studio__other,mcp__studio__write");
        let kept: Value = serde_json::from_slice(&std::fs::read(after("--mcp-config")).unwrap()).unwrap();
        assert_eq!(kept["mcpServers"]["studio"]["args"], json!(["/c", r"C:\A b\mcp.bat"]));
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn only_one_model_changes_things_at_a_time() {
        let texts = Texts::of("en");
        let (claude, codex, gemini) = (Some("claude"), Some("codex"), Some("agy"));
        assert!(check(&[studio(false)], &[claude, codex], texts).is_ok());
        assert!(check(&[studio(true)], &[codex], texts).is_ok());
        assert!(check(&[studio(true)], &[claude, codex], texts).is_err());
        assert!(check(&[studio(false)], &[gemini], texts).is_err(), "Antigravity does not have it");
        assert!(can("agy-claude") && can("codex") && !can("ollama"));
        assert!(check(&[studio(false)], &[None], texts).is_err());
        assert!(check(&[Connection { chosen: Vec::new(), ..studio(true) }], &[codex], texts).is_err());
        assert!(check(&[], &[None, gemini], texts).is_ok());
    }

    #[test]
    fn what_was_done_is_known_even_when_it_did_not_end() {
        let codex = [
            r#"{"type":"item.started","item":{"id":"1","type":"mcp_tool_call","server":"studio","tool":"look","arguments":{"path":"game.Lamp"},"status":"in_progress"}}"#,
            r#"{"type":"item.completed","item":{"id":"1","type":"mcp_tool_call","server":"studio","tool":"look","arguments":{},"error":null,"status":"completed"}}"#,
            r#"{"type":"item.started","item":{"id":"2","type":"mcp_tool_call","server":"studio","tool":"write","arguments":{"n":1,"source":"a\nb"},"status":"in_progress"}}"#,
            "not json",
        ];
        let expected = [
            json!({"connection": "studio", "tool": "look", "on": "game.Lamp", "ok": true}),
            json!({"connection": "studio", "tool": "write", "on": "a b", "ok": false}),
        ];
        assert_eq!(calls(&codex.join("\n")), expected);
        let claude = [
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":"mcp__studio__look","input":{"path":"game.Lamp"}},{"type":"tool_use","id":"w","name":"WebSearch","input":{}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"b","name":"mcp__studio__write","input":{"source":"a b"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"b","is_error":true}]}}"#,
        ];
        assert_eq!(calls(&claude.join("\n")), expected);
    }

    #[test]
    fn a_program_gives_its_own_name() {
        assert_eq!(name_from("My  Server (v2)"), "my-server-v2");
        assert_eq!((name_from("ñ"), name_from("Web")), ("program".to_owned(), "program".to_owned()));
        assert_eq!(name_from(&"a".repeat(80)).len(), LONGEST_NAME);
    }

    #[test]
    fn a_tool_that_does_not_say_so_may_change_things() {
        let reads = |about: Value| tool_of(&json!({"name": "x", "annotations": about})).unwrap().reads;
        assert!(reads(json!({"readOnlyHint": true})));
        assert!(!reads(json!({"readOnlyHint": true, "destructiveHint": true})));
        assert!(!reads(json!({})) && !reads(Value::Null));
        assert_eq!(tool_of(&json!({"name": "a b"})), None);
    }
}
