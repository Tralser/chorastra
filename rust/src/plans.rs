//! The providers, their plans, and how fast each window of a plan is being used. Plain arithmetic, no tokens.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::clock::moment;
use crate::connections::{self, Connection};
use crate::db::{Cell, Db};
use crate::json::{from_cell, is_set};
use crate::outcome::{Answer, OrUnexpected, Stop, py_repr_str};
use crate::send::codex;
use crate::send::files::{Rules, real};
use crate::session::Session;
use crate::text::{is_space, median};

const HOUR: f64 = 3600.0;
const WEEK: f64 = 7.0 * 24.0 * HOUR;
/// A plan that would lose this much of its week goes first.
const SPARE: f64 = 25.0;
pub const DATA_CLASSES: [&str; 4] = ["public", "synthetic", "personal", "work"];

/// The models that Claude Code offers with a plan, and its short names, which are always the newest of each family. Fable is not
/// here because a plan may charge it apart.
const CLAUDE: [&str; 8] =
    ["claude-opus-5-6", "claude-sonnet-5-6", "claude-haiku-5-5", "claude-opus-5-5", "claude-sonnet-5-5", "sonnet", "opus", "haiku"];

#[derive(Clone)]
pub struct Provider {
    pub name: String,
    pub commercial: bool,
    pub vision: bool,
    pub family: Option<&'static str>,
    /// Providers of the same client share the account and its plan.
    pub account: String,
    pub models: Vec<String>,
    pub max_chars: Option<i64>,
    pub client: Option<&'static str>,
}

impl Provider {
    fn paid(name: &str, client: &'static str, vision: bool, family: Option<&'static str>, models: &[&str]) -> Self {
        let max_chars = (client == "agy").then_some(24_000);
        let models = models.iter().map(|model| (*model).to_owned()).collect();
        Provider { name: name.into(), commercial: true, vision, family, account: client.into(), models, max_chars, client: Some(client) }
    }

    /// What lets it use the programs of the computer: its client, or Chorastra for a model of this computer.
    pub fn hands(&self) -> Option<&str> {
        self.client.or_else(|| (!self.name.starts_with("fake")).then_some(connections::LOCAL))
    }

    /// Whether it can be chosen for a message that takes these. Not every model of a computer knows how to use tools, so the
    /// user has to ask for one.
    pub fn may_take(&self, taken: &[Connection], prefer: &str) -> bool {
        (self.client.is_some() || prefer == "local") && self.hands().is_some_and(|hands| connections::reach(taken, hands))
    }

    /// One without an account: a model on this computer or a simulated one.
    pub fn unpaid(name: &str, vision: bool) -> Self {
        let (family, models, max_chars, client) = (None, Vec::new(), None, None);
        Provider { name: name.into(), commercial: false, vision, family, account: name.into(), models, max_chars, client }
    }
}

/// Every provider in its usual order. Nothing when the rules of the owner cannot be read.
pub fn providers(session: &Session, home: &Path) -> Option<Vec<Provider>> {
    providers_checked(session, home).ok()
}

/// Checked version of `providers` that refuses invalid `protected_paths.json` schemas.
pub fn providers_checked(session: &Session, home: &Path) -> Answer<Vec<Provider>> {
    let mut out = vec![
        Provider { models: codex::models(), ..Provider::paid("codex", "codex", true, None, &[]) },
        Provider::paid("agy", "agy", false, Some("Gemini Models"), &["gemini-4-carbon", "gemini-4-hydrogen", "gemini-4-neon"]),
        Provider::paid("agy-claude", "agy", false, Some("Claude and GPT models"), &["claude-opus-5-5", "claude-sonnet-5-5"]),
        Provider::paid("claude", "claude", true, None, &CLAUDE),
    ];
    let excluded = crate::config::owner_rules_checked(home, "excluded_local_models")?;
    for model in crate::config::local_models_of(&session.settings) {
        let name = model["name"].as_str().or_unexpected()?;
        if !excluded.contains(&crate::text::casefold(model["model"].as_str().or_unexpected()?.trim_matches(is_space))) {
            out.push(Provider::unpaid(name, model["vision"].as_bool().or_unexpected()?));
        }
    }
    Ok(out)
}

