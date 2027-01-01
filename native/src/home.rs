//! Where a project is: its brief, the folder where its agents work, and the way to take all of it to another computer.

use std::path::PathBuf;

use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{
    Align, Align2, Button, CollapsingHeader, CursorIcon, Frame, Label, Layout, Margin, RichText, Sense, Stroke, TextEdit, Ui, WidgetInfo,
    WidgetType, vec2,
};
use serde_json::Value;

use crate::acts::Change;
use crate::data::{Chat, State};
use crate::icons;
use crate::land::{self, Land};
use crate::look;
use crate::project::{MODES, Part, Rules, View, row};
use crate::prose;
use crate::score::{self, ago, name_of};
use crate::system;
use crate::zero::{self, Zero};

/// The names of the sections as the program writes them, and their texts.
const SECTIONS: [(&str, &str); 6] = [
    ("Objetivo", "brief_sec_goal"),
    ("Decisiones", "brief_sec_decisions"),
    ("Hecho", "brief_sec_done"),
    ("Pendiente", "brief_sec_pending"),
    ("Archivos clave", "brief_sec_files"),
    ("Reglas", "brief_sec_rules"),
];
const BRIEF_MAX: usize = 2500;

pub enum Act {
    Change(Change),
    /// Read an earlier version of the brief.
    Version(String),
    /// Ask the user for the folder of the project.
    Choose(system::Owner),
    /// Look at how the folder is.
    Check,
    /// Do these suggestions in the folder.
    Prepare(Vec<i64>),
    /// See what a packed project would have.
    Preview,
    /// Pack the project without these parts.
    Export(Vec<&'static str>, system::Owner),
    Import(system::Owner),
    /// Open one of its chats, or start one.
    Visit(String),
    Begin,
    /// See another part of the page.
    Go(Part),
    /// Something about what the folder has inside.
    Land(land::Act),
}

#[derive(Default)]
pub struct Home {
    pub folder: Option<PathBuf>,
    pub land: Land,
    pub zero: Zero,
    /// The brief that is being written.
    pub written: Option<String>,
    /// The earlier version that is open, and its text once it was read.
    version: Option<(String, Option<String>)>,
    checked: Option<Value>,
    /// The suggestions for the folder that the user wants.
    picked: Vec<i64>,
    packing: Option<Value>,
    left_out: Vec<&'static str>,
    /// What is being done, in the words of the program.
    doing: Option<&'static str>,
    said: Option<Result<String, String>>,
}

/// The brief with the name of each section in the language of the user.
fn told(view: &View, brief: &str) -> String {
    let name = |line: &str| {
        let bare = line.strip_prefix("## ").map(str::trim);
        let known = SECTIONS.iter().find(|(name, _)| bare == Some(*name));
        known.map_or(line.to_owned(), |(_, key)| format!("## {}", view.texts.get(key)))
    };
    brief.lines().map(name).collect::<Vec<_>>().join("\n")
}

fn is_new(found: &Value) -> bool {
    found["status"] == "nueva"
}

/// The sections that say something.
fn filled(brief: &str) -> String {
    let parts = brief.split("## ").filter(|part| part.split_once('\n').is_some_and(|(_, said)| !said.trim().is_empty()));
    parts.map(|part| format!("## {}", part.trim_end())).collect::<Vec<_>>().join("\n\n")
}

impl Home {
    /// Something was asked of the program, and this is what it is doing.
    pub fn wait(&mut self, doing: &'static str) {
        (self.doing, self.said) = (Some(doing), None);
    }

    pub fn fail(&mut self, why: String) {
        (self.doing, self.said) = (None, Some(Err(why)));
    }

    pub fn say(&mut self, said: String) {
        (self.doing, self.packing) = (None, None);
        self.said = Some(Ok(said)).filter(|said| said.as_ref().is_ok_and(|said| !said.is_empty()));
    }

    pub fn read(&mut self, version: String) {
        self.doing = None;
        if let Some((_, text)) = &mut self.version {
            *text = Some(version);
        }
    }

