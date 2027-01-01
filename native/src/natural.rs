//! Voices that sound like a person. A model on this computer makes them, so nothing that is read leaves it and no quota is spent.
//! The model is not part of Chorastra: it is downloaded when somebody wants it, and without it the voices of the system read.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::kit::{ENGINE, Kit, MODEL, Part};
use crate::send::process::without_window;

/// The engine and the model.
pub const KIT: Kit = Kit {
    folder: "voices",
    parts: &[
        Part { files: &["sherpa-onnx-offline-tts.exe", "onnxruntime.dll"], ..ENGINE },
        Part {
            name: "model.tar.bz2",
            url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/sherpa-onnx-supertonic-3-tts-int8-2026-05-11.tar.bz2",
            bytes: 128_774_318,
            sha256: "82fa96f91c4ef8abaae3a14a3f4153facf88bed821d1f7331cec2700f432c427",
            inside: ("sherpa-onnx-supertonic-3-tts-int8-2026-05-11", 1),
            files: &[
                "duration_predictor.int8.onnx",
                "text_encoder.int8.onnx",
                "vector_estimator.int8.onnx",
                "vocoder.int8.onnx",
                "tts.json",
                "unicode_indexer.bin",
                "voice.bin",
                "LICENSE",
                "README.md",
            ],
            to: MODEL,
        },
    ],
    needs: 166_200_000,
};

/// The voice of each line: low and high ones take turns, so that two AIs are not mistaken for each other.
const VOICES: [usize; 7] = [8, 3, 6, 4, 5, 1, 9];
/// How well it is made. Fewer are faster, and lose a word now and then.
const STEPS: usize = 8;

/// How much of it is here while it is on its way, from 0 to 1.
static FETCHING: Mutex<Option<f32>> = Mutex::new(None);
static IS_LEFT: AtomicBool = AtomicBool::new(false);

pub fn fetching() -> Option<f32> {
    *FETCHING.lock().unwrap_or_else(|lock| lock.into_inner())
}

fn set(share: Option<f32>) {
    *FETCHING.lock().unwrap_or_else(|lock| lock.into_inner()) = share;
}

/// Leave the download. What is already here is kept for another time.
pub fn cancel() {
    IS_LEFT.store(true, Ordering::SeqCst);
}

/// Bring the model. It gives false when the user leaves it, or when it is already on its way.
pub fn fetch(home: &Path) -> Result<bool, &'static str> {
    {
        let mut share = FETCHING.lock().unwrap_or_else(|lock| lock.into_inner());
        if share.is_some() {
            return Ok(false);
        }
        *share = Some(0.0);
    }
    IS_LEFT.store(false, Ordering::SeqCst);
    let done = KIT.fetch(home, &|share| set(Some(share)), &|| IS_LEFT.load(Ordering::SeqCst));
    set(None);
    done
}

/// Some words as a WAV, with the voice of a line.
pub fn say(home: &Path, text: &str, language: &str, line: usize) -> io::Result<Vec<u8>> {
    static NUMBER: AtomicU64 = AtomicU64::new(0);
    let text = told(text).ok_or(io::ErrorKind::InvalidInput)?;
    // The engine does not know every letter that the name of a folder may have, so it works inside its own.
    let place = KIT.place(home);
    let name = format!("said-{}-{}.wav", std::process::id(), NUMBER.fetch_add(1, Ordering::Relaxed));
    let threads = std::thread::available_parallelism().map_or(2, |count| (count.get() / 2).clamp(1, 4));
    let mut command = Command::new(place.join("sherpa-onnx-offline-tts.exe"));
    without_window(&mut command);
    for part in ["duration-predictor", "text-encoder", "vector-estimator", "vocoder"] {
        command.arg(format!("--supertonic-{part}={MODEL}/{}.int8.onnx", part.replace('-', "_")));
    }
    for (part, file) in [("tts-json", "tts.json"), ("unicode-indexer", "unicode_indexer.bin"), ("voice-style", "voice.bin")] {
        command.arg(format!("--supertonic-{part}={MODEL}/{file}"));
    }
    let voice = VOICES[line % VOICES.len()];
    command.args([format!("--lang={language}"), format!("--sid={voice}"), format!("--num-steps={STEPS}")]);
    command.args([format!("--num-threads={threads}"), format!("--output-filename={name}"), "--".into()]).arg(text);
    let done = command.current_dir(&place).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    let wav = fs::read(place.join(&name));
    let _ = fs::remove_file(place.join(&name));
    wav.ok()
        .filter(|wav| done.is_ok_and(|done| done.success()) && wav.starts_with(b"RIFF"))
        .ok_or_else(|| io::Error::other("it was not said"))
}