/// The rule of a provider in the settings; a local model without one is open to every kind of data.
fn rule(session: &Session, provider: &Provider) -> Option<Value> {
    let kept = match session.settings.get("providers") {
        Some(rules) => rules.get(&provider.name).cloned(),
        None if provider.commercial => {
            let data = &DATA_CLASSES[..3];
            Some(if provider.name == "agy-claude" {
                json!({"enabled": true, "data": data, "auto": false})
            } else {
                json!({"enabled": true, "data": data})
            })
        }
        None => None,
    };
    kept.or_else(|| (!provider.commercial).then(|| json!({"enabled": true, "data": DATA_CLASSES})))
}

/// Whether the settings turn a provider off.
pub fn is_off(session: &Session, name: &str) -> bool {
    session.settings.get("providers").is_some_and(|rules| rules[name]["enabled"] == false)
}

/// Whether the settings let a provider be used at all.
pub fn is_on(session: &Session, provider: &Provider) -> bool {
    let may_pay = !provider.commercial || session.settings.get("allow_commercial") == Some(&Value::Bool(true));
    may_pay && rule(session, provider).is_some_and(|rule| rule["enabled"] == true)
}

/// The kinds of data that the settings let a provider receive.
pub fn allowed_data(session: &Session, provider: &Provider) -> Vec<&'static str> {
    let Some(rule) = rule(session, provider).filter(|_| is_on(session, provider)) else { return Vec::new() };
    let data = rule["data"].as_array().cloned().unwrap_or_default();
    DATA_CLASSES.into_iter().filter(|class| data.iter().any(|allowed| allowed == class)).collect()
}

/// Vision contract rule matching `policy.check_vision`.
pub fn check_vision(session: &Session, provider: &Provider, images: usize) -> Answer<()> {
    if images > 0 && !provider.vision {
        return Err(Stop::refuse(session.texts, "policy_err_no_vision", &[("provider", &provider.name)]));
    }
    Ok(())
}

/// Authorization gate matching `policy.admit` exact 5-step order.
pub fn admit_checked(session: &Session, provider: &Provider, data: &str, images: usize, allow_disabled_commercial: bool) -> Answer<()> {
    let texts = session.texts;
    if !DATA_CLASSES.contains(&data) {
        let shown = py_repr_str(data);
        return Err(Stop::refuse(texts, "policy_err_unknown_data", &[("data", &shown)]));
    }
    check_vision(session, provider, images)?;
    let name = ("provider", provider.name.as_str());
    let Some(rule) = rule(session, provider).filter(|rule| rule["enabled"] == true) else {
        return Err(Stop::refuse(texts, "policy_err_provider_disabled", &[name]));
    };
    if provider.commercial && session.settings.get("allow_commercial") != Some(&Value::Bool(true)) && !allow_disabled_commercial {
        return Err(Stop::refuse(texts, "policy_err_commercial_disabled", &[name]));
    }
    let allowed = rule["data"].as_array().is_some_and(|all| all.iter().any(|class| class == data));
    if !allowed {
        return Err(Stop::refuse(texts, "policy_err_data_not_allowed", &[name, ("data", data)]));
    }
    Ok(())
}

/// Whether the automatic mode may choose it.
pub fn in_auto(session: &Session, provider: &Provider) -> bool {
    let auto = rule(session, provider).and_then(|rule| rule.get("auto")?.as_bool());
    auto.unwrap_or(!matches!(provider.name.as_str(), "qwen-iq4" | "gpt-oss" | "agy-claude"))
}

/// The model of each provider for each kind of work.
pub fn model_rules(session: &Session) -> Value {
    let usual = || json!({"claude": {"*": "sonnet"}, "agy": {"*": "gemini-4-hydrogen"}, "agy-claude": {"*": "claude-sonnet-5-5"}});
    session.settings.get("model_defaults").cloned().unwrap_or_else(usual)
}

