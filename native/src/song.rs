//! The music of a chat. Under the notes there is always a chord, which changes every few turns and comes home at the end. Each
//! voice has its height, and goes from one note of the chord to another, so whatever the chat is, its notes belong together.

use std::f32::consts::{FRAC_PI_2, TAU};

/// An answer that is heard.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    /// The line of its voice, from the top one down.
    pub line: usize,
    /// The turn that it belongs to.
    pub column: usize,
    /// How much it said, from 0 to 1: a long answer rings longer and fuller.
    pub size: f32,
}

/// What sounds under some turns.
struct Chord {
    /// The far choir, from its bass up, as MIDI notes. They are well apart, because low notes that are close sound muddy.
    choir: [u8; 4],
    /// What can be played over it, in any octave. No two of them are a semitone apart, which would sound rough.
    tones: [u8; 4],
}

/// In D major. The last one asks for the first one.
const CHORDS: [Chord; 8] = [
    Chord { choir: [38, 50, 57, 66], tones: [2, 4, 6, 9] },  // D with its ninth
    Chord { choir: [35, 47, 54, 62], tones: [11, 2, 6, 9] }, // B minor seventh
    Chord { choir: [43, 50, 59, 62], tones: [7, 9, 11, 2] }, // G with its ninth
    Chord { choir: [33, 45, 52, 62], tones: [9, 11, 2, 4] }, // A, suspended
    Chord { choir: [42, 49, 57, 64], tones: [6, 9, 1, 4] },  // F sharp minor seventh
    Chord { choir: [43, 50, 59, 67], tones: [7, 9, 11, 2] }, // G again, higher
    Chord { choir: [40, 47, 55, 62], tones: [4, 7, 11, 2] }, // E minor seventh
    Chord { choir: [33, 45, 52, 64], tones: [9, 11, 2, 4] }, // A, suspended
];
/// The turns that a chord lasts.
const BAR: usize = 4;
/// How a voice moves around its height, in semitones: it rises and comes back, as somebody who sings.
const PATH: [i32; 8] = [0, 4, 7, 12, 9, 5, 7, 2];
/// The rolled chord that ends a song, from the bottom up.
const LAST: [u8; 7] = [50, 57, 62, 66, 69, 76, 81];

const RATE: usize = 44_100;
/// How long the end takes to fade, in seconds.
const TAIL: f32 = 6.0;
/// The loudest sample of a song.
const PEAK: f32 = 0.5;

/// The time between two turns, in seconds. A long chat goes a little faster.
pub fn beat(columns: usize) -> f32 {
    (54.0 / columns.max(1) as f32).clamp(0.42, 0.72)
}

/// How many turns are heard.
pub fn columns(notes: &[Note]) -> usize {
    notes.iter().map(|note| note.column + 1).max().unwrap_or_default()
}

/// How long a song lasts, in seconds.
pub fn seconds(notes: &[Note]) -> f32 {
    let columns = columns(notes);
    if columns == 0 { 0.0 } else { columns as f32 * beat(columns) + TAIL }
}

/// The height of each note, in the same order.
fn heights(notes: &[Note]) -> Vec<u8> {
    let mut told: Vec<(usize, u8)> = Vec::new();
    for note in notes {
        let nth = notes[..told.len()].iter().filter(|one| one.line == note.line).count();
        let center = 76 - 5 * note.line.min(6) as i32 + PATH[nth % PATH.len()];
        let tones = CHORDS[note.column / BAR % CHORDS.len()].tones;
        let is_near = |height: u8| told.iter().any(|(column, other)| *column == note.column && other.abs_diff(height) < 3);
        let free = (45_u8..=90).filter(|height| tones.contains(&(height % 12)) && !is_near(*height));
        let height = free.min_by_key(|height| (i32::from(*height) - center).abs()).unwrap_or(62);
        told.push((note.column, height));
    }
    told.into_iter().map(|(_, height)| height).collect()
}