    /// What was found in the folder. What moves files is only done if the user asks for it.
    pub fn check(&mut self, found: Value) {
        let number = |one: &Value| one["n"].as_i64();
        let is_safe = |one: &&Value| one["type"] != "mover";
        self.picked = list(&found["proposals"]).iter().filter(is_safe).filter_map(number).collect();
        (self.doing, self.checked) = (None, Some(found));
    }

    pub fn pack(&mut self, preview: Value) {
        self.left_out.clear();
        (self.doing, self.packing) = (None, Some(preview));
    }

    pub fn show(&mut self, ui: &mut Ui, view: &View, rules: &Rules, chats: &[&Chat]) -> Option<Act> {
        if let Some(said) = &self.said {
            let (said, color) = match said {
                Ok(said) => (said, view.sky.star),
                Err(why) => (why, view.sky.bad),
            };
            ui.add(Label::new(RichText::new(said).color(color)).wrap().selectable(true));
            ui.add_space(8.0);
        }
        // What the project is made of goes beside its chats, or below them in a narrow window.
        const SIDE: f32 = 290.0;
        const GAP: f32 = 36.0;
        let width = ui.available_width();
        if width < 620.0 {
            let act = self.brief(ui, view, rules, chats);
            let act = act.or(self.inside(ui, view));
            let act = act.or(list_chats(ui, view, chats));
            ui.add_space(26.0);
            return act.or(self.made_of(ui, view, rules));
        }
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let column = |ui: &mut Ui, width: f32| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.x = 8.0;
            };
            let act = ui.vertical(|ui| {
                column(ui, width - SIDE - GAP);
                let act = self.brief(ui, view, rules, chats);
                let act = act.or(self.inside(ui, view));
                act.or(list_chats(ui, view, chats))
            });
            ui.add_space(GAP);
            let next = ui.vertical(|ui| {
                column(ui, SIDE);
                self.made_of(ui, view, rules)
            });
            act.inner.or(next.inner)
        })
        .inner
    }

    /// What its folder has, once it has one.
    fn inside(&mut self, ui: &mut Ui, view: &View) -> Option<Act> {
        self.folder.as_ref()?;
        if let Some(found) = self.checked.as_ref().filter(|found| is_new(found)) {
            let act = self.zero.show(ui, view, list(&found["proposals"]), &mut self.picked, self.doing.is_none());
            ui.add_space(26.0);
            return act.map(|act| match act {
                zero::Act::Look => Act::Check,
                zero::Act::Create => Act::Prepare(self.picked.clone()),
            });
        }
        self.land.show(ui, view).map(Act::Land)
    }

    /// Its folder, what goes with every question, who works in it, and its copy.
    fn made_of(&mut self, ui: &mut Ui, view: &View, rules: &Rules) -> Option<Act> {
        const GAP: f32 = 20.0;
        let (sky, texts) = (view.sky, view.texts);
        let say = |ui: &mut Ui, said: &str| {
            ui.add(Label::new(RichText::new(said).font(look::text(14.5)).line_height(Some(21.0)).color(sky.muted)).wrap());
        };
        let mut act = self.place(ui, view);
        let mut link = |ui: &mut Ui, name: &str, label: &str, part: Part| {
            ui.add_space(GAP);
            section(ui, name, |ui| {
                let button = icons::ghost(ui, sky, None, texts.get(label), false);
                button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{name}: {}", texts.get(label))));
                if button.clicked() {
                    act = Some(Act::Go(part));
                }
            });
        };
        link(ui, texts.get("instructions"), "edit_lower", Part::Knowledge);
        let first: String = rules.instructions.trim().chars().take(280).collect();
        say(ui, if first.is_empty() { texts.get("no_instructions") } else { &first });
        link(ui, texts.get("knowledge"), "add_lower", Part::Knowledge);
        if rules.files.is_empty() {
            say(ui, texts.get("no_knowledge_files"));
        }
        for (name, size) in &rules.files {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(weight(*size)).font(look::text(13.0)).color(sky.faint));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(Label::new(RichText::new(name).font(look::text(14.5))).truncate());
                    });
                });
            });
        }
        link(ui, texts.get("who_works"), "change_lower", Part::Rules);
        crew(ui, view, rules);
        link(ui, texts.get("template_heading"), "edit_lower", Part::Templates);
        let names = rules.templates.iter().map(|one| one.name.as_str()).collect::<Vec<_>>().join(", ");
        say(ui, if names.is_empty() { texts.get("template_empty") } else { &names });
        link(ui, texts.get("connections"), if rules.connections.is_empty() { "add_lower" } else { "edit_lower" }, Part::Connections);
        let names = rules.connections.iter().map(|one| one.label.as_str()).collect::<Vec<_>>().join(", ");
        say(ui, if names.is_empty() { texts.get("connections_empty") } else { &names });
        link(ui, texts.get("notes_panel_title"), "edit_lower", Part::Notes);
        say(ui, &if rules.notes.is_empty() { texts.get("notes_none").to_owned() } else { rules.notes.len().to_string() });
        ui.add_space(GAP);
        act = act.or(self.bundle(ui, view));
        ui.add_space(14.0);
        let away = view.shown.away.iter().filter(|chat| chat.project == view.project).count();
        let label = texts.with("archived_and_trash", &[("count", &away.to_string())]);
        if icons::ghost(ui, sky, None, &label, false).clicked() {
            act = Some(Act::Go(Part::Away));
        }
        act
    }

    fn brief(&mut self, ui: &mut Ui, view: &View, rules: &Rules, chats: &[&Chat]) -> Option<Act> {
        let (sky, texts) = (view.sky, view.texts);
        let mut act = None;
        let last = chats.iter().map(|chat| chat.last).fold(0.0, f64::max);
        let mut parts = vec![texts.count("chats_count", chats.len() as i64)];
        parts.extend((rules.plans > 0).then(|| texts.count("plans_count", rules.plans)));
        parts.extend((rules.agents > 0).then(|| texts.count("agent_jobs", rules.agents)));
        let recent = match chats.is_empty() {
            true => String::new(),
            false => {
                let ago = ago(texts, last, crate::clock::now());
                texts.with("recent_activity_summary", &[("summary", &parts.join(", ")), ("ago", &ago)])
            }
        };
        let shown = told(view, &rules.brief);
        section(ui, texts.get("where_we_are"), |ui| {
            if self.written.is_some() {
                return;
            }
            let hint = texts.get(if chats.is_empty() { "brief_no_chats_hint" } else { "brief_update_about" });
            let update = ui.add_enabled_ui(!chats.is_empty(), |ui| icons::ghost(ui, sky, None, texts.get("update_now"), false)).inner;
            if update.on_hover_text(hint).on_disabled_hover_text(hint).clicked() {
                act = Some(Act::Change(Change::BriefUpdate));
            }
            if icons::ghost(ui, sky, None, texts.get("edit"), false).clicked() {
                let empty = || SECTIONS.map(|(_, key)| format!("## {}", texts.get(key))).join("\n\n");
                self.written = Some(if shown.trim().is_empty() { empty() } else { shown.clone() });
            }
        });
        if let Some(mut text) = self.written.take() {
            let label = texts.get("project_brief_label");
            let field = TextEdit::multiline(&mut text)
                .char_limit(BRIEF_MAX)
                .font(look::text(15.0))
                .desired_rows(12)
                .desired_width(f32::INFINITY)
                .margin(Margin::symmetric(12.0, 10.0));
            ui.add(field).widget_info(|| WidgetInfo { label: Some(label.to_owned()), ..WidgetInfo::text_edit(true, "", &text) });
            let is_left = ui.horizontal(|ui| {
                if ui.add_enabled(text != shown, Button::new(texts.get("save"))).clicked() {
                    act = Some(Act::Change(Change::Brief { text: text.clone(), before: rules.brief.clone() }));
                }
                ui.button(texts.get("cancel")).clicked()
            });
            self.written = (!is_left.inner).then_some(text);
            return act;
        }
        let said = filled(&shown);
        if said.is_empty() {
            ui.label(RichText::new(texts.get("no_project_brief")).color(sky.muted));
        } else {
            prose::show(ui, sky, texts, "brief", &said);
        }
        if let Some(proposed) = &rules.proposed {
            ui.add_space(8.0);
            card(ui, view, |ui| {
                ui.add(Label::new(RichText::new(texts.get("brief_waits")).font(look::strong(15.0))).wrap());
                prose::show(ui, sky, texts, "brief-proposed", &filled(&told(view, proposed)));
                ui.horizontal(|ui| {
                    for (key, is_kept) in [("accept", true), ("discard", false)] {
                        if ui.button(texts.get(key)).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            act = Some(Act::Change(Change::BriefProposal(is_kept)));
                        }
                    }
                });
            });
        }
        if !recent.is_empty() {
            ui.add_space(8.0);
            ui.add(Label::new(RichText::new(&recent).color(sky.muted)).wrap());
        }
        if rules.versions.is_empty() {
            return act;
        }
        ui.add_space(4.0);
        CollapsingHeader::new(texts.get("brief_history")).id_salt("versions").show(ui, |ui| {
            for (name, size) in &rules.versions {
                let is_open = self.version.as_ref().is_some_and(|(open, _)| open == name);
                let label = texts.with("version_chars", &[("version", &moment(name)), ("chars", &size.to_string())]);
                if ui.selectable_label(is_open, label).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    self.version = (!is_open).then(|| (name.clone(), None));
                    act = self.version.as_ref().map(|(name, _)| Act::Version(name.clone()));
                }
                if let Some((_, Some(text))) = self.version.as_ref().filter(|_| is_open) {
                    Frame::none()
                        .inner_margin(Margin { left: 14.0, top: 4.0, bottom: 10.0, right: 0.0 })
                        .show(ui, |ui| prose::show(ui, sky, texts, "brief-before", &filled(&told(view, text))));
                }
            }
        });
        act
    }

    /// The folder of the project, and what would put it in order.
    fn place(&mut self, ui: &mut Ui, view: &View) -> Option<Act> {
        let (sky, texts) = (view.sky, view.texts);
        let mut act = None;
        let hint = if self.folder.is_some() { "" } else { texts.get("no_folder_linked") };
        section(ui, texts.get("project_folder_heading"), |ui| {
            let label = texts.get(if self.folder.is_some() { "change_lower" } else { "link_folder" });
            if system::HAS_DIALOGS && icons::ghost(ui, sky, None, label, false).clicked() {
                act = Some(Act::Choose(system::owner()));
            }
        });
        if !hint.is_empty() {
            ui.add(Label::new(RichText::new(hint).font(look::text(14.5)).line_height(Some(21.0)).color(sky.muted)).wrap());
        }
        if let Some(folder) = &self.folder {
            ui.add(Label::new(RichText::new(folder.to_string_lossy()).font(look::code(14.0))).wrap().selectable(true));
        }
        // What a new folder needs depends on what it is for, and is asked at its side.
        let found = self.checked.as_ref().filter(|found| !is_new(found));
        if let Some(found) = found {
            let findings = list(&found["findings"]);
            let ok = findings.iter().filter(|one| one["ok"] == true).count();
            let fields = [("ok", ok.to_string()), ("total", findings.len().to_string())];
            let title = texts.with("init_findings_toggle", &fields.each_ref().map(|(name, value)| (*name, value.as_str())));
            ui.add_space(4.0);
            CollapsingHeader::new(title).id_salt("findings").show(ui, |ui| {
                for one in findings {
                    let is_ok = one["ok"] == true;
                    let said = format!("{} {}", if is_ok { "✓" } else { "!" }, one["text"].as_str().unwrap_or_default());
                    let color = if is_ok { sky.muted } else { sky.star };
                    ui.add(Label::new(RichText::new(said).font(look::text(14.0)).color(color)).wrap());
                }
            });
            let proposals = list(&found["proposals"]);
            if proposals.is_empty() {
                ui.label(RichText::new(format!("✓ {}", texts.get("init_tidy_ready"))).color(sky.muted));
            } else {
                ui.label(texts.get("init_proposals_heading"));
            }
            for one in proposals {
                let number = one["n"].as_i64().unwrap_or_default();
                let word = |name: &str| one[name].as_str().unwrap_or_default();
                let mut is_picked = self.picked.contains(&number);
                let label = format!("{} {}", word("type_label"), word("path"));
                ui.horizontal_wrapped(|ui| {
                    if look::check(ui, sky, &mut is_picked, &label).changed() {
                        self.picked.retain(|one| *one != number);
                        self.picked.extend(is_picked.then_some(number));
                    }
                    ui.label(RichText::new(word("reason")).font(look::text(13.5)).color(sky.muted));
                });
            }
            if !proposals.is_empty() {
                let label = texts.with("init_apply_selected", &[("count", &self.picked.len().to_string())]);
                if ui.add_enabled(!self.picked.is_empty() && self.doing.is_none(), Button::new(label)).clicked() {
                    self.picked.sort_unstable();
                    act = Some(Act::Prepare(self.picked.clone()));
                }
            }
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let is_here = self.folder.is_some();
            if is_here && ui.add_enabled(self.doing.is_none(), Button::new(texts.get("check_folder"))).clicked() {
                act = Some(Act::Check);
            }
            self.busy(ui, view, &["init_checking", "init_applying"]);
        });
        act
    }

    /// What is being done, next to the button that asked for it.
    fn busy(&self, ui: &mut Ui, view: &View, here: &[&str]) {
        if let Some(doing) = self.doing.filter(|doing| here.contains(doing)) {
            ui.label(RichText::new(view.texts.get(doing)).color(view.sky.muted));
        }
    }

    fn bundle(&mut self, ui: &mut Ui, view: &View) -> Option<Act> {
        let (sky, texts) = (view.sky, view.texts);
        let mut act = None;
        section(ui, texts.get("bundle_heading"), |_| {});
        ui.add(Label::new(RichText::new(texts.get("bundle_help")).font(look::text(14.5)).color(sky.muted)).wrap());
        ui.add_space(6.0);
        let Some(preview) = self.packing.clone() else {
            ui.horizontal(|ui| {
                let is_free = self.doing.is_none();
                if ui.add_enabled(is_free, look::pill(sky, texts.get("bundle_export_btn"))).clicked() {
                    act = Some(Act::Preview);
                }
                if system::HAS_DIALOGS
                    && ui
                        .add_enabled(
                            is_free,
                            Button::new(RichText::new(texts.get("bundle_import_btn")).color(sky.muted)).stroke(Stroke::NONE),
                        )
                        .clicked()
                {
                    act = Some(Act::Import(system::owner()));
                }
                self.busy(ui, view, &["bundle_exporting", "bundle_importing"]);
            });
            return act;
        };
        let mut is_left = false;
        card(ui, view, |ui| {
            ui.add(Label::new(texts.get("bundle_preview_lead")).wrap());
            ui.add_space(4.0);
            for (part, name, amount) in packed(view, &preview) {
                row(ui, sky, |ui| {
                    ui.label(RichText::new(amount.as_deref().unwrap_or(texts.get("cli_bundle_absent"))).color(sky.muted));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if part.is_empty() || amount.is_none() {
                            ui.label(name);
                            return;
                        }
                        let mut is_in = !self.left_out.contains(&part);
                        if look::check(ui, sky, &mut is_in, name).changed() {
                            self.left_out.retain(|one| *one != part);
                            self.left_out.extend((!is_in).then_some(part));
                        }
                    });
                });
            }
            let hidden = |name: &str| preview["redactions"][name].as_i64().unwrap_or_default();
            let (secrets, paths) = (hidden("secrets"), hidden("paths"));
            let cleaned = if secrets + paths > 0 {
                texts.with("cli_bundle_redactions_summary", &[("secrets", &secrets.to_string()), ("paths", &paths.to_string())])
            } else {
                texts.get("cli_bundle_redactions_clean").to_owned()
            };
            ui.add_space(4.0);
            ui.add(Label::new(RichText::new(cleaned).font(look::text(14.0)).color(sky.muted)).wrap());
            for one in list(&preview["excluded_knowledge"]) {
                let word = |name: &str| one[name].as_str().unwrap_or_default();
                ui.add(Label::new(RichText::new(format!("{}: {}", word("name"), word("reason"))).color(sky.star)).wrap());
            }
            let is_empty = preview["empty"] == true;
            if is_empty {
                ui.label(RichText::new(texts.get("bundle_empty_note")).color(sky.muted));
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let keep = look::go(sky, texts.get("bundle_download_btn"));
                if !is_empty && ui.add_enabled(self.doing.is_none(), keep).clicked() {
                    act = Some(Act::Export(self.left_out.clone(), system::owner()));
                }
                is_left = ui.button(texts.get("cancel")).clicked();
                self.busy(ui, view, &["bundle_exporting"]);
            });
        });
        if is_left {
            self.packing = None;
        }
        act
    }
}

