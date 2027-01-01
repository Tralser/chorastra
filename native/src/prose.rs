//! The text of an answer: headings, lists, quotes and code, with bold, italics and code inside a line.

use std::ops::Range;
use std::sync::Arc;

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    Align, Button, CollapsingHeader, CursorIcon, Frame, Id, Label, Layout, Margin, OpenUrl, Rect, RichText, Rounding, ScrollArea, Sense,
    Stroke, TextWrapMode, Ui, UiBuilder, WidgetInfo, WidgetType, vec2,
};

use crate::browser::is_web;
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
        if let Some(columns) = columns(bare, lines.clone().next()) {
            lines.next();
            let count = lines.clone().take_while(|line| line.trim_start().starts_with('|')).count();
            let rows: Vec<Vec<String>> = lines.by_ref().take(count).map(split_cells).collect();
            blocks += 1;
            show_table(ui, sky, &columns, &rows);
            continue;
        }
        let level = bare.bytes().take_while(|byte| *byte == b'#').count();
        if (1..=6).contains(&level) && bare.as_bytes().get(level) == Some(&b' ') {
            ui.add_space(6.0);
            write(ui, if level < 3 { title(sky, bare[level..].trim()).into() } else { inline(sky, bare[level..].trim(), 17.0, true) });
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

/// The cells of a row of a table. A bar after a backslash is part of the text.
fn split_cells(row: &str) -> Vec<String> {
    let row = row.trim();
    let row = row.strip_prefix('|').unwrap_or(row);
    let (mut out, mut cell, mut letters) = (Vec::new(), String::new(), row.chars().peekable());
    while let Some(letter) = letters.next() {
        match letter {
            '\\' if letters.peek() == Some(&'|') => cell.extend(letters.next()),
            '|' => out.push(std::mem::take(&mut cell).trim().to_owned()),
            _ => cell.push(letter),
        }
    }
    if !cell.trim().is_empty() {
        out.push(cell.trim().to_owned());
    }
    out
}

/// The names of the columns, when a line begins a table: the next one only has the marks that set them apart.
fn columns(line: &str, next: Option<&str>) -> Option<Vec<String>> {
    let marks = split_cells(next.filter(|next| line.starts_with('|') && next.trim_start().starts_with('|'))?);
    let is_mark = |cell: &String| cell.contains('-') && cell.chars().all(|letter| "-: ".contains(letter));
    let names = split_cells(line);
    (!marks.is_empty() && marks.iter().all(is_mark) && names.len() == marks.len()).then_some(names)
}

/// How wide each column is. The ones that fit in an equal share keep their width, and the others share the rest.
fn widths(natural: &[f32], room: f32) -> Vec<f32> {
    let (mut out, mut room) = (natural.to_vec(), room);
    let mut waiting: Vec<usize> = (0..natural.len()).collect();
    while !waiting.is_empty() {
        let share = (room / waiting.len() as f32).max(40.0);
        let (fit, long): (Vec<usize>, Vec<usize>) = waiting.iter().partition(|at| natural[**at] <= share);
        if fit.is_empty() {
            long.iter().for_each(|at| out[*at] = share);
            break;
        }
        room -= fit.iter().map(|at| natural[*at]).sum::<f32>();
        waiting = long;
    }
    out
}

fn show_table(ui: &mut Ui, sky: &Sky, names: &[String], rows: &[Vec<String>]) {
    const GAP: f32 = 22.0;
    let cell = |said: &str, is_name: bool| inline(sky, said, SIZE - 1.0, is_name);
    let wide = |ui: &Ui, said: &str, is_name: bool| ui.fonts(|fonts| fonts.layout_job(cell(said, is_name).job)).size().x + 2.0;
    let natural: Vec<f32> = (0..names.len())
        .map(|at| rows.iter().filter_map(|row| row.get(at)).map(|said| wide(ui, said, false)).fold(wide(ui, &names[at], true), f32::max))
        .collect();
    let widths = widths(&natural, ui.available_width() - GAP * (names.len() - 1) as f32);
    let whole = widths.iter().sum::<f32>() + GAP * (names.len() - 1) as f32;
    let row = |ui: &mut Ui, cells: &[String], is_name: bool| {
        let shown = ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for (at, width) in widths.iter().enumerate() {
                ui.vertical(|ui| {
                    ui.set_width(*width);
                    write(ui, cell(cells.get(at).map_or("", String::as_str), is_name));
                });
            }
        });
        let place = shown.response.rect;
        let line = Stroke::new(1.0_f32, sky.line(if is_name { 0.35 } else { 0.12 }));
        ui.painter().hline(place.left()..=place.left() + whole, place.bottom() + 2.0, line);
        ui.add_space(2.0);
    };
    ui.add_space(4.0);
    row(ui, names, true);
    rows.iter().for_each(|cells| row(ui, cells, false));
    ui.add_space(6.0);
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

