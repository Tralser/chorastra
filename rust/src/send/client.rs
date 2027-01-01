//! The official clients and the local servers: how each one is called, and how its answer is read.
//!
//! Every call is a program of its own, so stopping it stops the call. No client gets tools or a key that is billed apart.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::checks::tools_flags_checked;
use super::failure;
use super::files::Rules;
use super::images::Image;
use super::local::Address;
use super::store::{Outcome, Reading};
use super::web::Web;
use crate::clock::utc;
use crate::commands::ask_args::EFFORTS;
use crate::config;
use crate::connections::{self, Connection};
use crate::json::{is_set, line};
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected, Stop, py_repr_str};
use crate::permissions;
use crate::plans::{self, Provider, program};
use crate::session::Session;
use crate::text::{is_space, one_decimal};

/// What lightens a call of Claude Code without tools: nothing of its own around the message, and a cache of five minutes.
/// How long Claude Code waits for the programs of a call to start, which may have to be brought first.
const PATIENT: [(&str, &str); 1] = [("MCP_TIMEOUT", "90000")];
pub const LEAN: [(&str, &str); 6] = [
    ("CLAUDE_CODE_DISABLE_CLAUDE_MDS", "1"),
    ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
    ("CLAUDE_CODE_DISABLE_GIT_INSTRUCTIONS", "1"),
    ("CLAUDE_CODE_DISABLE_BUNDLED_SKILLS", "1"),
    ("CLAUDE_CODE_DISABLE_CLAUDE_API_SKILL", "1"),
    ("FORCE_PROMPT_CACHING_5M", "1"),
];
/// What lightens a call of Codex without subagents, plugins, apps, tool suggestions, sleep, or system skills.
pub const CODEX_LEAN_ARGS: [&str; 14] = [
    "--disable",
    "plugins",
    "--disable",
    "apps",
    "--disable",
    "tool_suggest",
    "--disable",
    "sleep_tool",
    "-c",
    "agents.enabled=false",
    "-c",
    "skills.bundled.enabled=false",
    "-c",
    "skills.include_instructions=false",
];
/// The files with what Codex has to know for a chat, in the folder of the call: without the web, when it can ask for it, and with it.
const CHAT_RULES: [(&str, Web); 3] =
    [("chat_rules.md", Web::No), ("chat_rules_offered.md", Web::Offered), ("chat_rules_web.md", Web::Here)];
/// A question has everything it needs in the message, so Codex goes without what it takes to work on a folder. It is less than
/// a third of what it sends by itself with each message.
const CODEX_CHAT_ARGS: [&str; 26] = [
    "-c",
    "include_permissions_instructions=false",
    "-c",
    "include_environment_context=false",
    "-c",
    "include_apps_instructions=false",
    "-c",
    "include_collaboration_mode_instructions=false",
    "--disable",
    "shell_tool",
    "--disable",
    "unified_exec",
    "--disable",
    "multi_agent",
    "--disable",
    "goals",
    "--disable",
    "view_image",
    "--disable",
    "image_generation",
    "--disable",
    "browser_use",
    "--disable",
    "computer_use",
    "--disable",
    "in_app_browser",
];
/// Without the web, Codex does not need the program that its tools are called through. The web does not work without it.
const CODEX_WITHOUT_TOOLS: [&str; 2] = ["--disable", "code_mode_host"];
/// Without it, Antigravity may try a tool, be denied and return an empty answer that is billed whole.
const TEXT_ONLY: &str = "\n\n[Chorastra] Respond with text only. Do not call tools, run commands, or open files. \
                         Use the information in this message and state what is missing.";
/// Antigravity always carries its search, so it does not have to ask for it.
const TEXT_AND_WEB: &str = "\n\n[Chorastra] Answer with text, directly and without a plan. Do not run commands or open files: \
                            use the information in this message and state what is missing.";
/// Antigravity never pays with the credits of the user.
const WITHOUT_CREDITS: &str = "{\"useG1Credits\": false}";
/// The longest command line that is safe on Windows.
pub const LONGEST_COMMAND: usize = 30_000;

pub enum Kind {
    Claude,
    Antigravity,
    Codex,
    /// A server on this computer.
    Local {
        url: String,
        model: String,
        style: String,
    },
    /// The simulated provider of the tests.
    Fake {
        behavior: String,
    },
}

pub struct Client {
    pub provider: Provider,
    pub kind: Kind,
}

/// What goes in the file of rules that a call names, with its name.
pub fn chat_rules(args: &[String]) -> Option<(&'static str, String)> {
    let named = |name: &str| args.iter().any(|arg| arg.ends_with(&format!("\"{name}\"")));
    let (name, web) = CHAT_RULES.into_iter().find(|(name, _)| named(name))?;
    let rule = web.rule().unwrap_or_else(|| {
        let has_tools = connections::is_in(args);
        if has_tools { "There is no web either." } else { "There is no web either: do not call tools." }.to_owned()
    });
    Some((name, include_str!("../../assets/chat_rules.md").replace("{web}", &rule)))
}

/// A program ready to start.
pub struct Call {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub input: Option<String>,
    pub env: Vec<(String, String)>,
    /// Where it runs, for an agent. Any other call has a folder of its own.
    pub folder: Option<PathBuf>,
}

/// How an agent works on some files.
pub struct Work<'a> {
    pub folder: &'a Path,
    pub mode: &'a str,
    /// The only tools it may have, or all the usual ones.
    pub tools: Option<&'a [&'a str]>,
    /// The programs of this computer that it can use.
    pub connections: &'a [Connection],
}

/// The length of a command line on Windows, with the marks that some arguments need.
fn command_length(program: &Path, args: &[String]) -> usize {
    let cells = |arg: &str| {
        let is_quoted = arg.is_empty() || arg.contains([' ', '\t']);
        let (mut cells, mut slashes) = (arg.encode_utf16().count() + if is_quoted { 2 } else { 0 }, 0);
        for ch in arg.chars() {
            if ch == '"' {
                cells += slashes + 1;
            }
            slashes = if ch == '\\' { slashes + 1 } else { 0 };
        }
        cells + if is_quoted { slashes } else { 0 }
    };
    args.iter().map(|arg| cells(arg) + 1).sum::<usize>() + cells(&program.to_string_lossy())
}

/// The program of a client. Nothing for a script, which would pass the message through a shell.
pub fn executable(client: &str) -> Option<PathBuf> {
    native(client, Texts::of("en")).ok()
}

/// Checked version of `executable` in the language of the installation.
pub fn executable_checked(client: &str, home: &Path) -> Answer<PathBuf> {
    native(client, Texts::of(config::language(home))).map_err(Stop::Refuse)
}

/// The program that a name stands for, or why it cannot be used, matching `adapters.native_exe`.
pub fn native(name: &str, texts: &Texts) -> Result<PathBuf, String> {
    let usual = || {
        let path = std::env::home_dir()?.join(".local").join("bin").join("claude.exe");
        (name == "claude" && path.is_file()).then_some(path)
    };
    let Some(path) = program(name).or_else(usual) else {
        return Err(match crate::setup::CLIENTS.iter().find(|(client, ..)| *client == name) {
            Some((_, _, url)) => texts.with("cli_err_client_missing", &[("provider", name), ("url", url)]),
            None => texts.with("cli_executable_missing", &[("name", name)]),
        });
    };
    let shown = path.to_string_lossy();
    if [".cmd", ".bat"].iter().any(|end| shown.to_lowercase().ends_with(end)) {
        return Err(texts.with("cli_executable_shim", &[("name", name), ("path", &shown)]));
    }
    Ok(path)
}