/// What goes in a packed project: the name of the part when it can be left out, what it is called, and how much there is of it.
fn packed(view: &View, preview: &Value) -> [(&'static str, &'static str, Option<String>); 7] {
    let texts = view.texts;
    let count = |value: &Value| value.as_i64().unwrap_or_default();
    let some = |amount: i64, key: &str, fields: &[(&str, i64)]| {
        let fields: Vec<(&str, String)> = fields.iter().map(|(name, value)| (*name, value.to_string())).collect();
        let fields: Vec<(&str, &str)> = fields.iter().map(|(name, value)| (*name, value.as_str())).collect();
        (amount > 0).then(|| texts.with(key, &fields))
    };
    let written = |part: &Value| some(i64::from(part["present"] == true), "cli_bundle_present_chars", &[("chars", count(&part["chars"]))]);
    let files = list(&preview["knowledge"]);
    let (size, known) = (files.iter().map(|file| count(&file["bytes"])).sum(), files.len() as i64);
    let (notes, templates) = (count(&preview["notes"]["count"]), count(&preview["templates"]));
    let (choices, chats) = (count(&preview["preferences"]), &preview["chats"]);
    let sessions = count(&chats["sessions"]);
    let of_chats = [("sessions", sessions), ("turns", count(&chats["turns"])), ("answers", count(&chats["answers"]))];
    [
        ("", texts.get("cli_bundle_brief"), written(&preview["brief"])),
        ("", texts.get("cli_bundle_instructions"), written(&preview["instructions"])),
        ("knowledge", texts.get("cli_bundle_knowledge"), some(known, "cli_bundle_knowledge_count", &[("count", known), ("bytes", size)])),
        ("notes", texts.get("cli_bundle_notes"), some(notes, "cli_bundle_notes_count", &[("count", notes)])),
        ("templates", texts.get("template_heading"), (templates > 0).then(|| templates.to_string())),
        ("preferences", texts.get("cli_bundle_preferences"), some(choices, "cli_bundle_preferences_count", &[("count", choices)])),
        ("chats", texts.get("cli_bundle_chats"), some(sessions, "cli_bundle_chats_count", &of_chats)),
    ]
}

