//! The label that the user gave to the account of each client.

use super::{Session, model_name};
use crate::term::{Icon, Row, Theme, Tone};

pub fn accounts(session: &Session, theme: &Theme) -> Option<String> {
    let texts = session.texts;
    let mut out = vec![theme.header(texts.get("cli_account_title"), texts.get("cli_zero_tokens")), String::new()];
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
                    "declarada por el usuario" => texts.get("account_src_declared"),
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