/// Where a local model of the settings answers, how, and the name its server knows it by.
pub fn local_model(session: &Session, name: &str) -> Option<(String, String, String)> {
    let models = crate::config::local_models_of(&session.settings);
    let own = models.iter().find(|model| model["name"] == name)?;
    let field = |key: &str| own[key].as_str().map(|text| text.trim_matches(is_space).to_owned());
    let style = field("style")?;
    Some((endpoint(own["url"].as_str()?, &style)?, style, field("model")?))
}

/// Whether a name can be an argument without being taken for an option.
fn is_plain_name(name: &str) -> bool {
    name.len() <= 128
        && name.starts_with(|ch: char| ch.is_ascii_alphanumeric())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._:/-".contains(&b))
}

/// The model that Antigravity uses when nobody chooses one.
pub fn usual_family(provider: &str) -> Option<&'static str> {
    match provider {
        "agy" => Some("gemini-4-hydrogen"),
        "agy-claude" => Some("claude-sonnet-5-5"),
        _ => None,
    }
}

/// The name of a model of Antigravity without the effort.
pub fn family(name: &str) -> &str {
    match name {
        "opus" => "claude-opus-5-5",
        "sonnet" => "claude-sonnet-5-5",
        "hydrogen" => "gemini-4-hydrogen",
        "neon" => "gemini-4-neon",
        "carbon" => "gemini-4-carbon",
        name => name,
    }
}

/// The full name of a model of Antigravity, which includes the effort.
fn with_effort(base: &str, effort: Option<&str>) -> String {
    let base = family(base);
    let last = base.rsplit('-').next().unwrap_or(base);
    if matches!(last, "low" | "medium" | "high" | "xhigh") || base.starts_with("gemini-pro-orchestrator") {
        return base.to_owned();
    }
    let highest = if base.starts_with("claude-") || base.starts_with("gemini-4-carbon") { "high" } else { "xhigh" };
    let level = match effort.filter(|e| !e.is_empty()).unwrap_or("low") {
        "none" => "low",
        "max" | "xhigh" => highest,
        level => level,
    };
    format!("{base}-{level}")
}

/// Checked model resolution for any `Provider` (including `codex`), matching `cli_common.pick_model`.
pub fn choose_model_for_provider(
    home: &Path,
    session: &Session,
    provider: &Provider,
    work: &str,
    asked: Option<&str>,
    effort: Option<&str>,
) -> Answer<(Option<String>, &'static str)> {
    let rules = plans::model_rules(session);
    let rule = rules.get(&provider.name).filter(|rule| is_set(Some(rule)));
    let rule = rule.and_then(|rule| [work, "*"].iter().filter_map(|key| rule.get(key)).find(|model| is_set(Some(model))));
    let (wanted, source) = match (asked, rule) {
        (Some(asked), _) => (Some(asked), "pedido"),
        (None, Some(rule)) => (Some(rule.as_str().or_unexpected()?), "regla"),
        (None, None) => (None, ""),
    };
    let model = complete_for_provider(home, session, provider, wanted, effort)?;
    let source = match (wanted, &model) {
        (Some(_), _) => source,
        (None, Some(_)) => "predeterminado",
        (None, None) => "cliente",
    };
    Ok((model, source))
}

/// Checked model validation matching `adapters.*.resolve_model` (`err_invalid_field`, `err_agy_claude_model`).
pub fn complete_for_provider(
    home: &Path,
    session: &Session,
    provider: &Provider,
    wanted: Option<&str>,
    effort: Option<&str>,
) -> Answer<Option<String>> {
    if provider.name.starts_with("fake") {
        return Ok(wanted.map(str::to_owned));
    }
    let own = match provider.client {
        Some("agy") => usual_family(&provider.name).map(str::to_owned),
        None => Some(local_model(session, &provider.name).or_unexpected()?.2),
        _ => None,
    };
    let mut model = wanted.map(str::to_owned).or(own);
    if provider.client == Some("agy")
        && let Some(base) = model.as_deref()
    {
        model = Some(with_effort(base, effort));
    }
    if provider.name == "agy-claude"
        && let Some(m) = model.as_deref()
        && !m.starts_with("claude-")
    {
        return Err(Stop::install(home, "err_agy_claude_model", &[("model", m)]));
    }
    Ok(model)
}

/// What a provider receives.
#[derive(Clone, Copy)]
pub struct Content<'a> {
    pub text: &'a str,
    pub images: &'a [Image],
    pub web: Web,
    /// The programs of this computer that it can use while it answers.
    pub connections: &'a [Connection],
}

impl Client {
    pub fn fake(name: &str) -> Self {
        let behavior = name.split_once(':').map_or("", |(_, behavior)| behavior);
        let behavior = if behavior.is_empty() { "ok" } else { behavior }.to_owned();
        Client { provider: Provider::unpaid(name, true), kind: Kind::Fake { behavior } }
    }

    /// Construct a client for any supported provider (`claude`, `agy`, `agy-claude`, `codex`, or configured local model).
    pub fn new(provider: Provider, session: &Session) -> Option<Self> {
        let kind = match provider.client {
            Some("claude") => Kind::Claude,
            Some("agy") => Kind::Antigravity,
            Some("codex") => Kind::Codex,
            Some(_) => return None,
            None => {
                let (url, style, model) = local_model(session, &provider.name)?;
                Kind::Local { url, style, model }
            }
        };
        Some(Client { provider, kind })
    }

    pub fn is_simulated(&self) -> bool {
        matches!(self.kind, Kind::Fake { .. })
    }

    /// Whether the text arrives little by little.
    pub fn streams(&self) -> bool {
        !matches!(self.kind, Kind::Antigravity)
    }

    /// The model to ask for and where the choice comes from. No model means that the client chooses.
    pub fn choose_model(
        &self,
        session: &Session,
        work: &str,
        asked: Option<&str>,
        effort: Option<&str>,
    ) -> Option<(Option<String>, &'static str)> {
        let rules = plans::model_rules(session);
        let rule = rules.get(&self.provider.name).filter(|rule| is_set(Some(rule)));
        let rule = rule.and_then(|rule| [work, "*"].iter().filter_map(|key| rule.get(key)).find(|model| is_set(Some(model))));
        let (wanted, source) = match (asked, rule) {
            (Some(asked), _) => (Some(asked), "pedido"),
            (None, Some(rule)) => (Some(rule.as_str()?), "regla"),
            (None, None) => (None, ""),
        };
        let model = self.complete(wanted, effort)?;
        let source = match (wanted, &model) {
            (Some(_), _) => source,
            (None, Some(_)) => "predeterminado",
            (None, None) => "cliente",
        };
        Some((model, source))
    }