/// What was brought from a packed project.
pub fn imported(texts: &crate::messages::Texts, done: &Value) -> String {
    let count = |name: &str| done[name].as_i64().unwrap_or_default().to_string();
    let (files, notes, turns) = (count("knowledge_added"), count("notes_added"), count("turns_added"));
    let first = texts.with("bundle_imported_ok", &[("knowledge", &files), ("notes", &notes), ("turns", &turns)]);
    let (added, skipped) = (count("templates_added"), count("templates_skipped"));
    format!("{first} {}", texts.with("template_bundle_imported", &[("added", &added), ("skipped", &skipped)]))
}

/// A version is named after the day and the hour when it was kept.
fn moment(version: &str) -> String {
    let part = |from: usize, to: usize| version.get(from..to).unwrap_or_default();
    format!("{}-{}-{} {}:{}", part(0, 4), part(4, 6), part(6, 8), part(9, 11), part(11, 13))
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

/// The size of a file.
fn weight(bytes: u64) -> String {
    if bytes < 1024 { format!("{bytes} B") } else { format!("{} KB", bytes.div_ceil(1024)) }
}

/// The name of a part of the page, with what can be done at its right.
pub fn section(ui: &mut Ui, name: &str, acts: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            acts(ui);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                // A long name is written smaller, and not cut.
                let whole = ui.painter().layout_no_wrap(name.to_owned(), look::display(30.0), ui.visuals().text_color()).size().x;
                let size = (29.0 * (ui.available_width() - 6.0) / whole).clamp(22.0, 30.0);
                ui.add(Label::new(look::title(name, size)).truncate());
            });
        });
    });
}

