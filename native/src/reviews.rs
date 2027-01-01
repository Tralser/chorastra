//! What an agent changed in its copy, to choose what goes to the folder of the user.

use eframe::egui::collapsing_header::CollapsingState;
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{Button, Checkbox, Frame, Id, Label, Margin, RichText, Rounding, ScrollArea, TextEdit, Ui, WidgetInfo, WidgetType};

use crate::acts::{Ask, Block, ChangedFile, Changes, Selection, Tests};
use crate::deals::under;
use crate::look::{self, Sky};
use crate::messages::Texts;
use crate::score::decimal;
use crate::text::line_of;

/// A file with more lines than these starts closed.
const LONG: usize = 200;

pub enum Decision {
    Apply(Selection),
    Discard,
    /// Look at what would be taken back, or do it.
    Undo {
        is_confirmed: bool,
    },
    /// Ask the agent to correct what the tests found: how they ended and what they said.
    Repair {
        folder: String,
        code: i64,
        said: String,
        is_applied: bool,
    },
    /// Test the project where the changes are, with a command that the user has just accepted if there was none.
    Test {
        is_applied: bool,
        accepted: Option<(String, Vec<String>)>,
    },
    /// Look at what would go to Git with a message, or keep it.
    Commit {
        message: String,
        is_confirmed: bool,
    },
}

#[derive(Default)]
pub struct Review {
    changes: Option<Changes>,
    /// Whether each block of each file goes. A file without blocks has one answer for all of it.
    chosen: Vec<Vec<bool>>,
    said: Vec<String>,
    is_bad: bool,
    /// The text for what is being done.
    waiting: Option<&'static str>,
    is_discarding: bool,
    /// What the user has to agree to.
    ask: Option<Ask>,
}

impl Review {
    pub fn wait(&mut self, doing: &'static str) {
        (self.waiting, self.is_discarding) = (Some(doing), false);
        self.said.clear();
    }

    pub fn fail(&mut self, why: String) {
        (self.waiting, self.is_bad, self.said) = (None, true, vec![why]);
    }

    pub fn ask(&mut self, ask: Ask) {
        (self.waiting, self.ask) = (None, Some(ask));
    }

    /// What was applied starts without a mark, so that it is not sent twice.
    pub fn receive(&mut self, changes: Changes, said: Vec<String>, is_bad: bool) {
        // A test or a commit changes nothing, and has nothing to say.
        let is_same = said.is_empty()
            && self.changes.as_ref().is_some_and(|before| (&before.files, before.can_undo) == (&changes.files, changes.can_undo));
        if !is_same {
            let chosen = |file: &ChangedFile| vec![!changes.can_undo && !file.is_outside; file.blocks.len().max(1)];
            self.chosen = changes.files.iter().map(chosen).collect();
        }
        self.changes = Some(changes);
        self.ask = None;
        (self.waiting, self.is_bad, self.said) = (None, is_bad, said);
    }

    /// What the agent changed, once it is read.
    pub fn files(&self) -> &[ChangedFile] {
        self.changes.as_ref().map(|changes| changes.files.as_slice()).unwrap_or_default()
    }

    fn selection(&self) -> Selection {
        let files = self.changes.iter().flat_map(|changes| &changes.files);
        let marked = files.zip(&self.chosen).filter(|(_, blocks)| blocks.contains(&true));
        let selected = marked.map(|(file, blocks)| {
            let some = || file.blocks.iter().zip(blocks).filter(|(_, is_chosen)| **is_chosen).map(|(block, _)| block.id).collect();
            (file.path.clone(), blocks.contains(&false).then(some))
        });
        selected.collect()
    }