/// A line of text, and the addresses of some of its letters.
struct Line {
    job: LayoutJob,
    links: Vec<(Range<usize>, String)>,
}

impl From<LayoutJob> for Line {
    fn from(job: LayoutJob) -> Self {
        Self { job, links: Vec::new() }
    }
}

fn write(ui: &mut Ui, line: impl Into<Line>) {
    let Line { mut job, links } = line.into();
    job.wrap.max_width = ui.available_width();
    // A card gives its whole width to what it holds, and a label would spread the words of each row over it.
    job.justify = false;
    let galley = ui.fonts(|fonts| fonts.layout_job(job));
    let whole = ui.add(Label::new(Arc::clone(&galley)).selectable(true));
    let corner = whole.rect.min.to_vec2();
    for (n, (letters, address)) in links.iter().enumerate() {
        let mut start = 0;
        for (at, row) in galley.rows.iter().enumerate() {
            let count = row.char_count_excluding_newline();
            let inside = letters.start.max(start) - start..letters.end.min(start + count).max(start) - start;
            start += count + usize::from(row.ends_with_newline);
            if inside.is_empty() {
                continue;
            }
            let ends = row.x_offset(inside.start)..=row.x_offset(inside.end);
            let link =
                ui.interact(Rect::from_x_y_ranges(ends, row.rect.y_range()).translate(corner), whole.id.with((n, at)), Sense::click());
            link.widget_info(|| WidgetInfo::labeled(WidgetType::Link, true, address));
            if link.has_focus() {
                ui.painter().rect_stroke(link.rect.expand(1.0), Rounding::same(3.0), Stroke::new(1.5_f32, ui.visuals().hyperlink_color));
            }
            // Where it leads is seen before it is opened.
            if link.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(address).clicked() {
                ui.ctx().open_url(OpenUrl::same_tab(address));
            }
        }
    }
}

/// A link inside a line: where it begins and ends, what is read, and its address.
struct Link<'a> {
    whole: Range<usize>,
    said: &'a str,
    address: &'a str,
}

