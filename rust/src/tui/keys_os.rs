//! Platform-specific raw terminal input for Windows (`ReadConsoleInputW`) and POSIX (`termios` + `poll`).
//!
//! Separated from `keys.rs` so all pure key-decoding logic compiles and runs identically across platforms without
//! touching a console. `restore_terminal()` is async-signal-safe on POSIX and safe to invoke from a panic hook
//! (under `panic = "abort"`) or console control handler on both platforms.

#[cfg(windows)]
#[expect(dead_code, reason = "used by the interactive console in the next port step")]
mod imp {
    use std::collections::VecDeque;
    use std::ffi::c_void;
    use std::io;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::time::Duration;

    use crate::term;
    use crate::tui::keys::{Key, WinRecord, decode_windows_batch};

    const STD_INPUT_HANDLE: u32 = -10i32 as u32;
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const ENABLE_PROCESSED_INPUT: u32 = 0x0001;
    const ENABLE_WINDOW_INPUT: u32 = 0x0008;
    const ENABLE_EXTENDED_FLAGS: u32 = 0x0080;
    const KEY_EVENT: u16 = 0x0001;
    const WINDOW_BUFFER_SIZE_EVENT: u16 = 0x0004;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct KeyEventRecord {
        key_down: i32,
        repeat_count: u16,
        virtual_key_code: u16,
        virtual_scan_code: u16,
        unicode_char: u16,
        control_key_state: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    union EventUnion {
        key: KeyEventRecord,
        raw: [u8; 16],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct InputRecord {
        event_type: u16,
        event: EventUnion,
    }

    const _: () = assert!(std::mem::size_of::<InputRecord>() == 20);

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(which: u32) -> *mut c_void;
        fn GetConsoleMode(handle: *mut c_void, mode: *mut u32) -> i32;
        fn SetConsoleMode(handle: *mut c_void, mode: u32) -> i32;
        fn WaitForSingleObject(handle: *mut c_void, millis: u32) -> u32;
        fn ReadConsoleInputW(handle: *mut c_void, buffer: *mut InputRecord, length: u32, read: *mut u32) -> i32;
        fn SetConsoleCtrlHandler(handler: Option<unsafe extern "system" fn(u32) -> i32>, add: i32) -> i32;
        fn WriteFile(handle: *mut c_void, buf: *const u8, len: u32, written: *mut u32, overlapped: *mut c_void) -> i32;
    }

    static SAVED_MODE: AtomicU32 = AtomicU32::new(0);
    static HAS_SAVED: AtomicBool = AtomicBool::new(false);
    static CTRL_HANDLER_SET: AtomicBool = AtomicBool::new(false);

    unsafe extern "system" fn ctrl_handler(_ctrl_type: u32) -> i32 {
        restore_terminal();
        0 // Let the default handler terminate after restoring the console mode and cursor.
    }

    pub fn restore_terminal() {
        if !HAS_SAVED.swap(false, Ordering::AcqRel) {
            return;
        }
        let saved = SAVED_MODE.load(Ordering::Acquire);
        // SAFETY: handles returned by GetStdHandle are valid for process lifetime; errors are ignored during cleanup.
        unsafe {
            let input = GetStdHandle(STD_INPUT_HANDLE);
            let _ = SetConsoleMode(input, saved);
            let output = GetStdHandle(STD_OUTPUT_HANDLE);
            let show = term::SHOW_CURSOR.as_bytes();
            let mut written = 0u32;
            let _ = WriteFile(output, show.as_ptr(), show.len() as u32, &mut written, std::ptr::null_mut());
        }
    }

    pub struct Reader {
        handle: *mut c_void,
        high_surrogate: Option<u16>,
        pub queue: VecDeque<Key>,
    }

    impl Reader {
        pub fn new() -> Self {
            // SAFETY: GetStdHandle only reads a process-global handle slot.
            let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
            Self { handle, high_surrogate: None, queue: VecDeque::new() }
        }

        pub fn start(&mut self, signals: bool) -> io::Result<()> {
            let mut mode = 0u32;
            // SAFETY: `mode` is valid writable memory; handle comes from GetStdHandle.
            if unsafe { GetConsoleMode(self.handle, &mut mode) } == 0 {
                return Err(io::Error::other("no console input"));
            }
            if !CTRL_HANDLER_SET.swap(true, Ordering::AcqRel) {
                // SAFETY: `ctrl_handler` has the required `extern "system"` signature and lives for `'static`.
                let _ = unsafe { SetConsoleCtrlHandler(Some(ctrl_handler), 1) };
            }
            SAVED_MODE.store(mode, Ordering::Release);
            HAS_SAVED.store(true, Ordering::Release);
            let raw = ENABLE_EXTENDED_FLAGS | ENABLE_WINDOW_INPUT | if signals { ENABLE_PROCESSED_INPUT } else { 0 };
            // SAFETY: `self.handle` is a valid console input handle verified by GetConsoleMode above.
            if unsafe { SetConsoleMode(self.handle, raw) } == 0 {
                HAS_SAVED.store(false, Ordering::Release);
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        pub fn stop(&mut self) {
            restore_terminal();
        }

        pub fn fill(&mut self, timeout: Duration) {
            let millis = timeout.as_millis().min(u32::MAX as u128) as u32;
            // SAFETY: `self.handle` is a console input handle.
            if unsafe { WaitForSingleObject(self.handle, millis) } != 0 {
                return;
            }
            let mut raw = [InputRecord { event_type: 0, event: EventUnion { raw: [0; 16] } }; 256];
            let mut count = 0u32;
            // SAFETY: `raw` holds 256 `InputRecord` slots and `count` receives the number actually written.
            if unsafe { ReadConsoleInputW(self.handle, raw.as_mut_ptr(), raw.len() as u32, &mut count) } == 0 {
                self.queue.push_back(Key::CtrlD);
                return;
            }
            let mut parsed = Vec::with_capacity(count as usize);
            for rec in &raw[..(count as usize).min(raw.len())] {
                parsed.push(match rec.event_type {
                    WINDOW_BUFFER_SIZE_EVENT => WinRecord::Resize,
                    KEY_EVENT => {
                        // SAFETY: `event_type == KEY_EVENT` guarantees the `key` union field is initialized.
                        let ev = unsafe { rec.event.key };
                        WinRecord::Key {
                            down: ev.key_down != 0,
                            repeat: ev.repeat_count,
                            vk: ev.virtual_key_code,
                            ch: ev.unicode_char,
                            state: ev.control_key_state,
                        }
                    }
                    _ => WinRecord::Other,
                });
            }
            self.queue.extend(decode_windows_batch(&parsed, &mut self.high_surrogate));
        }
    }
}

#[cfg(not(windows))]
#[expect(dead_code, reason = "used by the interactive console in the next port step")]
mod imp {
    use std::cell::UnsafeCell;
    use std::collections::VecDeque;
    #[cfg(target_os = "macos")]
    use std::ffi::c_uint;
    use std::ffi::{c_int, c_ulong, c_void};
    use std::io;
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
    use std::time::Duration;

    use crate::term;
    use crate::tui::keys::{Key, PASTE_END, PASTE_START, decode_posix};

    #[cfg(target_os = "macos")]
    type TcFlag = c_ulong;
    #[cfg(not(target_os = "macos"))]
    type TcFlag = u32;

    #[cfg(target_os = "macos")]
    type Nfds = c_uint;
    #[cfg(not(target_os = "macos"))]
    type Nfds = c_ulong;

    #[cfg(target_os = "macos")]
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Termios {
        c_iflag: TcFlag,
        c_oflag: TcFlag,
        c_cflag: TcFlag,
        c_lflag: TcFlag,
        c_cc: [u8; 20],
        c_ispeed: TcFlag,
        c_ospeed: TcFlag,
    }

    #[cfg(not(target_os = "macos"))]
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Termios {
        c_iflag: TcFlag,
        c_oflag: TcFlag,
        c_cflag: TcFlag,
        c_lflag: TcFlag,
        c_line: u8,
        c_cc: [u8; 32],
        c_ispeed: TcFlag,
        c_ospeed: TcFlag,
    }

    impl Termios {
        const fn zeroed() -> Self {
            #[cfg(target_os = "macos")]
            {
                Self { c_iflag: 0, c_oflag: 0, c_cflag: 0, c_lflag: 0, c_cc: [0; 20], c_ispeed: 0, c_ospeed: 0 }
            }
            #[cfg(not(target_os = "macos"))]
            {
                Self { c_iflag: 0, c_oflag: 0, c_cflag: 0, c_lflag: 0, c_line: 0, c_cc: [0; 32], c_ispeed: 0, c_ospeed: 0 }
            }
        }
    }

    #[cfg(target_os = "macos")]
    const ICRNL: TcFlag = 0x0000_0100;
    #[cfg(target_os = "macos")]
    const IXON: TcFlag = 0x0000_0200;
    #[cfg(target_os = "macos")]
    const ECHO: TcFlag = 0x0000_0008;
    #[cfg(target_os = "macos")]
    const ISIG: TcFlag = 0x0000_0080;
    #[cfg(target_os = "macos")]
    const ICANON: TcFlag = 0x0000_0100;
    #[cfg(target_os = "macos")]
    const IEXTEN: TcFlag = 0x0000_0400;

    #[cfg(not(target_os = "macos"))]
    const ICRNL: TcFlag = 0x0100;
    #[cfg(not(target_os = "macos"))]
    const IXON: TcFlag = 0x0400;
    #[cfg(not(target_os = "macos"))]
    const ISIG: TcFlag = 0x0001;
    #[cfg(not(target_os = "macos"))]
    const ICANON: TcFlag = 0x0002;
    #[cfg(not(target_os = "macos"))]
    const ECHO: TcFlag = 0x0008;
    #[cfg(not(target_os = "macos"))]
    const IEXTEN: TcFlag = 0x8000;

    const TCSADRAIN: c_int = 1;
    const POLLIN: i16 = 0x0001;
    const SIGINT: c_int = 2;
    const SIGTERM: c_int = 15;

    #[repr(C)]
    struct PollFd {
        fd: c_int,
        events: i16,
        revents: i16,
    }

    unsafe extern "C" {
        fn tcgetattr(fd: c_int, termios_p: *mut Termios) -> c_int;
        fn tcsetattr(fd: c_int, optional_actions: c_int, termios_p: *const Termios) -> c_int;
        fn poll(fds: *mut PollFd, nfds: Nfds, timeout: c_int) -> c_int;
        fn read(fd: c_int, buf: *mut u8, count: usize) -> isize;
        fn write(fd: c_int, buf: *const u8, count: usize) -> isize;
        fn signal(sig: c_int, handler: *mut c_void) -> *mut c_void;
        fn raise(sig: c_int) -> c_int;
    }

    struct SavedTermios(UnsafeCell<Termios>);
    // SAFETY: access is strictly synchronized by `HAS_SAVED` (written before Release, read only after AcqRel swap).
    unsafe impl Sync for SavedTermios {}

    static SAVED: SavedTermios = SavedTermios(UnsafeCell::new(Termios::zeroed()));
    static HAS_SAVED: AtomicBool = AtomicBool::new(false);
    static PREV_SIGINT: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
    static PREV_SIGTERM: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
    static SIGNALS_INSTALLED: AtomicBool = AtomicBool::new(false);

    extern "C" fn restore_on_signal(sig: c_int) {
        restore_terminal();
        // SAFETY: SIG_DFL (null) and `raise` are async-signal-safe and re-deliver the original termination signal.
        unsafe {
            let _ = signal(sig, null_mut());
            let _ = raise(sig);
        }
    }

    fn write_all_raw(bytes: &[u8]) {
        // SAFETY: `write` to stdout (fd 1) is async-signal-safe; errors during cleanup are ignored.
        unsafe {
            let _ = write(1, bytes.as_ptr(), bytes.len());
        }
    }

    pub fn restore_terminal() {
        if !HAS_SAVED.swap(false, Ordering::AcqRel) {
            return;
        }
        write_all_raw(term::PASTE_OFF.as_bytes());
        write_all_raw(term::SHOW_CURSOR.as_bytes());
        // SAFETY: `HAS_SAVED` guarantees `SAVED` holds valid initialized termios data and no concurrent writer exists.
        unsafe {
            let _ = tcsetattr(0, TCSADRAIN, SAVED.0.get().cast_const());
        }
        if SIGNALS_INSTALLED.swap(false, Ordering::AcqRel) {
            let prev_int = PREV_SIGINT.load(Ordering::Acquire);
            let prev_term = PREV_SIGTERM.load(Ordering::Acquire);
            // SAFETY: restores the handlers returned earlier by `signal`.
            unsafe {
                let _ = signal(SIGINT, prev_int);
                let _ = signal(SIGTERM, prev_term);
            }
        }
    }

    fn count_subslice(haystack: &[u8], needle: &[u8]) -> usize {
        if needle.is_empty() || haystack.len() < needle.len() {
            return 0;
        }
        let mut count = 0;
        let mut at = 0;
        while at + needle.len() <= haystack.len() {
            if &haystack[at..at + needle.len()] == needle {
                count += 1;
                at += needle.len();
            } else {
                at += 1;
            }
        }
        count
    }

    fn utf8_ignore(bytes: &[u8]) -> String {
        bytes.utf8_chunks().map(std::str::Utf8Chunk::valid).collect()
    }

    pub struct Reader {
        pub queue: VecDeque<Key>,
    }

    impl Reader {
        pub fn new() -> Self {
            Self { queue: VecDeque::new() }
        }

        pub fn start(&mut self, signals: bool) -> io::Result<()> {
            let mut saved = Termios::zeroed();
            // SAFETY: `saved` is valid writable memory matching the platform's `struct termios`.
            if unsafe { tcgetattr(0, &mut saved) } != 0 {
                return Err(io::Error::last_os_error());
            }
            let mut mode = saved;
            mode.c_iflag &= !(ICRNL | IXON);
            mode.c_lflag &= !(ICANON | ECHO | IEXTEN | if signals { 0 } else { ISIG });
            // SAFETY: no concurrent reader exists while `HAS_SAVED` is false.
            unsafe { *SAVED.0.get() = saved };
            HAS_SAVED.store(true, Ordering::Release);
            if !SIGNALS_INSTALLED.swap(true, Ordering::AcqRel) {
                let handler: extern "C" fn(c_int) = restore_on_signal;
                let ptr = handler as *const () as *mut c_void;
                // SAFETY: `restore_on_signal` is async-signal-safe with C ABI.
                unsafe {
                    PREV_SIGINT.store(signal(SIGINT, ptr), Ordering::Release);
                    PREV_SIGTERM.store(signal(SIGTERM, ptr), Ordering::Release);
                }
            }
            // SAFETY: `mode` is initialized from `tcgetattr`.
            if unsafe { tcsetattr(0, TCSADRAIN, &mode) } != 0 {
                restore_terminal();
                return Err(io::Error::last_os_error());
            }
            write_all_raw(term::PASTE_ON.as_bytes());
            Ok(())
        }

        pub fn stop(&mut self) {
            restore_terminal();
        }

        pub fn fill(&mut self, timeout: Duration) {
            let timeout_ms = timeout.as_millis().min(c_int::MAX as u128) as c_int;
            let mut pfd = PollFd { fd: 0, events: POLLIN, revents: 0 };
            // SAFETY: `pfd` points to 1 valid `PollFd`.
            if unsafe { poll(&mut pfd, 1, timeout_ms) } <= 0 {
                return;
            }
            let mut buf = [0u8; 65536];
            // SAFETY: `buf` is valid writable memory of 65536 bytes.
            let n = unsafe { read(0, buf.as_mut_ptr(), buf.len()) };
            if n <= 0 {
                self.queue.push_back(Key::CtrlD);
                return;
            }
            let mut raw = buf[..n as usize].to_vec();
            let paste_open = PASTE_START.as_bytes();
            let paste_close = PASTE_END.as_bytes();
            // A paste, a split escape sequence, or a multi-byte UTF-8 character may arrive in several reads.
            loop {
                let inside_paste = count_subslice(&raw, paste_open) > count_subslice(&raw, paste_close);
                if !inside_paste {
                    pfd.revents = 0;
                    // SAFETY: `pfd` points to 1 valid `PollFd`; 20ms distinguishes split escape sequences from bare Esc.
                    if unsafe { poll(&mut pfd, 1, 20) } <= 0 {
                        break;
                    }
                }
                // SAFETY: `buf` is valid writable memory of 65536 bytes.
                let more = unsafe { read(0, buf.as_mut_ptr(), buf.len()) };
                if more <= 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..more as usize]);
            }
            self.queue.extend(decode_posix(&utf8_ignore(&raw)));
        }
    }
}

pub use imp::{Reader, restore_terminal};
