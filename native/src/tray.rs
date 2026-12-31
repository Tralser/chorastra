//! Chorastra from any other program: its icon beside the clock, the keys that bring it to the front, and only one window for
//! each data folder.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, Ordering};

/// Elsewhere the window ends when it is closed.
pub const HAS_TRAY: bool = cfg!(windows);

/// The keys that can bring it, as they are shown. Without the first ones there are none.
pub const KEYS: [&str; 4] = ["", "Ctrl Alt C", "Ctrl Shift Space", "Alt Shift C"];

/// Which of the keys were chosen, and whether another program had them before.
static CHOSEN: AtomicU8 = AtomicU8::new(0);
static ARE_TAKEN: AtomicBool = AtomicBool::new(false);
/// Whether the window stays beside the clock when it is closed.
static STAYS: AtomicBool = AtomicBool::new(false);
/// The user asked to end the program.
static ENDS: AtomicBool = AtomicBool::new(false);
/// It was just brought from another program.
static ARRIVES: AtomicBool = AtomicBool::new(false);
/// The hidden window that hears the icon and the keys.
static EAR: AtomicIsize = AtomicIsize::new(0);

pub fn chosen() -> usize {
    CHOSEN.load(Ordering::Relaxed).into()
}

pub fn are_taken() -> bool {
    ARE_TAKEN.load(Ordering::Relaxed)
}

/// Whether to hide in place of ending.
pub fn stays() -> bool {
    HAS_TRAY && STAYS.load(Ordering::Relaxed) && !ENDS.load(Ordering::Relaxed)
}

/// Whether it was brought since the last time that this was asked.
pub fn arrived() -> bool {
    ARRIVES.swap(false, Ordering::Relaxed)
}

/// What the user wants of it from now on.
pub fn settle(stays: bool, keys: &str) {
    STAYS.store(stays, Ordering::Relaxed);
    let place = KEYS.iter().position(|known| *known == keys).unwrap_or_default();
    CHOSEN.store(place as u8, Ordering::Relaxed);
    #[cfg(windows)]
    on_windows::settle();
}

