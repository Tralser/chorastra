//! Answers that are heard. The voices are those of the system, or better ones that the user can bring to this computer, so nothing
//! leaves it. Each AI has its own, as in a chorus.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::natural;
use crate::text::{first, length};

/// Elsewhere there are no voices yet.
pub const HAS_VOICES: bool = cfg!(windows);

/// How much is said at once. A long sentence waits more for its sound.
const BREATH: usize = 280;

/// Each reading ends the one before.
static TURN: AtomicU64 = AtomicU64::new(0);
/// What is being read.
static READING: Mutex<Option<String>> = Mutex::new(None);

/// Read an answer aloud, with the voice of who gave it.
pub fn read(home: &Path, id: &str, said: &str, provider: &str, wake: impl Fn() + Send + 'static) {
    stop();
    let breaths = breaths(said);
    if !HAS_VOICES || breaths.is_empty() {
        return;
    }
    let (home, line) = (home.to_owned(), line_of(provider));
    let turn = TURN.load(Ordering::SeqCst);
    let is_mine = move || TURN.load(Ordering::SeqCst) == turn;
    set(Some(id.to_owned()));
    std::thread::spawn(move || {
        #[cfg(windows)]
        let _ = tell(home, &breaths, line, &is_mine);
        #[cfg(not(windows))]
        let _ = (home, line);
        if is_mine() {
            set(None);
        }
        wake();
    });
}

pub fn stop() {
    TURN.fetch_add(1, Ordering::SeqCst);
    if reading().is_some() {
        set(None);
        crate::system::play(Vec::new());
    }
}

/// The answer that is being read.
pub fn reading() -> Option<String> {
    READING.lock().unwrap_or_else(|lock| lock.into_inner()).clone()
}

/// Each AI has the same voice in every chat.
fn line_of(provider: &str) -> usize {
    const KNOWN: [&str; 4] = ["claude", "codex", "agy", "agy-claude"];
    KNOWN.iter().position(|name| *name == provider).unwrap_or_else(|| KNOWN.len() + provider.bytes().map(usize::from).sum::<usize>() % 3)
}

fn set(what: Option<String>) {
    *READING.lock().unwrap_or_else(|lock| lock.into_inner()) = what;
}

/// Who reads: a natural voice if it is here, and one of Windows if not.
#[cfg(windows)]
struct Reader {
    home: PathBuf,
    language: &'static str,
    line: usize,
    is_natural: bool,
    usual: Option<Speaker>,
}

#[cfg(windows)]
impl Reader {
    fn say(&mut self, text: &str) -> windows::core::Result<Vec<u8>> {
        if self.is_natural {
            if let Ok(wav) = natural::say(&self.home, text, self.language, self.line) {
                return Ok(wav);
            }
            // The rest is read with one voice, and not with two that take turns.
            self.is_natural = false;
        }
        let speaker = match self.usual.take() {
            Some(speaker) => speaker,
            None => Speaker::new(self.language, self.line)?,
        };
        self.usual.insert(speaker).say(text)
    }
}

/// One of the voices of Windows.
#[cfg(windows)]
struct Speaker(windows::Media::SpeechSynthesis::SpeechSynthesizer);

#[cfg(windows)]
impl Speaker {
    fn new(language: &str, line: usize) -> windows::core::Result<Self> {
        use windows::Media::SpeechSynthesis::{SpeechSynthesizer, VoiceInformation};

        let speaker = SpeechSynthesizer::new()?;
        let all: Vec<VoiceInformation> = SpeechSynthesizer::AllVoices()?.into_iter().collect();
        let own: Vec<&VoiceInformation> =
            all.iter().filter(|voice| voice.Language().is_ok_and(|name| name.to_string().starts_with(language))).collect();
        // Without one of that language, the usual one of the system reads.
        let voices = if own.is_empty() { 1 } else { own.len() };
        if let Some(voice) = own.get(line % voices) {
            speaker.SetVoice(*voice)?;
        }
        // With fewer voices than AIs, some of them speak higher or lower.
        speaker.Options()?.SetAudioPitch([1.0, 1.18, 0.86][line / voices % 3])?;
        Ok(Self(speaker))
    }