/// A text as it has to be given for the engine to read it in UTF-8. Windows gives it to a program of this kind in the letters of the
/// country of the computer, and there an `ñ` would be another letter. Nothing, where those letters cannot carry it.
#[cfg(windows)]
fn told(text: &str) -> Option<OsString> {
    use std::os::windows::ffi::OsStringExt as _;

    use windows::Win32::Globalization::{CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar, WideCharToMultiByte};
    use windows::core::PCSTR;

    let mut wide = vec![0; text.len()];
    // SAFETY: both functions only write inside the buffers that they are given, and say how much.
    let size = unsafe { MultiByteToWideChar(CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), text.as_bytes(), Some(&mut wide)) };
    wide.truncate(usize::try_from(size).ok()?);
    let mut back = vec![0; text.len() * 2 + 2];
    // SAFETY: as above.
    let size = unsafe { WideCharToMultiByte(CP_ACP, 0, &wide, Some(&mut back), PCSTR::null(), None) };
    back.truncate(usize::try_from(size).ok()?);
    (back == text.as_bytes()).then(|| OsString::from_wide(&wide))
}

#[cfg(not(windows))]
fn told(text: &str) -> Option<OsString> {
    Some(text.into())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn every_letter_reaches_the_engine() {
        for text in ["Mañana, ¿quién?", "“Ágil” — Íñigo…", "plain"] {
            assert!(told(text).is_some_and(|told| !told.is_empty()), "{text}");
        }
    }

    /// `CHORASTRA_VOICES` is a folder with both parts. It does not play anything.
    #[test]
    #[ignore = "it needs the model"]
    fn it_is_brought_here_and_speaks() {
        let Some(from) = std::env::var_os("CHORASTRA_VOICES").map(PathBuf::from) else { return };
        let home = std::env::temp_dir().join(format!("chorastra-voices-ñ-{}", std::process::id()));
        fs::create_dir_all(home.join("voices.new")).unwrap();
        for part in KIT.parts {
            fs::copy(from.join(part.name), home.join("voices.new").join(part.name)).unwrap();
        }
        assert_eq!((KIT.is_ready(&home), fetch(&home), KIT.is_ready(&home), fetching()), (false, Ok(true), true, None));
        let text = "--Mañana añade un límite y prueba otra vez.";
        let all: Vec<Vec<u8>> = (0..VOICES.len()).map(|line| say(&home, text, "es", line).unwrap()).collect();
        for (at, wav) in all.iter().enumerate() {
            let seconds = crate::voice::seconds(wav);
            assert!((1.5..6.0).contains(&seconds), "{seconds}");
            assert!(!all[..at].contains(wav), "two of them sound the same");
        }
        if let Some(to) = std::env::var_os("CHORASTRA_VOICES_TO") {
            all.iter().enumerate().for_each(|(at, wav)| fs::write(Path::new(&to).join(format!("line{at}.wav")), wav).unwrap());
        }
        assert_eq!(fs::read_dir(KIT.place(&home)).unwrap().count(), 3, "what was said is not kept");
        assert_eq!(KIT.forget(&home), Ok(()));
        fs::remove_dir_all(&home).unwrap();
    }
}
