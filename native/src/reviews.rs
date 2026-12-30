//! What an agent changed in its copy, to choose what goes to the folder of the user.

use eframe::egui::collapsing_header::CollapsingState;
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{Button, Checkbox, Frame, Id, Label, Margin, RichText, Rounding, ScrollArea, Stroke, Ui, WidgetInfo, WidgetType};

use crate::acts::{Block, ChangedFile, Changes, Selection};
use crate::look::{self, Sky};
use crate::messages::Texts;

/// A file with more lines than these starts closed.
const LONG: usize = 200;

pub enum Decision {
    Apply(Selection),
    Discard,
    Undo,
    Close,
}

#[derive(Default)]
pub struct Review {
    changes: Option<Changes>,
    /// Whether each block of each file goes. A file without blocks has one answer for all of it.
    chosen: Vec<Vec<bool>>,
    said: Vec<String>,
    is_bad: bool,
    is_waiting: bool,
    is_discarding: bool,
}

impl Review {
    pub fn wait(&mut self) {
        (self.is_waiting, self.is_discarding) = (true, false);
        self.said.clear();
    }

    pub fn fail(&mut self, why: String) {
        (self.is_waiting, self.is_bad, self.said) = (false, true, vec![why]);
    }

    /// What was applied starts without a mark, so that it is not sent twice.
    pub fn receive(&mut self, changes: Changes, said: Vec<String>, is_bad: bool) {
        self.chosen = changes.files.iter().map(|file| vec![!changes.can_undo; file.blocks.len().max(1)]).collect();
        self.changes = Some(changes);
        (self.is_waiting, self.is_bad, self.said) = (false, is_bad, said);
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

    pub fn show(&mut self, ui: &mut Ui, sky: &Sky, texts: &Texts, task: &str) -> Option<Decision> {
        let mut decision = None;
        Frame::none()
            .stroke(Stroke::new(1.0_f32, sky.line(0.25)))
            .rounding(Rounding::same(12.0))
            .inner_margin(Margin::symmetric(16.0, 12.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if let Some(changes) = &self.changes {
                    ui.label(RichText::new(&changes.folder).font(look::text(13.5)).color(sky.muted));
                    if changes.files.is_empty() && !changes.is_discarded {
                        ui.label(texts.get("workcopy_no_changes"));
                    }
                    for (at, (file, chosen)) in changes.files.iter().zip(&mut self.chosen).enumerate() {
                        show_file(ui, sky, texts, Id::new((task, "file", at)), file, chosen);
                    }
                }
                for said in &self.said {
                    let color = if self.is_bad { sky.bad } else { sky.ink };
                    ui.add(Label::new(RichText::new(said).color(color)).wrap().selectable(true));
                }
                if self.is_waiting {
                    ui.label(RichText::new(texts.get("loading")).color(sky.muted));
                    return;
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| decision = self.decide(ui, sky, texts, task));
            });
        decision
    }

    fn decide(&mut self, ui: &mut Ui, sky: &Sky, texts: &Texts, task: &str) -> Option<Decision> {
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
            if !changes.files.is_empty() {
                let selection = self.selection();
                let apply = RichText::new(texts.get("apply_selection")).font(look::strong(14.5)).color(sky.ground);
                let apply = ui.add_enabled(!selection.is_empty(), Button::new(apply).fill(sky.ink));
                if apply.on_disabled_hover_text(texts.get("select_changes")).clicked() {
                    return Some(Decision::Apply(selection));
                }
            }
            if changes.can_undo && ui.add(plain(texts.get("undo_applied_btn"))).clicked() {
                return Some(Decision::Undo);
            }
            if ui.add(danger(texts.get("discard_copy"))).clicked() {
                self.is_discarding = true;
            }
        }
        ui.add(plain(texts.get("close"))).clicked().then_some(Decision::Close)
    }
}

fn show_file(ui: &mut Ui, sky: &Sky, texts: &Texts, id: Id, file: &ChangedFile, chosen: &mut [bool]) {
    let lines: usize = file.blocks.iter().map(|block| block.lines.len()).sum();
    let state = CollapsingState::load_with_default_open(ui.ctx(), id, lines <= LONG);
    let header = state.show_header(ui, |ui| {
        let (mut is_whole, is_any) = (!chosen.contains(&false), chosen.contains(&true));
        let is_part = is_any && !is_whole;
        let check = ui.add(Checkbox::without_text(&mut is_whole).indeterminate(is_part));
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
                ui.checkbox(chosen, RichText::new(name).font(look::text(13.5)));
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
}
