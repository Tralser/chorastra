//! User-approved chat compaction with reversible, versioned history boundaries.

use serde_json::{Value, json};

use crate::db::{Db, Error};
use crate::send::history::{Budget, Draft, Turn, active_draft, matches_draft, package_for, read_draft, sizes, told};
use crate::send::store::{change, tell};
use crate::session::Session;

/// Public view of a compaction draft with its estimated savings against the current boundary.
pub fn draft_view(db: &Db, project: &str, chat: &str, turns: &[Turn], draft: &Draft, current: Option<&Draft>) -> Option<Value> {
    let budget = Budget::exact(&draft.budget)?;
    let cur_summary = current.map(Draft::as_summary);
    let before = package_for(db, project, chat, turns, budget, cur_summary.as_ref())?;
    let draft_summary = draft.as_summary();
    let after = package_for(db, project, chat, turns, budget, Some(&draft_summary))?;
    let s = sizes(&before, &after);
    Some(json!({
        "task": draft.task,
        "text": draft.text,
        "covered": draft.covered,
        "savings": {"before": s.before, "after": s.after, "saved": s.saved},
    }))
}

/// Activate a validated compaction draft if its boundary still matches the chat and it saves tokens.
pub fn apply(session: &Session, project: &str, chat: &str, task_id: Option<&str>) -> Option<Result<(), String>> {
    let err = |key| Some(Err(session.texts.get(key).to_owned()));
    let Some(task_id) = task_id else { return err("compact_stale") };
    let draft = read_draft(&session.db, task_id)?;
    let turns = told(session, project, chat)?;
    let Some(draft) = draft.filter(|d| d.project == project && d.session == chat && matches_draft(d, &turns)) else {
        return err("compact_stale");
    };
    let current = active_draft(&session.db, project, chat, &turns)?;
    let view = draft_view(&session.db, project, chat, &turns, &draft, current.as_ref())?;
    if view["savings"]["saved"].as_i64()? <= 0 {
        return err("compact_no_saving");
    }
    let stale_msg = session.texts.get("compact_stale").to_owned();
    let result = change(&session.db, || {
        let rows = session.db.query("SELECT task_id FROM chat_compaction WHERE project=? AND session=?", &[project.into(), chat.into()])?;
        let existing = rows.first().map(|row| row[0].text().to_owned());
        if existing != draft.base {
            return Err(Error::new("stale"));
        }
        session.db.query(
            "INSERT INTO chat_compaction VALUES (?, ?, ?) ON CONFLICT(project, session) DO UPDATE SET task_id = excluded.task_id",
            &[project.into(), chat.into(), task_id.into()],
        )?;
        tell(&session.db, "session.compacted", Some(task_id), None, json!({"project": project, "session": chat}))
    });
    match result {
        Ok(()) => Some(Ok(())),
        Err(e) if e.to_string() == "stale" => Some(Err(stale_msg)),
        Err(_) => None,
    }
}

/// Remove the active compaction boundary so subsequent questions use the original history layers.
pub fn restore(session: &Session, project: &str, chat: &str) -> Option<()> {
    change(&session.db, || {
        session.db.query("DELETE FROM chat_compaction WHERE project=? AND session=?", &[project.into(), chat.into()])?;
        tell(&session.db, "session.compaction_restored", None, None, json!({"project": project, "session": chat}))
    })
    .ok()
}