/// The chats of the project, the last one first.
fn list_chats(ui: &mut Ui, view: &View, chats: &[&Chat]) -> Option<Act> {
    const ROW: f32 = 59.0;
    let (sky, texts) = (view.sky, view.texts);
    let mut act = None;
    ui.add_space(20.0);
    section(ui, texts.get("chats_heading"), |ui| {
        if icons::ghost(ui, sky, None, texts.get("plus_new_chat"), false).clicked() {
            act = Some(Act::Begin);
        }
    });
    ui.add_space(2.0);
    ui.spacing_mut().item_spacing.y = 0.0;
    let across = |ui: &Ui| ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0_f32, sky.line(0.16)));
    if !chats.is_empty() {
        across(ui);
    }
    let now = crate::clock::now();
    for chat in chats {
        let (place, row) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
        across(ui);
        if !ui.is_rect_visible(place) {
            continue;
        }
        let (turns, when) = (texts.count("turns", chat.turns), ago(texts, chat.last, now));
        row.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{}, {turns}, {when}", chat.title)));
        let painter = ui.painter();
        let end = painter.text(place.right_center() - vec2(2.0, 0.0), Align2::RIGHT_CENTER, when, look::text(13.5), sky.faint);
        let color = if row.hovered() || row.has_focus() { sky.star } else { sky.ink };
        for (said, font, color, y) in [(&chat.title, look::strong(16.5), color, -10.0), (&turns, look::text(14.5), sky.muted, 10.0)] {
            let mut job = LayoutJob::simple_singleline(said.clone(), font, color);
            job.wrap = TextWrapping::truncate_at_width(end.left() - place.left() - 16.0);
            let said = painter.layout_job(job);
            painter.galley(place.left_center() + vec2(2.0, y - said.size().y / 2.0), said, color);
        }
        if row.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            act = Some(Act::Visit(chat.session.clone()));
        }
    }
    act
}

