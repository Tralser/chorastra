//! The tools of the programs for a model of this computer. It asks for one, and Chorastra uses it: only the ones that the message
//! gives, whatever the model asks for.

use serde_json::{Value, json};

use super::session::Session;
use super::{Connection, target};
use crate::text::{first, length};

/// What a model reads of each use. The models of a computer remember little.
const SAID_MAX: usize = 12_000;

struct Hand {
    /// How the model calls it.
    name: String,
    session: usize,
    tool: String,
    about: Value,
}

/// The programs that are open for one answer.
pub struct Hands {
    sessions: Vec<(String, Session)>,
    hands: Vec<Hand>,
    used: usize,
}

impl Hands {
    /// Open what a message takes. The error names the one that could not be.
    pub fn open(taken: &Value) -> Result<Self, (String, String)> {
        let mut all = Self { sessions: Vec::new(), hands: Vec::new(), used: 0 };
        for one in taken.as_array().into_iter().flatten().filter_map(Connection::of) {
            let trouble = |why: String| (one.command.join(" "), why);
            let mut session = Session::open(&one.command).map_err(trouble)?;
            let offered: Vec<&str> = one.offered().map(|tool| tool.name.as_str()).collect();
            for about in session.tools().map_err(trouble)? {
                let Some(tool) = about["name"].as_str().filter(|name| offered.contains(name)).map(str::to_owned) else { continue };
                let is_taken = all.hands.iter().any(|hand| hand.name == tool);
                let name = if is_taken { format!("{}__{tool}", one.name) } else { tool.clone() };
                all.hands.push(Hand { name, session: all.sessions.len(), tool, about });
            }
            all.sessions.push((one.name.clone(), session));
        }
        Ok(all)
    }

    pub fn is_empty(&self) -> bool {
        self.hands.is_empty()
    }

    /// What they are, in the form that the servers of models take.
    pub fn told(&self) -> Value {
        let tell = |hand: &Hand| {
            let schema = if hand.about["inputSchema"].is_object() { hand.about["inputSchema"].clone() } else { json!({"type": "object"}) };
            json!({"type": "function", "function": {"name": hand.name, "description": hand.about["description"], "parameters": schema}})
        };
        self.hands.iter().map(tell).collect()
    }

    /// Use one, and get what it said. `told` hears when it starts and when it ends, as Codex tells it.
    pub fn take(&mut self, name: &str, given: &Value, mut told: impl FnMut(&Value)) -> String {
        let Some(hand) = self.hands.iter().find(|hand| hand.name == name) else {
            let names: Vec<&str> = self.hands.iter().map(|hand| hand.name.as_str()).collect();
            return format!("There is no tool called {name}. These are the ones there are: {}.", names.join(", "));
        };
        self.used += 1;
        let (connection, session) = &mut self.sessions[hand.session];
        let id = format!("use-{}", self.used);
        let mut item = json!({
            "id": id, "type": "mcp_tool_call", "server": connection, "tool": hand.tool, "arguments": {"on": target(given)}, "status": "in_progress",
        });
        told(&json!({"type": "item.started", "item": item}));
        let (is_well, said) = session.call(&hand.tool, given);
        item["status"] = if is_well { "completed" } else { "failed" }.into();
        told(&json!({"type": "item.completed", "item": item}));
        let cut = if length(&said) > SAID_MAX { "\n[The rest is left out because it is too long.]" } else { "" };
        let said = format!("{}{cut}", first(&said, SAID_MAX));
        if is_well { said } else { format!("It failed: {said}") }
    }
}
