//! The label that the user gave to the account of each client.

use serde_json::json;

use super::given::Given;
use super::{Session, model_name, recorded};
use crate::clock::now;
use crate::db::Cell;
use crate::send::store;
use crate::term::{Icon, Row, Theme, Tone};

const DECLARED: &str = "declarada por el usuario";

/// Keep the label that the user gives to an account. The one of Antigravity also has a mark, which the engine reads.
pub fn set(words: &[&str], session: &Session, theme: &Theme) -> Option<String> {
    let given = Given::parse(words, 2..=2, &[])?;
    let (client, label) = (Some(given.places[0]).filter(|client| *client != "agy")?, given.places[1]);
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