/// The music of some notes as a WAV, with the ones of a turn together. The last chord is always the one of home.
pub fn song(notes: &[Note]) -> Vec<u8> {
    let columns = columns(notes);
    let beat = beat(columns);
    let mut sound = Sound::new(seconds(notes));
    let end = columns as f32 * beat;
    for (bar, start) in (0..columns).step_by(BAR).enumerate() {
        let chord = &CHORDS[bar % CHORDS.len()];
        let start = start as f32 * beat;
        sound.pad(chord, start, (start + BAR as f32 * beat).min(end) - start);
    }
    let mut nth = 0;
    for (at, (note, height)) in notes.iter().zip(heights(notes)).enumerate() {
        nth = if at > 0 && notes[at - 1].column == note.column { nth + 1 } else { 0 };
        // The ones of a turn follow each other, as the strings of a harp. The first one of a chord is a little stronger.
        let start = note.column as f32 * beat + nth as f32 * 0.09;
        let strength = if note.column.is_multiple_of(BAR) { 0.95 } else { 0.75 };
        // Many together are fuller, and not louder.
        let together = notes.iter().filter(|other| other.column == note.column).count();
        let strength = strength / (together as f32).sqrt();
        let side = (note.line.min(6) as f32 / 4.0 - 0.5).clamp(-0.5, 0.5) * 1.2;
        sound.string(height, start, strength, note.size, side);
    }
    if columns > 0 {
        sound.pad(&CHORDS[0], end, 1.6);
        for (at, height) in LAST.into_iter().enumerate() {
            sound.string(height, end + at as f32 * 0.14, 0.36, 0.8, at as f32 / 6.0 - 0.5);
        }
    }
    sound.wav()
}

/// What is heard when somebody ends: three notes that open upwards from the height of each voice.
pub fn chime(lines: &[usize]) -> Vec<u8> {
    let mut sound = Sound::new(if lines.is_empty() { 0.0 } else { 3.2 + lines.len() as f32 * 0.2 });
    for (at, line) in lines.iter().enumerate() {
        let tones = CHORDS[0].tones;
        let mut height = 74 - 5 * (*line).min(6) as u8;
        for step in 0..3 {
            height = (height..).find(|height| tones.contains(&(height % 12))).unwrap_or(height);
            sound.string(height, at as f32 * 0.2 + step as f32 * 0.1, 0.8 - 0.15 * step as f32, 0.3, step as f32 * 0.3 - 0.3);
            height += 5;
        }
    }
    sound.wav()
}

fn tone(height: u8) -> f32 {
    440.0 * ((f32::from(height) - 69.0) / 12.0).exp2()
}

/// A pure tone, found by turning a point around a circle, which is much faster than a sine for each sample.
struct Turning {
    at: (f32, f32),
    step: (f32, f32),
}

impl Turning {
    fn new(tone: f32, phase: f32) -> Self {
        let turn = TAU * tone / RATE as f32;
        Turning { at: (phase.cos(), phase.sin()), step: (turn.cos(), turn.sin()) }
    }

    fn next(&mut self) -> f32 {
        let ((x, y), (cos, sin)) = (self.at, self.step);
        self.at = (x * cos - y * sin, x * sin + y * cos);
        y
    }
}

/// What is heard at each side, and how much of it goes to the hall.
struct Sound {
    near: Vec<[f32; 2]>,
    hall: Vec<[f32; 2]>,
}

impl Sound {
    fn new(seconds: f32) -> Self {
        let empty = vec![[0.0; 2]; (seconds * RATE as f32) as usize];
        Sound { near: empty.clone(), hall: empty }
    }

    fn part(&mut self, start: f32, seconds: f32) -> impl Iterator<Item = (&mut [f32; 2], &mut [f32; 2])> {
        let from = ((start * RATE as f32) as usize).min(self.near.len());
        let to = (from + (seconds * RATE as f32) as usize).min(self.near.len());
        self.near[from..to].iter_mut().zip(&mut self.hall[from..to])
    }

