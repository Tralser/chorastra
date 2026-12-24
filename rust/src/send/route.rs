//! The automatic choice of who answers, by rules and without a model: what may receive the data, what can be used now,
//! how good its answers were in this kind of work, and how its plan is going.

use std::cmp::Ordering;
use std::path::Path;

use serde_json::Value;

use super::client::{executable, local_model};
use super::local::is_up;
use super::quota::{self, Access};
use crate::clock::now;
use crate::db::{Cell, Db};
use crate::json::{float, object};
use crate::plans::{self, DATA_CLASSES, Provider};
use crate::session::Session;
use crate::text::one_decimal;

const DAY: f64 = 86_400.0;
/// With fewer verdicts nothing is concluded about a provider.
const ENOUGH: usize = 5;
/// What starting a local server takes, in seconds.
const START: f64 = 35.0;

pub struct Route {
    pub name: String,
    /// Why each provider was chosen or not.
    pub reasons: Vec<String>,
}

/// How the user judged the answers of a provider.
struct Quality {
    provider: String,
    judged: usize,
    accepted: usize,
    seconds: Vec<f64>,
}

impl Quality {
    /// Between 0 and 1, and closer to the middle the fewer verdicts there are.
    fn score(&self) -> f64 {
        (self.accepted + 1) as f64 / (self.judged + 2) as f64
    }

    fn is_low(&self) -> bool {
        let rate = self.accepted as f64 / self.judged as f64;
        self.judged >= ENOUGH && format!("{rate:.2}").parse().is_ok_and(|rate: f64| rate < 0.5)
    }

    /// The seconds that half of its answers took at most.
    fn usual_seconds(&self) -> Option<f64> {
        let mut seconds = self.seconds.clone();
        seconds.sort_by(f64::total_cmp);
        let last = seconds.len().checked_sub(1)?;
        Some(one_decimal((seconds[last / 2] + seconds[last.div_ceil(2)]) / 2.0))
    }
}

/// The verdicts of the last two months. One for the whole task counts when only one provider answered.
fn quality(db: &Db, work: &str) -> Option<Vec<Quality>> {
    let sql = "SELECT t.id, t.meta, a.id, a.provider, a.duration_s FROM tasks t JOIN attempts a ON a.task_id=t.id \
               WHERE t.created_at>=? AND t.kind=? AND a.simulated=0 AND a.status='succeeded' \
               AND (json_extract(t.meta,'$.verdict') IS NOT NULL OR json_extract(t.meta,'$.attempt_verdicts') IS NOT NULL) ORDER BY t.rowid";
    let rows = db.query(sql, &[Cell::Real(now() - 60.0 * DAY), work.into()]).ok()?;
    let mut out: Vec<Quality> = Vec::new();
    for answers in rows.chunk_by(|a, b| a[0].text() == b[0].text()) {
        let meta = object(&answers[0][1])?;
        let own = |answer: &[Cell]| Some(meta.get("attempt_verdicts")?.get(answer[2].text())?["value"].as_str()?.to_owned());
        let mut judged: Vec<_> = answers.iter().filter_map(|answer| Some((answer, own(answer)?))).collect();
        if let ([], [only], Some(verdict)) = (&judged[..], answers, meta.get("verdict").and_then(Value::as_str)) {
            judged.push((only, verdict.to_owned()));
        }
        for (answer, verdict) in judged {
            let provider = answer[3].text();
            let at = out.iter().position(|known| known.provider == provider).unwrap_or_else(|| {
                out.push(Quality { provider: provider.to_owned(), judged: 0, accepted: 0, seconds: Vec::new() });
                out.len() - 1
            });
            out[at].judged += 1;
            out[at].accepted += usize::from(verdict == "aceptada");
            out[at].seconds.extend(answer[4].number());
        }
    }
    Some(out)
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
    pub data: &'a str,
    /// `auto`, `local` or `commercial`.
    pub prefer: &'a str,
    /// The characters of the message with everything around it.
    pub length: usize,
    pub has_images: bool,
}

/// Choose one provider. Nothing when the engine has to decide or to explain that there is none.
pub fn route(session: &Session, home: &Path, known: &[Provider], wish: &Wish) -> Option<Route> {
    if !DATA_CLASSES.contains(&wish.data) {
        return None;
    }
    let texts = session.texts;
    let quality = quality(&session.db, "ask")?;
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
    let mut candidates = candidates.into_iter();
    let chosen = candidates.next()?;
    let detail = format!("{}: {}", chosen.name, chosen.detail);
    reasons.push(texts.with("router_reason_chosen", &[("detail", &detail)]));
    reasons.extend(candidates.map(|one| texts.with("router_reason_not_chosen", &[("name", &one.name)])));
    Some(Route { name: chosen.name, reasons })
}