    /// The full name of the model that somebody wants, or of the usual one. Nothing when it cannot be asked for.
    pub fn complete(&self, wanted: Option<&str>, effort: Option<&str>) -> Option<Option<String>> {
        let own = match &self.kind {
            Kind::Antigravity => usual_family(&self.provider.name),
            Kind::Local { model, .. } => Some(model.as_str()),
            _ => None,
        };
        let mut model = wanted.or(own).map(str::to_owned);
        if let (Kind::Antigravity, Some(base)) = (&self.kind, &model) {
            model = Some(with_effort(base, effort));
        }
        if self.provider.commercial && !model.as_deref().is_none_or(is_plain_name) {
            return None;
        }
        if self.provider.name == "agy-claude" && !model.as_deref()?.starts_with("claude-") {
            return None;
        }
        Some(model)
    }

    /// Checked program and arguments that let `claude`, `agy`, or `codex` work on files with their own tools.
    pub fn work_checked(
        &self,
        home: &Path,
        codex_lean: bool,
        prompt: &str,
        model: Option<&str>,
        effort: Option<&str>,
        work: &Work,
    ) -> Answer<Call> {
        if let Some(bad) = model.filter(|m| !is_plain_name(m)) {
            let shown = py_repr_str(bad);
            return Err(Stop::install(home, "err_invalid_field", &[("field", "model"), ("value", &shown)]));
        }
        let client_name = self.provider.client.or_unexpected()?;
        let limits = permissions::options(client_name, work.mode, work.tools).or_unexpected()?;
        let limits: Vec<&str> = limits.iter().map(String::as_str).collect();
        let mut args = Vec::new();
        let mut add = |new: &[&str]| args.extend(new.iter().map(|arg| (*arg).to_owned()));
        match &self.kind {
            Kind::Claude => {
                add(&["-p", "--output-format", "stream-json", "--verbose"]);
                let unexpected = |_| Stop::unexpected();
                if work.connections.is_empty() {
                    add(&limits);
                } else {
                    let (own, free) = limits.split_at(limits.iter().position(|limit| *limit == "--allowedTools").unwrap_or(limits.len()));
                    let free: Vec<&str> = free.get(1).into_iter().flat_map(|all| all.split(',')).collect();
                    add(own);
                    let given = connections::given_to_claude(home, work.connections, &free).map_err(unexpected)?;
                    add(&given.iter().map(String::as_str).collect::<Vec<_>>());
                    add(&["--append-system-prompt", &connections::rule(work.connections).unwrap_or_default()]);
                }
                add(&["--strict-mcp-config"]);
                if let Some(model) = model {
                    add(&["--model", model]);
                }
                if let Some(effort) = effort {
                    add(&["--effort", if effort == "none" { "low" } else { effort }]);
                }
                let program = executable_checked("claude", home)?;
                let env =
                    PATIENT.iter().filter(|_| !work.connections.is_empty()).map(|&(name, value)| (name.into(), value.into())).collect();
                Ok(Call { program, args, input: Some(prompt.to_owned()), env, folder: Some(work.folder.to_owned()) })
            }
            Kind::Antigravity => {
                if prompt.contains('\0') {
                    return Err(Stop::install(home, "cli_agent_null_prompt", &[]));
                }
                let (mut said, mut settings) = (as_message(prompt).or_unexpected()?, WITHOUT_CREDITS.to_owned());
                let edits = work.mode == "edicion";
                if !work.connections.is_empty() {
                    let (permissions, rule) = connections::for_antigravity(work.connections, edits).or_unexpected()?;
                    (settings, said) = (with_permissions(permissions).or_unexpected()?, format!("{said}\n\n[Chorastra] {rule}"));
                }
                add(&["-p", &said, "--output-format", "stream-json"]);
                // In its mode of plans it would only plan to use them.
                if edits || work.connections.is_empty() {
                    add(&limits);
                }
                add(&["--sandbox", "--settings", &settings]);
                if let Some(model) = model {
                    add(&["--model", model]);
                }
                if let Some(effort) = effort {
                    add(&["--effort", effort]);
                }
                let program = executable_checked("agy", home)?;
                if command_length(&program, &args) > LONGEST_COMMAND {
                    return Err(Stop::install(home, "cli_agy_command_too_long", &[]));
                }
                Ok(Call { program, args, input: None, env: Vec::new(), folder: Some(work.folder.to_owned()) })
            }
            Kind::Codex => {
                let reasoning = format!("model_reasoning_effort={}", codex_effort(effort));
                add(&["--ask-for-approval", "never", "exec", "--json"]);
                add(&limits);
                add(&[
                    "--skip-git-repo-check",
                    "--ignore-user-config",
                    "-c",
                    &reasoning,
                    "-c",
                    "project_doc_max_bytes=0",
                    "-c",
                    "web_search=\"live\"",
                ]);
                if codex_lean {
                    add(&CODEX_LEAN_ARGS);
                }
                if let Some(model) = model {
                    add(&["-m", model]);
                }
                add(&connections::for_codex(work.connections).iter().map(String::as_str).collect::<Vec<_>>());
                add(&["-"]);
                let program = executable_checked("codex", home)?;
                Ok(Call { program, args, input: Some(prompt.to_owned()), env: Vec::new(), folder: Some(work.folder.to_owned()) })
            }
            _ => Err(Stop::unexpected()),
        }
    }

    /// The program and arguments that send the message. Nothing when it cannot be sent.
    pub fn call(&self, session: &Session, content: &Content, model: Option<&str>, effort: Option<&str>) -> Option<Call> {
        self.call_with_resume(session, content, model, effort, None)
    }

    /// Build the client invocation, optionally resuming a provider-native session (`--resume` / `--conversation`).
    pub fn call_with_resume(
        &self,
        session: &Session,
        content: &Content,
        model: Option<&str>,
        effort: Option<&str>,
        resume: Option<&str>,
    ) -> Option<Call> {
        self.call_checked(session, Path::new("."), content, model, effort, resume).ok()
    }

    /// Checked version of `call_with_resume` matching `Adapter.spec` admission checks (no extra tools).
    pub fn call_checked(
        &self,
        session: &Session,
        home: &Path,
        content: &Content,
        model: Option<&str>,
        effort: Option<&str>,
        resume: Option<&str>,
    ) -> Answer<Call> {
        self.call_with_tools_checked(session, home, None, content, model, effort, resume, &[])
    }