/// Who prepares the plans, who does their steps, and what they may do.
fn crew(ui: &mut Ui, view: &View, rules: &Rules) {
    let (sky, texts) = (view.sky, view.texts);
    let who = |ui: &mut Ui, name: &str| {
        let (place, _) = ui.allocate_exact_size(vec2(15.0, 18.0), Sense::hover());
        score::draw_note(ui.painter(), sky, place.center(), State::Done, sky.voice(name, view.locals), 0.8);
        ui.label(RichText::new(name_of(name)).font(look::text(15.0)));
    };
    let line = |ui: &mut Ui, label: &str, rest: &dyn Fn(&mut Ui)| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(7.0, 4.0);
            let label = ui.painter().layout_no_wrap(texts.get(label).to_owned(), look::text(15.0), sky.muted);
            let (place, _) = ui.allocate_exact_size(vec2(96.0, 20.0), Sense::hover());
            ui.painter().galley(place.left_center() - vec2(0.0, label.size().y / 2.0), label, sky.muted);
            rest(ui);
        });
    };
    if let Some((first, rest)) = rules.chain.split_first() {
        line(ui, "orchestrates_cap", &|ui| who(ui, first));
        if !rest.is_empty() {
            let names = rest.iter().map(|name| name_of(name)).collect::<Vec<_>>().join(", ");
            let said = format!("{} {names}", texts.get("if_no_quota"));
            ui.add(Label::new(RichText::new(said).font(look::text(15.0))).wrap());
        }
    }
    line(ui, "executors_cap", &|ui| rules.executors.iter().for_each(|name| who(ui, name)));
    let mode = MODES.iter().find(|(mode, ..)| *mode == rules.mode).map_or("", |(_, label, _)| texts.get(label));
    line(ui, "permissions", &|ui| {
        ui.add(Label::new(RichText::new(mode).font(look::text(15.0))).wrap());
    });
}