/// The first link of a text, written as `[words](address)`, `<address>` or the address alone. Only those of the web are links.
fn next_link(text: &str) -> Option<Link<'_>> {
    text.match_indices(['[', '<', 'h', 'H']).find_map(|(at, mark)| {
        let rest = &text[at..];
        match mark {
            "[" => {
                let middle = rest.find("](")?;
                let said = &rest[1..middle];
                let inside = &rest[middle + 2..];
                let mut deep = 0;
                let end = inside.find(|letter| {
                    deep += i32::from(letter == '(') - i32::from(letter == ')');
                    deep < 0
                })?;
                let address = inside[..end].split_whitespace().next()?.trim_matches(['<', '>']);
                let is_link = is_web(address) && !said.is_empty() && !said.contains('[');
                is_link.then_some(Link { whole: at..at + middle + 3 + end, said, address })
            }
            "<" => {
                let address = &rest[1..rest.find('>')?];
                let is_link = is_web(address) && !address.contains(char::is_whitespace);
                is_link.then_some(Link { whole: at..at + address.len() + 2, said: address, address })
            }
            _ => {
                let is_inside = text[..at].ends_with(char::is_alphanumeric);
                let long = rest.find(|letter: char| letter.is_whitespace() || "<>\"`*|".contains(letter)).unwrap_or(rest.len());
                let mut address = rest[..long].trim_end_matches(['.', ',', ';', ':', '!', '?', '\'', '…']);
                while address.ends_with(')') && address.matches(')').count() > address.matches('(').count() {
                    address = address[..address.len() - 1].trim_end_matches(['.', ',', ';', ':', '!', '?', '\'']);
                }
                (!is_inside && is_web(address)).then_some(Link { whole: at..at + address.len(), said: address, address })
            }
        }
    })
}

impl Line {
    /// Add some words, with what they link to.
    fn add(&mut self, sky: &Sky, words: &str, format: &TextFormat) {
        let mut rest = words;
        while let Some(link) = next_link(rest) {
            self.job.append(&rest[..link.whole.start], 0.0, format.clone());
            self.link(sky, &link, format);
            rest = &rest[link.whole.end..];
        }
        self.job.append(rest, 0.0, format.clone());
    }