/// The model of the settings for any kind of work. Nothing inside means that the client chooses.
pub fn default_model(session: &Session, name: &str) -> Option<Value> {
    let rules = &model_rules(session);
    if !is_set(Some(rules)) {
        return Some(Value::Null);
    }
    match rules.as_object()?.get(name).filter(|rule| is_set(Some(rule))) {
        Some(rule) => Some(rule.as_object()?.get("*").cloned().unwrap_or(Value::Null)),
        None => Some(Value::Null),
    }
}

/// The program that starts the server of a local model, if the settings have one. Nothing when they are wrong.
pub fn launcher(session: &Session, home: &Path, name: &str) -> Option<Option<PathBuf>> {
    launcher_checked(session, home, name).ok()
}

/// Checked version of `launcher` matching `localserve.configured_launcher` (`err_launchers_map`,
/// `err_launcher_config`, `err_launcher_fields`, `err_launcher_path`).
pub fn launcher_checked(session: &Session, home: &Path, name: &str) -> Answer<Option<PathBuf>> {
    Ok(launcher_entry_checked(session, home, name)?.map(|(path, _)| path))
}

/// Checked launcher returning both resolved script path and profile name (`localserve.configured_launcher`).
pub fn launcher_entry_checked(session: &Session, home: &Path, name: &str) -> Answer<Option<(PathBuf, String)>> {
    let settings = &session.settings;
    let launchers = match settings.get("local_launchers") {
        None => None,
        Some(Value::Object(map)) => Some(map),
        Some(_) => return Err(Stop::install(home, "err_launchers_map", &[])),
    };
    let entry = launchers.and_then(|all| all.get(name)).filter(|entry| !entry.is_null());
    let (script, profile) = match entry {
        Some(Value::Object(map)) => {
            let field = |key: &str| map.get(key).and_then(Value::as_str).filter(|text| !text.is_empty());
            let (Some(script), Some(profile)) = (field("script"), field("profile")) else {
                return Err(Stop::install(home, "err_launcher_fields", &[("name", name)]));
            };
            (script, profile.to_owned())
        }
        Some(_) => return Err(Stop::install(home, "err_launcher_config", &[("name", name)])),
        None if name == "qwen-iq4" && is_set(settings.get("strata_launcher")) => {
            (settings["strata_launcher"].as_str().or_unexpected()?, "strata-iq4".to_owned())
        }
        None => return Ok(None),
    };
    let expanded = crate::assistant::expand_user(script);
    let resolved = real(&expanded).or_else(|| std::path::absolute(&expanded).ok()).unwrap_or(expanded);
    let rules = Rules::read_checked(home)?;
    if !rules.allows(&resolved) {
        return Err(Stop::install(home, "err_launcher_path", &[("name", name)]));
    }
    Ok(Some((resolved, profile)))
}

/// Whether a client is installed, looked up again every half a minute.
pub fn installed(client: &str) -> bool {
    static KNOWN: Mutex<Vec<(String, bool, Instant)>> = Mutex::new(Vec::new());
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    known.retain(|(_, _, at)| at.elapsed() < Duration::from_secs(30));
    if let Some((_, found, _)) = known.iter().find(|(name, ..)| name == client) {
        return *found;
    }
    let found = program(client).is_some()
        || client == "claude" && std::env::home_dir().is_some_and(|home| home.join(".local").join("bin").join("claude.exe").is_file());
    known.push((client.to_owned(), found, Instant::now()));
    found
}