    /// Checked version of `Adapter.spec` with optional per-call `--tool` flags (`web`, `mcp:PATH`).
    #[allow(clippy::too_many_arguments)]
    pub fn call_with_tools_checked(
        &self,
        session: &Session,
        home: &Path,
        rules: Option<&Rules>,
        content: &Content,
        model: Option<&str>,
        effort: Option<&str>,
        resume: Option<&str>,
        tools: &[&str],
    ) -> Answer<Call> {
        if self.provider.commercial
            && let Some(bad) = model.filter(|m| !is_plain_name(m))
        {
            let shown = py_repr_str(bad);
            return Err(Stop::install(home, "err_invalid_field", &[("field", "model"), ("value", &shown)]));
        }
        if let Some(bad) = resume.filter(|r| !is_plain_name(r)) {
            let shown = py_repr_str(bad);
            return Err(Stop::install(home, "err_invalid_field", &[("field", "resume"), ("value", &shown)]));
        }
        if self.provider.commercial
            && let Some(bad) = effort.filter(|e| !EFFORTS.contains(e))
        {
            return Err(Stop::install(home, "err_effort", &[("value", &py_repr_str(bad))]));
        }
        let Content { text: prompt, images, connections, .. } = *content;
        // Asking for the web is for who has nothing else to call.
        let is_offered = content.web == Web::Offered && !connections.is_empty();
        let web = if tools.contains(&"web") || is_offered { Web::Here } else { content.web };
        let mut tools = tools.to_vec();
        if web == Web::Here && !tools.contains(&"web") {
            tools.push("web");
        }
        let tools = tools.as_slice();
        let setting = |key: &str| session.settings.get(key);
        let mut args = Vec::new();
        let mut add = |new: &[&str]| args.extend(new.iter().map(|arg| (*arg).to_owned()));
        match &self.kind {
            Kind::Claude => {
                let lean = setting("claude_lean") != Some(&Value::Bool(false));
                let system_prompt = match setting("claude_system_prompt").filter(|own| is_set(Some(own))) {
                    Some(own) => Some(own.as_str().or_unexpected()?),
                    None => None,
                };
                let has_mcp = tools.iter().any(|t| t.starts_with("mcp:"));
                let tool_flags = if !connections.is_empty() {
                    if has_mcp {
                        return Err(Stop::install(home, "connection_err_mcp", &[]));
                    }
                    let own: &[&str] = if web == Web::Here { &["WebSearch", "WebFetch"] } else { &[] };
                    connections::for_claude(home, connections, own)
                        .map_err(|why| Stop::install(home, "err_unexpected", &[("detail", &why.to_string())]))?
                } else if tools.is_empty() {
                    vec!["--tools".into(), String::new(), "--strict-mcp-config".into()]
                } else {
                    let owned_rules;
                    let r = match rules {
                        Some(r) => r,
                        None => {
                            owned_rules = Rules::read_checked(home)?;
                            &owned_rules
                        }
                    };
                    tools_flags_checked(home, r, "claude", tools)?.0
                };
                let rules: Vec<String> = web.rule().into_iter().chain(connections::rule(connections)).collect();
                let args =
                    claude_args(!images.is_empty(), model, effort, resume, lean, system_prompt, &rules.join("\n"), &tool_flags, has_mcp)
                        .or_unexpected()?;
                let env = if lean { &LEAN[..] } else { &[] }.iter().chain(PATIENT.iter().filter(|_| !connections.is_empty()));
                let env = env.map(|&(name, value)| (name.into(), value.into())).collect();
                let input = if images.is_empty() { prompt.to_owned() } else { with_images(prompt, images) };
                Ok(Call { program: executable_checked("claude", home)?, args, input: Some(input), env, folder: None })
            }
            Kind::Codex => {
                for image in images {
                    image.verify_current(home).map_err(Stop::Refuse)?;
                }
                if resume.is_some() && !images.is_empty() {
                    return Err(Stop::install(home, "err_codex_resume_images", &[]));
                }
                let lean = setting("codex_lean") != Some(&Value::Bool(false));
                // With its own instructions, it already knows how to use the web and not how to ask for it.
                let web = if !lean && web == Web::Offered { Web::Here } else { web };
                let tools = if web == Web::Here && tools.is_empty() { &["web"] } else { tools };
                let tool_flags = if tools.is_empty() {
                    vec!["-c".into(), "web_search=\"disabled\"".into()]
                } else {
                    let owned_rules;
                    let r = match rules {
                        Some(r) => r,
                        None => {
                            owned_rules = Rules::read_checked(home)?;
                            &owned_rules
                        }
                    };
                    tools_flags_checked(home, r, "codex", tools)?.0
                };
                let tool_flags = [tool_flags, connections::for_codex(connections)].concat();
                let args = codex_args(model, effort, resume, lean, web, &tool_flags, images);
                Ok(Call {
                    program: executable_checked("codex", home)?,
                    args,
                    input: Some(prompt.to_owned()),
                    env: Vec::new(),
                    folder: None,
                })
            }
            Kind::Antigravity => {
                if !images.is_empty() {
                    return Err(Stop::install(home, "err_no_vision", &[("name", &self.provider.name)]));
                }
                if prompt.contains('\0') {
                    return Err(Stop::install(home, "err_prompt_null", &[]));
                }
                let args = agy_args(prompt, model.or_unexpected()?, effort, resume, web, connections).or_unexpected()?;
                let program = executable_checked("agy", home)?;
                if command_length(&program, &args) > LONGEST_COMMAND {
                    return Err(Stop::install(home, "cli_agy_command_too_long", &[]));
                }
                Ok(Call { program, args, input: None, env: Vec::new(), folder: None })
            }
            Kind::Local { url, style, .. } => {
                add(&[super::local::ARGUMENT]);
                let mut request = json!({"url": url, "style": style, "model": model.or_unexpected()?, "prompt": prompt, "stream": true});
                if !connections.is_empty() {
                    request["connections"] = connections.iter().map(Connection::stored).collect();
                    request["rule"] = connections::rule(connections).into();
                }
                if !images.is_empty() {
                    request["images"] = images.iter().map(|image| json!({"mime": image.kind, "b64": image.base64()})).collect();
                }
                Ok(Call {
                    program: std::env::current_exe().ok().or_unexpected()?,
                    args,
                    input: Some(line(&request)),
                    env: Vec::new(),
                    folder: None,
                })
            }
            Kind::Fake { behavior } => {
                let size: usize = images.iter().map(|image| image.raw.len()).sum();
                let seen = if images.is_empty() { String::new() } else { format!("[{} img {size} B] ", images.len()) };
                add(&[super::fake::ARGUMENT, behavior]);
                Ok(Call {
                    program: std::env::current_exe().ok().or_unexpected()?,
                    args,
                    input: Some(seen + prompt),
                    env: Vec::new(),
                    folder: None,
                })
            }
        }
    }

    /// The same call without the setting that this version of the client does not know, when it stopped because of it.
    pub fn without_unknown(call: &Call, errors: &str) -> Option<Call> {
        let after = |mark: &str| errors.split_once(mark).map(|(_, rest)| rest.trim_start());
        let is_name = |ch: char| ch.is_ascii_alphanumeric() || "._-".contains(ch);
        let flag = after("Unknown feature flag:").map(|rest| rest.split(|ch| !is_name(ch)).next().unwrap_or_default());
        let field = after("unknown configuration field `").and_then(|rest| rest.split('`').next());
        let name = flag.or(field).filter(|name| !name.is_empty())?;
        let is_it = |pair: &[String]| match pair {
            [mark, value] if mark == "--disable" => value == name,
            [mark, value] if mark == "-c" => value.split('=').next() == Some(name),
            _ => false,
        };
        let at = call.args.windows(2).position(is_it)?;
        let args = [&call.args[..at], &call.args[at + 2..]].concat();
        Some(Call { args, program: call.program.clone(), input: call.input.clone(), env: call.env.clone(), folder: call.folder.clone() })
    }

