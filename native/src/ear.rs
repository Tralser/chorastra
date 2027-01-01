//! Words that are said in place of typed. A model on this computer writes them, so nothing that is heard leaves it and no quota is
//! spent. The model is not part of Chorastra: it is downloaded the first time that somebody wants it.

use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use sha2::{Digest as _, Sha256};

use crate::disk::patiently;
use crate::send::process::without_window;

/// Elsewhere the system has its own way of dictating.
pub const HAS_EARS: bool = cfg!(windows);
/// What the model needs once it is here.
pub const NEEDS: u64 = 693_600_000;

/// The samples of a second.
const RATE: usize = 16_000;
/// How much is heard at once: a tenth of a second.
const BLOCK: usize = RATE / 10;
/// A microphone that was forgotten is not heard for longer.
const LIMIT: Duration = Duration::from_secs(600);

/// Something that is downloaded, and what is kept of it.
struct Part {
    name: &'static str,
    url: &'static str,
    bytes: u64,
    sha256: &'static str,
    /// The folder of the files inside it, and how many folders that is.
    inside: (&'static str, usize),
    files: &'static [&'static str],
    /// Where they go.
    to: &'static str,
}

const PARTS: [Part; 2] = [
    Part {
        name: "engine.tar.bz2",
        url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.4/sherpa-onnx-v2.0.4-win-x64-shared-MT-Release.tar.bz2",
        bytes: 33_731_595,
        sha256: "111d4a471e049b65137bef589837f4fdcab4d4732cc4e4a7f2412f16063d41bc",
        inside: ("sherpa-onnx-v2.0.4-win-x64-shared-MT-Release/bin", 2),
        files: &["sherpa-onnx-offline.exe", "onnxruntime.dll"],
        to: "",
    },
    Part {
        name: "model.tar.bz2",
        url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2",
        bytes: 488_140_948,
        sha256: "45894326b0394a80b928be7f80dad937e94275acd0ebbd8de356c95f4d539f9d",
        inside: ("sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8", 1),
        files: &["encoder.int8.onnx", "encoder.int8.weights", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt", "README.md"],
        to: "model",
    },
];

/// How much is downloaded.
pub fn weight() -> u64 {
    PARTS.iter().map(|part| part.bytes).sum()
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Idle,
    /// The model is on its way, and how much of it is here, from 0 to 1.
    Fetching(f32),
    /// Since when, and how loud it is now, from 0 to 1.
    Listening(Instant, f32),
    /// Writing what was said last.
    Writing,
}

static STATE: Mutex<State> = Mutex::new(State::Idle);

/// What was asked of whatever is being done.
static ORDER: AtomicU8 = AtomicU8::new(GO_ON);
const GO_ON: u8 = 0;
const FINISH: u8 = 1;
const CANCEL: u8 = 2;

pub fn state() -> State {
    *STATE.lock().unwrap_or_else(|lock| lock.into_inner())
}

fn set(state: State) {
    *STATE.lock().unwrap_or_else(|lock| lock.into_inner()) = state;
}

/// Look as if something was being done, to see how it is drawn.
#[cfg(test)]
pub fn pretend(state: State) {
    set(state);
}

/// Stop listening, and write what was said.
pub fn finish() {
    let _ = ORDER.compare_exchange(GO_ON, FINISH, Ordering::SeqCst, Ordering::SeqCst);
}

/// Leave what is being done, without anything of it.
pub fn cancel() {
    ORDER.store(CANCEL, Ordering::SeqCst);
}

fn is_cancelled() -> bool {
    ORDER.load(Ordering::SeqCst) == CANCEL
}

/// Only one thing is done at once. It ends with this value, however it ends.
struct Turn;

impl Turn {
    fn begin(first: State) -> Option<Self> {
        let mut state = STATE.lock().unwrap_or_else(|lock| lock.into_inner());
        if *state != State::Idle {
            return None;
        }
        *state = first;
        ORDER.store(GO_ON, Ordering::SeqCst);
        Some(Self)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        set(State::Idle);
    }
}

fn folder(home: &Path) -> PathBuf {
    home.join("dictation")
}

/// Whether the model is on this computer.
pub fn is_ready(home: &Path) -> bool {
    HAS_EARS && folder(home).join("model").is_dir()
}

/// Take the model away from this computer.
pub fn forget(home: &Path) -> Result<(), &'static str> {
    let _turn = Turn::begin(State::Writing).ok_or("ear_busy")?;
    fs::remove_dir_all(folder(home)).map_err(|_| "ear_not_saved")
}

