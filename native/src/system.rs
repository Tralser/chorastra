//! What the window asks of the system: its own dialogs to choose files and folders, the image in the clipboard, sounds, and the
//! notices that are seen from other programs.

use std::path::PathBuf;
#[cfg(windows)]
use std::sync::atomic::AtomicIsize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

/// Elsewhere files and folders are dropped on the window.
pub const HAS_DIALOGS: bool = cfg!(windows);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Wanted {
    Files,
    Folder,
    /// A project that was packed.
    Bundle,
}

/// The window that a dialog stops until it is closed. It is asked from the thread that draws.
#[derive(Clone, Copy)]
pub struct Owner(isize);

#[cfg(windows)]
pub fn owner() -> Owner {
    // SAFETY: it takes nothing, and gives a null handle when this thread has no active window.
    Owner(unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow() }.0 as isize)
}

#[cfg(not(windows))]
pub fn owner() -> Owner {
    Owner(0)
}

/// What the user chooses. Nothing when they close the dialog. It waits, so it runs in a thread of its own.
#[cfg(windows)]
pub fn choose(wanted: Wanted, owner: Owner) -> Vec<PathBuf> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FILEOPENDIALOGOPTIONS, FOS_ALLOWMULTISELECT, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
        SIGDN_FILESYSPATH,
    };

    let ask = || -> windows::core::Result<Vec<PathBuf>> {
        // SAFETY: COM is ready in this thread, every pointer comes from the dialog, and each name is freed once after it is copied.
        unsafe {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let kind = match wanted {
                Wanted::Files => FOS_ALLOWMULTISELECT,
                Wanted::Folder => FOS_PICKFOLDERS,
                Wanted::Bundle => FILEOPENDIALOGOPTIONS(0),
            };
            dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | kind)?;
            if wanted == Wanted::Bundle {
                dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: windows::core::w!(".zip"), pszSpec: windows::core::w!("*.zip") }])?;
            }
            dialog.Show(Some(HWND(owner.0 as *mut _)))?;
            let chosen = dialog.GetResults()?;
            let mut paths = Vec::new();
            for at in 0..chosen.GetCount()? {
                let name = chosen.GetItemAt(at)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                paths.extend(name.to_string().map(PathBuf::from));
                CoTaskMemFree(Some(name.0.cast()));
            }
            Ok(paths)
        }
    };
    // SAFETY: this thread starts COM once and ends it once, after everything that uses it is gone.
    unsafe {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            return Vec::new();
        }
        let chosen = ask().unwrap_or_default();
        CoUninitialize();
        chosen
    }
}

/// Where the user wants to keep a file. Nothing when they close the dialog. It waits, so it runs in a thread of its own.
#[cfg(windows)]
pub fn save(name: &str, owner: Owner) -> Option<PathBuf> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FileSaveDialog, IFileSaveDialog, SIGDN_FILESYSPATH};
    use windows::core::HSTRING;

    let ask = || -> windows::core::Result<PathBuf> {
        // SAFETY: COM is ready in this thread, every pointer comes from the dialog, and the name is freed once after it is copied.
        unsafe {
            let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT)?;
            dialog.SetFileName(&HSTRING::from(name))?;
            if let Some((_, ending)) = name.rsplit_once('.') {
                dialog.SetDefaultExtension(&HSTRING::from(ending))?;
            }
            dialog.Show(Some(HWND(owner.0 as *mut _)))?;
            let chosen = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = chosen.to_string().map(PathBuf::from).unwrap_or_default();
            CoTaskMemFree(Some(chosen.0.cast()));
            Ok(path)
        }
    };
    // SAFETY: this thread starts COM once and ends it once, after everything that uses it is gone.
    unsafe {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            return None;
        }
        let chosen = ask().ok().filter(|path| !path.as_os_str().is_empty());
        CoUninitialize();
        chosen
    }
}

/// Without a dialog, a file goes to the folder of the downloads.
#[cfg(not(windows))]
pub fn save(name: &str, _: Owner) -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    Some([home.join("Downloads"), home].into_iter().find(|folder| folder.is_dir())?.join(name))
}

#[cfg(not(windows))]
pub fn choose(_: Wanted, _: Owner) -> Vec<PathBuf> {
    Vec::new()
}