    /// What the client answered. The quota it reported on the way comes apart.
    pub fn read(&self, output: &str, errors: &str, code: i32, nothing: &str) -> (Outcome, Vec<Reading>) {
        match &self.kind {
            Kind::Claude => read_claude(output, errors, code, nothing),
            Kind::Antigravity => (read_antigravity(output, errors, code, nothing), Vec::new()),
            Kind::Codex => (read_codex(output, errors, code), Vec::new()),
            Kind::Local { .. } => (read_local(output, errors, code, nothing), Vec::new()),
            Kind::Fake { .. } if code != 0 => (failed(failure::class(errors), last(errors, 2000)), Vec::new()),
            Kind::Fake { .. } => (read_local(output, errors, code, nothing), Vec::new()),
        }
    }
}

/// Map Chorastra's common effort vocabulary to Codex's `model_reasoning_effort`.
fn codex_effort(effort: Option<&str>) -> &str {
    match effort {
        None => "low",
        Some("none") => "minimal",
        Some("max") => "xhigh",
        Some(other) => other,
    }
}

/// Build the Codex CLI argument list matching `adapters.Codex.spec`.
fn codex_args(
    model: Option<&str>,
    effort: Option<&str>,
    resume: Option<&str>,
    lean: bool,
    web: Web,
    tool_flags: &[String],
    images: &[Image],
) -> Vec<String> {
    let mut args = Vec::new();
    let mut add = |new: &[&str]| args.extend(new.iter().map(|arg| (*arg).to_owned()));
    let tool_refs: Vec<&str> = tool_flags.iter().map(String::as_str).collect();
    let rules = CHAT_RULES.iter().find(|(_, known)| *known == web).map(|(name, _)| format!("model_instructions_file=\"{name}\""));
    let mut chat = vec!["-c", rules.as_deref().unwrap_or_default()];
    chat.extend(CODEX_CHAT_ARGS);
    chat.extend(CODEX_WITHOUT_TOOLS.iter().filter(|_| web != Web::Here && !connections::is_in(tool_flags)));
    if let Some(resume) = resume {
        add(&["exec", "resume", "--json", "--skip-git-repo-check", "--ignore-user-config"]);
        add(&tool_refs);
        if lean {
            add(&CODEX_LEAN_ARGS);
            add(&chat);
        }
        add(&[resume, "-"]);
        return args;
    }
    let reasoning = format!("model_reasoning_effort={}", codex_effort(effort));
    add(&["exec", "--json", "-s", "read-only", "--skip-git-repo-check", "--ignore-user-config", "-c", &reasoning]);
    add(&["-c", "project_doc_max_bytes=0"]);
    add(&tool_refs);
    if lean {
        add(&CODEX_LEAN_ARGS);
        add(&chat);
    }
    if let Some(model) = model {
        add(&["-m", model]);
    }
    for image in images {
        add(&["-i", image.path()]);
    }
    add(&["-"]);
    args
}

/// Build the Claude CLI argument list, including per-call tool flags and `--resume` right after `--effort`.
#[allow(clippy::too_many_arguments)]
fn claude_args(
    has_images: bool,
    model: Option<&str>,
    effort: Option<&str>,
    resume: Option<&str>,
    lean: bool,
    system_prompt: Option<&str>,
    rules: &str,
    tool_flags: &[String],
    has_mcp: bool,
) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut add = |new: &[&str]| args.extend(new.iter().map(|arg| (*arg).to_owned()));
    let mode = if has_mcp { "plan" } else { "dontAsk" };
    let tool_refs: Vec<&str> = tool_flags.iter().map(String::as_str).collect();
    add(&["-p", "--output-format", "stream-json", "--verbose", "--permission-mode", mode]);
    add(&tool_refs);
    add(&["--include-partial-messages"]);
    if has_images {
        add(&["--input-format", "stream-json"]);
    }
    if let Some(model) = model {
        add(&["--model", model]);
    }
    if let Some(effort) = effort {
        add(&["--effort", if effort == "none" { "low" } else { effort }]);
    }
    if let Some(resume) = resume {
        if !is_plain_name(resume) {
            return None;
        }
        add(&["--resume", resume]);
    }
    if lean {
        add(&["--disable-slash-commands"]);
        match system_prompt {
            Some(own) => add(&["--system-prompt", own]),
            None => add(&["--exclude-dynamic-system-prompt-sections"]),
        }
    }
    if !rules.is_empty() {
        add(&["--append-system-prompt", rules]);
    }
    Some(args)
}

/// Build the Antigravity CLI argument list, including `--conversation` right after `--model` and before `--effort`.
fn agy_args(prompt: &str, model: &str, effort: Option<&str>, resume: Option<&str>, web: Web, chosen: &[Connection]) -> Option<Vec<String>> {
    let mut after = match web {
        Web::No => TEXT_ONLY.to_owned(),
        _ => format!("{TEXT_AND_WEB} {}", Web::Here.rule()?),
    };
    let mut args = Vec::new();
    let mut add = |new: &[&str]| args.extend(new.iter().map(|arg| (*arg).to_owned()));
    // With the tools of other programs it tells every step, and it would only plan to use them in its mode of plans.
    let mut settings = WITHOUT_CREDITS.to_owned();
    let mut way = &["json", "--mode", "plan", "--sandbox"][..];
    if !chosen.is_empty() {
        let (permissions, rule) = connections::for_antigravity(chosen, false)?;
        (settings, way) = (with_permissions(permissions)?, &["stream-json", "--sandbox"]);
        if web == Web::No {
            after = TEXT_AND_WEB.to_owned();
        }
        after = format!("{after}\n{rule}");
    }
    add(&["-p", &(as_message(prompt)? + &after), "--output-format"]);
    add(way);
    add(&["--settings", &settings, "--model", model]);
    if let Some(resume) = resume {
        if !is_plain_name(resume) {
            return None;
        }
        add(&["--conversation", resume]);
    }
    if let Some(effort) = effort {
        add(&["--effort", effort]);
    }
    Some(args)
}

/// The settings of a call of Antigravity that has rules of its own.
fn with_permissions(permissions: Value) -> Option<String> {
    let mut own = object(WITHOUT_CREDITS)?;
    own.insert("permissions".to_owned(), permissions);
    Some(line(&Value::Object(own)))
}

/// The message as an argument of Antigravity. One that starts like a command or an option would be taken for one.
fn as_message(prompt: &str) -> Option<String> {
    let first = prompt.trim_start_matches(is_space).chars().next();
    let start = if matches!(first, Some('/' | '-')) { "Request:\n" } else { "" };
    (!prompt.contains('\0')).then(|| format!("{start}{prompt}"))
}

/// The message as Claude takes it when it is more than text.
fn with_images(prompt: &str, images: &[Image]) -> String {
    let block = |image: &Image| json!({"type": "image", "source": {"type": "base64", "media_type": image.kind, "data": image.base64()}});
    let mut blocks: Vec<Value> = images.iter().map(block).collect();
    blocks.push(json!({"type": "text", "text": prompt}));
    line(&json!({"type": "user", "message": {"role": "user", "content": blocks}})) + "\n"
}

/// The address that answers questions, when the settings only give the server.
fn endpoint(url: &str, style: &str) -> Option<String> {
    let Address { server, path, .. } = Address::of(url)?;
    let path = match (path.trim_end_matches('/'), style) {
        ("", "ollama") => "/api/chat",
        ("" | "/v1", "openai") => "/v1/chat/completions",
        (path, _) => path,
    };
    Some(format!("{server}{path}"))
}