    /// A string of a celestial harp: it starts softly, and its high part goes out first.
    fn string(&mut self, height: u8, start: f32, strength: f32, size: f32, side: f32) {
        // The ear finds the high ones louder.
        let strength = strength * 0.2 * (1.0 - (f32::from(height) - 62.0) * 0.012);
        let life = (1.1 + size) * (1.0 - (f32::from(height) - 62.0) * 0.01);
        let [left, right] = [(1.0 - side) * FRAC_PI_2 / 2.0, (1.0 + side) * FRAC_PI_2 / 2.0].map(f32::sin);
        // How many times the tone, how loud and how short.
        for (times, loud, short) in [(1.0, 1.0, 1.0), (2.0, 0.28 + 0.2 * size, 1.7), (3.0, 0.1, 2.6), (4.0, 0.05, 3.6)] {
            let mut one = Turning::new(tone(height) * times, 0.0);
            let mut other = Turning::new(tone(height) * times * 1.0012, 1.0);
            let (mut now, fall) = (strength * loud, (-short / (life * RATE as f32)).exp());
            let whole = life * 5.0 / short;
            let samples = whole * RATE as f32;
            for (at, (near, hall)) in self.part(start, whole).enumerate() {
                let at = at as f32;
                let rise = (at / (0.012 * RATE as f32)).min(1.0);
                let ease = rise * rise * (3.0 - 2.0 * rise) * ((samples - at) / (0.05 * samples)).min(1.0);
                let (one, other) = (one.next() * now * ease, other.next() * now * ease * 0.5);
                let both = [(one + other) * left, (one - other) * right];
                for (at, sample) in both.into_iter().enumerate() {
                    near[at] += sample * 0.7;
                    hall[at] += sample * 0.6;
                }
                now *= fall;
            }
        }
    }

    /// The chord underneath, as a far choir. Each one goes out slowly while the next one comes in.
    fn pad(&mut self, chord: &Chord, start: f32, lasts: f32) {
        const COMES: f32 = 0.9;
        const GOES: f32 = 2.2;
        // An octave above everything, a breath of light.
        let light = (chord.choir[3] + 12, 0.012);
        let voices = chord.choir.into_iter().zip([0.05, 0.034, 0.03, 0.03]).chain([light]);
        for (at, (height, loud)) in voices.enumerate() {
            // Three that are almost the same are heard as many.
            for (away, side) in [(1.0, 0.5), (1.0023, 0.15), (0.9978, 0.85)] {
                for (times, part) in [(1.0, 1.0), (2.0, 0.22), (3.0, 0.07)] {
                    let phase = (at as f32 * 2.4 + side * 7.0) % TAU;
                    let mut wave = Turning::new(tone(height) * times * away, phase);
                    for (sample, (near, hall)) in self.part(start, lasts + GOES).enumerate() {
                        let now = sample as f32 / RATE as f32;
                        let ease = (now / COMES).min(1.0) * ((lasts + GOES - now) / GOES).clamp(0.0, 1.0);
                        let value = wave.next() * loud * part * ease * ease;
                        for (at, share) in [1.0 - side, side].into_iter().enumerate() {
                            near[at] += value * share * 0.6;
                            hall[at] += value * share * 0.5;
                        }
                    }
                }
            }
        }
    }

    /// A great hall: the sound goes around eight long ways, and loses its brightness at every turn.
    fn echo(&mut self) {
        const WAYS: [usize; 8] = [1_557, 1_867, 2_161, 2_473, 2_819, 3_167, 3_559, 3_923];
        const LASTS: f32 = 3.6;
        let mut ways = WAYS.map(|length| vec![0.0_f32; length]);
        let keeps = WAYS.map(|length| 10.0_f32.powf(-3.0 * length as f32 / (LASTS * RATE as f32)));
        let mut dull = [0.0_f32; 8];
        for (sample, (near, hall)) in self.near.iter_mut().zip(&self.hall).enumerate() {
            let mut heard = [0.0_f32; 8];
            for (at, way) in ways.iter().enumerate() {
                dull[at] += 0.42 * (way[sample % WAYS[at]] - dull[at]);
                heard[at] = dull[at] * keeps[at];
            }
            let shared = heard.iter().sum::<f32>() / 4.0;
            for (at, way) in ways.iter_mut().enumerate() {
                way[sample % WAYS[at]] = hall[at % 2] * 0.35 + heard[at] - shared;
            }
            near[0] += heard[0] - heard[2] + heard[4] - heard[6];
            near[1] += heard[1] - heard[3] + heard[5] - heard[7];
        }
    }

