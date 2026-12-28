//! The automatic choice of who answers, by rules and without a model: what may receive the data, what can be used now,
//! how good its answers were in this kind of work, and how its plan is going.

use std::cmp::Ordering;
use std::path::Path;

use serde_json::Value;

use super::client::{executable, local_model};
use super::local::is_up;
use super::quota;
use crate::clock::now;
use crate::json::float;
use crate::outcome::{Answer, Defer, Stop};
use crate::plans::{self, Provider};
use crate::quality::{Quality, quality};
use crate::session::Session;

/// What starting a local server takes, in seconds.
const START: f64 = 35.0;

pub struct Route {
    pub name: String,
    /// Why each provider was chosen or not.
    pub reasons: Vec<String>,
}

/// One that can answer. The first one in order is chosen.
struct Candidate {
    name: String,
    /// Which group goes first, and then the best measured ones.
    group: u8,
    score: f64,
    /// For a plan: how its week goes, its fixed cost and what is left. For a local model, its seconds.
    then: [f64; 3],
    detail: String,
    launchable: bool,
}

impl Candidate {
    fn order(&self, other: &Self) -> Ordering {
        let numbers = |one: &Self| [one.score, one.then[0], one.then[1], one.then[2]];
        let pairs = numbers(self).into_iter().zip(numbers(other));
        let by_number = pairs.map(|(a, b)| a.partial_cmp(&b).unwrap_or(Ordering::Equal)).find(|order| order.is_ne());
        self.group.cmp(&other.group).then(by_number.unwrap_or(Ordering::Equal)).then_with(|| self.name.cmp(&other.name))
    }
}

/// What the question needs.
pub struct Wish<'a> {
    /// The kind of work, `ask` or `delegate`, whose verdicts count.
    pub work: &'a str,
    pub data: &'a str,
    /// `auto`, `local` or `commercial`.
    pub prefer: &'a str,
    /// The characters of the message with everything around it.
    pub length: usize,
    pub has_images: bool,
}

/// Choose one provider. Nothing when the engine has to decide or to explain that there is none.
pub fn route(session: &Session, home: &Path, known: &[Provider], wish: &Wish) -> Option<Route> {
    route_checked(session, home, known, wish).ok()
}

/// Checked version of `route` matching `router.route(..., n=1)`.
pub fn route_checked(session: &Session, home: &Path, known: &[Provider], wish: &Wish) -> Answer<Route> {
    let (mut names, reasons) = route_n_checked(session, home, known, wish, 1)?;
    let name = names.drain(..).next().defer()?;
    Ok(Route { name, reasons })
}

/// Checked version of `router.route` selecting up to `n` providers (at most one launchable local model).
pub fn route_n_checked(session: &Session, home: &Path, known: &[Provider], wish: &Wish, n: usize) -> Answer<(Vec<String>, Vec<String>)> {
    let texts = session.texts;
    let quality = quality(&session.db, wish.work, 60.0).defer()?;
    let judge = Judge { session, home, quality: &quality, wish };
    let (mut reasons, mut candidates) = (Vec::new(), Vec::new());
    // Asking a server that is not running takes a moment, so all of them are asked at the same time.
    let running: Vec<Option<bool>> = std::thread::scope(|scope| {
        let ask = |provider: &Provider| {
            let (url, style, _) = local_model(session, &provider.name)?;
            Some(scope.spawn(move || is_up(&url, &style)))
        };
        let asked: Vec<_> = known.iter().map(|provider| if provider.commercial { None } else { ask(provider) }).collect();
        asked.into_iter().map(|answer| answer?.join().ok()).collect()
    });
    for (provider, running) in known.iter().zip(running) {
        match judge.look(provider, running)? {
            Ok(candidate) => candidates.push(candidate),
            Err(reason) => reasons.push(format!("{}: {reason}", provider.name)),
        }
    }
    if wish.prefer == "commercial" {
        candidates.retain(|one| known.iter().any(|provider| provider.name == one.name && provider.commercial));
    }
    candidates.sort_by(Candidate::order);
    let mut chosen = Vec::new();
    let mut rest = Vec::new();
    let mut strata = false;
    for one in candidates {
        if chosen.len() < n && (!one.launchable || !strata) {
            if one.launchable {
                strata = true;
            }
            chosen.push(one);
        } else {
            rest.push(one);
        }
    }
    for one in &chosen {
        let detail = format!("{}: {}", one.name, one.detail);
        reasons.push(texts.with("router_reason_chosen", &[("detail", &detail)]));
    }
    reasons.extend(rest.into_iter().map(|one| texts.with("router_reason_not_chosen", &[("name", &one.name)])));
    if chosen.is_empty() {
        return Err(Stop::refuse(texts, "router_err_no_provider", &[("reasons", &reasons.join("; "))]));
    }
    Ok((chosen.into_iter().map(|one| one.name).collect(), reasons))
}

struct Judge<'a> {
    session: &'a Session,
    home: &'a Path,
    quality: &'a [Quality],
    wish: &'a Wish<'a>,
}