fn card(ui: &mut Ui, view: &View, inside: impl FnOnce(&mut Ui)) {
    let frame = Frame::none().fill(view.sky.surface).rounding(look::leaf());
    frame.inner_margin(Margin::symmetric(16.0, 12.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        inside(ui);
    });
}

#[cfg(test)]
mod tests {
    use eframe::egui::{CentralPanel, Context, RawInput};
    use serde_json::json;

    use super::*;
    use crate::data::Shown;
    use crate::messages::Texts;

    #[test]
    fn a_brief_is_told_in_the_language_of_the_user_without_what_is_empty() {
        let shown = Shown::default();
        let view = View {
            sky: &look::SKIES[0],
            texts: Texts::of("en"),
            shown: &shown,
            locals: &[],
            project: "",
            phones: None,
            can_hear: false,
            has_voices: false,
        };
        let brief = told(&view, "## Objetivo\nGrow\n\n## Decisiones\n\n\n## Pendiente\n- Water\n## Mine\nx");
        assert_eq!(filled(&brief), "## Goal\nGrow\n\n## Pending\n- Water\n\n## Mine\nx");
        assert!(filled(&told(&view, "## Objetivo\n\n## Hecho\n")).is_empty());
        assert_eq!(moment("20261230-142501-000123"), "2026-12-30 14:25");
    }