fn last(text: &str, count: usize) -> String {
    let skipped = text.chars().count().saturating_sub(count);
    text.chars().skip(skipped).collect()
}

fn first(text: &str, count: usize) -> String {
    text.chars().take(count).collect()
}

fn failed(class: &str, error: String) -> Outcome {
    let status = if class == "rate_limited" { "rate_limited" } else { "failed" };
    Outcome { status, ..Outcome::failed(class, error) }
}

/// An answer that is not in the form this program knows.
fn unreadable(output: &str, errors: &str, code: i32, nothing: &str) -> Outcome {
    let class = if code != 0 { failure::class(&format!("{output}{errors}")) } else { "parse_error" };
    let why = [errors, output, nothing].into_iter().find(|text| !text.is_empty()).unwrap_or_default();
    Outcome { output: Some(last(output, 2000)).filter(|text| !text.is_empty()), ..failed(class, last(why, 2000)) }
}

fn object(text: &str) -> Option<Map<String, Value>> {
    serde_json::from_str(text).ok()
}

fn text_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        value if !is_set(value) => String::new(),
        value => value.map(line).unwrap_or_default(),
    }
}

fn usage(fields: Value) -> Map<String, Value> {
    match fields {
        Value::Object(fields) => fields,
        _ => Map::new(),
    }
}

fn read_claude(output: &str, errors: &str, code: i32, nothing: &str) -> (Outcome, Vec<Reading>) {
    let (mut result, mut limits) = (object(output.trim_matches(is_space)), Vec::new());
    if result.is_none() {
        for event in output.lines().filter_map(object) {
            match event.get("type").and_then(Value::as_str) {
                Some("result") => result = Some(event),
                Some("rate_limit_event") => limits.push(event),
                _ => {}
            }
        }
    }
    let Some(data) = result else { return (unreadable(output, errors, code, nothing), Vec::new()) };
    let empty = Map::new();
    let used = data.get("usage").and_then(Value::as_object).unwrap_or(&empty);
    let field = |key: &str| used.get(key).cloned().unwrap_or_default();
    let count = |key: &str| used.get(key).and_then(Value::as_i64);
    let (fresh, read, written) = (count("input_tokens"), count("cache_read_input_tokens"), count("cache_creation_input_tokens"));
    let mut models: Vec<&String> = data.get("modelUsage").and_then(Value::as_object).map(|all| all.keys().collect()).unwrap_or_default();
    models.sort();
    let readings = plan_windows(&limits);
    let observed: Vec<Value> =
        readings.iter().map(|r| json!({"window": r.window, "remaining": r.remaining, "resets_at": r.resets_at})).collect();
    let raw = ["input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens", "output_tokens"];
    let usage = usage(json!({
        "input_total": fresh.map(|fresh| fresh + read.unwrap_or(0) + written.unwrap_or(0)),
        "input_cached": field("cache_read_input_tokens"),
        "input_uncached": fresh.map(|fresh| fresh + written.unwrap_or(0)),
        "cache_write": field("cache_creation_input_tokens"),
        "output": field("output_tokens"),
        "reasoning": used.get("output_tokens_details").and_then(|details| details.get("thinking_tokens")),
        "cost_usd_reported": data.get("total_cost_usd"),
        "coverage": "native",
        "models_used": models,
        "quota_obs": observed,
        "rate_events": limits.len(),
        "raw": raw.iter().map(|key| ((*key).to_owned(), field(key))).collect::<Map<_, _>>(),
    }));
    let native_id = data.get("session_id").and_then(Value::as_str).map(str::to_owned);
    let answer = text_of(data.get("result")).trim_matches(is_space).to_owned();
    let is = |key: &str, wanted: &str| data.get(key).and_then(Value::as_str) == Some(wanted);
    if code == 0 && data.get("is_error") == Some(&Value::Bool(false)) && is("subtype", "success") && !answer.is_empty() {
        return (Outcome { status: "succeeded", output: Some(answer), usage, native_id, ..Outcome::default() }, readings);
    }
    let about: Map<_, _> = ["subtype", "is_error", "result", "num_turns"]
        .iter()
        .map(|key| ((*key).to_owned(), data.get(*key).cloned().unwrap_or_default()))
        .collect();
    let lower = answer.to_lowercase();
    let class = if failure::is_without_plan(&answer) {
        "no_plan"
    } else if ["not logged in", "/login", "authenticat"].iter().any(|sign| lower.contains(sign)) {
        "auth"
    } else if is("subtype", "refusal") || is("stop_reason", "refusal") || failure::is_refusal(&format!("{answer}\n{errors}")) {
        "policy_refusal"
    } else if failure::is_limit(&format!("{answer}{errors}")) {
        "rate_limited"
    } else if answer.is_empty() {
        "empty_output"
    } else {
        "provider_error"
    };
    (Outcome { usage, native_id, ..failed(class, line(&Value::Object(about)) + &last(errors, 800)) }, readings)
}

pub const CLAUDE_WINDOWS: [(&str, &str); 4] = [
    ("five_hour", "Five Hour Limit Remaining"),
    ("seven_day", "Weekly Limit Remaining"),
    ("seven_day_opus", "Weekly Opus Limit Remaining"),
    ("seven_day_sonnet", "Weekly Sonnet Limit Remaining"),
];

/// The plan windows that Claude reports while it answers. An event without a figure says nothing.
fn plan_windows(events: &[Map<String, Value>]) -> Vec<Reading> {
    let mut found: Vec<(String, Reading)> = Vec::new();
    for event in events {
        let about = event.get("rate_limit_info").and_then(Value::as_object).unwrap_or(event);
        let windows: Vec<(&str, &Map<String, Value>)> = match about.get("unifiedWindows").and_then(Value::as_object) {
            Some(all) => all.iter().filter_map(|(key, window)| Some((key.as_str(), window.as_object()?))).collect(),
            None => about.get("rateLimitType").and_then(Value::as_str).map(|key| (key, about)).into_iter().collect(),
        };
        for (key, window) in windows {
            let Some(used) = window.get("utilization").and_then(Value::as_f64) else { continue };
            let used = if used <= 1.0 { used * 100.0 } else { used };
            let resets_at = match window.get("resetsAt") {
                Some(Value::Number(at)) => at.as_f64().map(|at| utc(at.floor() as i64)),
                Some(Value::String(at)) => Some(at.clone()),
                _ => None,
            };
            let name = CLAUDE_WINDOWS.iter().find(|(known, _)| *known == key).map_or(key, |(_, name)| name);
            let reading = Reading { window: format!("Claude / {name}"), remaining: one_decimal(100.0 - used), resets_at, raw: None };
            match found.iter_mut().find(|(known, _)| known == key) {
                Some((_, kept)) => *kept = reading,
                None => found.push((key.to_owned(), reading)),
            }
        }
    }
    found.into_iter().map(|(_, reading)| reading).collect()
}

