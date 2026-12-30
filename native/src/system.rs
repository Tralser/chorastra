//! What the window asks of the system: its own dialogs to choose files and folders, and the image in the clipboard.

use std::path::PathBuf;

/// Elsewhere files and folders are dropped on the window.
pub const HAS_DIALOGS: bool = cfg!(windows);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Wanted {
    Files,
    Folder,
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
    use windows::Win32::UI::Shell::{
        FOS_ALLOWMULTISELECT, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
    };

    let ask = || -> windows::core::Result<Vec<PathBuf>> {
        // SAFETY: COM is ready in this thread, every pointer comes from the dialog, and each name is freed once after it is copied.
        unsafe {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let kind = if wanted == Wanted::Folder { FOS_PICKFOLDERS } else { FOS_ALLOWMULTISELECT };
            dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | kind)?;
            dialog.Show(HWND(owner.0 as *mut _))?;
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
            dialog.Show(HWND(owner.0 as *mut _))?;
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