    fn wav(mut self) -> Vec<u8> {
        self.echo();
        let loudest = self.near.iter().flatten().fold(0.0_f32, |most, sample| most.max(sample.abs()));
        let gain = if loudest > 0.0 { PEAK / loudest } else { 0.0 };
        let (whole, fade) = (self.near.len(), 1.5 * RATE as f32);
        let data = whole as u32 * 4;
        let mut wav = Vec::with_capacity(44 + data as usize);
        wav.extend(b"RIFF");
        wav.extend((36 + data).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16_u32.to_le_bytes());
        // Plain samples, in two channels.
        wav.extend(1_u16.to_le_bytes());
        wav.extend(2_u16.to_le_bytes());
        wav.extend((RATE as u32).to_le_bytes());
        wav.extend((RATE as u32 * 4).to_le_bytes());
        wav.extend(4_u16.to_le_bytes());
        wav.extend(16_u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(data.to_le_bytes());
        for (at, both) in self.near.iter().enumerate() {
            let left = ((whole - at) as f32 / fade).min(1.0);
            for sample in both {
                wav.extend(((sample * gain * left * left * f32::from(i16::MAX)) as i16).to_le_bytes());
            }
        }
        wav
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(lines: &[&[usize]]) -> Vec<Note> {
        let column =
            |(column, lines): (usize, &&[usize])| lines.iter().map(move |line| Note { line: *line, column, size: 0.5 }).collect::<Vec<_>>();
        lines.iter().enumerate().flat_map(column).collect()
    }

    #[test]
    fn a_song_is_a_whole_wav_that_is_not_too_loud() {
        for wav in [song(&chat(&[&[0, 3], &[1]])), chime(&[2, 9])] {
            let size = |at: usize| u32::from_le_bytes(wav[at..at + 4].try_into().unwrap()) as usize;
            assert_eq!((&wav[..4], size(4) + 8, size(40) + 44), (&b"RIFF"[..], wav.len(), wav.len()));
            let samples: Vec<i16> = wav[44..].chunks(2).map(|two| i16::from_le_bytes([two[0], two[1]])).collect();
            let loudest = samples.iter().map(|sample| sample.unsigned_abs()).max().unwrap();
            assert!((10_000..20_000).contains(&loudest), "{loudest}");
            // It neither clicks at the start nor at the end.
            assert!(samples[0].abs() < 50 && samples.last().unwrap().abs() < 50);
        }
        assert_eq!((song(&[]).len(), chime(&[]).len()), (44, 44));
    }

    #[test]
    fn the_notes_belong_to_their_chord() {
        for chord in &CHORDS {
            let apart = |one: u8, other: u8| (one + 12 - other) % 12;
            assert!(chord.tones.iter().all(|one| chord.tones.iter().all(|other| ![1, 11].contains(&apart(*one, *other)))));
            assert!(chord.choir.iter().all(|height| chord.tones.contains(&(height % 12))));
            assert!(chord.choir.windows(2).all(|two| two[1] - two[0] > 2));
        }
        let lines: Vec<&[usize]> = [&[2][..], &[2], &[0, 1, 2, 3, 4], &[4], &[2, 2, 2], &[0]].into_iter().cycle().take(90).collect();
        let notes = chat(&lines);
        let heights = heights(&notes);
        for (note, height) in notes.iter().zip(&heights) {
            assert!(CHORDS[note.column / BAR % 8].tones.contains(&(height % 12)));
        }
        for (at, note) in notes.iter().enumerate() {
            let same = |other: usize| notes[other].column == note.column;
            assert!((0..at).filter(|other| same(*other)).all(|other| heights[other].abs_diff(heights[at]) > 2));
        }
    }

    #[test]
    fn a_voice_alone_sings_and_does_not_repeat_itself() {
        let heights = heights(&chat(&[&[2_usize][..]; 16]));
        let repeated = heights.windows(2).filter(|two| two[0] == two[1]).count();
        assert!(repeated <= 2, "{heights:?}");
        // The highest line is above the lowest one.
        let both = super::heights(&chat(&[&[0, 4]]));
        assert!(both[0] > both[1] + 7, "{both:?}");
    }

    #[test]
    fn a_long_chat_goes_faster() {
        assert!(beat(1) > beat(100) && beat(100) > beat(200) && seconds(&[]) == 0.0);
        let notes = chat(&[&[2_usize][..]; 3]);
        assert!((seconds(&notes) - (song(&notes).len() - 44) as f32 / (RATE * 4) as f32).abs() < 0.01);
    }
}