struct Judge<'a> {
    session: &'a Session,
    home: &'a Path,
    quality: &'a [Quality],
    wish: &'a Wish<'a>,
}

impl Judge<'_> {
    /// A candidate, or why it is not one. Nothing when the engine has to look.
    fn look(&self, provider: &Provider, running: Option<bool>) -> Option<Result<Candidate, String>> {
        let (session, texts) = (self.session, self.session.texts);
        let name = ("name", provider.name.as_str());
        let no = |key: &str, fields: &[(&str, &str)]| Some(Err(texts.with(key, fields)));
        if provider.client.is_some_and(|client| !plans::installed(client)) {
            return no("router_reason_not_installed", &[]);
        }
        if self.wish.has_images && !provider.vision {
            return no("policy_err_no_vision", &[("provider", &provider.name)]);
        }
        if let Some(reason) = plans::refusal(session, provider, self.wish.data) {
            return Some(Err(reason));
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
                let fields = [("accepted", accepted.as_str()), ("judged", &judged), ("kind", "ask"), ("secs", &seconds)];
                texts.with("router_reason_quality_stats", &fields)
            },
        );
        if quality.is_some_and(Quality::is_low) {
            return no("router_reason_low_quality", &[("quality", &known), name]);
        }
        let score = quality.map_or(-0.5, |quality| -quality.score());
        let last = self.wish.prefer == "local";
        let candidate = |group, then, detail: String| {
            Some(Ok(Candidate { name: provider.name.clone(), group, score, then, detail: format!("{detail}; {known}") }))
        };
        if let Some(client) = provider.client {
            return match self.look_at_plan(provider, client)? {
                Ok((then, detail)) => candidate(if last { 2 } else { 0 }, then, detail),
                Err(reason) => Some(Err(reason)),
            };
        }
        let launcher = plans::launcher(session, self.home, &provider.name)?;
        let mut speed = seconds.filter(|&seconds| seconds != 0.0).unwrap_or(1e6);
        if !running? {
            if !launcher.is_some_and(|launcher| launcher.is_file()) {
                return no("router_reason_local_down", &[]);
            }
            speed += START;
        }
        candidate(u8::from(!last), [speed, 0.0, 0.0], texts.get("router_reason_local_free").to_owned())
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
        match quota::access(client) {
            Access::SignedOut => return no("access_signed_out", &[]),
            Access::Open if !plans::plan_was_refused(db, &provider.name, now)? => {}
            _ => return no("access_no_plan", &[]),
        }
        let account = plans::account(db, &provider.account)?;
        if account.as_ref().is_some_and(|(_, confirmed, _)| !confirmed) {
            return no("router_reason_unconfirmed_account", &[]);
        }
        let since = account.map_or(0.0, |(.., since)| since);
        let plan = plans::plan(db, provider, since, now)?;
        let reserve = self.session.settings.get("quota_reserve_pct").map_or(Some(5.0), Value::as_f64)?;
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
fn short(value: f64) -> String {
    let text = format!("{value:.4}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quality(judged: usize, accepted: usize, seconds: &[f64]) -> Quality {
        Quality { provider: "x".into(), judged, accepted, seconds: seconds.into() }
    }

    #[test]
    fn few_verdicts_conclude_nothing() {
        assert!(quality(5, 2, &[]).is_low() && !quality(4, 0, &[]).is_low() && !quality(6, 3, &[]).is_low());
        assert_eq!(quality(2, 2, &[]).score(), 0.75);
    }

    #[test]
    fn the_usual_time_is_the_one_in_the_middle() {
        assert_eq!(quality(1, 1, &[]).usual_seconds(), None);
        assert_eq!(quality(1, 1, &[2.0]).usual_seconds(), Some(2.0));
        assert_eq!(quality(1, 1, &[9.0, 1.0]).usual_seconds(), Some(5.0));
        assert_eq!(quality(1, 1, &[9.0, 1.0, 2.0]).usual_seconds(), Some(2.0));
        assert_eq!(quality(1, 1, &[9.0, 1.0, 2.0, 4.0]).usual_seconds(), Some(3.0));
    }

    #[test]
    fn percentages_are_short() {
        assert_eq!([45.0, 59.5, 0.0, 100.0].map(short), ["45", "59.5", "0", "100"]);
    }
}
