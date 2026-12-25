//! `chorastra reassign`: another provider gets the message of an attempt that failed. The answers that a task already has
//! stay, and the attempt that failed too.

use std::path::Path;
use std::process::ExitCode;

use serde_json::Value;

use super::ask::Conditions;
use super::follow::{client, ended, patience};
use super::given::Given;
use super::model_name;
use crate::json::{is_set, object};
use crate::send::client::Content;
use crate::send::files::Rules;
use crate::send::guard::Around;
use crate::send::images;
use crate::send::progress::{Progress, Work};
use crate::send::run::{self, Attempt, Task};
use crate::send::{process, store};
use crate::session::Session;
use crate::term::Theme;

pub fn reassign(words: &[&str], home: &Path, plain: bool) -> Option<ExitCode> {
    let known = [
        ("--to", "to", true),
        ("--attempt", "attempt", true),
        ("-m", "model", true),
        ("--model", "model", true),
        ("--timeout", "timeout", true),
        ("--json", "json", false),
        ("--use-reserve", "reserve", false),
    ];
    let given = Given::parse(words, 1..=1, &known)?;
    let session = Session::open(home)?;
    let around = Around::look(&session.db)?;
    let task = given.places[0];
    let row = session.db.query("SELECT kind, meta FROM tasks WHERE id=?", &[task.into()]).ok()?.pop()?;
    let (kind, about) = (row[0].text(), object(&row[1])?);
    let prompt = about.get("prompt")?.as_str()?;
    let effort = about.get("effort").filter(|effort| !effort.is_null()).map_or(Some(None), |effort| effort.as_str().map(Some))?;
    let data = about.get("data").map_or(Some("personal"), Value::as_str)?;

    let sql = "SELECT id, provider, status, superseded_by IS NOT NULL FROM attempts WHERE task_id=? ORDER BY rowid";
    let attempts = session.db.query(sql, &[task.into()]).ok()?;
    let is_wanted = |row: &&crate::db::Row| match given.one("attempt") {
        Some(id) => row[0].text() == id,
        None => row[2].text() != "succeeded" && row[3].int() == 0,
    };
    let [old] = attempts.iter().filter(is_wanted).collect::<Vec<_>>()[..] else { return None };
    let has_failed = matches!(old[2].text(), "failed" | "rate_limited" | "timeout" | "cancelled" | "interrupted");
    if !has_failed || old[3].int() != 0 {
        return None;
    }

    let client = client(&session, home, given.one("to")?)?;
    let kept = about.get("images").filter(|images| is_set(Some(images))).map_or(Some(&[][..]), |all| all.as_array().map(Vec::as_slice))?;
    let paths = kept.iter().map(|image| image["path"].as_str()).collect::<Option<Vec<_>>>()?;
    let images = images::load(&session, &Rules::read(home)?, &paths)?;
    let is_same = images.iter().zip(kept).all(|(image, kept)| image.record()["sha256_16"] == kept["sha256_16"]);
    if !is_same || !images.is_empty() && !client.provider.vision {
        return None;
    }
    let (model, _) = client.choose_model(&session, kind, given.one("model"), effort)?;
    let call = client.call(&session, &Content { text: prompt, images: &images }, model.as_deref(), effort)?;
    let patience = patience(given.one("timeout"), &session)?;
    let warning = Conditions::of_one(&session, home, around, data, given.has("reserve")).check(&client, 1, 0)?;

    let name = client.provider.name.as_str();
    let attempt = store::NewAttempt { provider: name, model: model.as_deref(), simulated: client.is_simulated() };
    let new = store::supersede(&session.db, task, old[0].text(), &attempt).ok()?;
    process::prepare();
    let count = attempts.iter().filter(|row| row[2].text() == "succeeded").count().to_string();
    let fields = [
        ("old", old[0].text()),
        ("provider", old[1].text()),
        ("status", old[2].text()),
        ("new", &new),
        ("to", name),
        ("kept", count.as_str()),
    ];
    let end = if cfg!(windows) { "\r\n" } else { "\n" };
    for line in warning.into_iter().chain([session.texts.with("cli_reassigned_line", &fields)]) {
        eprint!("{line}{end}");
    }
    let theme = Theme::for_stderr(plain);
    let running = [Attempt { id: &new, client: &client, call }];
    let progress = Progress {
        theme: &theme,
        texts: session.texts,
        names: model_name(name).into(),
        streams: client.streams(),
        home,
        attempts: std::slice::from_ref(&new),
        work: Work::Answer,
    };
    let work = Task { id: task, home, prompt, patience, texts: session.texts };
    progress.during(!given.has("json") && !plain, || run::all(&work, &running));
    Some(ended(task, &session, given.has("json"), plain))
}
