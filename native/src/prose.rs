//! The text of an answer: headings, lists, quotes and code, with bold, italics and code inside a line.

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{Frame, Label, Margin, Rounding, ScrollArea, Stroke, Ui};

use crate::look::{self, Sky};

const SIZE: f32 = 15.5;

pub fn show(ui: &mut Ui, sky: &Sky, id: &str, said: &str) {
    let mut lines = said.lines();
    let mut blocks = 0;
    while let Some(line) = lines.next() {
        let bare = line.trim_start();
        if let Some(mark) = ["```", "~~~"].into_iter().find(|mark| bare.starts_with(mark)) {
            let inside: Vec<&str> = lines.by_ref().take_while(|line| !line.trim_start().starts_with(mark)).collect();
            blocks += 1;
            show_code(ui, sky, &format!("{id}-{blocks}"), &inside.join("\n"));
            continue;
        }
        if bare.is_empty() {
            ui.add_space(3.0);
            continue;
        }
        let level = bare.bytes().take_while(|byte| *byte == b'#').count();
        if (1..=6).contains(&level) && bare.as_bytes().get(level) == Some(&b' ') {
            ui.add_space(6.0);
            label(ui, inline(sky, bare[level..].trim(), if level < 3 { 19.0 } else { 16.5 }, true));
            continue;
        }
        let deep = ((line.len() - bare.len()) as f32 * 7.0).min(84.0);
        let item = ["- ", "* ", "+ "].iter().find_map(|mark| bare.strip_prefix(mark)).map(|rest| ("•", rest)).or_else(|| numbered(bare));
        match (item, bare.strip_prefix('>')) {
            (Some((mark, rest)), _) => {
                ui.horizontal_top(|ui| {
                    ui.add_space(6.0 + deep);
                    ui.label(LayoutJob::single_section(mark.to_owned(), TextFormat::simple(look::text(SIZE), sky.muted)));
                    label(ui, inline(sky, rest, SIZE, false));
                });
            }
            (None, Some(quoted)) => {
                let aside = Frame::none()
                    .inner_margin(Margin { left: 12.0, ..Margin::ZERO })
                    .show(ui, |ui| label(ui, inline(sky, quoted.trim(), SIZE, false)));
                let edge = aside.response.rect;
                ui.painter().vline(edge.left() + 2.0, edge.y_range(), Stroke::new(2.0_f32, sky.line(0.35)));
            }
            _ => label(ui, inline(sky, bare, SIZE, false)),
        }
    }
}

/// The number of an item of a list and what follows it.
fn numbered(line: &str) -> Option<(&str, &str)> {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let rest = line.get(digits..)?;
    ((1..=3).contains(&digits) && (rest.starts_with(". ") || rest.starts_with(") "))).then(|| (&line[..=digits], rest[2..].trim_start()))
}

fn label(ui: &mut Ui, job: LayoutJob) {
    ui.add(Label::new(job).wrap().selectable(true));
}

fn show_code(ui: &mut Ui, sky: &Sky, id: &str, code: &str) {
    Frame::none()
        .fill(sky.side)
        .rounding(Rounding::same(7.0))
        .inner_margin(Margin::symmetric(14.0, 11.0))
        .outer_margin(Margin::symmetric(0.0, 4.0))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ScrollArea::horizontal().id_salt(id).show(ui, |ui| {
                let job = LayoutJob::single_section(code.to_owned(), TextFormat::simple(look::code(13.5), sky.ink));
                ui.add(Label::new(job).extend().selectable(true));
            });
        });
}

/// A line with `code`, **strong** and *slanted* pieces. A mark that nobody closes is shown as it is.
fn inline(sky: &Sky, line: &str, size: f32, heading: bool) -> LayoutJob {
    let plain = TextFormat {
        line_height: Some(size * 1.5),
        ..TextFormat::simple(if heading { look::strong(size) } else { look::text(size) }, sky.ink)
    };
    let mut job = LayoutJob::default();
    let mut rest = line;
    while !rest.is_empty() {
        let next =
            ["`", "**", "*"].iter().filter_map(|mark| rest.find(mark).map(|at| (at, *mark))).min_by_key(|(at, mark)| (*at, 3 - mark.len()));
        let Some((at, mark)) = next else { break };
        let inside = &rest[at + mark.len()..];
        let end = inside.find(mark).filter(|end| *end > 0 && (mark == "`" || !inside.starts_with(' ') && !inside[..*end].ends_with(' ')));
        let Some(end) = end else {
            job.append(&rest[..at + mark.len()], 0.0, plain.clone());
            rest = inside;
            continue;
        };
        job.append(&rest[..at], 0.0, plain.clone());
        let format = match mark {
            "`" => TextFormat { font_id: look::code(size - 1.5), color: sky.star, ..plain.clone() },
            "**" => TextFormat { font_id: look::strong(size), ..plain.clone() },
            _ => TextFormat { italics: true, ..plain.clone() },
        };
        job.append(&inside[..end], 0.0, format);
        rest = &inside[end + mark.len()..];
    }
    job.append(rest, 0.0, plain);
    job
}