/// A program of the system, and never another one with its name.
fn tool(name: &str) -> Command {
    let path = match std::env::var_os("SystemRoot").filter(|_| cfg!(windows)) {
        Some(root) => Path::new(&root).join("System32").join(format!("{name}.exe")),
        None => name.into(),
    };
    let mut command = Command::new(path);
    without_window(&mut command);
    command.stdin(Stdio::null()).stderr(Stdio::null());
    command
}

/// Bring the model. What was already downloaded another time is kept. It gives false when the user leaves it.
pub fn fetch(home: &Path) -> Result<bool, &'static str> {
    let _turn = Turn::begin(State::Fetching(0.0)).ok_or("ear_busy")?;
    let new = home.join("dictation.new");
    fs::create_dir_all(&new).map_err(|_| "ear_not_saved")?;
    let mut before = 0;
    for part in &PARTS {
        if !download(part, &new, before)? {
            return Ok(false);
        }
        before += part.bytes;
    }
    set(State::Fetching(1.0));
    for part in &PARTS {
        unpack(part, &new).map_err(|_| "ear_not_saved")?;
    }
    for part in &PARTS {
        let _ = fs::remove_file(new.join(part.name));
    }
    // An antivirus may still be looking at what is new.
    patiently(|| fs::rename(&new, folder(home))).map(|()| true).map_err(|_| "ear_not_saved")
}

/// Download one of the parts, or the rest of it. It gives false when the user leaves it.
fn download(part: &Part, to: &Path, before: u64) -> Result<bool, &'static str> {
    let path = to.join(part.name);
    let mut here = fs::metadata(&path).map_or(0, |file| file.len());
    if here < part.bytes {
        let mut command = tool("curl");
        command.args(["--fail", "--location", "--silent", "--proto", "=https", "--proto-redir", "=https", "--connect-timeout", "20"]);
        command.args(["--speed-limit", "1", "--speed-time", "30", "--continue-at", &here.to_string(), "--output", "-", part.url]);
        // It gives what it downloads to this program, so it ends with it.
        let mut curl = command.stdout(Stdio::piped()).spawn().map_err(|_| "ear_no_download")?;
        let mut file = File::options().create(true).append(true).open(&path).map_err(|_| "ear_not_saved")?;
        let mut piece = vec![0; 1 << 16];
        let mut trouble = None;
        while let Some(size) = curl.stdout.as_mut().and_then(|out| out.read(&mut piece).ok()).filter(|size| *size > 0) {
            if is_cancelled() || here + size as u64 > part.bytes {
                break;
            }
            if file.write_all(&piece[..size]).is_err() {
                trouble = Some("ear_not_saved");
                break;
            }
            here += size as u64;
            set(State::Fetching((before + here) as f32 / weight() as f32));
        }
        let _ = curl.kill();
        let _ = curl.wait();
        if let Some(trouble) = trouble {
            return Err(trouble);
        }
        if is_cancelled() {
            return Ok(false);
        }
        if here < part.bytes {
            return Err("ear_no_download");
        }
    }
    if hash(&path).map_err(|_| "ear_not_saved")? != part.sha256 {
        let _ = fs::remove_file(&path);
        return Err("ear_damaged");
    }
    Ok(true)
}

fn hash(path: &Path) -> io::Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Take out of a part only what is needed.
fn unpack(part: &Part, new: &Path) -> io::Result<()> {
    let to = new.join(part.to);
    fs::create_dir_all(&to)?;
    let mut command = tool("tar");
    command.arg("-xf").arg(new.join(part.name)).arg("-C").arg(&to).args(["--strip-components", &part.inside.1.to_string()]);
    command.args(part.files.iter().map(|file| format!("{}/{file}", part.inside.0)));
    let is_done = command.stdout(Stdio::null()).status()?.success() && part.files.iter().all(|file| to.join(file).is_file());
    if is_done { Ok(()) } else { Err(io::Error::other("it could not be unpacked")) }
}

/// Where the sound comes from.
trait Sound {
    /// What was heard since the last time.
    fn next(&mut self) -> Vec<Vec<i16>>;
    /// What was heard at the end, with nothing after it.
    fn end(&mut self) -> Vec<i16>;
}