    #[test]
    fn what_moves_files_is_not_chosen_for_the_user() {
        let mut home = Home::default();
        home.wait("init_checking");
        home.check(json!({"proposals": [{"n": 1, "type": "crear"}, {"n": 2, "type": "mover"}, {"n": 3, "type": "git_init"}]}));
        assert_eq!((home.picked, home.doing), (vec![1, 3], None));
    }

    #[test]
    fn a_new_folder_asks_what_to_make() {
        let ctx = Context::default();
        look::letters(&ctx);
        let shown = Shown::default();
        let view = View {
            sky: &look::SKIES[0],
            texts: Texts::of("en"),
            shown: &shown,
            locals: &[],
            project: "",
            phones: None,
            can_hear: false,
            has_voices: false,
        };
        let mut home = Home { folder: Some("beds".into()), ..Home::default() };
        home.check(json!({"status": "nueva", "proposals": [{"n": 1, "type": "crear", "path": "README.md", "reason": "why"}]}));
        assert_eq!(home.zero.chosen(), None);
        let _ = ctx.run(RawInput::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| assert!(home.show(ui, &view, &Rules::default(), &[]).is_none()));
        });
    }

    #[test]
    fn the_whole_page_can_be_drawn() {
        let ctx = Context::default();
        look::letters(&ctx);
        let (shown, chat) = (Shown::default(), Chat { last: 5.0, ..Chat::default() });
        let view = View {
            sky: &look::SKIES[0],
            texts: Texts::of("es"),
            shown: &shown,
            locals: &[],
            project: "",
            phones: None,
            can_hear: false,
            has_voices: false,
        };
        let mut home = Home { folder: Some("beds".into()), ..Home::default() };
        home.land.receive(json!({"portrait": null}));
        home.check(json!({"findings": [{"ok": true, "text": "a"}], "proposals": [{"n": 1, "type": "crear", "path": "x"}]}));
        home.pack(json!({"knowledge": [{"name": "a", "bytes": 3}], "chats": {"sessions": 1}, "redactions": {"secrets": 1}}));
        let brief = "## Objetivo\nRegar".to_owned();
        let rules = Rules { brief, versions: vec![("20261230-142501-000123".into(), 9)], proposed: Some("x".into()), ..Rules::default() };
        for _ in 0..2 {
            let _ = ctx.run(RawInput::default(), |ctx| {
                CentralPanel::default().show(ctx, |ui| assert!(home.show(ui, &view, &rules, &[&chat]).is_none()));
            });
            home.written = Some("new".into());
        }
        home.say(String::new());
        assert!(home.packing.is_none() && home.said.is_none());
    }
}