/// Find a program in the folders of the system, never in the current one.
pub fn program(name: &str) -> Option<PathBuf> {
    let endings: Vec<String> = if cfg!(windows) {
        let endings = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD;.VBS;.JS;.WS;.MSC".into());
        let endings: Vec<&str> = endings.split(';').filter(|ending| !ending.is_empty()).collect();
        let is_whole = endings.iter().any(|ending| name.to_uppercase().ends_with(&ending.to_uppercase()));
        is_whole.then_some("").into_iter().chain(endings).map(str::to_owned).collect()
    } else {
        vec![String::new()]
    };
    let runs = |path: &Path| {
        let Ok(about) = path.metadata() else { return false };
        #[cfg(unix)]
        let allowed = std::os::unix::fs::PermissionsExt::mode(&about.permissions()) & 0o111 != 0;
        #[cfg(not(unix))]
        let allowed = true;
        about.is_file() && allowed
    };
    // One with its folder is only there.
    if name.contains('/') || cfg!(windows) && name.contains(['\\', ':']) {
        return endings.iter().map(|ending| PathBuf::from(format!("{name}{ending}"))).find(|path| runs(path));
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|folder| folder.is_absolute())
        .flat_map(|folder| endings.iter().map(move |ending| folder.join(format!("{name}{ending}"))))
        .find(|path| runs(path))
}

/// The label of the account that uses a client, whether the user confirmed it, and since when.
pub fn account(db: &Db, name: &str) -> Option<Option<(Value, bool, f64)>> {
    let (label, confirmed, at, _) = match account_with_source(db, name)? {
        Some(row) => row,
        None => return Some(None),
    };
    Some(Some((label, confirmed, at)))
}

/// Same as `account`, also returning the recorded `source` string for `router_err_account_unconfirmed`.
pub fn account_with_source(db: &Db, name: &str) -> Option<Option<(Value, bool, f64, String)>> {
    let sql = "SELECT label, confirmed, observed_at, source FROM accounts WHERE provider=? ORDER BY id DESC LIMIT 1";
    let rows = db.query(sql, &[name.into()]).ok()?;
    let Some(row) = rows.first() else { return Some(None) };
    Some(Some((from_cell(&row[0])?, row[1].int() != 0, row[2].number()?, row[3].text().to_owned())))
}

/// A plan window as it was last seen.
struct Window {
    name: Option<String>,
    remaining: f64,
    resets_at: Cell,
    resets: Option<f64>,
    observed_at: f64,
    id: i64,
    source: String,
}

/// The valid windows of a plan since the last change of account. Nothing when a date cannot be read.
fn windows(db: &Db, provider: &Provider, since: f64, now: f64) -> Option<Vec<Window>> {
    let rows = db
        .query(
            "SELECT id, window, remaining, resets_at, observed_at, source FROM (SELECT *, row_number() OVER (PARTITION BY window \
             ORDER BY observed_at DESC, id DESC) AS rank FROM quota_obs WHERE provider=? AND remaining IS NOT NULL AND observed_at>=?) \
             WHERE rank=1 ORDER BY window",
            &[provider.account.as_str().into(), Cell::Real(since - 1.0)],
        )
        .ok()?;
    // The same window under an old and a new name counts once, in the place of the first and with the latest reading.
    let mut latest: Vec<((String, String), Window)> = Vec::new();
    let mut official: Option<(f64, i64)> = None;
    for mut row in rows {
        let name = (row[1] != Cell::Null).then(|| row[1].text().to_owned());
        let label = name.clone().unwrap_or_default();
        if provider.family.is_some_and(|family| !label.starts_with(family)) {
            continue;
        }
        let resets = if row[3].text().is_empty() { None } else { moment(row[3].text()) };
        let window = Window {
            name,
            remaining: row[2].number()?,
            resets_at: std::mem::replace(&mut row[3], Cell::Null),
            resets,
            observed_at: row[4].number()?,
            id: row[0].int(),
            source: row[5].text().to_owned(),
        };
        let order = (window.observed_at, window.id);
        if !window.is_manual() && official.is_none_or(|best| order > best) {
            official = Some(order);
        }
        let label = label.trim_matches(is_space).to_lowercase();
        let (prefix, kind) = label.rsplit_once(" / ").unwrap_or(("", &label));
        let prefix = Some(prefix.trim_matches(is_space)).filter(|prefix| *prefix != provider.account).unwrap_or_default();
        let kind = match kind.trim_matches(is_space) {
            "semanal" => "weekly limit remaining",
            "5 horas" => "five hour limit remaining",
            kind => kind,
        };
        let key = (prefix.to_owned(), kind.to_owned());
        match latest.iter_mut().find(|(known, _)| *known == key) {
            Some((_, kept)) if order > (kept.observed_at, kept.id) => *kept = window,
            Some(_) => {}
            None => latest.push((key, window)),
        }
    }
    let replaced = |key: &(String, String), window: &Window| {
        let general = key.0.is_empty() && matches!(key.1.as_str(), "" | "cuota del plan (dato del usuario)");
        general && window.is_manual() && official.is_some_and(|best| (window.observed_at, window.id) < best)
    };
    latest.retain(|(key, window)| !replaced(key, window));
    let valid = |window: &Window| now - window.observed_at <= WEEK && window.resets.is_none_or(|resets| resets >= now);
    Some(latest.into_iter().map(|(_, window)| window).filter(valid).collect())
}

