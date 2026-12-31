//! The model of this computer that helps with small things, when the settings have one.

use std::path::Path;
use std::sync::mpsc::channel;
use std::time::Duration;

use serde_json::{Value, json};

use super::client::{Client, Kind, local_model};
use super::local;
use crate::config::owner_rules;
use crate::json::is_set;
use crate::messages::Texts;
use crate::session::Session;
use crate::text::first;

/// How long it may take to fill a form.
const PATIENCE: Duration = Duration::from_secs(180);

#[derive(Clone)]
pub struct Helper {
    pub name: String,
    pub url: String,
    pub style: String,
    pub model: String,
}

impl Helper {
    /// The one of the settings. Nothing for settings that cannot be right, and nothing inside when there is none.
    pub fn of(session: &Session, home: &Path) -> Option<Option<Self>> {
        let setting = ["ficha_resumidor", "session_summarizer"].iter().find_map(|name| session.settings.get(*name));
        let Some(name) =
            setting.map_or(Some(Some("qwen-4b")), |name| if is_set(Some(name)) { name.as_str().map(Some) } else { Some(None) })?
        else {
            return Some(None);
        };
        Self::named(session, home, name)
    }

    /// The one of the settings, or the first one of this computer when they do not choose.
    pub fn any(session: &Session, home: &Path) -> Option<Option<Self>> {
        let found = Self::of(session, home)?;
        if found.is_some() || ["ficha_resumidor", "session_summarizer"].iter().any(|name| session.settings.contains_key(*name)) {
            return Some(found);
        }
        let models = session.settings.get("local_models").and_then(Value::as_array).into_iter().flatten();
        for name in models.filter_map(|model| model["name"].as_str()) {
            let found = Self::named(session, home, name)?;
            if found.is_some() {
                return Some(found);
            }
        }
        Some(None)
    }

    /// One of this computer by its name.
    pub fn named(session: &Session, home: &Path, name: &str) -> Option<Option<Self>> {
        let Some((url, style, model)) = local_model(session, name) else { return Some(None) };
        let is_excluded = owner_rules(home, "excluded_local_models")?.contains(&model.to_lowercase());
        Some((!is_excluded).then(|| Helper { name: name.to_owned(), url, style, model }))
    }

    /// The one that a call is for, already chosen.
    pub fn behind(client: &Client, asked: Option<&str>) -> Option<Self> {
        let Kind::Local { url, style, model } = &client.kind else { return None };
        let model = asked.unwrap_or(model).to_owned();
        Some(Helper { name: client.provider.name.clone(), url: url.clone(), style: style.clone(), model })
    }

    pub fn is_up(&self) -> bool {
        local::is_up(&self.url, &self.style)
    }

    /// Ask for an answer with the form of a schema. `context` and `most` are tokens: what it can read, or what its
    /// server always gives it, and what it can write.
    pub fn fill(
        &self,
        prompt: &str,
        schema: &Value,
        context: impl Into<Option<usize>>,
        most: usize,
        texts: &'static Texts,
    ) -> Result<Value, String> {
        let context = context.into();
        let request = json!({
            "url": self.url, "style": self.style, "model": self.model, "prompt": prompt, "schema": schema, "context": context, "most": most,
        });
        let (told, answers) = channel();
        // A server that never ends must not keep this waiting: the call ends with this program.
        std::thread::spawn(move || told.send(local::ask(&request, texts, |_| ())));
        let late = || local::Failure { class: "unavailable", text: texts.with("err_http_down", &[("detail", "timed out")]) };
        let answer = answers.recv_timeout(PATIENCE).unwrap_or_else(|_| Err(late()));
        let answer = answer.map_err(|failure| format!("{}: {} {}", self.name, failure.class, first(&failure.text, 200)))?;
        let text = answer["output"].as_str().unwrap_or_default();
        // A server that does not know about forms may write around it.
        let form = text.find('{').zip(text.rfind('}')).and_then(|(from, to)| text.get(from..=to));
        let form = form.and_then(|form| serde_json::from_str::<Value>(form).ok()).filter(Value::is_object);
        form.ok_or_else(|| format!("{}: {}", self.name, texts.get("err_helper_form")))
    }
}