/// The image that was copied, as a PNG. Some programs copy one, and Windows makes a bitmap of any other.
#[cfg(windows)]
pub fn copied_image() -> Option<Vec<u8>> {
    use windows::Win32::System::DataExchange::{CloseClipboard, OpenClipboard, RegisterClipboardFormatW};
    const BITMAP: u32 = 8;

    // SAFETY: the clipboard is closed once after it is opened, and what it holds is copied before that.
    let (png, bitmap) = unsafe {
        let png = RegisterClipboardFormatW(windows::core::w!("PNG"));
        OpenClipboard(None).ok()?;
        let found = (copied(png), copied(BITMAP));
        let _ = CloseClipboard();
        found
    };
    png.or_else(|| to_png(&bitmap?))
}

#[cfg(not(windows))]
pub fn copied_image() -> Option<Vec<u8>> {
    None
}

/// What the clipboard holds in a format.
///
/// # Safety
///
/// The clipboard has to be open.
#[cfg(windows)]
unsafe fn copied(format: u32) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::GetClipboardData;
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    // SAFETY: the memory is of the clipboard, which is open, and it is read while it is locked, up to its own size.
    unsafe {
        let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
        let start = GlobalLock(memory);
        if start.is_null() {
            return None;
        }
        let content = std::slice::from_raw_parts(start.cast::<u8>(), GlobalSize(memory)).to_vec();
        let _ = GlobalUnlock(memory);
        Some(content)
    }
}

/// The sound that is playing. Windows reads it from here until it ends.
static PLAYING: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// How many sounds were asked for, to know which one is the last.
static ASKED: AtomicUsize = AtomicUsize::new(0);

/// Play a WAV, in place of the one before. Without a sound, there is silence.
pub fn play(wav: Vec<u8>) {
    ASKED.fetch_add(1, Ordering::SeqCst);
    sound(wav);
}

/// Play what takes a while to make, unless something else is asked for meanwhile. It tells when it begins.
pub fn play_later(make: impl FnOnce() -> Vec<u8> + Send + 'static) -> Arc<OnceLock<Instant>> {
    play(Vec::new());
    let own = ASKED.load(Ordering::SeqCst);
    let began = Arc::new(OnceLock::new());
    let tell = Arc::clone(&began);
    std::thread::spawn(move || {
        let wav = make();
        if ASKED.load(Ordering::SeqCst) == own {
            sound(wav);
            let _ = tell.set(Instant::now());
        }
    });
    began
}

#[cfg(windows)]
fn sound(wav: Vec<u8>) {
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    use windows::core::PCWSTR;

    let mut playing = PLAYING.lock().unwrap_or_else(|lock| lock.into_inner());
    // SAFETY: what was playing is stopped before its memory is freed, and the new sound stays there while it is heard.
    unsafe {
        let _ = PlaySoundW(PCWSTR::null(), None, Default::default());
        *playing = wav;
        if !playing.is_empty() {
            let _ = PlaySoundW(PCWSTR(playing.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
        }
    }
}

/// The player of the system reads the sound from a file. The one before is stopped with its process.
#[cfg(not(windows))]
fn sound(wav: Vec<u8>) {
    static PLAYER: Mutex<Option<std::process::Child>> = Mutex::new(None);
    let mut player = PLAYER.lock().unwrap_or_else(|lock| lock.into_inner());
    if let Some(mut before) = player.take() {
        let _ = before.kill();
        let _ = before.wait();
    }
    let path = std::env::temp_dir().join(format!("chorastra-{}.wav", std::process::id()));
    let mut playing = PLAYING.lock().unwrap_or_else(|lock| lock.into_inner());
    *playing = wav;
    if playing.is_empty() || std::fs::write(&path, &*playing).is_err() {
        return;
    }
    let players: &[&str] = if cfg!(target_os = "macos") { &["afplay"] } else { &["paplay", "aplay"] };
    let quiet = std::process::Stdio::null;
    *player = players
        .iter()
        .find_map(|name| std::process::Command::new(name).arg(&path).stdin(quiet()).stdout(quiet()).stderr(quiet()).spawn().ok());
}

/// The window of the program, once it has been in front.
#[cfg(windows)]
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// Know which window is this one, and say whether it was not known until now. It is called from the thread that draws.
pub fn remember_window() -> bool {
    #[cfg(windows)]
    if WINDOW.load(Ordering::Relaxed) == 0 {
        WINDOW.store(own_window(), Ordering::Relaxed);
        return WINDOW.load(Ordering::Relaxed) != 0;
    }
    false
}

/// The window of this process that has the name of the program. It may be behind others.
#[cfg(windows)]
fn own_window() -> isize {
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId};
    use windows::core::w;

    let mut before = None;
    // SAFETY: the names are fixed, and the number of the process is written in a place of its own.
    while let Ok(window) = unsafe { FindWindowExW(None, before, None, w!("Chorastra")) } {
        let mut process = 0;
        unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
        if process == std::process::id() {
            return window.0 as isize;
        }
        before = Some(window);
    }
    0
}

/// This window, for the other threads. It is null until it was drawn.
#[cfg(windows)]
pub fn known_window() -> windows::Win32::Foundation::HWND {
    windows::Win32::Foundation::HWND(WINDOW.load(Ordering::Relaxed) as *mut _)
}

/// This window, once it is known.
#[cfg(windows)]
pub fn window() -> Option<isize> {
    remember_window();
    Some(WINDOW.load(Ordering::Relaxed)).filter(|window| *window != 0)
}

/// Whether the user is in another program. A window that was never in front has nothing to tell.
#[cfg(windows)]
pub fn is_elsewhere(_: bool) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId, IsIconic};

    let (window, mut process) = (WINDOW.load(Ordering::Relaxed), 0);
    // SAFETY: a null window is allowed, and the number of the process is written in a place of its own.
    let is_minimized = unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut process));
        IsIconic(HWND(window as *mut _)).as_bool() // it may still be the one in front
    };
    window != 0 && (is_minimized || process != std::process::id())
}