impl Window {
    fn is_manual(&self) -> bool {
        self.source.to_lowercase().contains("manual")
    }

    fn label(&self) -> &str {
        self.name.as_deref().unwrap_or_default()
    }

    /// The limit of a single model of Claude does not stop the others.
    fn is_of_one_model(&self, provider: &str) -> bool {
        provider == "claude"
            && words(&self.label().to_lowercase(), "weekly ")
                .any(|rest| !rest.strip_prefix("limit").is_some_and(|after| !after.starts_with(is_word)))
    }

    fn show(&self, provider: &Provider, now: f64) -> Option<Value> {
        let full = Some(self.label()).filter(|name| !name.is_empty()).unwrap_or("cuota");
        let name = full.rsplit(" / ").next().unwrap_or(full);
        let name = match name.trim_matches(is_space).to_lowercase().as_str() {
            "weekly limit remaining" => "semanal",
            "five hour limit remaining" => "5 horas",
            _ => name,
        };
        let prefix = self.label().rsplit_once(" / ").map_or("", |(prefix, _)| prefix).trim_matches(is_space);
        let own = prefix.is_empty() || prefix.to_lowercase() == provider.account.to_lowercase() || Some(prefix) == provider.family;
        let name = if own { name.to_owned() } else { format!("{prefix} / {name}") };
        let pace = pace(&name, self.remaining, self.resets, self.observed_at, now);
        Some(json!({
            "window": name, "remaining": self.remaining, "resets_at": from_cell(&self.resets_at)?,
            "left": self.resets.map(|resets| time_left(resets - now)), "age_min": round((now - self.observed_at) / 60.0),
            "source": self.source, "pace": pace.map(|pace| pace.show()),
        }))
    }
}

fn is_word(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}

/// What follows each place where `needle` starts a word.
fn words<'a>(text: &'a str, needle: &'a str) -> impl Iterator<Item = &'a str> {
    text.match_indices(needle).filter(|(at, _)| !text[..*at].ends_with(is_word)).map(|(at, found)| &text[at + found.len()..])
}

/// To the nearest whole number, and to the even one from the middle.
pub fn round(value: f64) -> i64 {
    value.round_ties_even() as i64
}

fn time_left(seconds: f64) -> String {
    let seconds = (seconds as i64).max(0);
    let (days, hours, minutes) = (seconds / 86_400, seconds % 86_400 / 3600, seconds % 3600 / 60);
    match (days, hours) {
        (0, 0) => format!("{minutes} min"),
        (0, _) => format!("{hours} h {minutes} min"),
        _ => format!("{days} d {hours} h"),
    }
}

/// Whether a window lasts until it renews, if the average pace so far continues.
#[derive(Debug, PartialEq)]
struct Pace {
    even: i64,
    out_at: Option<i64>,
    left_at_reset: Option<i64>,
}