    fn link(&mut self, sky: &Sky, link: &Link, format: &TextFormat) {
        let start = self.job.text.chars().count();
        let format = TextFormat { color: sky.star, underline: Stroke::new(1.0_f32, sky.star), ..format.clone() };
        self.job.append(&link.said.replace(['*', '`'], ""), 0.0, format);
        self.links.push((start..self.job.text.chars().count(), link.address.to_owned()));
    }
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
    let corner = Rect::from_min_max(place.left_top() + vec2(0.0, 6.0), place.right_bottom() + vec2(-8.0, 0.0));
    let mark = Id::new((id, "copied"));
    let is_near = ui.rect_contains_pointer(place);
    let now = ui.input(|input| input.time);
    let is_copied = ui.data(|data| data.get_temp::<f64>(mark)).is_some_and(|at| now - at < 1.5);
    let label = RichText::new(texts.get(if is_copied { "copied_code" } else { "copy_code" })).font(look::text(12.5));
    let color = if is_near || is_copied { sky.muted } else { sky.faint };
    // It is over the code and takes no place, or what follows would begin under it.
    let mut over = ui.new_child(UiBuilder::new().max_rect(corner).layout(Layout::right_to_left(Align::Min)));
    let copy = Button::new(label.color(color)).fill(sky.well).stroke(Stroke::NONE).wrap_mode(TextWrapMode::Extend);
    let copy = over.add(copy);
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
fn inline(sky: &Sky, line: &str, size: f32, heading: bool) -> Line {
    let plain = TextFormat {
        line_height: Some(size * 1.5),
        ..TextFormat::simple(if heading { look::strong(size) } else { look::text(size) }, sky.ink)
    };
    let (mut rest, mut line) = (line, Line::from(LayoutJob::default()));
    while !rest.is_empty() {
        let next =
            ["`", "**", "*"].iter().filter_map(|mark| rest.find(mark).map(|at| (at, *mark))).min_by_key(|(at, mark)| (*at, 3 - mark.len()));
        // An address may have marks inside, and they are its own.
        if let Some(link) = next_link(rest).filter(|link| next.is_none_or(|(at, _)| link.whole.start < at)) {
            line.job.append(&rest[..link.whole.start], 0.0, plain.clone());
            line.link(sky, &link, &plain);
            rest = &rest[link.whole.end..];
            continue;
        }
        let Some((at, mark)) = next else { break };
        let inside = &rest[at + mark.len()..];
        let end = inside.find(mark).filter(|end| *end > 0 && (mark == "`" || !inside.starts_with(' ') && !inside[..*end].ends_with(' ')));
        let Some(end) = end else {
            line.job.append(&rest[..at + mark.len()], 0.0, plain.clone());
            rest = inside;
            continue;
        };
        line.job.append(&rest[..at], 0.0, plain.clone());
        let code = TextFormat { font_id: look::code_inside(size - 1.5), color: sky.star, ..plain.clone() };
        let format = match mark {
            "`" => code.clone(),
            "**" => TextFormat { font_id: look::strong(size), ..plain.clone() },
            _ => TextFormat { italics: true, ..plain.clone() },
        };
        if mark == "`" {
            line.job.append(&inside[..end], 0.0, format);
        } else if inside[..end].matches('`').count() % 2 == 0 {
            // There may be code in what is strong.
            for (at, part) in inside[..end].split('`').enumerate() {
                if at % 2 == 1 { line.job.append(part, 0.0, code.clone()) } else { line.add(sky, part, &format) }
            }
        } else {
            line.add(sky, &inside[..end], &format);
        }
        rest = &inside[end + mark.len()..];
    }
    line.job.append(rest, 0.0, plain);
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_links_of_a_line_are_only_those_of_the_web() {
        let sky = &look::SKIES[0];
        let of = |said: &str| {
            let Line { job, links } = inline(sky, said, SIZE, false);
            let letters: Vec<char> = job.text.chars().collect();
            let links: Vec<(String, String)> = links.into_iter().map(|(at, to)| (letters[at].iter().collect(), to)).collect();
            (job.text, links)
        };
        let link = |said: &str, to: &str| (said.to_owned(), to.to_owned());
        let (text, links) = of("Ñandú: see [the **guide**](https://a.org/b_(c)) or **https://b.org/x.** End");
        assert_eq!(text, "Ñandú: see the guide or https://b.org/x. End");
        assert_eq!(links, [link("the guide", "https://a.org/b_(c)"), link("https://b.org/x", "https://b.org/x")]);
        assert_eq!(
            of("(<https://a.org>, http://b.org/c).").1,
            [link("https://a.org", "https://a.org"), link("http://b.org/c", "http://b.org/c")]
        );
        for said in ["[a](file:///C:/x)", "[a](javascript:x)", "`https://a.org`", "xhttps://a.org", "[a] (https:)", "[](https://)"] {
            assert_eq!(of(said).1, [], "{said}");
        }
    }

    #[test]
    fn what_follows_a_code_begins_under_it() {
        let ctx = eframe::egui::Context::default();
        look::letters(&ctx);
        let code = "one\n".repeat(20);
        for _ in 0..2 {
            let _ = ctx.run(Default::default(), |ctx| {
                eframe::egui::CentralPanel::default().show(ctx, |ui| {
                    let top = ui.cursor().top();
                    paper(ui, &look::SKIES[0], Texts::of("es"), "code", &code);
                    assert!(ui.cursor().top() > top + 20.0 * 13.5, "{} {top}", ui.cursor().top());
                });
            });
        }
    }

    #[test]
    fn a_table_is_told_by_its_marks() {
        let of = |line: &str, next: &str| columns(line, Some(next));
        assert_eq!(of("| Part | State |", "|---|:-:|"), Some(vec!["Part".into(), "State".into()]));
        assert_eq!((of("| a | b |", "| c | d |"), of("a | b", "|---|---|"), of("| a |", "|---|---|")), (None, None, None));
        assert_eq!(split_cells("| `a\\|b` |  | c |"), ["`a|b`", "", "c"]);
        assert_eq!(widths(&[50.0, 60.0], 400.0), [50.0, 60.0]);
        assert_eq!(widths(&[50.0, 900.0, 300.0], 450.0), [50.0, 200.0, 200.0]);
        let sky = &look::SKIES[0];
        assert_eq!(inline(sky, "As **`a.zip` now**.", SIZE, false).job.text, "As a.zip now.");
    }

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
