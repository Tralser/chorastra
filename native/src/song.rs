//! The sound of the notes. Each line of the score has its tone, of a scale where any chord sounds well.

use std::f32::consts::TAU;

/// From the top line down.
const TONES: [f32; 8] = [659.26, 587.33, 493.88, 440.0, 392.0, 329.63, 293.66, 246.94];
const RATE: usize = 22_050;
/// How long a note is heard, in seconds.
const LENGTH: f32 = 1.2;
const LOUDEST: f32 = 0.16;

/// The sound of some notes, each one with its line and the second when it starts, as a WAV.
pub fn song(notes: &[(usize, f32)]) -> Vec<u8> {
    let end = notes.iter().map(|(_, at)| at + LENGTH).fold(0.0, f32::max);
    let mut wave = vec![0.0_f32; (end * RATE as f32) as usize];
    for (line, start) in notes {
        let tone = TONES[line % TONES.len()];
        for (at, sample) in wave[(start * RATE as f32) as usize..].iter_mut().take((LENGTH * RATE as f32) as usize).enumerate() {
            *sample += note(tone, at as f32 / RATE as f32);
        }
    }
    let data = wave.len() as u32 * 2;
    let mut wav = Vec::with_capacity(44 + data as usize);
    wav.extend(b"RIFF");
    wav.extend((36 + data).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16_u32.to_le_bytes());
    // Plain samples, in one channel.
    wav.extend(1_u16.to_le_bytes());
    wav.extend(1_u16.to_le_bytes());
    wav.extend((RATE as u32).to_le_bytes());
    wav.extend((RATE as u32 * 2).to_le_bytes());
    wav.extend(2_u16.to_le_bytes());
    wav.extend(16_u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(data.to_le_bytes());
    for sample in wave {
        wav.extend(((sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16).to_le_bytes());
    }
    wav
}

/// One tone and its octave, with a gentle start and a long end.
fn note(tone: f32, at: f32) -> f32 {
    let strength = if at < 0.03 { at / 0.03 } else { (-(at - 0.03) * 5.1).exp() };
    let turn = (tone * at).fract();
    let triangle = 1.0 - 4.0 * (turn - 0.5).abs();
    // The last instant fades, so that it does not click.
    let fade = ((LENGTH - at) / 0.05).clamp(0.0, 1.0);
    LOUDEST * strength * fade * (triangle + 0.7 * (TAU * tone * 2.0 * at).sin())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_song_is_a_whole_wav_that_is_not_too_loud() {
        let wav = song(&[(0, 0.0), (3, 0.0), (9, 0.33)]);
        let size = |at: usize| u32::from_le_bytes(wav[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!((&wav[..4], size(4) + 8, size(40) + 44), (&b"RIFF"[..], wav.len(), wav.len()));
        let samples: Vec<i16> = wav[44..].chunks(2).map(|two| i16::from_le_bytes([two[0], two[1]])).collect();
        let loudest = samples.iter().map(|sample| sample.unsigned_abs()).max().unwrap();
        assert!((5_000..i16::MAX as u16).contains(&loudest), "{loudest}");
        assert!(samples.last().unwrap().abs() < 200);
        assert_eq!(song(&[]).len(), 44);
    }
}