/// Where the front window is not known, the window itself says when it loses the keyboard.
#[cfg(not(windows))]
pub fn is_elsewhere(is_here: bool) -> bool {
    !is_here
}

/// Tell something over the other programs. When it is pressed, the window comes to the front and `pressed` runs.
#[cfg(windows)]
pub fn notify(title: String, text: String, pressed: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        if toast(&title, &text).unwrap_or_default() {
            pressed();
            come_back();
        }
    });
}

#[cfg(not(windows))]
pub fn notify(title: String, text: String, _: impl FnOnce() + Send + 'static) {
    let mut command = if cfg!(target_os = "macos") {
        let mut command = std::process::Command::new("osascript");
        // The words go apart from the script, so that nothing in them is run.
        command.args(["-e", "on run {title, said}", "-e", "display notification said with title title", "-e", "end run"]);
        command
    } else {
        let mut command = std::process::Command::new("notify-send");
        command.arg("--");
        command
    };
    if let Ok(mut child) = command.args([title, text]).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

/// Bring the window to the front.
#[cfg(windows)]
pub fn come_back() {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindowVisible, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow};

    let window = HWND(WINDOW.load(Ordering::Relaxed) as *mut _);
    // SAFETY: a window that is gone is refused by each of them.
    unsafe {
        if !IsWindowVisible(window).as_bool() {
            let _ = ShowWindow(window, SW_SHOW);
        }
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        let _ = SetForegroundWindow(window);
    }
}

/// Give the screen back to the program that was behind.
#[cfg(windows)]
pub fn go_away(is_hidden: bool) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_MINIMIZE, ShowWindow};

    let window = HWND(WINDOW.load(Ordering::Relaxed) as *mut _);
    // SAFETY: a window that is gone is refused.
    let _ = unsafe { ShowWindow(window, if is_hidden { SW_HIDE } else { SW_MINIMIZE }) };
}