    /// `asked` is what the agent was asked, which is a good start for the message of a commit.
    pub fn show(&mut self, ui: &mut Ui, sky: &Sky, texts: &Texts, task: &str, asked: &str) -> Option<Decision> {
        let mut decision = None;
        ui.scope(|ui| {
            ui.set_width(ui.available_width());
            if let Some(changes) = &self.changes {
                ui.label(RichText::new(&changes.folder).font(look::text(13.5)).color(sky.muted));
                if changes.files.is_empty() && !changes.is_discarded {
                    ui.label(texts.get("workcopy_no_changes"));
                }
                let warn = |ui: &mut Ui, said: String, color| {
                    ui.add(Label::new(RichText::new(said).font(look::text(14.0)).color(color)).wrap());
                };
                if !changes.left_out.is_empty() {
                    let files = first_ones(changes.left_out.iter().map(String::as_str));
                    warn(ui, texts.with("dirty_copy_warning", &[("files", &files)]), sky.star);
                }
                let outside = || changes.files.iter().filter(|file| file.is_outside).map(|file| file.path.as_str());
                if outside().next().is_some() {
                    let count = outside().count().to_string();
                    let files = first_ones(outside());
                    warn(ui, texts.with("scope_banner_warn", &[("count", &count), ("files", &files)]), sky.bad);
                }
                for (at, one) in changes.around.iter().enumerate() {
                    warn(ui, one.said.clone(), if one.is_bad { sky.star } else { sky.muted });
                    if !one.detail.trim().is_empty() {
                        under(ui, sky, Id::new((task, "around", at)), texts.get("test_output"), one.detail.trim());
                    }
                }
                for (at, (file, chosen)) in changes.files.iter().zip(&mut self.chosen).enumerate() {
                    show_file(ui, sky, texts, Id::new((task, "file", at)), file, chosen);
                }
                if let Some(tests) = &changes.tests {
                    show_tests(ui, sky, texts, Id::new((task, "tests")), tests, changes.is_applied);
                }
                if !changes.events.is_empty() {
                    show_events(ui, sky, texts, Id::new((task, "events")), &changes.events);
                }
                if let Some(commit) = &changes.commit {
                    ui.label(texts.with("cli_commit_saved", &[("sha", commit)]));
                }
            }
            for said in &self.said {
                let color = if self.is_bad { sky.bad } else { sky.ink };
                ui.add(Label::new(RichText::new(said).color(color)).wrap().selectable(true));
            }
            if let Some(doing) = self.waiting {
                ui.label(RichText::new(texts.get(doing)).color(sky.muted));
                return;
            }
            ui.add_space(4.0);
            if self.ask.is_some() {
                decision = self.agree(ui, sky, texts);
                return;
            }
            ui.horizontal_wrapped(|ui| decision = self.decide(ui, sky, texts, task, asked));
        });
        decision
    }

    /// What is about to be done, for the user to accept it.
    fn agree(&mut self, ui: &mut Ui, sky: &Sky, texts: &Texts) -> Option<Decision> {
        let ask = self.ask.as_mut()?;
        let action = match ask {
            Ask::Tests { project, words } => {
                let question = texts.with("confirm_test_command", &[("project", project), ("command", &line_of(words))]);
                ui.add(Label::new(question).wrap());
                "save"
            }
            Ask::Commit { message, about } => {
                let label = texts.get("commit_message");
                ui.label(RichText::new(label).font(look::strong(14.5)));
                let field = TextEdit::multiline(message).font(look::text(15.0)).desired_rows(2).desired_width(f32::INFINITY);
                let field = ui.add(field.margin(Margin::symmetric(10.0, 7.0)));
                field.widget_info(|| WidgetInfo { label: Some(label.to_owned()), ..WidgetInfo::text_edit(true, "", &message) });
                ui.add(Label::new(RichText::new(about.as_str()).font(look::text(14.0)).color(sky.muted)).wrap());
                "commit_in_git"
            }
            Ask::Undo { files, .. } => {
                ui.label(RichText::new(texts.get("undo_preview_title")).font(look::strong(14.5)));
                for file in files {
                    ui.add(Label::new(RichText::new(file.as_str()).font(look::text(14.0)).color(sky.muted)).wrap());
                }
                "undo_confirm_btn"
            }
        };
        let is_ready = match ask {
            Ask::Tests { .. } => true,
            Ask::Commit { message, .. } => !message.trim().is_empty(),
            Ask::Undo { is_possible, .. } => *is_possible,
        };
        let (mut is_agreed, mut is_left) = (false, false);
        ui.horizontal(|ui| {
            let agree = RichText::new(texts.get(action)).font(look::strong(14.5)).color(sky.ground);
            is_agreed = ui.add_enabled(is_ready, Button::new(agree).fill(sky.ink)).clicked();
            is_left = ui.button(RichText::new(texts.get("cancel")).font(look::strong(14.5))).clicked();
        });
        if is_left {
            self.ask = None;
            self.said.clear();
        }
        let is_applied = self.changes.as_ref().is_some_and(|changes| changes.is_applied);
        self.ask.as_ref().filter(|_| is_agreed).map(|ask| match ask.clone() {
            Ask::Tests { project, words } => Decision::Test { is_applied, accepted: Some((project, words)) },
            Ask::Commit { message, .. } => Decision::Commit { message, is_confirmed: true },
            Ask::Undo { .. } => Decision::Undo { is_confirmed: true },
        })
    }

