//! Debug-only JSON test harness (`--tui-test`) for comparing Rust TUI blocks against Python's `chorastra.tui`.
//! Compiled only under `#[cfg(debug_assertions)]` and completely absent from `--release` binaries.

use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::io::{self, Read, Write};
use std::process::ExitCode;
use std::rc::Rc;
use std::time::Duration;

use serde_json::{Value, json};

use super::editor::{LayoutInput, LineEditor, ReadOptions, edit, layout, move_row, rows_of};
use super::keys::{Key, KeySource, WinRecord, decode_posix, decode_windows_batch};
use super::live::{LiveAnswer, is_memory_line, may_be_memory};
use super::menu::{Choice, Menu, Picked, Picker, filter_choices, menu_rows, pick_with_lines};
use crate::markdown::{MarkdownView, render};
use crate::term::{BoxStyle, Color, Theme, Tone, cursor_right, cursor_up, strip_ansi};

pub fn run() -> ExitCode {
    let mut raw = String::new();
    if io::stdin().read_to_string(&mut raw).is_err() {
        return ExitCode::from(1);
    }
    let Ok(req) = serde_json::from_str::<Value>(&raw) else {
        return ExitCode::from(2);
    };
    let out = dispatch(&req);
    let mut stdout = io::stdout().lock();
    match writeln!(stdout, "{out}") {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(1),
    }
}

fn dispatch(req: &Value) -> Value {
    match req["op"].as_str().unwrap_or_default() {
        "batch" => {
            let items = req["items"].as_array().map(Vec::as_slice).unwrap_or_default();
            json!({"results": items.iter().map(dispatch).collect::<Vec<_>>()})
        }
        "decode_posix" => {
            let keys: Vec<String> = decode_posix(req["data"].as_str().unwrap_or_default()).iter().map(Key::to_name).collect();
            json!({"keys": keys})
        }
        "windows_batch" => run_windows_batch(req),
        "rows_of" => {
            let rows = rows_of(req["text"].as_str().unwrap_or_default(), req["width"].as_u64().unwrap_or(10) as usize);
            json!({"rows": rows})
        }
        "move_row" => {
            let spans: Vec<(usize, usize)> = req["spans"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter_map(|pair| Some((pair[0].as_u64()? as usize, pair[1].as_u64()? as usize)))
                .collect();
            let cursor = req["cursor"].as_u64().unwrap_or(0) as usize;
            let step = req["step"].as_i64().unwrap_or(0) as isize;
            json!({"cursor": move_row(&spans, cursor, step)})
        }
        "edit" => {
            let key = Key::from_name(req["key"].as_str().unwrap_or_default()).unwrap_or(Key::Resize);
            let (text, cursor) = edit(req["text"].as_str().unwrap_or_default(), req["cursor"].as_u64().unwrap_or(0) as usize, &key);
            json!({"text": text, "cursor": cursor})
        }
        "menu_rows" => run_menu_rows(req),
        "filter_choices" => {
            let choices = parse_choices(&req["choices"]);
            let found: Vec<String> =
                filter_choices(&choices, req["query"].as_str().unwrap_or_default()).into_iter().map(|c| c.value.clone()).collect();
            json!({"values": found})
        }
        "editor_layout" => run_editor_layout(req),
        "editor_run" => run_editor(req),
        "pick_run" => run_pick(req),
        "live_answer" => run_live_answer(req),
        "markdown_view" => run_markdown_view(req),
        "term_extras" => run_term_extras(req),
        "memory_check" => {
            let line = req["line"].as_str().unwrap_or_default();
            json!({"is_memory": is_memory_line(line), "may_be_memory": may_be_memory(line)})
        }
        "console_run" => run_console_harness(req),
        other => json!({"error": format!("unknown op: {other}")}),
    }
}

fn parse_theme(val: &Value) -> Theme {
    let color = match val["color_mode"].as_str().unwrap_or("none") {
        "24" => Color::Full,
        "16" => Color::Basic,
        _ => Color::None,
    };
    let unicode = val["unicode_ok"].as_bool().unwrap_or(true);
    let width = val["width"].as_u64().unwrap_or(80) as usize;
    Theme::new(color, unicode, width)
}

fn parse_tone(name: &str) -> Tone {
    match name {
        "brass_bright" => Tone::BrassBright,
        "brass" => Tone::Brass,
        "cyan" => Tone::Cyan,
        "muted" => Tone::Muted,
        "faint" => Tone::Faint,
        "warn" => Tone::Warn,
        "error" => Tone::Error,
        "ok" => Tone::Ok,
        _ => Tone::Cream,
    }
}

fn parse_choices(val: &Value) -> Vec<Choice> {
    val.as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|item| Choice {
            value: item["value"].as_str().unwrap_or_default().to_owned(),
            label: item["label"].as_str().unwrap_or_default().to_owned(),
            detail: item["detail"].as_str().unwrap_or_default().to_owned(),
            more: item["more"].as_bool().unwrap_or(false),
        })
        .collect()
}

