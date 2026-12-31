//! The text of an answer: headings, lists, quotes and code, with bold, italics and code inside a line.

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    Button, CollapsingHeader, CursorIcon, Frame, Id, Label, Margin, Rect, RichText, Rounding, ScrollArea, Stroke, Ui, vec2,
};

use crate::look::{self, Sky};
use crate::messages::Texts;

const SIZE: f32 = 16.5;
/// A block with more lines than these is closed until the user wants to read it.
const LONG: usize = 24;

pub fn show(ui: &mut Ui, sky: &Sky, texts: &Texts, id: &str, said: &str) {
    let Some(proposed) = proposed(said) else { return show_text(ui, sky, texts, id, said) };
    show_text(ui, sky, texts, id, &proposed.before);
    show_files(ui, sky, texts, id, &proposed.files);
    show_text(ui, sky, texts, &format!("{id}-after"), &proposed.after);
}

fn show_text(ui: &mut Ui, sky: &Sky, texts: &Texts, id: &str, said: &str) {
    let mut lines = said.lines();
    let mut blocks = 0;
    while let Some(line) = lines.next() {
        let bare = line.trim_start();
        if let Some(mark) = fence(bare) {
            let language = bare.trim_start_matches(['`', '~']).trim();
            let inside: Vec<&str> = lines.by_ref().take_while(|line| !line.trim_start().starts_with(mark)).collect();
            blocks += 1;
            show_code(ui, sky, texts, &format!("{id}-{blocks}"), language, &inside);
            continue;
        }
        if bare.is_empty() {
            ui.add_space(3.0);
            continue;
        }
        let level = bare.bytes().take_while(|byte| *byte == b'#').count();
        if (1..=6).contains(&level) && bare.as_bytes().get(level) == Some(&b' ') {
            ui.add_space(6.0);
            write(ui, if level < 3 { title(sky, bare[level..].trim()) } else { inline(sky, bare[level..].trim(), 17.0, true) });
            continue;
        }
        let deep = ((line.len() - bare.len()) as f32 * 7.0).min(84.0);
        let item = ["- ", "* ", "+ "].iter().find_map(|mark| bare.strip_prefix(mark)).map(|rest| ("•", rest)).or_else(|| numbered(bare));
        match (item, bare.strip_prefix('>')) {
            (Some((mark, rest)), _) => {
                ui.horizontal_top(|ui| {
                    ui.add_space(6.0 + deep);
                    ui.label(LayoutJob::single_section(mark.to_owned(), TextFormat::simple(look::text(SIZE), sky.muted)));
                    write(ui, inline(sky, rest, SIZE, false));
                });
            }
            (None, Some(quoted)) => {
                let aside = Frame::none()
                    .inner_margin(Margin { left: 12.0, ..Margin::ZERO })
                    .show(ui, |ui| write(ui, inline(sky, quoted.trim(), SIZE, false)));
                let edge = aside.response.rect;
                ui.painter().vline(edge.left() + 2.0, edge.y_range(), Stroke::new(2.0_f32, sky.line(0.35)));
            }
            _ => write(ui, inline(sky, bare, SIZE, false)),
        }
    }
}

fn title(sky: &Sky, said: &str) -> LayoutJob {
    let bare = said.replace(['*', '`'], "");
    LayoutJob::single_section(bare, TextFormat::simple(look::display(28.0), sky.ink))
}

/// The number of an item of a list and what follows it.
fn numbered(line: &str) -> Option<(&str, &str)> {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let rest = line.get(digits..)?;
    ((1..=3).contains(&digits) && (rest.starts_with(". ") || rest.starts_with(") "))).then(|| (&line[..=digits], rest[2..].trim_start()))
}

fn write(ui: &mut Ui, job: LayoutJob) {
    ui.add(Label::new(job).wrap().selectable(true));
}

fn fence(line: &str) -> Option<&'static str> {
    ["```", "~~~"].into_iter().find(|mark| line.starts_with(mark))
}

/// A line of a change: whether it comes (+), goes (-) or stays ( ).
type Changed = (char, String);

/// The lines of a block that tells changes, as version control writes them.
fn changes_of(language: &str, lines: &[&str]) -> Option<Vec<Changed>> {
    let is_diff = matches!(language, "diff" | "patch")
        || lines.first().is_some_and(|line| line.starts_with("diff --git "))
        || lines.iter().any(|line| line.starts_with("@@ -") && line[3..].contains(" @@"));
    let sign = |line: &str| match line.chars().next() {
        _ if line.starts_with("+++ ") || line.starts_with("--- ") => ' ',
        Some(sign @ ('+' | '-')) => sign,
        _ => ' ',
    };
    is_diff.then(|| lines.iter().map(|line| (sign(line), (*line).to_owned())).collect())
}