impl Judge<'_> {
    /// A candidate, or why it is not one. Propagates launcher schema refusals like Python `router.route`.
    fn look(&self, provider: &Provider, running: Option<bool>) -> Answer<Result<Candidate, String>> {
        let (session, texts) = (self.session, self.session.texts);
        let name = ("name", provider.name.as_str());
        let no = |key: &str, fields: &[(&str, &str)]| Ok(Err(texts.with(key, fields)));
        if provider.client.is_some_and(|client| !plans::installed(client)) {
            return no("router_reason_not_installed", &[]);
        }
        match plans::admit_checked(session, provider, self.wish.data, usize::from(self.wish.has_images), false) {
            Ok(()) => {}
            Err(Stop::Refuse(reason)) => return Ok(Err(reason)),
            Err(Stop::Defer) => return Err(Stop::Defer),
        }
        if !plans::in_auto(session, provider) {
            return no("router_reason_out_of_auto", &[name]);
        }
        if let Some(most) = provider.max_chars.filter(|&most| self.wish.length as i64 > most) {
            let fields = [("limit", most.to_string()), ("chars", self.wish.length.to_string())];
            return no("router_reason_too_long", &fields.each_ref().map(|(field, value)| (*field, value.as_str())));
        }
        let quality = self.quality.iter().find(|quality| quality.provider == provider.name);
        let seconds = quality.and_then(Quality::usual_seconds);
        let known = quality.map_or_else(
            || texts.get("router_reason_no_verdicts").to_owned(),
            |quality| {
                let (accepted, judged) = (quality.accepted.to_string(), quality.judged.to_string());
                let seconds = seconds.map_or_else(|| "None".to_owned(), float);
                let fields = [("accepted", accepted.as_str()), ("judged", &judged), ("kind", self.wish.work), ("secs", &seconds)];
                texts.with("router_reason_quality_stats", &fields)
            },
        );
        if quality.is_some_and(Quality::is_low) {
            return no("router_reason_low_quality", &[("quality", &known), name]);
        }
        let score = quality.map_or(-0.5, |quality| -quality.score());
        let last = self.wish.prefer == "local";
        let candidate = |group, then, detail: String, launchable| {
            Ok(Ok(Candidate { name: provider.name.clone(), group, score, then, detail: format!("{detail}; {known}"), launchable }))
        };
        if let Some(client) = provider.client {
            return match self.look_at_plan(provider, client).defer()? {
                Ok((then, detail)) => candidate(if last { 2 } else { 0 }, then, detail, false),
                Err(reason) => Ok(Err(reason)),
            };
        }
        let launcher = plans::launcher_checked(session, self.home, &provider.name)?;
        let is_launchable = launcher.is_some();
        let mut speed = seconds.filter(|&seconds| seconds != 0.0).unwrap_or(1e6);
        if !running.defer()? {
            if !launcher.is_some_and(|launcher| launcher.is_file()) {
                return no("router_reason_local_down", &[]);
            }
            speed += START;
        }
        candidate(u8::from(!last), [speed, 0.0, 0.0], texts.get("router_reason_local_free").to_owned(), is_launchable)
    }

    /// How the plan of a provider is going, or why it is not used by itself.
    fn look_at_plan(&self, provider: &Provider, client: &'static str) -> Option<Result<([f64; 3], String), String>> {
        let (db, texts, now) = (&self.session.db, self.session.texts, now());
        let name = ("name", provider.name.as_str());
        let no = |key: &str, fields: &[(&str, &str)]| Some(Err(texts.with(key, fields)));
        if self.session.settings.get("auto_commercial") != Some(&Value::Bool(true)) {
            return no("router_reason_auto_commercial_off", &[name]);
        }
        executable(client)?;
        if let Some(why) = quota::closed(db, provider)? {
            return no(&format!("access_{why}"), &[]);
        }
        let account = plans::account(db, &provider.account)?;
        if account.as_ref().is_some_and(|(_, confirmed, _)| !confirmed) {
            return no("router_reason_unconfirmed_account", &[]);
        }
        let since = account.map_or(0.0, |(.., since)| since);
        let plan = plans::plan(db, provider, since, now)?;
        let reserve = self.session.reserve()?;
        let left = plan.remaining.map(|left| (left, short(left)));
        if let Some((_, left)) = left.as_ref().filter(|(left, _)| *left <= reserve) {
            return no("router_reason_in_reserve", &[("rem", left), ("window", plan.window.as_str().unwrap_or("None"))]);
        }
        if provider.name == "claude" && plans::is_stale(db, provider, since, now)? {
            return no("router_reason_claude_unconfirmed", &[name]);
        }
        let mut detail = match &left {
            Some((_, left)) => texts.with("router_reason_observed_quota", &[("rem", left)]),
            None => texts.get("router_reason_unknown_quota").to_owned(),
        };
        if plan.turn > 0 {
            detail += &format!("; {}", texts.get("router_reason_runs_out"));
        } else if plan.turn < 0 {
            detail += &format!("; {}", texts.with("router_reason_would_expire", &[("pct", &plan.left_at_reset?.to_string())]));
        }
        let fixed = plans::fixed_cost(db, &provider.name)?;
        let (cost, about) = match fixed["tokens"].as_i64() {
            None => (f64::INFINITY, texts.get("router_cost_unmeasured").to_owned()),
            Some(tokens) => {
                let old = if fixed["regime"] == "anterior" { texts.get("consumo_est_old_regime") } else { "" };
                let about = texts.with("router_cost_fixed", &[("tokens:,", &texts.number(tokens))]);
                ((tokens as f64 / 1000.0).round_ties_even(), about + old)
            }
        };
        let left = left.map_or(-1.0, |(left, _)| left);
        Some(Ok(([plan.turn as f64, cost, -left], format!("{detail}; {about}"))))
    }
}

/// A percentage with as few digits as it needs.
pub fn short(value: f64) -> String {
    let text = format!("{value:.4}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentages_are_short() {
        assert_eq!([45.0, 59.5, 0.0, 100.0].map(short), ["45", "59.5", "0", "100"]);
    }
}