fn run_windows_batch(req: &Value) -> Value {
    let mut high = req["high"].as_u64().map(|v| v as u16);
    let records: Vec<WinRecord> = req["records"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|rec| match rec["type"].as_str().unwrap_or_default() {
            "resize" => WinRecord::Resize,
            "key" => WinRecord::Key {
                down: rec["down"].as_bool().unwrap_or(true),
                repeat: rec["repeat"].as_u64().unwrap_or(1) as u16,
                vk: rec["vk"].as_u64().unwrap_or(0) as u16,
                ch: rec["ch"].as_u64().unwrap_or(0) as u16,
                state: rec["state"].as_u64().unwrap_or(0) as u32,
            },
            _ => WinRecord::Other,
        })
        .collect();
    let keys: Vec<String> = decode_windows_batch(&records, &mut high).iter().map(Key::to_name).collect();
    json!({"keys": keys, "high": high})
}

fn run_menu_rows(req: &Value) -> Value {
    let theme = parse_theme(&req["theme"]);
    let items = parse_choices(&req["items"]);
    let index = req["index"].as_u64().unwrap_or(0) as usize;
    let limit = req["limit"].as_u64().unwrap_or(8) as usize;
    let width = req["width"].as_u64().unwrap_or(80) as usize;
    let marks: Option<HashSet<String>> =
        req.get("marks").and_then(Value::as_array).map(|arr| arr.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect());
    let rows = menu_rows(&theme, &items, index, limit, width, marks.as_ref());
    json!({"rows": rows})
}

fn run_editor_layout(req: &Value) -> Value {
    let theme = parse_theme(&req["theme"]);
    let text = req["text"].as_str().unwrap_or_default();
    let cursor = req["cursor"].as_u64().unwrap_or(0) as usize;
    let placeholder = req["placeholder"].as_str().unwrap_or_default();
    let status: Vec<String> =
        req["status"].as_array().map(Vec::as_slice).unwrap_or_default().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
    let items = parse_choices(&req["items"]);
    let pick = req["pick"].as_u64().unwrap_or(0) as usize;
    let term_lines = req["lines"].as_u64().unwrap_or(24) as usize;
    let view = layout(&theme, &LayoutInput { text, cursor, placeholder, status: &status, items: &items, pick, term_lines });
    json!({"rows": view.rows, "spans": view.spans, "cursor": [view.cursor.0, view.cursor.1]})
}

enum ScriptStep {
    Key(Key),
    Resize(usize, usize),
    Snapshot,
    CancelAfterMs(u64),
}

struct SharedBuf(Rc<RefCell<Vec<u8>>>);

impl Write for SharedBuf {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct ScriptedKeys {
    steps: VecDeque<ScriptStep>,
    width: Rc<Cell<usize>>,
    lines: Rc<Cell<usize>>,
    buf: Rc<RefCell<Vec<u8>>>,
    snapshots: Rc<RefCell<Vec<String>>>,
    watch_started: Option<std::time::Instant>,
}

impl KeySource for ScriptedKeys {
    fn start(&mut self, _signals: bool) -> io::Result<()> {
        self.watch_started = Some(std::time::Instant::now());
        Ok(())
    }

    fn stop(&mut self) {
        self.watch_started = None;
    }

    fn get(&mut self, _timeout: Option<Duration>) -> Option<Key> {
        while let Some(step) = self.steps.pop_front() {
            match step {
                ScriptStep::Key(key) => return Some(key),
                ScriptStep::Resize(w, h) => {
                    self.width.set(w);
                    self.lines.set(h);
                    return Some(Key::Resize);
                }
                ScriptStep::Snapshot => {
                    let bytes = self.buf.borrow().clone();
                    self.snapshots.borrow_mut().push(String::from_utf8_lossy(&bytes).into_owned());
                }
                ScriptStep::CancelAfterMs(_) => {}
            }
        }
        Some(Key::CtrlC)
    }