impl Pace {
    fn show(&self) -> Value {
        let mut out = Map::from_iter([("even".to_owned(), self.even.into())]);
        for (name, value) in [("out_at", self.out_at), ("left_at_reset", self.left_at_reset)] {
            out.extend(value.map(|value| (name.to_owned(), value.into())));
        }
        out.into()
    }
}

/// The seconds a window lasts, or nothing when its name does not tell.
fn length(window: &str) -> Option<f64> {
    let name = window.to_lowercase();
    let whole = |needle: &str| words(&name, needle).any(|rest| !rest.starts_with(is_word));
    if ["5 horas", "five hour", "5 hour", "5 hours", "5-hour", "5-hours"].into_iter().any(whole) {
        return Some(5.0 * HOUR);
    }
    (name.contains("semanal") || name.contains("weekly")).then_some(WEEK)
}

fn pace(window: &str, remaining: f64, resets: Option<f64>, observed_at: f64, now: f64) -> Option<Pace> {
    let (span, resets) = (length(window)?, resets.filter(|&at| at != 0.0)?);
    if !(now < resets && resets <= now + span * 1.02) {
        return None;
    }
    let mut out = Pace { even: round((100.0 * (resets - now) / span).min(100.0)), out_at: None, left_at_reset: None };
    let (elapsed, used) = (observed_at - (resets - span), 100.0 - remaining);
    if elapsed < span * 0.10 || remaining <= 0.0 {
        return Some(out);
    }
    let rate = used / elapsed;
    if rate * span > 100.0 {
        let out_at = now.max(observed_at + remaining / rate);
        if resets - out_at >= span * 0.10 {
            out.out_at = Some(round(out_at));
        }
    } else {
        out.left_at_reset = Some(round(100.0 - rate * span));
    }
    Some(out)
}

/// Where a paid plan stands.
#[derive(Default)]
pub struct Plan {
    /// The windows to show, the weekly one first.
    pub windows: Vec<Value>,
    /// The least that is left, and in which window.
    pub remaining: Option<f64>,
    pub window: Value,
    /// -1 when much of the week would be lost, 1 when it would run out well before it renews, 0 otherwise.
    pub turn: i64,
    pub left_at_reset: Option<i64>,
}

pub fn plan(db: &Db, provider: &Provider, since: f64, now: f64) -> Option<Plan> {
    let windows = windows(db, provider, since, now)?;
    let mut plan = Plan::default();
    for window in &windows {
        plan.windows.push(window.show(provider, now)?);
        if window.is_of_one_model(&provider.account) {
            continue;
        }
        if plan.remaining.is_none_or(|least| window.remaining < least) {
            (plan.remaining, plan.window) = (Some(window.remaining), window.name.clone().into());
        }
        if plan.turn == 1 {
            continue;
        }
        let Some(pace) = pace(window.label(), window.remaining, window.resets, window.observed_at, now) else { continue };
        let name = window.label().to_lowercase();
        if pace.out_at.is_some() {
            (plan.turn, plan.left_at_reset) = (1, None);
        } else if (name.contains("weekly") || name.contains("semanal")) && pace.left_at_reset.is_some_and(|left| left as f64 >= SPARE) {
            (plan.turn, plan.left_at_reset) = (-1, pace.left_at_reset);
        }
    }
    plan.windows.sort_by_key(|window| window["window"] != "semanal");
    Some(plan)
}

/// An old reading stays in sight, but Claude is not chosen by itself with it.
pub fn is_stale(db: &Db, provider: &Provider, since: f64, now: f64) -> Option<bool> {
    let windows = windows(db, provider, since, now)?;
    Some(windows.is_empty() || windows.iter().any(|window| now - window.observed_at > 900.0))
}

/// Whether the last clear answer of a provider was that the account has no plan, less than an hour ago.
pub fn plan_was_refused(db: &Db, name: &str, now: f64) -> Option<bool> {
    let sql = "SELECT status, ended_at FROM attempts WHERE provider=? AND simulated=0 AND (status='succeeded' OR error_class='no_plan') \
               ORDER BY ended_at DESC LIMIT 1";
    let rows = db.query(sql, &[name.into()]).ok()?;
    Some(rows.first().is_some_and(|row| row[0].text() != "succeeded" && now - row[1].number().unwrap_or(0.0) < HOUR))
}

