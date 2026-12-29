//! The window itself: its pages, scripts and texts, read from disk inside a checkout or from the bundled copy.

use std::path::Path;

use serde_json::{Map, Value, json};

use super::http::Response;
use super::socket::secret;
use crate::assets;
use crate::json::ascii_line;

const SCRIPT: &str = "text/javascript; charset=utf-8";

fn asset(path: &str) -> Option<(&'static str, &'static str)> {
    Some(match path {
        "/ui_core.js" => ("ui_core.js", SCRIPT),
        "/ui_sky.js" => ("ui_sky.js", SCRIPT),
        "/ui_score.js" => ("ui_score.js", SCRIPT),
        "/ui_chat.js" => ("ui_chat.js", SCRIPT),
        "/ui_modes.js" => ("ui_modes.js", SCRIPT),
        "/ui_panels.js" => ("ui_panels.js", SCRIPT),
        "/ui_project.js" => ("ui_project.js", SCRIPT),
        "/ui_settings.js" => ("ui_settings.js", SCRIPT),
        "/ui_templates.js" => ("ui_templates.js", SCRIPT),
        "/ui_model_preferences.js" => ("ui_model_preferences.js", SCRIPT),
        "/ui_compaction.js" => ("ui_compaction.js", SCRIPT),
        "/ui_duel.js" => ("ui_duel.js", SCRIPT),
        "/ui_later.js" => ("ui_later.js", SCRIPT),
        "/ui_drafts.js" => ("ui_drafts.js", SCRIPT),
        "/ui_today.js" => ("ui_today.js", SCRIPT),
        "/v2.js" => ("ui_v2.js", SCRIPT),
        "/review.js" => ("ui_review.js", SCRIPT),
        "/palette.js" => ("ui_palette.js", SCRIPT),
        "/md.js" => ("ui_md.js", SCRIPT),
        "/favicon.svg" => ("ui_favicon.svg", "image/svg+xml"),
        _ => return None,
    })
}

/// A page, script or image that needs no token. Nothing for any other address, or when a file is missing.
pub fn serve(package: Option<&Path>, language: &str, path: &str) -> Option<Response> {
    if let Some((file, kind)) = asset(path) {
        return Some(Response::new(200, kind, assets::bytes(package, file)?.into_owned(), None));
    }
    let texts =
        || -> Option<Map<String, Value>> { serde_json::from_slice(&assets::bytes(package, &format!("messages_{language}.json"))?).ok() };
    match path {
        "/messages.js" => Some(Response::new(200, SCRIPT, script(language, texts()?).into_bytes(), None)),
        "/" | "/clasica" => {
            let classic = path == "/clasica";
            let file = if classic { "ui_page.html" } else { "ui_v2.html" };
            let mut texts = texts()?;
            texts.insert("document_language".into(), language.into());
            let raw = assets::bytes(package, file)?;
            let template = std::str::from_utf8(&raw).ok()?;
            let mut page = fill(&template.replace("\r\n", "\n"), &texts)?;
            let nonce = if classic { Some(secret().ok()?) } else { None };
            if let Some(nonce) = &nonce {
                page = page.replacen("<script>", &format!("<script nonce=\"{nonce}\">"), 1);
            }
            Some(Response::new(200, "text/html; charset=utf-8", page.into_bytes(), nonce.as_deref()))
        }
        _ => None,
    }
}

/// Put the texts in the places marked `{{key}}`. Nothing when a text does not exist.
fn fill(template: &str, texts: &Map<String, Value>) -> Option<String> {
    let mut out = String::with_capacity(template.len() + 4096);
    let mut rest = template;
    while let Some(at) = rest.find("{{") {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let key = rest[2..].split_once("}}").map(|(key, _)| key).filter(|key| {
            key.starts_with(|ch: char| ch.is_ascii_lowercase())
                && key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        });
        match key {
            Some(key) => {
                escape(texts.get(key)?.as_str()?, &mut out);
                rest = &rest[key.len() + 4..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    Some(out + rest)
}

fn escape(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(ch),
        }
    }
}

fn script(language: &str, texts: Map<String, Value>) -> String {
    const RENDER: &str = concat!(
        "globalThis.chorastraLocale.text = (key, values = {}) => {",
        "const messages = globalThis.chorastraLocale.messages;",
        "const variant = key + (values.count === 1 ? '_one' : '_other');",
        "const template = (Object.hasOwn(values, 'count') ? messages[variant] : undefined) ?? messages[key] ?? key;",
        r"return template.replace(/\{([a-z_]+)\}/g, ",
        "(marker, name) => Object.hasOwn(values, name) ? String(values[name]) : marker);};",
        "globalThis.chorastraLocale.plural = (key, count, values = {}) => ",
        "globalThis.chorastraLocale.text(key, {...values, count});",
    );
    format!("globalThis.chorastraLocale = {};\n{RENDER}\n", ascii_line(&json!({ "language": language, "messages": texts })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_are_escaped_and_other_braces_stay() {
        let texts = json!({"a_1": "<b> & \"it's\""}).as_object().unwrap().clone();
        assert_eq!(
            fill("{{{a_1}} {{A}} {{ a_1 }} {x} {{", &texts).unwrap(),
            "{&lt;b&gt; &amp; &quot;it&#x27;s&quot; {{A}} {{ a_1 }} {x} {{"
        );
        assert_eq!(fill("{{missing}}", &texts), None);
    }
}
