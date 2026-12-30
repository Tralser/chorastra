//! Every command of the program in one list, over whatever is open: find it, fill what it needs and run it. And the keys of the
//! window, in another one.

use eframe::egui::{
    Align, Align2, Area, Button, Checkbox, Context, CursorIcon, Frame, Id, Key, Label, Layout, Margin, Modifiers, Order, RichText,
    Rounding, ScrollArea, Sense, Stroke, TextEdit, Ui, WidgetInfo, WidgetType, vec2,
};
use serde_json::{Map, Value, json};

use crate::composer::{capital, chip};
use crate::data::Shown;
use crate::look::{self, Sky};
use crate::menus::Menus;
use crate::messages::Texts;
use crate::score::name_of;

const WIDTH: f32 = 640.0;
/// The keys that the window knows, each one with the text of what it does.
const KEYS: [(&str, &str); 11] = [
    ("Enter", "key_send"),
    ("Esc", "key_esc"),
    ("Ctrl K", "key_palette"),
    ("Alt N", "key_new_chat"),
    ("Alt T", "today_title"),
    ("↑", "key_last_message"),
    ("Ctrl ↑ ↓", "key_other_chat"),
    ("Ctrl Shift F", "key_search"),
    ("Ctrl B", "key_panel"),
    ("Ctrl ,", "key_settings"),
    ("F1", "key_help"),
];

pub enum Act {
    /// What to run, with what it needs, and whether the user already accepted what it does.
    Run(Value),
    /// Choose the folder that a command needs.
    Choose,
    /// Fill a template in the message.
    Template(String),
    /// Look at the changes that an agent made.
    Review(String),
    Close,
}

#[derive(Default)]
pub struct Palette {
    wanted: String,
    chosen: usize,
    commands: Vec<Command>,
    /// Why there are no commands.
    trouble: Option<String>,
    is_read: bool,
    form: Option<Form>,
    /// The command to open at once, with what is already known of it.
    first: Option<(String, Value)>,
}

struct Command {
    id: String,
    title: String,
    group: String,
    help: String,
    /// It ends in changes that can be looked at.
    has_review: bool,
    fields: Vec<Field>,
    is_template: bool,
}

struct Field {
    name: String,
    kind: String,
    label: String,
    is_required: bool,
    choices: Vec<String>,
    usual: String,
}

#[derive(Clone, Debug, PartialEq)]
enum Entry {
    Text(String),
    Is(bool),
    Some(Vec<String>),
}

struct Form {
    command: usize,
    entries: Vec<Entry>,
    /// What was missing when it was going to run.
    is_checked: bool,
    /// The field that waits for a folder.
    choosing: Option<usize>,
    state: State,
    is_drawn: bool,
}

enum State {
    Writing,
    Running,
    /// It spends quota, or it cannot be undone.
    Asking {
        is_cost: bool,
        title: String,
        preview: String,
    },
    Done {
        said: String,
        is_bad: bool,
    },
}

/// Something over the window, which waits until it is closed. Pressing outside of it closes it.
pub fn sheet<R>(ctx: &Context, sky: &Sky, name: &str, show: impl FnOnce(&mut Ui) -> R) -> (R, bool) {
    let screen = ctx.screen_rect();
    let back = Area::new(Id::new((name, "back"))).order(Order::Middle).fixed_pos(screen.min).show(ctx, |ui| {
        let (place, response) = ui.allocate_exact_size(screen.size(), Sense::click());
        ui.painter().rect_filled(place, Rounding::ZERO, sky.side.gamma_multiply(0.72));
        response.clicked()
    });
    let width = WIDTH.min(screen.width() - 48.0);
    let area =
        Area::new(Id::new(name)).order(Order::Foreground).anchor(Align2::CENTER_TOP, vec2(0.0, 64.0_f32.min(screen.height() * 0.08)));
    let frame = Frame::none().fill(sky.surface).stroke(Stroke::new(1.0_f32, sky.line(0.25))).rounding(Rounding::same(16.0));
    let inside = area.show(ctx, |ui| {
        frame.inner_margin(Margin::symmetric(22.0, 18.0)).show(ui, |ui| {
            ui.set_width(width);
            show(ui)
        })
    });
    (inside.inner.inner, back.inner)
}