/// How many of the last messages say what a client costs now. The clients change often, and the way of calling them too.
const LAST: usize = 15;

/// What a client adds to every call by itself: the median of what it reported beyond the text it received. A message with several
/// calls does not count.
pub fn fixed_cost(db: &Db, name: &str) -> Option<Value> {
    let sql = "SELECT a.prompt_chars, a.started_at, json_extract(a.usage,'$.input_total') FROM attempts a JOIN tasks t ON t.id=a.task_id \
               WHERE a.provider=? AND a.status='succeeded' AND a.simulated=0 AND t.kind!='agent' AND a.prompt_chars IS NOT NULL \
               AND json_extract(a.usage,'$.input_total') IS NOT NULL AND json_extract(t.meta,'$.images') IS NULL \
               AND json_extract(t.meta,'$.code_rounds') IS NULL ORDER BY a.started_at DESC";
    let mut costs = Vec::new();
    for row in db.query(sql, &[name.into()]).ok()? {
        costs.push((row[1].number().unwrap_or(0.0), row[2].number()? - row[0].number()? / 4.0));
    }
    if costs.is_empty() {
        return Some(Value::Null);
    }
    // Since these moments the clients are called with less around the message.
    let lean_since = match name {
        "claude" => Some(1_797_988_953.0),
        "codex" => Some(1_797_437_235.0),
        _ => None,
    };
    let mut regime = Value::Null;
    if let Some(since) = lean_since {
        let any = costs.iter().any(|cost| cost.0 >= since);
        regime = if any { "liviano" } else { "anterior" }.into();
        costs.retain(|cost| !any || cost.0 >= since);
    }
    let costs: Vec<f64> = costs.into_iter().take(LAST).map(|cost| cost.1).collect();
    Some(json!({"tokens": round(median(&costs)?), "n": costs.len(), "regime": regime}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_tell_how_long_they_last() {
        assert_eq!(["5 horas", "Claude / Five Hour Limit Remaining", "5-hour"].map(length), [Some(5.0 * HOUR); 3]);
        assert_eq!(["Weekly Opus Limit", "semanal"].map(length), [Some(WEEK); 2]);
        assert_eq!(["15 horas", "monthly", "", "five hours"].map(length), [None; 4]);
    }

    #[test]
    fn pace_projects_only_when_enough_time_has_passed() {
        let (now, span) = (1_800_000_000.0, 5.0 * HOUR);
        let at = |left: f64, remaining: f64| pace("5 horas", remaining, Some(now + left * span), now, now).unwrap();
        assert_eq!(at(0.95, 10.0), Pace { even: 95, out_at: None, left_at_reset: None });
        assert_eq!(at(0.5, 80.0), Pace { even: 50, out_at: None, left_at_reset: Some(60) });
        assert_eq!(at(0.5, 20.0), Pace { even: 50, out_at: Some(1_800_002_250), left_at_reset: None });
        assert_eq!(at(0.05, 4.0), Pace { even: 5, out_at: None, left_at_reset: None });
        assert_eq!(pace("5 horas", 50.0, Some(now - 1.0), now, now), None);
    }

    #[test]
    fn a_limit_of_one_model_is_told_apart() {
        let window = |name: &str| Window {
            name: Some(name.into()),
            remaining: 1.0,
            resets_at: Cell::Null,
            resets: None,
            observed_at: 0.0,
            id: 1,
            source: String::new(),
        };
        assert!(window("Claude / Weekly Opus Limit Remaining").is_of_one_model("claude"));
        assert!(window("Weekly limits").is_of_one_model("claude"));
        for name in ["Claude / Weekly Limit Remaining", "Biweekly Opus", "semanal"] {
            assert!(!window(name).is_of_one_model("claude"), "{name}");
        }
        assert!(!window("Weekly Opus").is_of_one_model("codex"));
    }
}
