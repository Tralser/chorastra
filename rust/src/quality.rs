//! How well each provider answers, measured with the verdicts of the user. No model takes part.

use serde_json::Value;

use crate::clock::now;
use crate::db::{Cell, Db};
use crate::json::{float, object};
use crate::messages::Texts;
use crate::text::{decimals, median};

const DAY: f64 = 86_400.0;
/// With fewer verdicts nothing is concluded about a provider.
const ENOUGH: usize = 5;

/// How the user judged the answers of a provider.
pub struct Quality {
    pub provider: String,
    pub judged: usize,
    pub accepted: usize,
    seconds: Vec<f64>,
}

impl Quality {
    /// Between 0 and 1, and closer to the middle the fewer verdicts there are.
    pub fn score(&self) -> f64 {
        (self.accepted + 1) as f64 / (self.judged + 2) as f64
    }

    fn rate(&self) -> f64 {
        decimals(self.accepted as f64 / self.judged as f64, 2)
    }

    pub fn is_low(&self) -> bool {
        self.judged >= ENOUGH && self.rate() < 0.5
    }

    /// The seconds that half of its answers took at most.
    pub fn usual_seconds(&self) -> Option<f64> {
        median(&self.seconds).map(|seconds| decimals(seconds, 1))
    }
}

/// The verdicts of the last days. One for the whole task counts when only one provider answered.
pub fn quality(db: &Db, work: &str, days: f64) -> Option<Vec<Quality>> {
    let sql = "SELECT t.id, t.meta, a.id, a.provider, a.duration_s FROM tasks t JOIN attempts a ON a.task_id=t.id \
               WHERE t.created_at>=? AND t.kind=? AND a.simulated=0 AND a.status='succeeded' \
               AND (json_extract(t.meta,'$.verdict') IS NOT NULL OR json_extract(t.meta,'$.attempt_verdicts') IS NOT NULL) ORDER BY t.rowid";
    let rows = db.query(sql, &[Cell::Real(now() - days * DAY), work.into()]).ok()?;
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

/// Advice for the user. It never changes the settings by itself.
pub fn suggestions(db: &Db, texts: &Texts, days: f64) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for kind in ["ask", "delegate"] {
        let known = quality(db, kind, days)?;
        let mut by_name: Vec<&Quality> = known.iter().collect();
        by_name.sort_by(|a, b| a.provider.cmp(&b.provider));
        let about = |key: &str, quality: &Quality| {
            let (accepted, judged) = (quality.accepted.to_string(), quality.judged.to_string());
            let seconds = quality.usual_seconds().map_or_else(|| "None".to_owned(), float);
            let fields =
                [("kind", kind), ("provider", &quality.provider), ("accepted", &accepted), ("judged", &judged), ("seconds", &seconds)];
            texts.with(key, &fields)
        };
        out.extend(by_name.iter().filter(|quality| quality.is_low()).map(|quality| about("quality_low", quality)));
        let time = |quality: &Quality| quality.usual_seconds().filter(|&seconds| seconds != 0.0).unwrap_or(1e9);
        let good = known.iter().filter(|quality| quality.judged >= ENOUGH && quality.rate() >= 0.8);
        out.extend(good.min_by(|a, b| time(a).total_cmp(&time(b))).map(|fastest| about("quality_fastest", fastest)));
        let thin: Vec<&str> = by_name.iter().filter(|quality| quality.judged < ENOUGH).map(|quality| quality.provider.as_str()).collect();
        if !thin.is_empty() {
            out.push(texts.with("quality_thin", &[("kind", kind), ("minimum", &ENOUGH.to_string()), ("providers", &thin.join(", "))]));
        }
    }
    Some(out)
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
}