fn read_antigravity(output: &str, errors: &str, code: i32, nothing: &str) -> Outcome {
    let text = output.trim_matches(is_space);
    // An agent tells every step, and its answer comes in an event of its own.
    let event = |line| object(line).filter(|event| event.get("event").and_then(Value::as_str) == Some("result"));
    let answer = text.lines().rev().find_map(|line| event(line)?.remove("result")?.as_object().cloned());
    let answer = answer.or_else(|| object(text)).or_else(|| object(text.lines().last()?));
    let Some(data) = answer else { return unreadable(output, errors, code, nothing) };
    let empty = Map::new();
    let used = data.get("usage").and_then(Value::as_object).unwrap_or(&empty);
    let field = |key: &str| used.get(key).cloned().unwrap_or_default();
    let count = |key: &str| used.get(key).and_then(Value::as_i64);
    let usage = usage(json!({
        "input_total": count("input_tokens").map(|fresh| fresh + count("cache_read_tokens").unwrap_or(0)),
        "input_cached": field("cache_read_tokens"),
        "input_uncached": field("input_tokens"),
        "output": field("output_tokens"),
        "reasoning": field("thinking_tokens"),
        "coverage": "native",
        "raw": used,
    }));
    let native_id = data.get("conversation_id").and_then(Value::as_str).map(str::to_owned);
    let answer = text_of(data.get("response")).trim_matches(is_space).to_owned();
    let success = code == 0 && data.get("status").and_then(Value::as_str) == Some("SUCCESS");
    if success && !answer.is_empty() {
        return Outcome { status: "succeeded", output: Some(answer), usage, native_id, ..Outcome::default() };
    }
    let denied = is_set(data.get("denied_actions"));
    let error = first(&line(&Value::Object(data)), 2500) + &last(errors, 1000);
    // An empty success usually means that a tool was denied.
    let class = match (denied, success) {
        (true, _) => "denied_tool",
        (_, true) => "empty_output",
        _ => failure::class(&error),
    };
    Outcome { output: Some(answer).filter(|answer| !answer.is_empty()), usage, native_id, ..failed(class, error) }
}

fn read_codex(output: &str, errors: &str, code: i32) -> Outcome {
    let (mut texts, mut used, mut tid, mut errs, mut completed) = (Vec::new(), Map::new(), None, Vec::new(), false);
    for event_line in output.split('\n') {
        let Some(ev) = object(event_line) else { continue };
        let ev_type = ev.get("type").and_then(Value::as_str);
        let empty = Map::new();
        let item = ev.get("item").and_then(Value::as_object).unwrap_or(&empty);
        match ev_type {
            Some("thread.started") => tid = ev.get("thread_id").and_then(Value::as_str).map(str::to_owned),
            Some("item.completed") if item.get("type").and_then(Value::as_str) == Some("agent_message") => {
                texts.push(text_of(item.get("text")));
            }
            Some("turn.completed") => {
                completed = true;
                let u = ev.get("usage").and_then(Value::as_object).unwrap_or(&empty);
                let field = |key: &str| u.get(key).cloned().unwrap_or(Value::Null);
                let inp = u.get("input_tokens").and_then(Value::as_i64);
                let cached = u.get("cached_input_tokens").and_then(Value::as_i64);
                let uncached = match (inp, cached) {
                    (Some(i), Some(c)) => Value::from(i - c),
                    _ => Value::Null,
                };
                used = usage(json!({
                    "input_total": field("input_tokens"),
                    "input_cached": field("cached_input_tokens"),
                    "input_uncached": uncached,
                    "cache_write": field("cache_write_input_tokens"),
                    "output": field("output_tokens"),
                    "reasoning": field("reasoning_output_tokens"),
                    "coverage": "native",
                    "raw": u,
                }));
            }
            Some("turn.failed" | "error") => {
                errs.push(first(&line(&Value::Object(ev)), 2000));
            }
            _ => {}
        }
    }
    if code == 0 && completed && !texts.is_empty() && errs.is_empty() {
        let answer = texts.pop().unwrap_or_default();
        return Outcome { status: "succeeded", output: Some(answer), usage: used, native_id: tid, ..Outcome::default() };
    }
    let msg = if !errs.is_empty() {
        errs.join("\n")
    } else if !errors.is_empty() || !output.is_empty() {
        last(errors, 2000) + &last(output, 1000)
    } else {
        "turn.completed ausente".to_owned()
    };
    let cls = if code != 0 || !errs.is_empty() { failure::class(&msg) } else { "parse_error" };
    let joined = texts.join("\n");
    Outcome { output: Some(joined).filter(|s| !s.is_empty()), usage: used, native_id: tid, ..failed(cls, msg) }
}