    fn decide(&mut self, ui: &mut Ui, sky: &Sky, texts: &Texts, task: &str, asked: &str) -> Option<Decision> {
        let plain = |text: &str| Button::new(RichText::new(text).font(look::strong(14.5)));
        let danger = |text: &str| Button::new(RichText::new(text).font(look::strong(14.5)).color(sky.bad));
        if self.is_discarding {
            ui.label(texts.with("confirm_discard", &[("task", task)]));
            if ui.add(danger(texts.get("discard_copy"))).clicked() {
                return Some(Decision::Discard);
            }
            if ui.add(plain(texts.get("cancel"))).clicked() {
                self.is_discarding = false;
            }
            return None;
        }
        if let Some(changes) = self.changes.as_ref().filter(|changes| !changes.is_discarded) {
            let selection = self.selection();
            // Once they are applied it comes back only when something is marked again.
            if !changes.files.is_empty() && !(changes.is_applied && selection.is_empty()) {
                let apply = RichText::new(texts.get("apply_selection")).font(look::strong(14.5)).color(sky.ground);
                let apply = ui.add_enabled(!selection.is_empty(), Button::new(apply).fill(sky.ink));
                if apply.on_disabled_hover_text(texts.get("select_changes")).clicked() {
                    return Some(Decision::Apply(selection));
                }
            }
            let Changes { is_applied, can_commit, .. } = *changes;
            let has_work = is_applied || !changes.files.is_empty();
            if has_work && ui.add(plain(texts.get(if is_applied { "test_live_folder" } else { "test_copy" }))).clicked() {
                return Some(Decision::Test { is_applied, accepted: None });
            }
            let failed = changes.tests.as_ref().and_then(|tests| Some((tests.code.filter(|code| *code != 0)?, &tests.said)));
            if let Some((code, said)) = failed
                && ui.add(plain(texts.get("agent_repair_failures"))).clicked()
            {
                return Some(Decision::Repair { folder: changes.folder.clone(), code, said: what_failed(said), is_applied });
            }
            if can_commit && ui.add(plain(texts.get("commit_in_git"))).on_hover_text(texts.get("cmd_title_commit_tarea")).clicked() {
                let first = asked.trim().lines().next().unwrap_or_default().chars().take(100).collect::<String>();
                let message = if first.is_empty() { texts.get("default_commit_message").to_owned() } else { first };
                return Some(Decision::Commit { message, is_confirmed: false });
            }
            if changes.can_undo && ui.add(plain(texts.get("undo_applied_btn"))).clicked() {
                return Some(Decision::Undo { is_confirmed: false });
            }
            if ui.add(danger(texts.get("discard_copy"))).clicked() {
                self.is_discarding = true;
            }
        }
        None
    }
}

/// The first names, and how many more there are.
fn first_ones<'a>(names: impl Iterator<Item = &'a str> + Clone) -> String {
    const FEW: usize = 5;
    let more = names.clone().count().saturating_sub(FEW);
    let first = names.take(FEW).collect::<Vec<_>>().join(", ");
    if more > 0 { format!("{first} (+{more})") } else { first }
}