    /// Some words as a WAV.
    fn say(&self, text: &str) -> windows::core::Result<Vec<u8>> {
        use windows::Storage::Streams::DataReader;

        let stream = self.0.SynthesizeTextToStreamAsync(&text.into())?.join()?;
        let size = u32::try_from(stream.Size()?).unwrap_or_default();
        let reader = DataReader::CreateDataReader(&stream)?;
        reader.LoadAsync(size)?.join()?;
        let mut wav = vec![0; size as usize];
        reader.ReadBytes(&mut wav)?;
        Ok(wav)
    }
}

/// Say one breath after another. The next one is prepared while the one before is heard, so there is no silence between them.
#[cfg(windows)]
fn tell(home: PathBuf, breaths: &[String], line: usize, is_mine: &impl Fn() -> bool) -> windows::core::Result<()> {
    use std::time::{Duration, Instant};

    let is_natural = natural::KIT.is_ready(&home);
    let mut reader = Reader { home, language: language(&breaths.join(" ")), line, is_natural, usual: None };
    let mut ends = Instant::now();
    for text in breaths {
        if !is_mine() {
            return Ok(());
        }
        let wav = reader.say(text)?;
        while Instant::now() < ends {
            if !is_mine() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        if !is_mine() {
            return Ok(());
        }
        ends = Instant::now() + Duration::from_secs_f64(seconds(&wav));
        crate::system::play(wav);
    }
    while Instant::now() < ends && is_mine() {
        std::thread::sleep(Duration::from_millis(15));
    }
    Ok(())
}

/// How long a WAV is.
pub fn seconds(wav: &[u8]) -> f64 {
    let rate = wav.get(28..32).and_then(|rate| rate.try_into().ok()).map_or(0, u32::from_le_bytes);
    if rate == 0 { 0.0 } else { wav.len().saturating_sub(44) as f64 / f64::from(rate) }
}

/// The language of a text, by the small words that only one of them has.
fn language(text: &str) -> &'static str {
    const SPANISH: [&str; 14] = ["el", "los", "las", "una", "que", "de", "del", "es", "para", "con", "por", "se", "y", "en"];
    const ENGLISH: [&str; 14] = ["the", "of", "and", "is", "are", "to", "that", "with", "for", "it", "you", "this", "on", "be"];
    let (mut spanish, mut english) = (0, 0);
    for word in text.split(|ch: char| !ch.is_alphabetic()).map(str::to_lowercase) {
        spanish += usize::from(SPANISH.contains(&&*word));
        english += usize::from(ENGLISH.contains(&&*word));
    }
    if spanish >= english { "es" } else { "en" }
}

/// What is said of an answer, in pieces that end where a person would breathe. The code is seen, not heard.
pub fn breaths(said: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut in_code = false;
    for line in said.lines() {
        let line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        let is_rule = !line.is_empty() && line.chars().all(|ch| "|-:=*_ ".contains(ch));
        if in_code || is_rule {
            continue;
        }
        let words = plain(line);
        if !words.chars().any(char::is_alphanumeric) {
            continue;
        }
        let mut left = &*words;
        while !left.is_empty() {
            let end = breath(left);
            let (now, rest) = left.split_at(end);
            let now = now.trim();
            // Small pieces are said together.
            match out.last_mut() {
                Some(last) if length(last) + length(now) < BREATH / 3 => {
                    if !last.ends_with(['.', '?', '!', ':', ';', ',']) {
                        last.push('.');
                    }
                    last.push(' ');
                    last.push_str(now);
                }
                _ => out.push(now.to_owned()),
            }
            left = rest.trim_start();
        }
    }
    out
}