/// The result of a local call is its last line.
fn read_local(output: &str, errors: &str, code: i32, nothing: &str) -> Outcome {
    let result = output.lines().rfind(|line| !line.trim_matches(is_space).is_empty()).and_then(object);
    let Some(mut data) = result else {
        let why = [errors, output, nothing].into_iter().find(|text| !text.is_empty()).unwrap_or_default();
        return failed("parse_error", last(why, 2000));
    };
    if code != 0 || data.contains_key("error") || !data.contains_key("output") {
        let class = data.get("error_class").and_then(Value::as_str).unwrap_or("provider_error").to_owned();
        return failed(&class, data.get("error").map_or_else(|| errors.to_owned(), |error| text_of(Some(error))));
    }
    let native_id = data.get("id").and_then(Value::as_str).map(str::to_owned);
    let usage = usage(data.remove("usage").unwrap_or_default());
    Outcome { status: "succeeded", output: Some(text_of(data.get("output"))), usage, native_id, ..Outcome::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_of_antigravity_carry_their_effort() {
        for (base, effort, expected) in [
            ("hydrogen", None, "gemini-4-hydrogen-low"),
            ("hydrogen", Some("max"), "gemini-4-hydrogen-xhigh"),
            ("carbon", Some("xhigh"), "gemini-4-carbon-high"),
            ("opus", Some("none"), "claude-opus-5-5-low"),
            ("gemini-4-neon-medium", Some("high"), "gemini-4-neon-medium"),
            ("gemini-pro-orchestrator-x", Some("high"), "gemini-pro-orchestrator-x"),
        ] {
            assert_eq!(with_effort(base, effort), expected);
        }
    }

    #[test]
    fn names_cannot_pass_for_options() {
        assert!(is_plain_name("claude-opus-5-5") && is_plain_name("a/b:c_1.2"));
        assert!(["-p", "", "a b", "ñ", "a\n"].iter().all(|name| !is_plain_name(name)));
    }

    #[test]
    fn a_server_gets_the_address_that_answers() {
        assert_eq!(endpoint("http://127.0.0.1:11434", "ollama").as_deref(), Some("http://127.0.0.1:11434/api/chat"));
        assert_eq!(endpoint("http://127.0.0.1:1234/v1/", "openai").as_deref(), Some("http://127.0.0.1:1234/v1/chat/completions"));
        assert_eq!(endpoint("http://localhost:9/own", "openai").as_deref(), Some("http://localhost:9/own"));
    }

    #[test]
    fn claude_reports_its_answer_and_its_plan() {
        let output = concat!(
            "{\"type\":\"rate_limit_event\",\"rate_limit_info\":{\"unifiedWindows\":{\"five_hour\":{\"utilization\":0.256,\"resetsAt\":1798761599},",
            "\"other\":{\"utilization\":\"x\"}}}}\nnoise\n",
            "{\"type\":\"rate_limit_event\",\"rate_limit_info\":{\"rateLimitType\":\"seven_day\",\"utilization\":40}}\n",
            "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\" hi\\u2028there \",\"session_id\":\"s\",",
            "\"usage\":{\"input_tokens\":3,\"cache_read_input_tokens\":10,\"cache_creation_input_tokens\":4,\"output_tokens\":2}}\n"
        );
        let (outcome, readings) = read_claude(output, "", 0, "nothing");
        assert_eq!((outcome.status, outcome.output.as_deref()), ("succeeded", Some("hi\u{2028}there")));
        assert_eq!((&outcome.usage["input_total"], &outcome.usage["input_uncached"]), (&json!(17), &json!(7)));
        let found: Vec<_> = readings.iter().map(|r| (r.window.as_str(), r.remaining, r.resets_at.as_deref())).collect();
        let five = ("Claude / Five Hour Limit Remaining", 74.4, Some("2026-12-31T23:59:59Z"));
        assert_eq!(found, [five, ("Claude / Weekly Limit Remaining", 60.0, None)]);
    }

    #[test]
    fn failures_keep_what_the_client_said() {
        let result = |text: &str| format!("{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":true,\"result\":\"{text}\"}}");
        let class = |output: &str, errors: &str, code| read_claude(output, errors, code, "nothing").0.class.unwrap();
        assert_eq!(class(&result("Not logged in"), "", 1), "auth");
        assert_eq!(class(&result("usage limit reached"), "", 1), "rate_limited");
        assert_eq!(class(&result(""), "", 0), "empty_output");
        assert_eq!(class("", "", 0), "parse_error");
        assert_eq!(class("", "HTTP 429", 1), "rate_limited");
        let denied = read_antigravity("{\"status\":\"SUCCESS\",\"response\":\"\",\"denied_actions\":[1]}", "", 0, "");
        assert_eq!(denied.class.unwrap(), "denied_tool");
    }

    #[test]
    fn resume_tokens_are_validated_for_claude_and_antigravity() {
        let default_tools = vec!["--tools".into(), String::new(), "--strict-mcp-config".into()];
        let claude = claude_args(
            false,
            Some("sonnet"),
            Some("high"),
            Some("sess-123"),
            true,
            None,
            &Web::Offered.rule().unwrap(),
            &default_tools,
            false,
        )
        .unwrap();
        let pos_effort = claude.iter().position(|arg| arg == "--effort").unwrap();
        let pos_resume = claude.iter().position(|arg| arg == "--resume").unwrap();
        let pos_lean = claude.iter().position(|arg| arg == "--disable-slash-commands").unwrap();
        assert!(pos_effort < pos_resume && pos_resume < pos_lean);
        assert_eq!(claude[pos_resume + 1], "sess-123");
        assert!(claude_args(false, Some("sonnet"), None, Some("-bad"), true, None, "", &default_tools, false).is_none());

        let mcp_tools = vec!["--tools".into(), String::new(), "--strict-mcp-config".into(), "--mcp-config".into(), "a.json".into()];
        let claude_mcp = claude_args(false, None, None, None, true, None, "", &mcp_tools, true).unwrap();
        let pos_mode = claude_mcp.iter().position(|arg| arg == "--permission-mode").unwrap();
        assert_eq!(claude_mcp[pos_mode + 1], "plan");

        let agy = agy_args("hello", "gemini-4-hydrogen-low", Some("high"), Some("conv-456"), Web::Offered, &[]).unwrap();
        let pos_model = agy.iter().position(|arg| arg == "--model").unwrap();
        let pos_conv = agy.iter().position(|arg| arg == "--conversation").unwrap();
        let pos_agy_effort = agy.iter().position(|arg| arg == "--effort").unwrap();
        assert!(pos_model < pos_conv && pos_conv < pos_agy_effort);
        assert_eq!(agy[pos_conv + 1], "conv-456");
        assert!(agy_args("hello", "gemini-4-hydrogen-low", None, Some("bad space"), Web::No, &[]).is_none());
    }

    #[test]
    fn codex_builds_arguments_and_parses_jsonl_events() {
        let off = vec!["-c".into(), "web_search=\"disabled\"".into()];
        let args = codex_args(Some("gpt-5.4"), Some("max"), None, true, Web::No, &off, &[]);
        assert!(args.starts_with(&[
            "exec".into(),
            "--json".into(),
            "-s".into(),
            "read-only".into(),
            "--skip-git-repo-check".into(),
            "--ignore-user-config".into(),
            "-c".into(),
            "model_reasoning_effort=xhigh".into(),
        ]));
        assert!(args.contains(&"agents.enabled=false".into()));
        assert_eq!(args.last().map(String::as_str), Some("-"));

        let chat = codex_args(None, None, Some("thr-1"), true, Web::No, &off, &[]);
        assert!(CODEX_LEAN_ARGS.iter().chain(&CODEX_CHAT_ARGS).all(|own| chat.iter().any(|arg| arg == own)));
        let call = Call { program: "codex".into(), args: chat.clone(), input: None, env: Vec::new(), folder: None };
        let flag = Client::without_unknown(&call, "Error: Unknown feature flag: goals\n").unwrap();
        assert!(flag.args.len() + 2 == chat.len() && !flag.args.contains(&"goals".into()));
        let field = "Error: unknown configuration field `include_apps_instructions` for -c/--config.";
        assert_eq!(Client::without_unknown(&flag, field).unwrap().args.len() + 4, chat.len());
        assert!(
            Client::without_unknown(&call, "Unknown feature flag: other").is_none() && Client::without_unknown(&call, "HTTP 500").is_none()
        );

        let resumed = codex_args(None, None, Some("thr-1"), false, Web::No, &off, &[]);
        assert_eq!(
            resumed,
            ["exec", "resume", "--json", "--skip-git-repo-check", "--ignore-user-config", "-c", "web_search=\"disabled\"", "thr-1", "-"]
        );

        let stream = concat!(
            "{\"type\":\"thread.started\",\"thread_id\":\"thr-42\"}\n",
            "{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"first\"}}\n",
            "{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"final answer\"}}\n",
            "{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":100,\"cached_input_tokens\":40,\"output_tokens\":12,\"reasoning_output_tokens\":5}}\n"
        );
        let ok = read_codex(stream, "", 0);
        assert_eq!((ok.status, ok.output.as_deref(), ok.native_id.as_deref()), ("succeeded", Some("final answer"), Some("thr-42")));
        assert_eq!(
            (&ok.usage["input_total"], &ok.usage["input_cached"], &ok.usage["input_uncached"], &ok.usage["output"]),
            (&json!(100), &json!(40), &json!(60), &json!(12))
        );

        let err = read_codex("{\"type\":\"turn.failed\",\"error\":{\"message\":\"HTTP 429 rate limit\"}}\n", "", 1);
        assert_eq!((err.status, err.class.as_deref()), ("rate_limited", Some("rate_limited")));
        let empty = read_codex("", "", 0);
        assert_eq!(
            (empty.status, empty.class.as_deref(), empty.error.as_deref()),
            ("failed", Some("parse_error"), Some("turn.completed ausente"))
        );
    }
}
