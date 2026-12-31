//! Candara and Gabriola write their figures in the old style, each one with its height. Quotas and tables need them all alike, and
//! the fonts have them too: the letters are the same, and only the figures point to the other drawings.

use eframe::egui::ahash::HashMap;
use ttf_parser::opentype_layout::LayoutTable;
use ttf_parser::{Face, GlyphId, Tag, gsub::SingleSubstitution, gsub::SubstitutionSubtable};

/// The font with its figures all of the same height and width, or as it was when it has no others.
pub fn even(font: Vec<u8>) -> Vec<u8> {
    remapped(&font).unwrap_or(font)
}

fn remapped(font: &[u8]) -> Option<Vec<u8>> {
    let face = Face::parse(font, 0).ok()?;
    let mut glyphs: HashMap<u32, u16> = HashMap::default();
    for table in face.tables().cmap?.subtables.into_iter().filter(|table| table.is_unicode()) {
        table.codepoints(|letter| {
            if let Some(glyph) = table.glyph_index(letter) {
                glyphs.entry(letter).or_insert(glyph.0);
            }
        });
    }
    let shapes = face.tables().gsub?;
    let mut is_changed = false;
    for figure in u32::from(b'0')..=u32::from(b'9') {
        let glyph = glyphs.get_mut(&figure)?;
        for style in [b"lnum", b"tnum"] {
            if let Some(other) = instead(&shapes, Tag::from_bytes(style), GlyphId(*glyph)) {
                (*glyph, is_changed) = (other.0, true);
            }
        }
    }
    is_changed.then(|| with_letters(font, glyphs)).flatten()
}

/// What a style of the font draws in the place of a glyph.
fn instead(shapes: &LayoutTable, style: Tag, glyph: GlyphId) -> Option<GlyphId> {
    let lookups = shapes.features.into_iter().filter(|feature| feature.tag == style).flat_map(|feature| feature.lookup_indices);
    let subtables = lookups.filter_map(|at| shapes.lookups.get(at)).flat_map(|lookup| lookup.subtables.into_iter::<SubstitutionSubtable>());
    subtables.into_iter().find_map(|subtable| match subtable {
        SubstitutionSubtable::Single(SingleSubstitution::Format1 { coverage, delta }) => {
            coverage.get(glyph).map(|_| GlyphId(glyph.0.wrapping_add_signed(delta)))
        }
        SubstitutionSubtable::Single(SingleSubstitution::Format2 { coverage, substitutes }) => substitutes.get(coverage.get(glyph)?),
        _ => None,
    })
}

/// The same font with another table of letters, that is written after the rest.
fn with_letters(font: &[u8], glyphs: HashMap<u32, u16>) -> Option<Vec<u8>> {
    let mut glyphs: Vec<(u32, u16)> = glyphs.into_iter().collect();
    glyphs.sort_unstable();
    let mut groups: Vec<[u32; 3]> = Vec::new();
    for (letter, glyph) in glyphs {
        match groups.last_mut() {
            Some([from, to, first]) if *to + 1 == letter && *first + (letter - *from) == u32::from(glyph) => *to = letter,
            _ => groups.push([letter, letter, u32::from(glyph)]),
        }
    }
    let count = u32::try_from(groups.len()).ok()?;
    let mut table: Vec<u8> = Vec::new();
    // One table for all of Unicode, in the form that lists groups of letters.
    table.extend([0_u16, 1, 3, 10].iter().flat_map(|part| part.to_be_bytes()));
    table.extend(12_u32.to_be_bytes());
    table.extend([12_u16, 0].iter().flat_map(|part| part.to_be_bytes()));
    table.extend([16 + 12 * count, 0, count].iter().flat_map(|part| part.to_be_bytes()));
    table.extend(groups.iter().flatten().flat_map(|part| part.to_be_bytes()));

    let mut out = font.to_vec();
    out.resize(out.len().next_multiple_of(4), 0);
    let tables = usize::from(u16::from_be_bytes([*font.get(4)?, *font.get(5)?]));
    let record = (0..tables).map(|at| 12 + at * 16).find(|at| font.get(*at..at + 4) == Some(b"cmap"))?;
    let (place, length) = (u32::try_from(out.len()).ok()?, u32::try_from(table.len()).ok()?);
    out[record + 8..record + 12].copy_from_slice(&place.to_be_bytes());
    out[record + 12..record + 16].copy_from_slice(&length.to_be_bytes());
    out.extend(table);
    Some(out)
}

#[cfg(all(test, windows))]
mod tests {
    use super::{Face, even};

    #[test]
    fn the_figures_are_alike_and_the_letters_stay() {
        for name in ["Candara.ttf", "Candarab.ttf", "Gabriola.ttf"] {
            let Ok(font) = std::fs::read(std::path::Path::new(r"C:\Windows\Fonts").join(name)) else { continue };
            let other = even(font.clone());
            let (before, after) = (Face::parse(&font, 0).unwrap(), Face::parse(&other, 0).unwrap());
            for letter in "aZñ€ä%—.".chars() {
                assert_eq!(before.glyph_index(letter), after.glyph_index(letter), "{name} {letter}");
            }
            let height = |face: &Face, figure| face.glyph_bounding_box(face.glyph_index(figure).unwrap()).unwrap();
            let tops: Vec<i16> = ('0'..='9').map(|figure| height(&after, figure).y_max).collect();
            let spread = |tops: &[i16]| tops.iter().max().unwrap() - tops.iter().min().unwrap();
            let old: Vec<i16> = ('0'..='9').map(|figure| height(&before, figure).y_max).collect();
            assert!(spread(&tops) * 4 < spread(&old), "{name}: {old:?} {tops:?}");
        }
    }

    #[test]
    fn what_is_not_a_font_stays_as_it_was() {
        assert_eq!(even(b"not a font".to_vec()), b"not a font");
    }
}