/// What the keys do. It is over when this says so.
pub fn show_keys(ctx: &Context, sky: &Sky, texts: &Texts) -> bool {
    let is_left = ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape) || input.consume_key(Modifiers::NONE, Key::F1));
    let (_, is_outside) = sheet(ctx, sky, "keys", |ui| {
        ui.label(RichText::new(texts.get("keyboard_shortcuts")).font(look::display(27.0)));
        ui.add_space(8.0);
        for (key, about) in KEYS {
            ui.horizontal(|ui| {
                ui.set_min_height(28.0);
                ui.allocate_ui_with_layout(vec2(130.0, 24.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_width(130.0);
                    let key = RichText::new(key).font(look::code(13.5)).color(sky.star);
                    Frame::none()
                        .stroke(Stroke::new(1.0_f32, sky.line(0.25)))
                        .rounding(Rounding::same(6.0))
                        .inner_margin(Margin::symmetric(8.0, 3.0))
                        .show(ui, |ui| ui.label(key));
                });
                ui.add(Label::new(RichText::new(capital(texts.get(about))).font(look::text(15.0))).wrap());
            });
        }
    });
    is_left || is_outside
}

/// The words without capitals or accents, as they are looked for.
fn plain(text: &str) -> String {
    let bare = |letter: char| match letter {
        'á' | 'à' | 'ä' => 'a',
        'é' | 'è' | 'ë' => 'e',
        'í' | 'ì' | 'ï' => 'i',
        'ó' | 'ò' | 'ö' => 'o',
        'ú' | 'ù' | 'ü' => 'u',
        'ñ' => 'n',
        other => other,
    };
    text.to_lowercase().chars().map(bare).collect()
}

impl Command {
    fn read(found: &Value) -> Self {
        let word = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let field = |field: &Value| Field {
            name: word(&field["n"]),
            kind: word(&field["t"]),
            label: Some(word(&field["label"])).filter(|label| !label.is_empty()).unwrap_or_else(|| word(&field["n"])),
            is_required: field["req"] == true,
            choices: field["choices"].as_array().into_iter().flatten().map(word).collect(),
            usual: word(&field["dflt"]),
        };
        Self {
            id: word(&found["id"]),
            title: word(&found["title"]),
            group: word(&found["group"]),
            help: word(&found["help"]),
            has_review: found["review"] == true,
            fields: found["fields"].as_array().into_iter().flatten().map(field).collect(),
            is_template: false,
        }
    }

    fn has(&self, wanted: &str) -> bool {
        let all = plain(&[self.title.as_str(), &self.group, &self.id].join(" "));
        plain(wanted).split_whitespace().all(|word| all.contains(word))
    }

    /// What is written in each field when the form opens. What the command needs and the open chat knows is already there.
    fn entries(&self, known: &Value, shown: &Shown) -> Vec<Entry> {
        let last = shown.turns.iter().rev().find(|turn| !turn.is_inherited);
        let (project, session) = shown.open.clone().unwrap_or_default();
        let start = |field: &Field| match (&known[&field.name], field.kind.as_str()) {
            (Value::String(known), _) => known.clone(),
            (Value::Number(known), _) => known.to_string(),
            _ if !field.is_required => field.usual.clone(),
            (_, "task") => last.map(|turn| turn.id.clone()).unwrap_or_default(),
            (_, "attempt") => last.and_then(|turn| turn.answers.last()).map(|answer| answer.id.clone()).unwrap_or_default(),
            _ if matches!(field.name.as_str(), "project" | "proyecto") && !project.is_empty() => project.clone(),
            _ if matches!(field.name.as_str(), "session" | "sesion") => session.clone(),
            _ => field.usual.clone(),
        };
        let entry = |field: &Field| match field.kind.as_str() {
            "bool" => Entry::Is(start(field) == "true"),
            "multi" if !field.choices.is_empty() => {
                Entry::Some(start(field).split(',').map(str::to_owned).filter(|one| !one.is_empty()).collect())
            }
            _ => Entry::Text(start(field)),
        };
        self.fields.iter().map(entry).collect()
    }
}

/// What a field gives to the command, or nothing when it was left empty.
fn value_of(field: &Field, entry: &Entry) -> Option<Value> {
    match (entry, field.kind.as_str()) {
        (Entry::Is(is_on), _) => is_on.then_some(Value::Bool(true)),
        (Entry::Some(chosen), _) => (!chosen.is_empty()).then(|| json!(chosen)),
        (Entry::Text(text), "multi") => {
            let lines: Vec<&str> = text.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
            (!lines.is_empty()).then(|| json!(lines))
        }
        (Entry::Text(text), "area") => (!text.trim().is_empty()).then(|| json!(text)),
        (Entry::Text(text), _) => (!text.trim().is_empty()).then(|| json!(text.trim())),
    }
}