fn show_code(ui: &mut Ui, sky: &Sky, texts: &Texts, id: &str, language: &str, lines: &[&str]) {
    let name = texts.count("code_lines", lines.len() as i64);
    if let Some(changes) = changes_of(language, lines) {
        fold(ui, sky, id, texts.get("diff_label"), Some(&changes), |ui| show_changes(ui, sky, id, &changes));
    } else if lines.len() <= LONG {
        paper(ui, sky, texts, id, &lines.join("\n"));
    } else {
        fold(ui, sky, id, &name, None, |ui| paper(ui, sky, texts, id, &lines.join("\n")));
    }
}

/// Something that is opened to be read, with how many lines come and go.
fn fold(ui: &mut Ui, sky: &Sky, id: &str, name: &str, changes: Option<&[Changed]>, inside: impl FnOnce(&mut Ui)) {
    let mut title = LayoutJob::single_section(name.to_owned(), TextFormat::simple(look::text(13.5), sky.ink));
    if let Some(changes) = changes {
        for (sign, shown, color) in [('+', "+", sky.ok), ('-', "−", sky.bad)] {
            let count = changes.iter().filter(|(one, _)| *one == sign).count();
            title.append(&format!("  {shown}{count}"), 0.0, TextFormat::simple(look::text(13.5), color));
        }
    }
    framed(ui, sky, |ui| CollapsingHeader::new(title).id_salt((id, "fold")).show_unindented(ui, inside));
}

/// A line around something that is opened to be read.
fn framed<R>(ui: &mut Ui, sky: &Sky, inside: impl FnOnce(&mut Ui) -> R) {
    let frame = Frame::none().stroke(Stroke::new(1.0_f32, sky.line(0.16))).inner_margin(Margin::symmetric(9.0, 5.0));
    frame.outer_margin(Margin::symmetric(0.0, 3.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        inside(ui)
    });
}

fn paper(ui: &mut Ui, sky: &Sky, texts: &Texts, id: &str, code: &str) {
    let job = LayoutJob::single_section(code.to_owned(), TextFormat::simple(look::code(13.5), sky.ink));
    let place = sheet(ui, sky, id, job);
    // The button stays quiet in its corner until somebody looks for it.
    let corner = Rect::from_min_size(place.right_top() + vec2(-74.0, 6.0), vec2(66.0, 22.0));
    let mark = Id::new((id, "copied"));
    let is_near = ui.rect_contains_pointer(place);
    let now = ui.input(|input| input.time);
    let is_copied = ui.data(|data| data.get_temp::<f64>(mark)).is_some_and(|at| now - at < 1.5);
    let label = RichText::new(texts.get(if is_copied { "copied_code" } else { "copy_code" })).font(look::text(12.5));
    let color = if is_near || is_copied { sky.muted } else { sky.faint };
    let copy = ui.put(corner, Button::new(label.color(color)).fill(sky.well).stroke(Stroke::NONE));
    if copy.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        ui.output_mut(|output| output.copied_text = code.to_owned());
        ui.data_mut(|data| data.insert_temp(mark, now));
    }
    if is_copied {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
    }
}

/// The lines keep their sign, so the color is not the only thing that tells them apart.
fn show_changes(ui: &mut Ui, sky: &Sky, id: &str, changes: &[Changed]) {
    let mut job = LayoutJob::default();
    for (sign, line) in changes {
        let color = match sign {
            '+' => sky.ok,
            '-' => sky.bad,
            _ => sky.muted,
        };
        job.append(&format!("{line}\n"), 0.0, TextFormat::simple(look::code(13.0), color));
    }
    sheet(ui, sky, id, job);
}

fn sheet(ui: &mut Ui, sky: &Sky, id: &str, job: LayoutJob) -> Rect {
    let frame = Frame::none()
        .fill(sky.well)
        .stroke(Stroke::new(1.0_f32, sky.line(0.16)))
        .rounding(Rounding::same(8.0))
        .inner_margin(Margin::symmetric(14.0, 11.0))
        .outer_margin(Margin::symmetric(0.0, 4.0));
    let drawn = frame.show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ScrollArea::horizontal().id_salt(id).show(ui, |ui| {
            ui.add(Label::new(job).extend().selectable(true));
        });
    });
    drawn.response.rect
}

