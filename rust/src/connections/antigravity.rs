//! The programs that Antigravity knows. Its client has no option to take one for a message, so the user adds them there, and its
//! settings are only read.

use serde_json::Value;

use super::Connection;

/// A program of its settings: its name there, and its whole command, written as `plain` does.
pub struct Server {
    name: String,
    command: String,
}

/// The ones that are on.
pub fn servers() -> Vec<Server> {
    let read = || std::fs::read(std::env::home_dir()?.join(".gemini").join("config").join("mcp_config.json")).ok();
    let Some(raw) = read() else { return Vec::new() };
    let raw = raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&raw);
    of(&serde_json::from_slice(raw).unwrap_or_default())
}

fn of(settings: &Value) -> Vec<Server> {
    let on = settings["mcpServers"].as_object().into_iter().flatten().filter(|(_, server)| server["disabled"] != true);
    let read = |(name, server): (&String, &Value)| {
        let rest = server["args"].as_array().into_iter().flatten().filter_map(Value::as_str);
        let words: Vec<&str> = std::iter::once(server["command"].as_str()?).chain(rest).collect();
        // The name goes in a rule that has these marks.
        (!name.contains(['/', '(', ')', '*'])).then(|| Server { name: name.clone(), command: plain(&words.join(" ")) })
    };
    on.filter_map(read).collect()
}

/// A command as it can be compared: with the values of its variables, in small letters, and with the same bars and no quotes.
fn plain(command: &str) -> String {
    let mut out = String::new();
    let mut rest = command;
    while let Some((before, after)) = rest.split_once('%') {
        out += before;
        let value = after.split_once('%').and_then(|(name, next)| Some((std::env::var(name).ok()?, next)));
        match value {
            Some((value, next)) => (out, rest) = (out + &value, next),
            None => (out, rest) = (out + "%", after),
        }
    }
    (out + rest).replace('\\', "/").replace('"', "").to_lowercase()
}

/// The name that a connection has in Antigravity, when it is there.
pub fn name_of<'a>(one: &Connection, known: &'a [Server]) -> Option<&'a str> {
    let command: Vec<String> = one.command.iter().map(|word| plain(word)).collect();
    // What reads a script on Windows can be written in several ways.
    let own = if command.first().is_some_and(|program| program == "cmd.exe") { command.get(2..)? } else { &command[..] };
    let (program, rest) = own.split_first()?;
    let is_in = |server: &&Server, word: &str| match word.rsplit_once('/') {
        // A script can also be started from its folder.
        Some((folder, file)) => server.command.contains(word) || server.command.contains(folder) && server.command.contains(file),
        None => server.command.split([' ', '/']).any(|known| known == word),
    };
    let name = program.rsplit('/').next().unwrap_or(program);
    let name = name.trim_end_matches(".exe").trim_end_matches(".cmd");
    // `npx` and the whole path of `npx.cmd` are the same program.
    let starts = |server: &&Server| {
        let words = server.command.split([' ', '/']).map(|known| known.trim_end_matches(".exe").trim_end_matches(".cmd"));
        if rest.is_empty() { is_in(server, program) } else { words.clone().any(|known| known == name) }
    };
    known.iter().find(|server| starts(server) && rest.iter().all(|word| is_in(server, word))).map(|server| server.name.as_str())
}

/// What a step of Antigravity does with one of them: its server, its tool, and what it is given.
pub fn used(step: &Value) -> Option<(&str, &str, &Value)> {
    let given = &step["tool_info"]["parameters"];
    let is_one = step["step_type"] == "tool" && step["tool_name"] == "call_mcp_tool";
    is_one.then(|| Some((given["ServerName"].as_str()?, given["ToolName"].as_str()?, &given["Arguments"])))?
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn named(command: &[&str], settings: Value) -> Option<String> {
        let command = command.iter().map(|word| (*word).to_owned()).collect();
        let one = Connection { name: "x".into(), label: "X".into(), command, changes: false, chosen: Vec::new(), tools: Vec::new() };
        name_of(&one, &of(&json!({"mcpServers": settings}))).map(str::to_owned)
    }

    #[test]
    fn a_program_is_known_however_its_command_is_written() {
        let studio = ["cmd.exe", "/c", r"C:\Users\Ana\AppData\Roblox\mcp.bat"];
        let there = json!({"command": "cmd.exe", "args": ["/c", r"cd /d C:\Users\Ana\AppData\Roblox && .\mcp.bat"]});
        assert_eq!(named(&studio, json!({"Roblox_Studio": there})), Some("Roblox_Studio".to_owned()));
        let off = json!({"command": "cmd.exe", "args": ["/c", r"C:\Users\Ana\AppData\Roblox\mcp.bat"], "disabled": true});
        assert_eq!(named(&studio, json!({"Roblox_Studio": off})), None);
        let files = json!({"command": "npx", "args": ["-y", "files", "/work"]});
        let all =
            json!({"web": {"serverUrl": "https://example.com"}, "other": {"command": "npx", "args": ["-y", "other"]}, "files": files});
        assert_eq!(named(&["cmd.exe", "/c", r"C:\node\npx.cmd", "-y", "files", "/work"], all.clone()), Some("files".to_owned()));
        assert_eq!(named(&["npx", "-y", "files", "/home"], all.clone()), None);
        assert_eq!(named(&["npx", "-y", "file"], all), None);
    }

    #[test]
    fn the_variables_of_windows_have_their_values() {
        let path = std::env::var("PATH").unwrap();
        assert_eq!(plain("%PATH%"), plain(&path));
        assert_eq!(plain(r#"100% "A\b" %NO-SUCH-NAME%"#), "100% a/b %no-such-name%");
    }
}