fn is_missing(field: &Field, entry: &Entry) -> bool {
    field.is_required && value_of(field, entry).is_none()
}

impl Palette {
    /// The list, open at one command when it is known which.
    pub fn new(ctx: &Context, first: Option<(&str, Value)>) -> Self {
        look::focus(ctx, search());
        Self { first: first.map(|(id, known)| (id.to_owned(), known)), ..Self::default() }
    }

    /// The commands that there are, or why they could not be read.
    pub fn receive(&mut self, found: Result<Value, String>, texts: &Texts, shown: &Shown) {
        self.is_read = true;
        match found {
            Err(why) => self.trouble = Some(why),
            Ok(found) => {
                self.commands = found["commands"].as_array().into_iter().flatten().map(Command::read).collect();
                self.commands.extend(shown.templates.iter().map(|template| Command {
                    id: template.name.clone(),
                    title: template.name.clone(),
                    group: texts.get("template_heading").to_owned(),
                    help: String::new(),
                    has_review: false,
                    fields: Vec::new(),
                    is_template: true,
                }));
                if let Some((id, known)) = self.first.take()
                    && let Some(at) = self.commands.iter().position(|command| command.id == id)
                {
                    self.open(at, &known, shown);
                }
            }
        }
    }

    pub fn choose_folder(&mut self, folder: Option<&std::path::Path>) {
        let Some(form) = &mut self.form else { return };
        if let (Some(at), Some(folder)) = (form.choosing.take(), folder) {
            form.entries[at] = Entry::Text(folder.to_string_lossy().into_owned());
        }
    }