#[cfg(not(windows))]
pub fn start(_: &std::path::Path, _: [&'static str; 2]) -> bool {
    true
}

#[cfg(windows)]
pub use on_windows::{end, start};

#[cfg(not(windows))]
pub fn end() {}

#[cfg(windows)]
mod on_windows {
    use std::path::Path;
    use std::sync::OnceLock;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc::channel;

    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey, VK_SPACE,
    };
    use windows::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
        FindWindowW, GetCursorPos, GetMessageW, GetWindowThreadProcessId, HICON, ICON_BIG, IDI_APPLICATION, LoadIconW, MF_STRING, MSG,
        PostMessageW, RegisterClassW, RegisterWindowMessageW, SendMessageW, SetForegroundWindow, TPM_NONOTIFY, TPM_RETURNCMD,
        TrackPopupMenu, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_GETICON, WM_HOTKEY, WM_LBUTTONUP, WM_RBUTTONUP,
        WNDCLASSW,
    };
    use windows::core::{HSTRING, w};

    use super::{ARE_TAKEN, ARRIVES, CHOSEN, EAR, ENDS, STAYS};
    use crate::system;

    /// The icon was pressed.
    const PRESSED: u32 = WM_APP;
    /// Come to the front, because it was opened again.
    const COME: u32 = WM_APP + 1;
    /// What the user wants of it has changed.
    const SETTLE: u32 = WM_APP + 2;

    /// What the menu of the icon says: to open it and to end it.
    static WORDS: OnceLock<[&'static str; 2]> = OnceLock::new();

    /// Begin to hear. It is false when another window has the same data folder: that one comes to the front, and this one ends.
    pub fn start(home: &Path, words: [&'static str; 2]) -> bool {
        let _ = WORDS.set(words);
        let name = HSTRING::from(format!("Chorastra {}", home.display()).to_lowercase());
        // SAFETY: a window that is gone is refused by each of them, and the number of its process is written in a place of its own.
        unsafe {
            if let Ok(other) = FindWindowW(w!("ChorastraEar"), &name) {
                let mut process = 0;
                GetWindowThreadProcessId(other, Some(&mut process));
                let _ = AllowSetForegroundWindow(process);
                return PostMessageW(Some(other), COME, WPARAM(0), LPARAM(0)).is_err();
            }
        }
        let (ready, is_ready) = channel::<()>();
        std::thread::spawn(move || {
            let _ = listen(&name, || drop(ready));
        });
        let _ = is_ready.recv(); // it only waits until the window is there
        true
    }

    pub fn settle() {
        send(SETTLE);
    }

    fn send(message: u32) {
        let ear = EAR.load(Ordering::Relaxed);
        if ear != 0 {
            // SAFETY: a message for a window of this program, without pointers.
            let _ = unsafe { PostMessageW(Some(HWND(ear as *mut _)), message, WPARAM(0), LPARAM(0)) };
        }
    }

    fn come() {
        ARRIVES.store(true, Ordering::Relaxed);
        system::come_back();
    }

    fn listen(name: &HSTRING, ready: impl FnOnce()) -> windows::core::Result<()> {
        // SAFETY: the window is made and used in this thread, and lives as long as the program.
        unsafe {
            let program = GetModuleHandleW(None)?;
            let class =
                WNDCLASSW { lpfnWndProc: Some(hear), hInstance: program.into(), lpszClassName: w!("ChorastraEar"), ..Default::default() };
            RegisterClassW(&class);
            let (style, plain) = (WINDOW_EX_STYLE::default(), WINDOW_STYLE::default());
            let ear = CreateWindowExW(style, class.lpszClassName, name, plain, 0, 0, 0, 0, None, None, Some(program.into()), None)?;
            EAR.store(ear.0 as isize, Ordering::Relaxed);
            ready();
            let mut said = MSG::default();
            while GetMessageW(&mut said, None, 0, 0).0 > 0 {
                DispatchMessageW(&said);
            }
        }
        Ok(())
    }

    /// The icon as it has to be now, with what it is for.
    fn icon(ear: HWND) -> NOTIFYICONDATAW {
        // SAFETY: the icon belongs to the window or to the system, so nobody frees it here.
        let image = unsafe {
            let own = SendMessageW(system::known_window(), WM_GETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(0)));
            if own.0 == 0 { LoadIconW(None, IDI_APPLICATION).unwrap_or_default() } else { HICON(own.0 as *mut _) }
        };
        let mut icon = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: ear,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: PRESSED,
            hIcon: image,
            ..Default::default()
        };
        for (place, letter) in icon.szTip.iter_mut().zip("Chorastra".encode_utf16()) {
            *place = letter;
        }
        icon
    }

    fn put_icon(ear: HWND) {
        let icon = icon(ear);
        // SAFETY: the structure says its size, and is only read.
        unsafe {
            if !STAYS.load(Ordering::Relaxed) {
                let _ = Shell_NotifyIconW(NIM_DELETE, &icon);
            } else if !Shell_NotifyIconW(NIM_MODIFY, &icon).as_bool() {
                let _ = Shell_NotifyIconW(NIM_ADD, &icon);
            }
        }
    }

    /// The keys in the order they are shown.
    fn keys(chosen: u8) -> Option<(HOT_KEY_MODIFIERS, u32)> {
        match chosen {
            1 => Some((MOD_CONTROL | MOD_ALT, u32::from(b'C'))),
            2 => Some((MOD_CONTROL | MOD_SHIFT, u32::from(VK_SPACE.0))),
            3 => Some((MOD_ALT | MOD_SHIFT, u32::from(b'C'))),
            _ => None,
        }
    }

    unsafe extern "system" fn hear(ear: HWND, message: u32, word: WPARAM, long: LPARAM) -> LRESULT {
        /// The bar of Windows was started again, and lost every icon.
        static BAR: OnceLock<u32> = OnceLock::new();
        // SAFETY: a fixed name.
        let bar = *BAR.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });
        let said = long.0 as u32 & 0xffff;
        match message {
            PRESSED if said == WM_LBUTTONUP => come(),
            PRESSED if said == WM_RBUTTONUP || said == WM_CONTEXTMENU => ask(ear),
            // The same keys take it away.
            WM_HOTKEY if !system::is_elsewhere(false) => system::go_away(STAYS.load(Ordering::Relaxed)),
            WM_HOTKEY | COME => come(),
            SETTLE => {
                // SAFETY: the keys belong to this window, which is of this thread.
                unsafe {
                    let _ = UnregisterHotKey(Some(ear), 1);
                    let wanted = keys(CHOSEN.load(Ordering::Relaxed));
                    let is_taken = wanted.is_some_and(|(with, key)| RegisterHotKey(Some(ear), 1, with | MOD_NOREPEAT, key).is_err());
                    ARE_TAKEN.store(is_taken, Ordering::Relaxed);
                }
                put_icon(ear);
            }
            message if message == bar => put_icon(ear),
            // SAFETY: what it was given goes on.
            _ => return unsafe { DefWindowProcW(ear, message, word, long) },
        }
        LRESULT(0)
    }

    /// The menu of the icon.
    fn ask(ear: HWND) {
        let [open, end] = WORDS.get().copied().unwrap_or(["Chorastra", "×"]);
        // SAFETY: the menu is made, shown and removed here, and its words live until then.
        let chosen = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let _ = AppendMenuW(menu, MF_STRING, 1, &HSTRING::from(open));
            let _ = AppendMenuW(menu, MF_STRING, 2, &HSTRING::from(end));
            let mut at = POINT::default();
            let _ = GetCursorPos(&mut at);
            // Without this, the menu would stay when the user presses somewhere else.
            let _ = SetForegroundWindow(ear);
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, at.x, at.y, None, ear, None);
            let _ = DestroyMenu(menu);
            chosen.0
        };
        match chosen {
            1 => come(),
            2 => {
                ENDS.store(true, Ordering::Relaxed);
                // A hidden window does not draw, and it writes what was left while it draws for the last time.
                system::come_back();
                // SAFETY: a message for the window of this program, without pointers.
                let _ = unsafe { PostMessageW(Some(system::known_window()), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }
            _ => {}
        }
    }

    /// The icon does not go by itself when the program ends.
    pub fn end() {
        let ear = EAR.load(Ordering::Relaxed);
        if ear != 0 {
            STAYS.store(false, Ordering::Relaxed);
            put_icon(HWND(ear as *mut _));
        }
    }
}
