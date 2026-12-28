//! The label that the user gave to the account of each client.

use std::path::Path;

use serde_json::json;

use super::given::Given;
use super::{Session, model_name, recorded};
use crate::clock::now;
use crate::db::Cell;
use crate::outcome::{Answer, Defer, Stop};
use crate::send::quota::warn;
use crate::send::{antigravity, store};
use crate::term::{Icon, Row, Theme, Tone};

const DECLARED: &str = "declarada por el usuario";

pub fn cmd_account(words: &[&str], home: &Path, plain: bool) -> Answer<String> {
    let given = Given::parse_raw(words, 0..=3, &[]).defer()?;
    let action = given.places.first().copied().unwrap_or("show");
    if !matches!(action, "show" | "set") {
        return Err(Stop::Defer);
    }
    let session = Session::open_checked(home)?;
    let theme = Theme::for_stdout(plain);
    if action == "show" {
        return accounts(&session, &theme, Vec::new()).defer();
    }
    let client = given.places.get(1).copied().unwrap_or("");
    let label = given.places.get(2).copied().unwrap_or("");
    if client.is_empty() || label.is_empty() {
        return Err(Stop::refuse(session.texts, "cli_err_account_usage", &[]));
    }
    set_inner(client, label, &session, &theme).defer()
}

/// Keep the label that the user gives to an account.
fn set_inner(client: &str, label: &str, session: &Session, theme: &Theme) -> Option<String> {
    if client == "agy" {
        return set_antigravity(label, session, theme);
    }
    let sql = "SELECT label, confirmed FROM accounts WHERE provider=? ORDER BY id DESC LIMIT 1";
    if session.db.query(sql, &[client.into()]).ok()?.first().is_some_and(|known| known[1].int() != 0 && known[0].text() == label) {
        let text = session.texts.with("cli_account_unchanged", &[("provider", client), ("label", label)]);
        return accounts(session, theme, theme.wrap(&text, 2, Tone::Muted));
    }
    recorded(&session.db, || {
        let sql = "INSERT INTO accounts(provider,label,fingerprint,confirmed,source,observed_at) VALUES(?,?,NULL,1,?,?)";
        session.db.query(sql, &[client.into(), label.into(), DECLARED.into(), Cell::Real(now())]).ok()?;
        let told = json!({"provider": client, "label": label, "confirmed": true, "source": DECLARED});
        store::tell(&session.db, "account.observed", None, None, told).ok()?;
        accounts(session, theme, Vec::new())
    })
}

/// The one of Antigravity goes with the mark that tells it from another.
fn set_antigravity(label: &str, session: &Session, theme: &Theme) -> Option<String> {
    let read = antigravity::read(session);
    let known = antigravity::account(&session.db).ok()?;
    // Without a new reading, the mark that was known may be the one of another account.
    let mark = known.as_ref().filter(|account| read.is_ok() && !account.mark.is_empty()).map(|account| account.mark.as_str());
    if let Err(warning) = &read {
        warn(warning);
    }
    if known.as_ref().is_some_and(|account| account.is_confirmed && account.label.text() == label) {
        let text = session.texts.with("cli_account_unchanged", &[("provider", "agy"), ("label", label)]);
        return accounts(session, theme, theme.wrap(&text, 2, Tone::Muted));
    }
    antigravity::record(&session.db, &label.into(), mark, true, DECLARED).ok()?;
    accounts(session, theme, Vec::new())
}

pub fn accounts(session: &Session, theme: &Theme, notice: Vec<String>) -> Option<String> {
    let texts = session.texts;
    let mut out = vec![theme.header(texts.get("cli_account_title"), texts.get("cli_zero_tokens")), String::new()];
    if !notice.is_empty() {
        out.extend(notice);
        out.push(String::new());
    }
    let dot = theme.separator();
    for client in ["agy", "codex"] {
        let sql = "SELECT label, confirmed, source FROM accounts WHERE provider=? ORDER BY id DESC LIMIT 1";
        let rows = session.db.query(sql, &[client.into()]).ok()?;
        let (icon, name_tone, detail_tone, detail) = match rows.first() {
            Some(account) => {
                let label = Some(account[0].text()).filter(|label| !label.is_empty()).unwrap_or("-");
                let source = match account[2].text() {
                    "primera observación: falta declarar la cuenta" => texts.get("account_src_first"),
                    "huella asociada a la cuenta declarada" => texts.get("account_src_linked"),
                    "ventana semanal renovada" => texts.get("account_src_renewed"),
                    "la renovación semanal cambió antes de cumplirse: posible cambio de cuenta" => texts.get("account_src_changed"),
                    DECLARED => texts.get("account_src_declared"),
                    "" => return None,
                    other => other,
                };
                let (icon, tone, state) = match account[1].int() {
                    0 => (Icon::Warn, Tone::Warn, "cli_account_unconfirmed"),
                    _ => (Icon::Paid, Tone::Cyan, "cli_account_confirmed"),
                };
                (icon, Tone::Cream, tone, format!("{label} {dot} {} {dot} {source}", texts.get(state)))
            }
            None => {
                let hint = texts.with("cli_account_declare_hint", &[("provider", client)]);
                (Icon::Off, Tone::Muted, Tone::Muted, format!("{} {dot} {hint}", texts.get("cli_account_undeclared")))
            }
        };
        out.extend(theme.row(&theme.icon(icon), model_name(client), &detail, &Row { name_width: 10, name_tone, detail_tone }));
    }
    Some(out.join("\n"))
}