    /// What a command answered.
    pub fn hear(&mut self, said: Result<Value, String>, texts: &Texts) {
        let Some(form) = self.form.as_mut().filter(|form| matches!(form.state, State::Running)) else { return };
        let word = |value: &Value| value.as_str().unwrap_or_default().trim_end().to_owned();
        form.state = match said {
            Err(why) => State::Done { said: why, is_bad: true },
            Ok(said) if said["confirm"] == true => State::Asking {
                is_cost: said["risk"] == "gasto",
                title: word(&said["title"]),
                preview: said["preview"]
                    .as_array()
                    .map_or_else(|| word(&said["preview"]), |lines| lines.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n")),
            },
            Ok(said) if said["started"] == true => State::Done { said: capital(texts.get("command_started")), is_bad: said["ok"] == false },
            Ok(said) => {
                let told = [word(&said["out"]), word(&said["error"]), texts.get("complete").to_owned()];
                State::Done { said: told.into_iter().find(|told| !told.is_empty()).unwrap_or_default(), is_bad: said["ok"] == false }
            }
        };
    }

    fn open(&mut self, at: usize, known: &Value, shown: &Shown) {
        let entries = self.commands[at].entries(known, shown);
        self.form = Some(Form { command: at, entries, is_checked: false, choosing: None, state: State::Writing, is_drawn: false });
    }

    pub fn show(&mut self, ctx: &Context, sky: &Sky, texts: &'static Texts, shown: &Shown, locals: &[String]) -> Option<Act> {
        let is_escape = ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
        if let Some(form) = self.form.as_mut().filter(|form| is_escape && matches!(form.state, State::Asking { .. })) {
            form.state = State::Writing; // only what was about to be accepted
        } else if is_escape {
            return Some(Act::Close);
        }
        let most = ctx.screen_rect().height() * 0.78;
        let (act, is_outside) = sheet(ctx, sky, "palette", |ui| {
            ui.set_max_height(most);
            match self.form.take() {
                Some(mut form) => {
                    let (act, is_back) = self.fill(ui, &mut form, (sky, texts, shown, locals));
                    if is_back {
                        look::focus(ui.ctx(), search());
                    } else {
                        self.form = Some(form);
                    }
                    act
                }
                None => self.list(ui, sky, texts, shown),
            }
        });
        let is_running = self.form.as_ref().is_some_and(|form| matches!(form.state, State::Running));
        act.or((is_outside && !is_running).then_some(Act::Close))
    }

    fn list(&mut self, ui: &mut Ui, sky: &Sky, texts: &Texts, shown: &Shown) -> Option<Act> {
        let step = |key| ui.input_mut(|input| input.consume_key(Modifiers::NONE, key));
        let (down, up, enter) = (step(Key::ArrowDown), step(Key::ArrowUp), step(Key::Enter));
        let label = texts.get("palette_search_aria");
        let find = TextEdit::singleline(&mut self.wanted)
            .id(search())
            .hint_text(RichText::new(texts.get("palette_search_placeholder")).color(sky.faint))
            .font(look::text(17.0))
            .margin(Margin::symmetric(12.0, 9.0))
            .desired_width(f32::INFINITY);
        let find = ui.add(find);
        look::take_focus(&find);
        find.widget_info(|| WidgetInfo { label: Some(label.to_owned()), ..WidgetInfo::text_edit(true, "", &self.wanted) });
        ui.add_space(8.0);
        if let Some(why) = &self.trouble {
            ui.add(Label::new(RichText::new(why).color(sky.bad)).wrap());
        } else if !self.is_read {
            ui.label(RichText::new(texts.get("loading_commands")).color(sky.muted));
        }
        let found: Vec<usize> = (0..self.commands.len()).filter(|at| self.commands[*at].has(&self.wanted)).collect();
        if self.is_read && found.is_empty() && self.trouble.is_none() {
            ui.label(RichText::new(texts.get("no_results")).color(sky.muted));
        }
        if find.changed() {
            self.chosen = 0;
        }
        let count = found.len().max(1);
        self.chosen = (self.chosen + usize::from(down) + if up { count - 1 } else { 0 }) % count;
        let mut opened = found.get(self.chosen).copied().filter(|_| enter);
        ScrollArea::vertical().id_salt("commands").max_height(ui.available_height().min(460.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut group = "";
            for (at, command) in found.iter().enumerate() {
                let command = &self.commands[*command];
                if command.group != group || at == 0 {
                    group = &command.group;
                    ui.add_space(if at == 0 { 0.0 } else { 8.0 });
                    let name = if group.is_empty() { texts.get("palette_group_other") } else { group };
                    ui.label(RichText::new(name).font(look::strong(13.5)).color(sky.muted));
                }
                let is_chosen = at == self.chosen;
                let (place, row) = ui.allocate_exact_size(vec2(ui.available_width() - 8.0, 30.0), Sense::click());
                row.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, is_chosen, &command.title));
                if row.hovered() && ui.input(|input| input.pointer.velocity().length() > 0.0) {
                    self.chosen = at;
                }
                if is_chosen {
                    ui.painter().rect_filled(place, Rounding::same(8.0), sky.line(0.13));
                }
                let start = place.left_center() + vec2(12.0, 0.0);
                let title = ui.painter().text(start, Align2::LEFT_CENTER, &command.title, look::text(15.5), sky.ink);
                let room = place.right() - title.right() - 30.0;
                if is_chosen && room > 60.0 && !command.help.is_empty() {
                    let mut help = eframe::egui::text::LayoutJob::simple_singleline(command.help.clone(), look::text(13.0), sky.muted);
                    help.wrap = eframe::egui::text::TextWrapping::truncate_at_width(room);
                    let help = ui.fonts(|fonts| fonts.layout_job(help));
                    let at = place.right_center() - vec2(help.size().x + 12.0, help.size().y / 2.0);
                    ui.painter().galley(at, help, sky.muted);
                }
                if is_chosen && (down || up) {
                    row.scroll_to_me(None);
                }
                if row.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    opened = Some(found[at]);
                }
            }
        });
        let opened = opened?;
        if self.commands[opened].is_template {
            return Some(Act::Template(self.commands[opened].id.clone()));
        }
        self.open(opened, &Value::Null, shown);
        None
    }

    /// The form of a command, and what came of it. It also says whether to go back to the list.
    fn fill(
        &self,
        ui: &mut Ui,
        form: &mut Form,
        (sky, texts, shown, locals): (&Sky, &'static Texts, &Shown, &[String]),
    ) -> (Option<Act>, bool) {
        let command = &self.commands[form.command];
        let is_free = matches!(form.state, State::Writing | State::Done { .. });
        let mut act = None;
        ui.label(RichText::new(&command.title).font(look::display(27.0)));
        if !command.help.is_empty() {
            ui.add(Label::new(RichText::new(&command.help).font(look::text(14.0)).color(sky.muted)).wrap());
        }
        ui.add_space(6.0);
        let mut is_enter = false;
        let room = ui.available_height() - 54.0;
        ScrollArea::vertical().id_salt(&command.id).max_height(room).show(ui, |ui| {
            ui.set_width(ui.available_width() - 10.0);
            ui.add_enabled_ui(is_free, |ui| {
                for (at, field) in command.fields.iter().enumerate() {
                    let ask = Ask { sky, texts, shown, locals, id: Id::new(("field", &command.id, at)) };
                    if at == 0 && !std::mem::replace(&mut form.is_drawn, true) {
                        look::focus(ui.ctx(), ask.id);
                    }
                    let (is_sent, is_choosing) = ask.field(ui, field, &mut form.entries[at]);
                    is_enter |= is_sent;
                    if is_choosing {
                        form.choosing = Some(at);
                        act = Some(Act::Choose);
                    }
                    if form.is_checked && is_missing(field, &form.entries[at]) {
                        let key = if matches!(form.entries[at], Entry::Some(_)) { "select_at_least_one" } else { "enter_value" };
                        ui.label(RichText::new(texts.get(key)).font(look::text(13.0)).color(sky.bad));
                    }
                    ui.add_space(8.0);
                }
            });
            match &form.state {
                State::Running => drop(ui.label(RichText::new(texts.get("running")).color(sky.muted))),
                State::Asking { is_cost, title, preview } => {
                    let color = if *is_cost { sky.star } else { sky.bad };
                    let title = if title.is_empty() { &command.title } else { title };
                    ui.label(RichText::new(title).font(look::strong(15.5)));
                    let risk = texts.get(if *is_cost { "risk_quota" } else { "risk_irreversible" });
                    ui.label(RichText::new(capital(risk)).font(look::strong(14.0)).color(color));
                    paper(ui, sky, preview, sky.ink);
                }
                State::Done { said, is_bad } => paper(ui, sky, said, if *is_bad { sky.bad } else { sky.ink }),
                State::Writing => {}
            }
        });
        ui.add_space(8.0);
        let mut is_back = false;
        ui.horizontal(|ui| {
            let main = |text: &str, fill, ink| Button::new(RichText::new(text).font(look::strong(14.5)).color(ink)).fill(fill);
            if let State::Asking { is_cost, .. } = form.state {
                let fill = if is_cost { sky.ink } else { sky.bad };
                if ui.add(main(texts.get("confirm"), fill, sky.ground)).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    act = Some(run(command, form, true));
                }
                if ui.button(texts.get("cancel")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    form.state = State::Writing;
                }
                return;
            }
            is_back = ui.button(texts.get("palette_back")).on_hover_cursor(CursorIcon::PointingHand).clicked();
            let is_wanted = ui.add_enabled(is_free, main(texts.get("run_action"), sky.ink, sky.ground));
            if is_free && (is_wanted.on_hover_cursor(CursorIcon::PointingHand).clicked() || is_enter) {
                form.is_checked = true;
                if !command.fields.iter().zip(&form.entries).any(|(field, entry)| is_missing(field, entry)) {
                    act = Some(run(command, form, false));
                }
            }
            let task = command.fields.iter().zip(&form.entries).find(|(field, _)| field.kind == "task");
            if let (State::Done { is_bad: false, .. }, true, Some((_, Entry::Text(task)))) = (&form.state, command.has_review, task)
                && ui.button(capital(texts.get("open_review"))).on_hover_cursor(CursorIcon::PointingHand).clicked()
            {
                act = Some(Act::Review(task.trim().to_owned()));
            }
        });
        (act, is_back)
    }
}