/// A file that an answer proposes: its whole text, or the pieces of it that change.
#[derive(Debug, PartialEq)]
struct Proposed {
    path: String,
    whole: Vec<String>,
    pieces: Vec<Vec<Changed>>,
}

/// An answer with files, and the text around them.
struct Split {
    before: String,
    files: Vec<Proposed>,
    after: String,
}

/// The files that an answer proposes, each one after a heading that says which. An answer without them stays as it is.
fn proposed(said: &str) -> Option<Split> {
    let lines: Vec<&str> = said.lines().collect();
    let (mut before, mut after, mut files) = (Vec::new(), Vec::new(), Vec::<Proposed>::new());
    let mut at = 0;
    while at < lines.len() {
        let found = heading(lines[at]).and_then(|(is_whole, path)| {
            let next = at + 1;
            if is_whole {
                let (code, end) = block(&lines, next)?;
                return Some((path, Ok(code.join("\n")), end));
            }
            let (old, end) = block(&lines, label(&lines, next, &["antes", "before"])?)?;
            let (new, end) = block(&lines, label(&lines, end, &["después", "despues", "after"])?)?;
            Some((path, Err(compared(old, new)?), end))
        });
        let Some((path, change, end)) = found else {
            // A block keeps its lines together, so that nothing inside of it is taken for a heading.
            let end = fence(lines[at].trim_start()).and_then(|_| block(&lines, at)).map_or(at + 1, |(_, end)| end);
            if files.is_empty() { &mut before } else { &mut after }.extend_from_slice(&lines[at..end]);
            at = end;
            continue;
        };
        let known = files.iter().position(|file| file.path == path).unwrap_or_else(|| {
            files.push(Proposed { path: path.to_owned(), whole: Vec::new(), pieces: Vec::new() });
            files.len() - 1
        });
        match change {
            Ok(whole) => files[known].whole.push(whole),
            Err(piece) => files[known].pieces.push(piece),
        }
        at = end;
    }
    let text = |lines: Vec<&str>| lines.join("\n").trim_matches('\n').to_owned();
    (!files.is_empty()).then(|| Split { before: text(before), files, after: text(after) })
}

/// Whether a heading names a whole file or a change of it, and which.
fn heading(line: &str) -> Option<(bool, &str)> {
    let bare = line.trim_start().strip_prefix('#')?.trim_start_matches('#').trim();
    let (kind, path) = bare.split_once(':')?;
    let is_whole = kind.trim().eq_ignore_ascii_case("archivo");
    let path = path.trim().trim_matches('`');
    (!path.is_empty() && (is_whole || kind.trim().eq_ignore_ascii_case("cambio"))).then_some((is_whole, path))
}

fn first_full(lines: &[&str], from: usize) -> Option<usize> {
    (from..lines.len()).find(|at| !lines[*at].trim().is_empty())
}

/// The line after one that only has one of these words.
fn label(lines: &[&str], from: usize, words: &[&str]) -> Option<usize> {
    let at = first_full(lines, from)?;
    let word = lines[at].trim().trim_matches(['*', '_']).trim_end_matches(':').trim_matches(['*', '_']).to_lowercase();
    words.contains(&word.trim()).then_some(at + 1)
}