/// Show a notice, and say whether it was pressed. It stays among those of Windows until the user comes back.
#[cfg(windows)]
fn toast(title: &str, text: &str) -> windows::core::Result<bool> {
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_LARGE_ICON, NIIF_USER, NIM_ADD, NIM_DELETE, NIN_BALLOONUSERCLICK, NOTIFYICONDATAW,
        Shell_NotifyIconW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HICON, HWND_MESSAGE, ICON_BIG, IDI_APPLICATION,
        LoadIconW, MSG, PostQuitMessage, RegisterClassW, SendMessageW, SetTimer, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_GETICON,
        WM_LBUTTONUP, WM_TIMER, WNDCLASSW,
    };
    use windows::core::w;

    /// How often to see whether the user came back without pressing it, in thousandths.
    const EVERY: u32 = 1000;

    unsafe extern "system" fn hear(window: HWND, message: u32, word: WPARAM, long: LPARAM) -> LRESULT {
        let said = long.0 as u32 & 0xffff;
        // SAFETY: it only ends the loop of this same thread, or passes on what it was given.
        unsafe {
            match message {
                WM_APP if said == NIN_BALLOONUSERCLICK || said == WM_LBUTTONUP => PostQuitMessage(1),
                WM_TIMER if !is_elsewhere(false) => PostQuitMessage(0),
                _ => return DefWindowProcW(window, message, word, long),
            }
        }
        LRESULT(0)
    }

    let write = |place: &mut [u16], text: &str| {
        let most = place.len() - 1;
        for (place, letter) in place[..most].iter_mut().zip(text.encode_utf16()) {
            *place = letter;
        }
    };
    // SAFETY: the window and its icon are made, used and removed in this thread, and every structure says its size.
    unsafe {
        let program = GetModuleHandleW(None)?;
        let class =
            WNDCLASSW { lpfnWndProc: Some(hear), hInstance: program.into(), lpszClassName: w!("ChorastraNotice"), ..Default::default() };
        RegisterClassW(&class); // the second time it is already there
        let (style, plain) = (WINDOW_EX_STYLE::default(), WINDOW_STYLE::default());
        let window =
            CreateWindowExW(style, class.lpszClassName, w!(""), plain, 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(program.into()), None)?;
        let own =
            SendMessageW(HWND(WINDOW.load(Ordering::Relaxed) as *mut _), WM_GETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(0)));
        let icon = if own.0 == 0 { LoadIconW(None, IDI_APPLICATION)? } else { HICON(own.0 as *mut _) };
        let mut notice = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uFlags: NIF_ICON | NIF_INFO | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_APP,
            hIcon: icon,
            hBalloonIcon: icon,
            dwInfoFlags: NIIF_USER | NIIF_LARGE_ICON,
            ..Default::default()
        };
        write(&mut notice.szTip, "Chorastra");
        write(&mut notice.szInfoTitle, title);
        write(&mut notice.szInfo, text);
        let mut said = MSG::default();
        if Shell_NotifyIconW(NIM_ADD, &notice).as_bool() {
            SetTimer(Some(window), 1, EVERY, None);
            while GetMessageW(&mut said, None, 0, 0).0 > 0 {
                DispatchMessageW(&said);
            }
            let _ = Shell_NotifyIconW(NIM_DELETE, &notice);
        }
        let _ = DestroyWindow(window);
        Ok(said.wParam.0 == 1)
    }
}

/// A bitmap without the header of a file, as the clipboard holds it.
#[cfg_attr(not(windows), allow(dead_code))]
fn to_png(bitmap: &[u8]) -> Option<Vec<u8>> {
    let bitmap = image::codecs::bmp::BmpDecoder::new_without_file_header(std::io::Cursor::new(bitmap)).ok()?;
    let mut png = std::io::Cursor::new(Vec::new());
    // Many programs leave the transparency of a screen empty, which would make it invisible.
    image::DynamicImage::from_decoder(bitmap).ok()?.to_rgb8().write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(png.into_inner())
}

#[cfg(test)]
mod tests {
    /// Without any sound, so nothing is heard.
    #[test]
    fn what_takes_a_while_to_make_does_not_begin_after_it_was_stopped() {
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let stopped = super::play_later(move || {
            let _ = wait.recv();
            Vec::new()
        });
        super::play(Vec::new());
        drop(go);
        let last = super::play_later(Vec::new);
        for _ in 0..200 {
            if last.get().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(last.get().is_some() && stopped.get().is_none());
    }

    #[test]
    fn a_copied_bitmap_keeps_its_colors() {
        // Two pixels, blue and red, in the order of a bitmap and without transparency.
        let mut bitmap = Vec::new();
        for part in [40_u32, 2, 1, 1 | 32 << 16, 0, 8, 0, 0, 0, 0] {
            bitmap.extend(part.to_le_bytes());
        }
        bitmap.extend([255, 0, 0, 0, 0, 0, 255, 0]);
        let png = super::to_png(&bitmap).expect("a bitmap");
        let pixels = image::load_from_memory(&png).expect("a png").to_rgb8().into_raw();
        assert_eq!(pixels, [0, 0, 255, 255, 0, 0]);
    }
}