fn run(command: &Command, form: &mut Form, is_confirmed: bool) -> Act {
    form.state = State::Running;
    let values = command.fields.iter().zip(&form.entries).filter_map(|(field, entry)| Some((field.name.clone(), value_of(field, entry)?)));
    let mut asked = json!({"id": command.id, "args": Value::Object(values.collect::<Map<_, _>>())});
    if is_confirmed {
        asked["confirm"] = true.into();
    }
    Act::Run(asked)
}

/// What the program writes for a terminal, with its columns.
fn paper(ui: &mut Ui, sky: &Sky, said: &str, color: eframe::egui::Color32) {
    let frame = Frame::none().fill(sky.side).rounding(Rounding::same(8.0)).inner_margin(Margin::symmetric(14.0, 10.0));
    frame.show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ScrollArea::horizontal().id_salt("paper").show(ui, |ui| {
            ui.add(Label::new(RichText::new(said).font(look::code(13.0)).color(color)).extend().selectable(true));
        });
    });
}

fn search() -> Id {
    Id::new("palette-search")
}

/// How a field is asked.
struct Ask<'a> {
    sky: &'a Sky,
    texts: &'static Texts,
    shown: &'a Shown,
    locals: &'a [String],
    id: Id,
}

impl Ask<'_> {
    /// Show the field, and say whether Enter was pressed in it and whether its folder has to be chosen.
    fn field(&self, ui: &mut Ui, field: &Field, entry: &mut Entry) -> (bool, bool) {
        let label = if field.is_required { format!("{} *", field.label) } else { field.label.clone() };
        if let Entry::Is(is_on) = entry {
            ui.add(Checkbox::new(is_on, RichText::new(label).font(look::text(15.0)))).on_hover_cursor(CursorIcon::PointingHand);
            return (false, false);
        }
        ui.label(RichText::new(label).font(look::text(14.0)).color(self.sky.muted));
        if !field.choices.is_empty() {
            self.choices(ui, field, entry);
            return (false, false);
        }
        let Entry::Text(text) = entry else { return (false, false) };
        let is_long = matches!(field.kind.as_str(), "area" | "multi");
        ui.horizontal(|ui| {
            let side = if matches!(field.kind.as_str(), "folder" | "task") { 110.0 } else { 0.0 };
            let edit = if is_long { TextEdit::multiline(text).desired_rows(3) } else { TextEdit::singleline(text) };
            let hint = if field.kind == "multi" { self.texts.get("one_value_per_line") } else { "" };
            let edit = edit
                .id(self.id)
                .font(look::text(15.5))
                .hint_text(RichText::new(hint).color(self.sky.faint))
                .margin(Margin::symmetric(10.0, 7.0))
                .desired_width(ui.available_width() - side);
            let edit = ui.add(edit);
            look::take_focus(&edit);
            edit.widget_info(|| WidgetInfo { label: Some(field.label.clone()), ..WidgetInfo::text_edit(true, "", &text) });
            if field.kind == "int" {
                text.retain(|letter| letter.is_ascii_digit());
            }
            if field.kind == "task" && !self.shown.turns.is_empty() {
                self.turns(ui, text);
            }
            let is_choosing = field.kind == "folder" && crate::system::HAS_DIALOGS && {
                ui.button(capital(self.texts.get("choose_ellipsis"))).on_hover_cursor(CursorIcon::PointingHand).clicked()
            };
            (!is_long && edit.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)), is_choosing)
        })
        .inner
    }

    fn choices(&self, ui: &mut Ui, field: &Field, entry: &mut Entry) {
        ui.horizontal_wrapped(|ui| {
            for choice in &field.choices {
                let voice = self.shown.voices.iter().find(|voice| voice.name == *choice);
                let name = if voice.is_some() { name_of(choice) } else { choice.clone() };
                let is_chosen = match &*entry {
                    Entry::Text(chosen) => chosen == choice,
                    Entry::Some(chosen) => chosen.contains(choice),
                    Entry::Is(_) => false,
                };
                if chip(ui, (self.sky, self.locals), voice, &name, is_chosen, "").on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    match entry {
                        // Again on the same one leaves it as it was, when it is not needed.
                        Entry::Text(chosen) => *chosen = if is_chosen && !field.is_required { String::new() } else { choice.clone() },
                        Entry::Some(chosen) if is_chosen => chosen.retain(|one| one != choice),
                        Entry::Some(chosen) => chosen.push(choice.clone()),
                        Entry::Is(_) => {}
                    }
                }
            }
        });
    }

    /// The turns of the open chat, to choose one without knowing its name.
    fn turns(&self, ui: &mut Ui, task: &mut String) {
        let menus = Menus { sky: *self.sky, texts: self.texts };
        ui.menu_button(capital(self.texts.get("choose_ellipsis")), |ui| {
            menus.wear(ui);
            for turn in self.shown.turns.iter().rev().take(10) {
                let asked: String = turn.asked.lines().next().unwrap_or_default().chars().take(60).collect();
                if menus.choice(ui, &asked, "", turn.id == *task) {
                    task.clone_from(&turn.id);
                    ui.close_menu();
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::SKIES;
    use eframe::egui::{Event, RawInput, Rect, pos2};

    fn shown() -> Shown {
        let open = Some(("garden".to_owned(), "one".to_owned()));
        Shown { open, turns: vec![crate::data::one_turn("mine")], ..Shown::default() }
    }

    fn found() -> Value {
        let field = |name: &str, kind: &str, req: bool| json!({"n": name, "t": kind, "label": name, "req": req});
        json!({"commands": [
            {"id": "show", "title": "Ver una tarea", "group": "Tareas", "review": true, "fields": [field("tarea", "task", true)]},
            {"id": "note-add", "title": "Añadir una nota", "group": "Memoria", "fields": [
                field("text", "area", true), field("project", "name", false), field("pin", "bool", false),
                json!({"n": "kind", "t": "choice", "label": "kind", "req": true, "choices": ["goal", "fact"]}),
                json!({"n": "who", "t": "multi", "label": "who", "choices": ["mine"]}), field("paths", "multi", false)]},
        ]})
    }

    #[test]
    fn a_command_is_found_filled_and_run_with_leave() {
        let (texts, shown) = (Texts::of("en"), shown());
        let ctx = Context::default();
        look::letters(&ctx);
        let mut palette = Palette::new(&ctx, None);
        palette.receive(Ok(found()), texts, &shown);
        let frame = |palette: &mut Palette, events: Vec<Event>| {
            let screen_rect = Some(Rect::from_min_max(pos2(0.0, 0.0), pos2(1000.0, 800.0)));
            let mut act = None;
            let output = ctx.run(RawInput { events, screen_rect, focused: true, ..RawInput::default() }, |ctx| {
                act = palette.show(ctx, &SKIES[0], texts, &shown, &[]);
            });
            assert!(look::is_focus_drawn(&output));
            act
        };
        let key = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        frame(&mut palette, vec![]);
        frame(&mut palette, vec![]);
        // The accents and the order of the words do not matter.
        frame(&mut palette, vec![Event::Text("TAREA una".into())]);
        frame(&mut palette, vec![key(Key::Enter)]);
        assert_eq!(palette.form.as_ref().unwrap().entries, [Entry::Text("T-1".into())]);
        frame(&mut palette, vec![]);
        frame(&mut palette, vec![]);
        let Some(Act::Run(asked)) = frame(&mut palette, vec![key(Key::Enter)]) else { panic!("it does not run") };
        assert_eq!(asked, json!({"id": "show", "args": {"tarea": "T-1"}}));
        palette.hear(Ok(json!({"confirm": true, "risk": "gasto", "title": "x", "preview": "y"})), texts);
        frame(&mut palette, vec![key(Key::Escape)]);
        assert!(matches!(palette.form.as_ref().unwrap().state, State::Writing));
        let form = palette.form.as_mut().unwrap();
        let Act::Run(asked) = run(&palette.commands[0], form, true) else { panic!() };
        assert_eq!(asked["confirm"], true);
        palette.hear(Ok(json!({"ok": false, "out": "no\n"})), texts);
        assert!(matches!(&palette.form.as_ref().unwrap().state, State::Done { said, is_bad: true } if said == "no"));
        assert!(matches!(frame(&mut palette, vec![key(Key::Escape)]), Some(Act::Close)));
    }

    #[test]
    fn only_what_was_filled_goes_with_a_command() {
        let shown = shown();
        let command = Command::read(&found()["commands"][1]);
        let mut entries = command.entries(&json!({"text": "Water  "}), &shown);
        assert_eq!(entries[1], Entry::Text(String::new())); // it is not needed, so it is not decided for the user
        assert!(is_missing(&command.fields[3], &entries[3]) && !is_missing(&command.fields[0], &entries[0]));
        entries[2] = Entry::Is(true);
        entries[5] = Entry::Text(" a \n\n b".into());
        let values: Vec<_> = command.fields.iter().zip(&entries).map(|(field, entry)| value_of(field, entry)).collect();
        assert_eq!(values, [Some(json!("Water  ")), None, Some(json!(true)), None, None, Some(json!(["a", "b"]))]);
        assert!(command.has("anadir NOTA") && command.has("memoria") && !command.has("tarea"));
    }

    #[test]
    fn a_command_can_be_open_from_the_beginning() {
        let mut palette = Palette::new(&Context::default(), Some(("show", json!({"tarea": "T-9"}))));
        palette.receive(Ok(found()), Texts::of("en"), &shown());
        assert_eq!(palette.form.unwrap().entries, [Entry::Text("T-9".into())]);
    }
}