/// The lines of the next block, if it comes at once and is closed, and where it ends.
fn block<'a>(lines: &'a [&'a str], from: usize) -> Option<(&'a [&'a str], usize)> {
    let start = first_full(lines, from)?;
    let mark = fence(lines[start].trim_start())?;
    let end = (start + 1..lines.len()).find(|at| lines[*at].trim_start().starts_with(mark))?;
    Some((&lines[start + 1..end], end + 1))
}

/// What goes and what comes between two texts. Nothing when they are too long to compare here.
fn compared(old: &[&str], new: &[&str]) -> Option<Vec<Changed>> {
    let width = new.len() + 1;
    if (old.len() + 1) * width > 250_000 {
        return None;
    }
    // How many lines are the same from each place to the end.
    let mut common = vec![0_u32; (old.len() + 1) * width];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            common[i * width + j] = if old[i] == new[j] {
                common[(i + 1) * width + j + 1] + 1
            } else {
                common[(i + 1) * width + j].max(common[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j, mut rows) = (0, 0, Vec::new());
    while i < old.len() || j < new.len() {
        if i < old.len() && j < new.len() && old[i] == new[j] {
            rows.push((' ', format!("  {}", old[i])));
            (i, j) = (i + 1, j + 1);
        } else if i < old.len() && (j == new.len() || common[(i + 1) * width + j] >= common[i * width + j + 1]) {
            rows.push(('-', format!("- {}", old[i])));
            i += 1;
        } else {
            rows.push(('+', format!("+ {}", new[j])));
            j += 1;
        }
    }
    Some(rows)
}

/// The files that an answer proposes, each one closed until the user wants to read it.
fn show_files(ui: &mut Ui, sky: &Sky, texts: &Texts, id: &str, files: &[Proposed]) {
    let all = |ui: &mut Ui| {
        for file in files {
            let id = format!("{id}-{}", file.path);
            let changes: Vec<Changed> = file.pieces.iter().flatten().cloned().collect();
            let lines = file.whole.first().map_or(0, |whole| whole.lines().count());
            let name = match file.whole.len() {
                0 => file.path.clone(),
                1 => format!("{}  {}", file.path, texts.count("full_file_lines", lines as i64)),
                count => format!("{}  {}", file.path, texts.with("full_files_count", &[("count", &count.to_string())])),
            };
            fold(ui, sky, &id, &name, (!changes.is_empty()).then_some(&changes[..]), |ui| {
                file.whole.iter().enumerate().for_each(|(at, whole)| paper(ui, sky, texts, &format!("{id}-{at}"), whole));
                for (at, piece) in file.pieces.iter().enumerate() {
                    if file.pieces.len() > 1 {
                        let fields = [("part", &*(at + 1).to_string()), ("total", &file.pieces.len().to_string())];
                        ui.label(RichText::new(texts.with("block_of_total", &fields)).font(look::text(13.0)).color(sky.muted));
                    }
                    show_changes(ui, sky, &format!("{id}-piece-{at}"), piece);
                }
            });
        }
    };
    if files.len() < 2 {
        return all(ui);
    }
    let changes: Vec<Changed> = files.iter().flat_map(|file| &file.pieces).flatten().cloned().collect();
    let whole = files.iter().map(|file| file.whole.len()).sum::<usize>() as i64;
    let mut name = texts.count("files_count", files.len() as i64);
    if whole > 0 {
        name = format!("{name}, {}", texts.count("complete_count", whole));
    }
    fold(ui, sky, id, &name, Some(&changes), all);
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
            "`" => TextFormat { font_id: look::code_inside(size - 1.5), color: sky.star, ..plain.clone() },
            "**" => TextFormat { font_id: look::strong(size), ..plain.clone() },
            _ => TextFormat { italics: true, ..plain.clone() },
        };
        job.append(&inside[..end], 0.0, format);
        rest = &inside[end + mark.len()..];
    }
    job.append(rest, 0.0, plain);
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_files_of_an_answer_are_set_apart_from_its_text() {
        let said = "Two files.\n\n### ARCHIVO: a.py\n```python\n# ARCHIVO: no\nx = 1\n```\n\n## Cambio: `b.py`\nAntes:\n```\none\ntwo\n```\n\
                    **Después:**\n```\none\n2\n```\nThat is all.";
        let split = proposed(said).unwrap();
        assert_eq!((split.before.as_str(), split.after.as_str()), ("Two files.", "That is all."));
        assert_eq!(split.files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>(), ["a.py", "b.py"]);
        assert_eq!(split.files[0].whole, ["# ARCHIVO: no\nx = 1"]);
        let signs: String = split.files[1].pieces[0].iter().map(|(sign, _)| *sign).collect();
        assert_eq!(signs, " -+");
        // Without its block, or inside of another, it is only text.
        assert!(proposed("## ARCHIVO: a.py\nIt has nothing.").is_none());
        assert!(proposed("```\n## ARCHIVO: a.py\n```\n").is_none() && proposed("## Files: a").is_none());
        assert!(proposed("## CAMBIO: a\nAntes:\n```\nx\n```\n").is_none());
    }

    #[test]
    fn a_diff_is_known_by_its_lines() {
        let signs = |language: &str, text: &str| {
            let lines: Vec<&str> = text.lines().collect();
            changes_of(language, &lines).map(|lines| lines.iter().map(|(sign, _)| *sign).collect::<String>())
        };
        assert_eq!(signs("diff", "--- a\n+++ b\n-x\n+y\n z").as_deref(), Some("  -+ "));
        assert_eq!(signs("", "@@ -1,2 +1 @@\n-x").as_deref(), Some(" -"));
        assert_eq!(signs("python", "-x"), None);
    }
}