/// The lines around each error, or the last ones when none is known.
fn what_failed(said: &str) -> String {
    const SIGNS: [&str; 8] = ["FAIL", "ERROR", "Traceback", "Error:", "Exception:", "error[", "error TS", "panicked at"];
    const LENGTH: usize = 1200;
    let lines: Vec<&str> = said.lines().collect();
    let is_near = |at: usize| {
        (at.saturating_sub(1)..=at + 1).any(|at| lines.get(at).is_some_and(|line| SIGNS.iter().any(|sign| line.contains(sign))))
    };
    let mut picked: Vec<&str> = (0..lines.len()).filter(|at| is_near(*at)).map(|at| lines[at]).collect();
    if picked.is_empty() {
        picked = lines[lines.len().saturating_sub(25)..].to_vec();
    }
    let picked = picked.join("\n");
    let extra = picked.trim().chars().count().saturating_sub(LENGTH);
    picked.trim().chars().skip(extra).collect()
}

/// What the agent did, one press away.
fn show_events(ui: &mut Ui, sky: &Sky, texts: &Texts, id: Id, events: &[String]) {
    let state = CollapsingState::load_with_default_open(ui.ctx(), id, false);
    let name = format!("{} ({})", texts.get("agent_events"), events.len());
    let header = state.show_header(ui, |ui| ui.label(RichText::new(name).font(look::text(13.5)).color(sky.muted)));
    header.body(|ui| {
        ScrollArea::vertical().id_salt(id.with("list")).max_height(260.0).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            for event in events {
                ui.add(Label::new(RichText::new(event).font(look::text(13.5)).color(sky.muted)).wrap().selectable(true));
            }
        });
    });
}

/// How the tests ended. What they said is one press away, or in sight when they failed.
fn show_tests(ui: &mut Ui, sky: &Sky, texts: &Texts, id: Id, tests: &Tests, is_applied: bool) {
    let outcome = match tests.code {
        None => texts.get("test_failed_to_run").trim_end_matches('.').to_owned(),
        Some(0) => texts.get("project_test_passed").to_owned(),
        Some(code) => texts.with("project_test_failed", &[("code", &code.to_string())]),
    };
    let place = texts.get(if is_applied { "project_test_folder" } else { "project_test_copy" });
    let seconds = decimal(texts, tests.seconds);
    let said = texts.with("project_test_outcome", &[("scope", place), ("outcome", &outcome), ("duration", &seconds)]);
    let is_good = tests.code == Some(0);
    ui.label(RichText::new(said).font(look::strong(14.0)).color(if is_good { sky.voices[1] } else { sky.bad }));
    if tests.said.trim().is_empty() {
        return;
    }
    let state = CollapsingState::load_with_default_open(ui.ctx(), id.with((is_applied, is_good)), !is_good);
    let header = state.show_header(ui, |ui| ui.label(RichText::new(texts.get("test_output")).font(look::text(13.5)).color(sky.muted)));
    header.body(|ui| {
        Frame::none().fill(sky.side).rounding(Rounding::same(7.0)).inner_margin(Margin::symmetric(12.0, 8.0)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let said = RichText::new(tests.said.trim_end()).font(look::code(13.0)).color(sky.muted);
            ScrollArea::both().id_salt(id.with("said")).max_height(260.0).show(ui, |ui| ui.add(Label::new(said).extend().selectable(true)));
        });
    });
}

fn show_file(ui: &mut Ui, sky: &Sky, texts: &Texts, id: Id, file: &ChangedFile, chosen: &mut [bool]) {
    let lines: usize = file.blocks.iter().map(|block| block.lines.len()).sum();
    let state = CollapsingState::load_with_default_open(ui.ctx(), id, lines <= LONG);
    let header = state.show_header(ui, |ui| {
        let (mut is_whole, is_any) = (!chosen.contains(&false), chosen.contains(&true));
        let is_part = is_any && !is_whole;
        let check = ui.add_enabled(!file.is_outside, Checkbox::without_text(&mut is_whole).indeterminate(is_part));
        check.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, is_whole, &file.path));
        if check.changed() {
            chosen.fill(is_whole);
        }
        ui.add(Label::new(RichText::new(&file.path).font(look::code(13.5))).truncate());
        let status = match file.status.as_str() {
            "added" => "cli_diff_status_added",
            "deleted" => "cli_diff_status_deleted",
            _ => "cli_diff_status_modified",
        };
        let about = format!("{}, +{} −{}", texts.get(status), file.plus, file.minus);
        ui.label(RichText::new(about).font(look::text(13.0)).color(sky.muted));
        if file.is_outside {
            ui.label(RichText::new(texts.get("scope_badge_blocked")).font(look::strong(13.0)).color(sky.bad));
        }
    });
    header.body(|ui| {
        if file.is_binary {
            ui.label(RichText::new(texts.get("binary_full")).color(sky.muted));
        }
        let total = file.blocks.len();
        for (at, (block, chosen)) in file.blocks.iter().zip(chosen).enumerate() {
            if total > 1 {
                let (part, total) = ((at + 1).to_string(), total.to_string());
                let name = texts.with("block_of_total", &[("part", &part), ("total", &total)]);
                ui.add_enabled_ui(!file.is_outside, |ui| look::check(ui, sky, chosen, &name));
            }
            show_block(ui, sky, id.with(at), block);
        }
    });
}