    fn poll_cancel(&mut self) -> bool {
        match self.steps.front() {
            Some(ScriptStep::CancelAfterMs(ms)) => {
                if self.watch_started.is_some_and(|at| at.elapsed() >= Duration::from_millis(*ms)) {
                    self.steps.pop_front();
                    return true;
                }
                false
            }
            _ => false,
        }
    }
}

fn parse_script(val: &Value) -> VecDeque<ScriptStep> {
    let mut steps = VecDeque::new();
    for item in val.as_array().map(Vec::as_slice).unwrap_or_default() {
        if let Some(name) = item.as_str() {
            if let Some(key) = Key::from_name(name) {
                steps.push_back(ScriptStep::Key(key));
            }
        } else if let Some(obj) = item.as_object() {
            if let Some(arr) = obj.get("resize").and_then(Value::as_array)
                && arr.len() == 2
            {
                steps.push_back(ScriptStep::Resize(arr[0].as_u64().unwrap_or(80) as usize, arr[1].as_u64().unwrap_or(24) as usize));
            } else if obj.get("snapshot").and_then(Value::as_bool) == Some(true) {
                steps.push_back(ScriptStep::Snapshot);
            } else if let Some(ms) = obj.get("cancel_after_ms").and_then(Value::as_u64) {
                steps.push_back(ScriptStep::CancelAfterMs(ms));
            }
        }
    }
    steps
}

fn run_editor(req: &Value) -> Value {
    let base_theme = parse_theme(&req["theme"]);
    let color = if !base_theme.has_color() {
        Color::None
    } else if req["theme"]["color_mode"].as_str() == Some("16") {
        Color::Basic
    } else {
        Color::Full
    };
    let unicode = base_theme.has_unicode();
    let width = Rc::new(Cell::new(base_theme.width));
    let lines = Rc::new(Cell::new(req["lines"].as_u64().unwrap_or(24) as usize));
    let buf = Rc::new(RefCell::new(Vec::<u8>::new()));
    let snapshots = Rc::new(RefCell::new(Vec::<String>::new()));

    let mut keys = ScriptedKeys {
        steps: parse_script(&req["keys"]),
        width: Rc::clone(&width),
        lines: Rc::clone(&lines),
        buf: Rc::clone(&buf),
        snapshots: Rc::clone(&snapshots),
        watch_started: None,
    };
    let mut editor = LineEditor::new();
    editor.history =
        req["history"].as_array().map(Vec::as_slice).unwrap_or_default().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();

    let status_rows: Vec<String> =
        req["status"].as_array().map(Vec::as_slice).unwrap_or_default().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
    let slash_items = parse_choices(&req["slash_items"]);
    let mention_items = parse_choices(&req["mention_items"]);
    let mut backtabs = 0usize;

    let width_c = Rc::clone(&width);
    let mut theme_fn = move || Theme::new(color, unicode, width_c.get());
    let mut complete = |text: &str, _cursor: usize| -> Option<Menu> {
        if !slash_items.is_empty() && text.starts_with('/') && !text.contains(' ') {
            let items: Vec<Choice> = slash_items.iter().filter(|c| c.value.starts_with(text)).cloned().collect();
            return (!items.is_empty()).then_some(Menu { start: 0, items });
        }
        if !mention_items.is_empty()
            && let Some(pos) = text.rfind('@')
        {
            let tail = &text[pos..];
            if !tail.contains(' ') {
                let items: Vec<Choice> = mention_items.iter().filter(|c| c.value.starts_with(tail)).cloned().collect();
                let char_pos = text[..pos].chars().count();
                return (!items.is_empty()).then_some(Menu { start: char_pos, items });
            }
        }
        None
    };
    let mut status_fn = || status_rows.clone();
    let mut on_backtab = || backtabs += 1;
    let options = ReadOptions {
        placeholder: req["placeholder"].as_str().unwrap_or_default(),
        remember: req["remember"].as_bool().unwrap_or(true),
        initial: req["initial"].as_str().unwrap_or_default(),
    };
    let lines_c = Rc::clone(&lines);
    let result = editor
        .read_with_lines(
            &mut keys,
            SharedBuf(Rc::clone(&buf)),
            &mut theme_fn,
            &mut complete,
            &mut status_fn,
            &mut on_backtab,
            &options,
            move || lines_c.get(),
        )
        .ok()
        .flatten();
    let stream = String::from_utf8_lossy(&buf.borrow()).into_owned();
    let snaps = snapshots.borrow().clone();
    json!({"result": result, "history": editor.history, "backtabs": backtabs, "stream": stream, "snapshots": snaps})
}

fn run_pick(req: &Value) -> Value {
    let theme = parse_theme(&req["theme"]);
    let width = Rc::new(Cell::new(theme.width));
    let lines = Rc::new(Cell::new(req["lines"].as_u64().unwrap_or(24) as usize));
    let buf = Rc::new(RefCell::new(Vec::<u8>::new()));
    let snapshots = Rc::new(RefCell::new(Vec::<String>::new()));
    let mut keys = ScriptedKeys {
        steps: parse_script(&req["keys"]),
        width,
        lines: Rc::clone(&lines),
        buf: Rc::clone(&buf),
        snapshots,
        watch_started: None,
    };
    let choices = parse_choices(&req["choices"]);
    let many_vec: Option<Vec<String>> =
        req.get("many").and_then(Value::as_array).map(|arr| arr.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect());
    let options = Picker {
        title: req["title"].as_str().unwrap_or_default(),
        hint: req["hint"].as_str().unwrap_or_default(),
        current: req["current"].as_str(),
        many: many_vec.as_deref(),
    };
    let picked = pick_with_lines(&mut keys, SharedBuf(Rc::clone(&buf)), &theme, &choices, &options, move || lines.get()).ok().flatten();
    let result = match picked {
        None => Value::Null,
        Some(Picked::One(val)) => Value::String(val),
        Some(Picked::Many(vals)) => json!(vals),
    };
    let stream = String::from_utf8_lossy(&buf.borrow()).into_owned();
    json!({"result": result, "stream": stream})
}

fn run_live_answer(req: &Value) -> Value {
    let theme = parse_theme(&req["theme"]);
    let live = req["live"].as_bool().unwrap_or(true);
    let indent = req["indent"].as_u64().unwrap_or(2) as usize;
    let term_lines = req["lines"].as_u64().unwrap_or(24) as usize;
    let buf = Rc::new(RefCell::new(Vec::<u8>::new()));
    let mut answer = LiveAnswer::with_lines(SharedBuf(Rc::clone(&buf)), &theme, live, indent, move || term_lines);
    let mut frames = Vec::new();
    let capture_frames = req["capture_frames"].as_bool().unwrap_or(false);
    for step in req["chunks"].as_array().map(Vec::as_slice).unwrap_or_default() {
        let chunk = step["chunk"].as_str().unwrap_or_default();
        let status = step["status"].as_str().unwrap_or_default();
        let _ = answer.write(chunk, status);
        if capture_frames {
            frames.push(String::from_utf8_lossy(&buf.borrow()).into_owned());
        }
    }
    let _ = answer.finish();
    let wrote = answer.wrote;
    let stream = String::from_utf8_lossy(&buf.borrow()).into_owned();
    json!({"stream": stream, "wrote": wrote, "frames": frames})
}

fn run_markdown_view(req: &Value) -> Value {
    let theme = parse_theme(&req["theme"]);
    let indent = req["indent"].as_u64().unwrap_or(2) as usize;
    let mut view = MarkdownView::new(&theme, indent);
    let mut fed = Vec::new();
    let mut previews = Vec::new();
    for step in req["steps"].as_array().map(Vec::as_slice).unwrap_or_default() {
        if let Some(line) = step.get("feed").and_then(Value::as_str) {
            fed.push(view.feed(line));
        } else if let Some(partial) = step.get("preview").and_then(Value::as_str) {
            previews.push(view.preview(partial));
        }
    }
    let closed = view.close();
    let rendered = req.get("render").and_then(Value::as_str).map(|text| render(&theme, text));
    json!({"fed": fed, "previews": previews, "closed": closed, "render": rendered})
}

fn run_term_extras(req: &Value) -> Value {
    let theme = parse_theme(&req["theme"]);
    let body: Vec<String> =
        req["body"].as_array().map(Vec::as_slice).unwrap_or_default().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
    let style = BoxStyle {
        title: req["title"].as_str().unwrap_or_default(),
        right: req["right"].as_str().unwrap_or_default(),
        indent: req["indent"].as_u64().unwrap_or(2) as usize,
        max_width: req["max_width"].as_u64().unwrap_or(86) as usize,
        border: parse_tone(req["border"].as_str().unwrap_or("brass")),
        title_tone: parse_tone(req["title_tone"].as_str().unwrap_or("brass_bright")),
        right_tone: parse_tone(req["right_tone"].as_str().unwrap_or("muted")),
    };
    let boxed = theme.boxed(&body, &style);
    let rule_labeled = theme.rule_with(
        req["rule_label"].as_str().unwrap_or_default(),
        req["rule_indent"].as_u64().unwrap_or(2) as usize,
        req["rule_width"].as_u64().map(|w| w as usize),
        parse_tone(req["rule_tone"].as_str().unwrap_or("faint")),
    );
    let prop_bar = theme.prop_bar_f64(
        req["prop_value"].as_f64().unwrap_or(0.0),
        req["prop_total"].as_f64().unwrap_or(100.0),
        req["prop_cells"].as_u64().unwrap_or(8) as usize,
        parse_tone(req["prop_tone"].as_str().unwrap_or("cyan")),
    );
    json!({
        "boxed": boxed,
        "rule": rule_labeled,
        "prop_bar": prop_bar,
        "cursor_up": cursor_up(req["up"].as_u64().unwrap_or(0) as usize),
        "cursor_right": cursor_right(req["right_n"].as_u64().unwrap_or(0) as usize),
        "clear_screen": theme.clear_screen(),
        "stripped": strip_ansi(req["ansi"].as_str().unwrap_or_default()),
    })
}

fn run_console_harness(req: &Value) -> Value {
    use crate::console::commands::Console;
    use crate::console::state::{ConsoleState, remember};
    use crate::session::Session;

    let home = std::path::PathBuf::from(req["home"].as_str().unwrap_or_default());
    let Some(session) = Session::open(&home) else {
        return json!({"error": "could not open session"});
    };
    let base_theme = parse_theme(&req["theme"]);
    let color = if !base_theme.has_color() {
        Color::None
    } else if req["theme"]["color_mode"].as_str() == Some("16") {
        Color::Basic
    } else {
        Color::Full
    };
    let unicode = base_theme.has_unicode();
    let width = Rc::new(Cell::new(base_theme.width));
    let lines = Rc::new(Cell::new(req["lines"].as_u64().unwrap_or(24) as usize));
    let buf = Rc::new(RefCell::new(Vec::<u8>::new()));
    let snapshots = Rc::new(RefCell::new(Vec::<String>::new()));

    let keys = ScriptedKeys {
        steps: parse_script(&req["keys"]),
        width: Rc::clone(&width),
        lines: Rc::clone(&lines),
        buf: Rc::clone(&buf),
        snapshots: Rc::clone(&snapshots),
        watch_started: None,
    };
    let providers: Vec<String> = req["providers"]
        .as_array()
        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
        .filter(|v: &Vec<String>| !v.is_empty())
        .unwrap_or_else(|| vec!["auto".into()]);
    let state = ConsoleState {
        project: req["project"].as_str().unwrap_or("general").into(),
        session: req["session"].as_str().unwrap_or("main").into(),
        mode: req["mode"].as_str().unwrap_or("chat").into(),
        providers,
        model: req["model"].as_str().map(str::to_owned),
        auditor: req["auditor"].as_str().map(str::to_owned),
        folder: req["folder"].as_str().map(str::to_owned),
        data: req["data"].as_str().unwrap_or("personal").into(),
        ..ConsoleState::default()
    };
    let plain = color == Color::None;
    let mut console = Console::new(home.clone(), session, state, plain, Some(keys), SharedBuf(Rc::clone(&buf)), |_| Ok(None));
    console.is_tty = true;
    let cli_calls = Rc::new(RefCell::new(Vec::<Vec<String>>::new()));
    let cli_calls_c = Rc::clone(&cli_calls);
    let preview_code = req["cli_code"].as_u64().unwrap_or(0) as u8;
    console.set_cli_override(move |argv| {
        cli_calls_c.borrow_mut().push(argv.to_vec());
        preview_code
    });
    let width_c = Rc::clone(&width);
    console.set_theme_fn(move || Theme::new(color, unicode, width_c.get()));
    let lines_c = Rc::clone(&lines);
    console.set_lines_fn(move || lines_c.get());
    let code = console.loop_run();
    if req["remember"].as_bool().unwrap_or(true) {
        remember(&home, &console.state);
    }
    let stream = String::from_utf8_lossy(&buf.borrow()).into_owned();
    let recorded_calls = cli_calls.borrow().clone();
    json!({
        "exit_code": code,
        "stream": stream,
        "cli_calls": recorded_calls,
        "state": {
            "project": console.state.project,
            "session": console.state.session,
            "mode": console.state.mode,
            "providers": console.state.providers,
            "model": console.state.model,
            "auditor": console.state.auditor,
            "folder": console.state.folder,
            "data": console.state.data,
            "last_task": console.state.last_task,
            "last_agent_task": console.state.last_agent_task,
            "last_plan_task": console.state.last_plan_task,
        }
    })
}
