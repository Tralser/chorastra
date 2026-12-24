//! What the answers propose to remember. It stays proposed until the user accepts it.

use std::sync::LazyLock;

use regex::Regex;

use super::store::change;
use crate::clock::now;
use crate::db::{Cell, Db, Error};
use crate::text::is_space;

/// The kind and the text of each proposal, on a line of its own.
fn find(answer: &str) -> Vec<(String, String)> {
    static LINE: LazyLock<Regex> = LazyLock::new(|| {
        let line = r"(?mi)^\s*MEMORIA\s*\((decision|next|blocker|evidence|rule)\)\s*:\s*(.{8,600})$";
        Regex::new(line).expect("the pattern is checked by the tests")
    });
    if !answer.to_lowercase().contains("memoria") {
        return Vec::new();
    }
    LINE.captures_iter(answer).map(|found| (found[1].to_lowercase(), found[2].trim_matches(is_space).to_owned())).collect()
}

/// Save the new proposals of a task and count them.
pub fn keep(db: &Db, task: &str, project: &str) -> Result<i64, Error> {
    let sql = "SELECT id, output FROM attempts WHERE task_id=? AND status='succeeded' AND simulated=0 ORDER BY rowid";
    let mut count = 0;
    for row in db.query(sql, &[task.into()])? {
        for (kind, text) in find(row[1].text()) {
            let text = text.as_str();
            count += change(db, || {
                if !db.query("SELECT 1 FROM notes WHERE text=? AND project=?", &[text.into(), project.into()])?.is_empty() {
                    return Ok(0);
                }
                db.query(
                    "INSERT INTO notes(kind,text,ref,created_at,project,state,source) VALUES(?,?,?,?,?,'proposed',?)",
                    &[kind.as_str().into(), text.into(), task.into(), Cell::Real(now()), project.into(), row[0].clone()],
                )?;
                Ok(1)
            })?;
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_lines_of_a_known_kind_count() {
        let answer = "Hi\n  MEMORIA (Rule): use tabs always \nMEMORIA(other): something long\nMEMORIA(next): short\ntext MEMORIA(rule): not at the start";
        assert_eq!(find(answer), [("rule".to_owned(), "use tabs always".to_owned())]);
        assert!(find(&format!("MEMORIA(rule): {}", "x".repeat(601))).is_empty());
    }
}