/// The lines keep their sign, so the color is not the only thing that tells them apart.
fn show_block(ui: &mut Ui, sky: &Sky, id: Id, block: &Block) {
    let mut job = LayoutJob::default();
    let mut add = |line: &str, color| job.append(line, 0.0, TextFormat::simple(look::code(13.0), color));
    if !block.header.is_empty() {
        add(&format!("{}\n", block.header.trim()), sky.faint);
    }
    for (sign, line) in &block.lines {
        let color = match sign {
            '+' => sky.voices[1],
            '-' => sky.bad,
            _ => sky.muted,
        };
        add(&format!("{sign} {}\n", line.trim_end_matches(['\r', '\n'])), color);
    }
    Frame::none().fill(sky.side).rounding(Rounding::same(7.0)).inner_margin(Margin::symmetric(12.0, 8.0)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ScrollArea::horizontal().id_salt(id).show(ui, |ui| ui.add(Label::new(job).extend().selectable(true)));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_failed_goes_back_to_the_agent() {
        let said = format!("{}FAIL: test_water\nTraceback\n  line 3\n{}", "ok\n".repeat(40), "done\n".repeat(40));
        let failed = what_failed(&said);
        assert!(failed.contains("test_water") && failed.contains("line 3") && failed.lines().count() < 8, "{failed}");
        assert_eq!(what_failed(&"quiet\n".repeat(60)).lines().count(), 25);
        assert!(what_failed(&format!("ERROR: {}", "é".repeat(5000))).chars().count() <= 1200);
    }

    #[test]
    fn only_the_marked_blocks_are_sent() {
        let block = |id| Block { id, ..Block::default() };
        let file = |path: &str, blocks| ChangedFile { path: path.into(), blocks, ..ChangedFile::default() };
        let files = vec![file("whole", vec![block(1), block(2)]), file("part", vec![block(3), block(4)]), file("image", vec![])];
        let mut review = Review::default();
        review.receive(Changes { files: files.clone(), ..Changes::default() }, Vec::new(), false);
        assert_eq!(review.selection(), [("whole".into(), None), ("part".into(), None), ("image".into(), None)]);
        review.chosen = vec![vec![true, true], vec![false, true], vec![false]];
        assert_eq!(review.selection(), [("whole".into(), None), ("part".into(), Some(vec![4]))]);
        review.receive(Changes { files, can_undo: true, ..Changes::default() }, Vec::new(), false);
        assert!(review.selection().is_empty());
    }

    #[test]
    fn testing_keeps_what_was_marked() {
        let file = ChangedFile { path: "a".into(), blocks: vec![Block::default(), Block::default()], ..ChangedFile::default() };
        let changes = Changes { files: vec![file], ..Changes::default() };
        let mut review = Review::default();
        review.receive(changes.clone(), Vec::new(), false);
        review.chosen = vec![vec![true, false]];
        review.ask(Ask::Tests { project: "garden".into(), words: vec!["test".into()] });
        let tests = Some(Tests { code: Some(1), ..Tests::default() });
        review.receive(Changes { tests, ..changes.clone() }, Vec::new(), false);
        assert!(review.chosen == [[true, false]] && review.ask.is_none());
        // Once something is applied nothing stays marked, so that it is not sent twice.
        review.receive(Changes { is_applied: true, can_undo: true, ..changes }, vec!["done".into()], false);
        assert!(review.selection().is_empty());
    }
}