/// Where the first piece of a text ends.
fn breath(text: &str) -> usize {
    let room = first(text, BREATH).len();
    if room == text.len() {
        return room;
    }
    let ends =
        |marks: &[char]| text[..room].char_indices().rfind(|(at, ch)| marks.contains(ch) && text[at + ch.len_utf8()..].starts_with(' '));
    let end = ends(&['.', '?', '!']).or_else(|| ends(&[';', ':', ','])).map(|(at, ch)| at + ch.len_utf8());
    end.or_else(|| text[..room].rfind(' ')).filter(|&end| end > 0).unwrap_or(room)
}

/// A line of Markdown as it is read: without its marks, and with the name of a link in place of its address.
fn plain(line: &str) -> String {
    let line = line.trim_start_matches(['#', '>', ' ']);
    let line = ["- ", "* ", "+ "].iter().find_map(|mark| line.strip_prefix(mark)).unwrap_or(line);
    let is_row = line.starts_with('|');
    let mut out = String::with_capacity(line.len());
    let mut left = line.trim_matches('|');
    while let Some(ch) = left.chars().next() {
        if ch == '['
            && let Some(middle) = left.find("](")
            && let Some(end) = left[middle..].find(')')
        {
            out.push_str(&left[1..middle].replace(['*', '`'], ""));
            left = &left[middle + end + 1..];
            continue;
        }
        if left.starts_with("http://") || left.starts_with("https://") {
            left = left.find([' ', ')', '>']).map_or("", |end| &left[end..]);
            continue;
        }
        match ch {
            '*' | '`' => {}
            '|' if is_row => {
                out.truncate(out.trim_end().len());
                out.push(',');
            }
            // An emoji has a long name.
            '\u{2190}'..='\u{2bff}' | '\u{fe0f}' | '\u{1f000}'..='\u{1faff}' => {}
            ch => out.push(ch),
        }
        left = &left[ch.len_utf8()..];
    }
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_heard_without_its_marks_and_its_code() {
        let said = "## The cause\n\nIt is **the pool**, see [the *guide*](https://a.b/c).\n\n```rust\nlet a = 1;\n```\n\n| Who | When |\n|---|---|\n| Ana | today |\n- `size` is 4 ✅\n---";
        assert_eq!(breaths(said).join(" "), "The cause. It is the pool, see the guide. Who, When. Ana, today. size is 4");
        assert_eq!(breaths("```\nonly code\n```"), Vec::<String>::new());
    }

    #[test]
    fn a_long_text_is_cut_where_one_breathes() {
        let sentence = "The pump opens one valve after another, and waits for the ground to be wet. ";
        let pieces = breaths(&sentence.repeat(12));
        assert!(pieces.len() > 3 && pieces.iter().all(|piece| length(piece) <= BREATH && piece.ends_with("wet.")), "{pieces:?}");
        let joined: String = breaths(&"ñ".repeat(900)).concat();
        assert_eq!(length(&joined), 900);
    }

    #[test]
    fn each_language_has_its_voice() {
        assert_eq!(language("La causa es que el grupo de conexiones se queda sin sitio"), "es");
        assert_eq!(language("The cause is that the pool of connections is empty"), "en");
        assert_eq!(seconds(&crate::song::chime(&[0])).round(), 3.0);
    }

    /// It does not play anything.
    #[cfg(windows)]
    #[test]
    #[ignore = "it uses the voices of this computer"]
    fn each_ai_speaks() {
        let said = |line| Speaker::new("es", line).and_then(|speaker| speaker.say("Son las cinco y todo va bien.")).unwrap();
        let all: Vec<Vec<u8>> = (0..4).map(said).collect();
        for (at, wav) in all.iter().enumerate() {
            assert!(wav.starts_with(b"RIFF") && (1.0..6.0).contains(&seconds(wav)), "{}", seconds(wav));
            assert!(!all[..at].contains(wav), "two of them sound the same");
        }
    }
}