/// Listen to the user until they finish, and write what they say. Nothing, when they leave it.
pub fn listen(home: &Path) -> Result<Option<String>, &'static str> {
    crate::voice::stop();
    let _turn = Turn::begin(State::Listening(Instant::now(), 0.0)).ok_or("ear_busy")?;
    let mut microphone = microphone::Microphone::open().ok_or("ear_no_microphone")?;
    write_down(&folder(home), &mut microphone)
}

fn write_down(ear: &Path, sound: &mut impl Sound) -> Result<Option<String>, &'static str> {
    let since = Instant::now();
    let mut said = Said::default();
    // What was already said is written while the user goes on, so at the end only the last words are missing.
    let mut written = Vec::new();
    let mut write = |samples: Vec<i16>| {
        let (ear, number) = (ear.to_owned(), written.len());
        written.push(std::thread::spawn(move || understand(&ear, number, &samples)));
    };
    while ORDER.load(Ordering::SeqCst) == GO_ON && since.elapsed() < LIMIT {
        for block in sound.next() {
            set(State::Listening(since, (loudness(&block) / 3000.0).min(1.0)));
            if let Some(samples) = said.hear(&block) {
                write(samples);
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let last = sound.end();
    if !is_cancelled() {
        set(State::Writing);
        said.samples.extend(last);
        write(said.samples);
    }
    let texts: io::Result<Vec<String>> =
        written.into_iter().map(|one| one.join().unwrap_or_else(|_| Err(io::ErrorKind::Other.into()))).collect();
    if is_cancelled() {
        return Ok(None);
    }
    let texts = texts.map_err(|_| "ear_failed")?;
    let text = texts.iter().map(|text| text.trim()).filter(|text| !text.is_empty()).collect::<Vec<_>>().join(" ");
    if text.is_empty() { Err("ear_nothing") } else { Ok(Some(text)) }
}

/// What was said and is not written yet.
#[derive(Default)]
struct Said {
    samples: Vec<i16>,
    /// How loud its blocks are together, and how many of the last ones are a silence.
    loud: f32,
    quiet: usize,
}

impl Said {
    /// Hear a little more. It gives what is long enough to be written apart, which ends where the user breathes: the model needs
    /// far more memory for a long sound than for its pieces.
    fn hear(&mut self, block: &[i16]) -> Option<Vec<i16>> {
        const ENOUGH: usize = 20 * RATE;
        const TOO_MUCH: usize = 50 * RATE;
        let loud = loudness(block);
        self.samples.extend(block);
        self.loud += loud;
        let usual = self.loud / (self.samples.len() as f32 / BLOCK as f32);
        self.quiet = if loud < usual * 0.3 { self.quiet + 1 } else { 0 };
        let is_whole = self.samples.len() >= ENOUGH && self.quiet >= 3 || self.samples.len() >= TOO_MUCH;
        is_whole.then(|| std::mem::take(self).samples)
    }
}

fn loudness(block: &[i16]) -> f32 {
    let sum: f32 = block.iter().map(|sample| f32::from(*sample).powi(2)).sum();
    (sum / block.len().max(1) as f32).sqrt()
}

/// The words of a sound.
fn understand(ear: &Path, number: usize, samples: &[i16]) -> io::Result<String> {
    // The engine does not know every letter that the name of a folder may have, so it works inside its own.
    let name = format!("said-{}-{number}.wav", std::process::id());
    let path = ear.join(&name);
    fs::write(&path, wav(samples))?;
    let threads = std::thread::available_parallelism().map_or(2, |count| (count.get() / 2).clamp(1, 4));
    let mut command = Command::new(ear.join("sherpa-onnx-offline.exe"));
    without_window(&mut command);
    command.args(["encoder", "decoder", "joiner"].map(|part| format!("--{part}=model/{part}.int8.onnx")));
    command.args(["--tokens=model/tokens.txt", "--model-type=nemo_transducer", &format!("--num-threads={threads}"), &name]);
    let told = command.current_dir(ear).stdin(Stdio::null()).stderr(Stdio::null()).output();
    let _ = fs::remove_file(&path);
    let told = told?;
    let told = String::from_utf8_lossy(&told.stdout);
    let found = told.lines().filter(|line| line.starts_with('{')).find_map(|line| serde_json::from_str::<serde_json::Value>(line).ok());
    let text = found.as_ref().and_then(|found| found["text"].as_str());
    text.map(str::to_owned).ok_or_else(|| io::Error::other("the engine said nothing"))
}

fn wav(samples: &[i16]) -> Vec<u8> {
    let size = samples.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + size as usize);
    out.extend(b"RIFF");
    out.extend((36 + size).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    out.extend((RATE as u32).to_le_bytes());
    out.extend((RATE as u32 * 2).to_le_bytes());
    out.extend(b"\x02\0\x10\0data");
    out.extend(size.to_le_bytes());
    out.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
    out
}

#[cfg(windows)]
mod microphone {
    use std::ptr;

    use windows::Win32::Media::Audio::{
        CALLBACK_NULL, HWAVEIN, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, WHDR_DONE, waveInAddBuffer, waveInClose, waveInOpen,
        waveInPrepareHeader, waveInReset, waveInStart, waveInUnprepareHeader,
    };
    use windows::core::PSTR;

    use super::{BLOCK, RATE};

    /// How many blocks the system can fill before anybody takes them: two seconds.
    const BLOCKS: usize = 20;
    const HEADER: u32 = size_of::<WAVEHDR>() as u32;

    /// The microphone that the user chose in the system.
    pub struct Microphone {
        handle: HWAVEIN,
        /// The system writes in them until it is reset, so they never move.
        headers: Box<[WAVEHDR]>,
        blocks: Box<[[i16; BLOCK]]>,
        /// The block that is filled next.
        at: usize,
    }

    impl Microphone {
        pub fn open() -> Option<Self> {
            let format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: 1,
                nSamplesPerSec: RATE as u32,
                nAvgBytesPerSec: RATE as u32 * 2,
                nBlockAlign: 2,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            let mut handle = HWAVEIN::default();
            // SAFETY: the format and the handle live during the call, and nobody is called back.
            if unsafe { waveInOpen(Some(&mut handle), WAVE_MAPPER, &format, None, None, CALLBACK_NULL) } != 0 {
                return None;
            }
            let blocks = vec![[0; BLOCK]; BLOCKS].into_boxed_slice();
            let mut own = Self { handle, headers: vec![WAVEHDR::default(); BLOCKS].into_boxed_slice(), blocks, at: 0 };
            for (header, block) in own.headers.iter_mut().zip(&mut own.blocks) {
                (header.lpData, header.dwBufferLength) = (PSTR(block.as_mut_ptr().cast()), size_of_val(block) as u32);
                // SAFETY: the header and its block are in the heap, and `drop` takes them back from the system before they are freed.
                if unsafe { waveInPrepareHeader(handle, header, HEADER) != 0 || waveInAddBuffer(handle, header, HEADER) != 0 } {
                    return None;
                }
            }
            // SAFETY: the handle is open.
            (unsafe { waveInStart(handle) } == 0).then_some(own)
        }

        /// What the system wrote in the next block, once it is done with it.
        fn take(&mut self) -> Option<Vec<i16>> {
            let header = &raw const self.headers[self.at];
            // SAFETY: the header is of this value. The system may be writing in it, so it is read as something that changes.
            let (flags, bytes) =
                unsafe { (ptr::read_volatile(&raw const (*header).dwFlags), ptr::read_volatile(&raw const (*header).dwBytesRecorded)) };
            if flags & WHDR_DONE == 0 {
                return None;
            }
            let heard = self.blocks[self.at][..(bytes as usize / 2).min(BLOCK)].to_vec();
            Some(heard)
        }
    }

    impl super::Sound for Microphone {
        fn next(&mut self) -> Vec<Vec<i16>> {
            let mut out = Vec::new();
            while out.len() < BLOCKS
                && let Some(heard) = self.take()
            {
                out.push(heard);
                // SAFETY: the system is done with this block, which is prepared and goes back to it.
                unsafe { waveInAddBuffer(self.handle, &raw mut self.headers[self.at], HEADER) };
                self.at = (self.at + 1) % BLOCKS;
            }
            out
        }

        fn end(&mut self) -> Vec<i16> {
            // SAFETY: the handle is open. After this every block is done, even the one that was half full.
            unsafe { waveInReset(self.handle) };
            let mut out = Vec::new();
            for _ in 0..BLOCKS {
                let Some(heard) = self.take() else { break };
                out.extend(heard);
                self.at = (self.at + 1) % BLOCKS;
            }
            out
        }
    }

    impl Drop for Microphone {
        fn drop(&mut self) {
            // SAFETY: the handle is open, and once it is reset the system leaves every block.
            unsafe {
                waveInReset(self.handle);
                for header in &mut self.headers {
                    waveInUnprepareHeader(self.handle, header, HEADER);
                }
                waveInClose(self.handle);
            }
        }
    }
}

#[cfg(not(windows))]
mod microphone {
    pub struct Microphone;

    impl Microphone {
        pub fn open() -> Option<Self> {
            None
        }
    }

    impl super::Sound for Microphone {
        fn next(&mut self) -> Vec<Vec<i16>> {
            Vec::new()
        }

        fn end(&mut self) -> Vec<i16> {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Something that was recorded before. It finishes by itself.
    struct Recorded(Vec<i16>);

    impl Sound for Recorded {
        fn next(&mut self) -> Vec<Vec<i16>> {
            let size = self.0.len().min(BLOCK * 50);
            if size < BLOCK * 50 {
                finish();
                return Vec::new();
            }
            self.0.drain(..size).collect::<Vec<_>>().chunks(BLOCK).map(<[i16]>::to_vec).collect()
        }

        fn end(&mut self) -> Vec<i16> {
            std::mem::take(&mut self.0)
        }
    }

    #[test]
    fn what_is_said_is_cut_where_one_breathes() {
        let (loud, quiet) = ([4000; BLOCK], [40; BLOCK]);
        let mut said = Said::default();
        let mut pieces = Vec::new();
        // Twelve seconds, a breath, twelve more, a breath, and a long speech without any.
        for (block, count) in [(loud, 120), (quiet, 5), (loud, 120), (quiet, 5), (loud, 700)] {
            pieces.extend((0..count).filter_map(|_| said.hear(&block)).map(|samples| samples.len() / BLOCK));
        }
        assert_eq!(pieces, [248, 500]);
        assert_eq!(said.samples.len() / BLOCK, 950 - 748);
    }

    #[test]
    fn a_silence_is_never_a_reason_to_cut_too_soon() {
        let mut said = Said::default();
        assert!((0..199).all(|_| said.hear(&[0; BLOCK]).is_none()));
        assert_eq!(loudness(&[]), 0.0);
        assert_eq!((loudness(&[-300; 8]), wav(&[1, -1]).len()), (300.0, 48));
    }

    #[test]
    fn a_part_that_is_not_the_one_expected_is_thrown_away() {
        let folder = std::env::temp_dir().join(format!("chorastra-ear-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let part = Part { bytes: 3, ..PARTS[0] };
        fs::write(folder.join(part.name), "abc").unwrap();
        assert_eq!(download(&part, &folder, 0), Err("ear_damaged"));
        assert!(!folder.join(part.name).exists());
        fs::write(folder.join(part.name), "abc").unwrap();
        let part = Part { sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", ..part };
        assert_eq!(download(&part, &folder, 0), Ok(true));
        fs::remove_dir_all(&folder).unwrap();
    }

    /// `CHORASTRA_EAR` is a folder with both parts and with `said.wav`, in Spanish. Half of the engine is downloaded again.
    #[test]
    #[ignore = "it needs the model, and the network"]
    fn it_is_brought_here_and_writes_what_is_said() {
        let Some(from) = std::env::var_os("CHORASTRA_EAR").map(PathBuf::from) else { return };
        let home = std::env::temp_dir().join(format!("chorastra-ear-ñ-{}", std::process::id()));
        fs::create_dir_all(home.join("dictation.new")).unwrap();
        for part in &PARTS {
            fs::copy(from.join(part.name), home.join("dictation.new").join(part.name)).unwrap();
        }
        let engine = File::options().write(true).open(home.join("dictation.new").join(PARTS[0].name)).unwrap();
        engine.set_len(PARTS[0].bytes / 2).unwrap();
        drop(engine);
        assert!(!is_ready(&home));
        assert_eq!(fetch(&home), Ok(true));
        assert!(is_ready(&home) && !home.join("dictation.new").exists());

        let said = fs::read(from.join("said.wav")).unwrap()[44..].as_chunks().0.iter().map(|two| i16::from_le_bytes(*two)).collect();
        let turn = Turn::begin(State::Listening(Instant::now(), 0.0)).unwrap();
        let began = Instant::now();
        let text = write_down(&folder(&home), &mut Recorded(said)).unwrap().unwrap();
        drop(turn);
        println!("{:.1} s: {text}", began.elapsed().as_secs_f32());
        assert!(text.contains("la prueba de los clientes") && text.contains("en una lista corta"), "{text}");
        assert_eq!(fs::read_dir(folder(&home)).unwrap().count(), 3, "what was said is not kept");
        assert_eq!(forget(&home), Ok(()));
        assert!(!is_ready(&home) && state() == State::Idle);
        fs::remove_dir_all(&home).unwrap();
    }
}
