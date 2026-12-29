use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT, DROPEFFECT_MOVE};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE};
use windows::core::w;

#[derive(Default)]
pub struct Copied {
    pub files: Vec<PathBuf>,
    /// Ctrl+X: they should be moved, not copied.
    pub cut: bool,
    /// The data as it was, to put it back.
    pub raw: Vec<(u32, Vec<u8>)>,
}

/// The files and folders copied or cut in Explorer.
pub fn copied() -> Copied {
    if !open(None) {
        return Copied::default();
    }
    // SAFETY: the clipboard stays open while its data is read.
    unsafe {
        let files = match GetClipboardData(u32::from(CF_HDROP.0)) {
            Ok(data) => names(HDROP(data.0)),
            Err(_) => Vec::new(),
        };
        let format = RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT);
        let effect = bytes(format);
        let effect = effect.as_deref().and_then(|e| e.first_chunk());
        let cut = effect.is_some_and(|e| u32::from_le_bytes(*e) & DROPEFFECT_MOVE.0 != 0);
        let ids = RegisterClipboardFormatW(CFSTR_SHELLIDLIST);
        let raw = [u32::from(CF_HDROP.0), ids, format]
            .into_iter()
            .filter_map(|f| Some((f, bytes(f)?)))
            .collect();
        let _ = CloseClipboard();
        Copied { files, cut, raw }
    }
}

/// The text on the clipboard.
pub fn text() -> Option<String> {
    if !open(None) {
        return None;
    }
    // SAFETY: the clipboard stays open while its data is read.
    let bytes = unsafe {
        let bytes = bytes(u32::from(CF_UNICODETEXT.0));
        let _ = CloseClipboard();
        bytes?
    };
    let units = bytes.as_chunks().0.iter().map(|c| u16::from_le_bytes(*c));
    let text: Vec<u16> = units.take_while(|u| *u != 0).collect();
    String::from_utf16(&text).ok()
}

/// Replaces what is on the clipboard by what was copied before.
pub fn put_back(copied: &Copied) {
    // SAFETY: the window lives until the end, as the clipboard needs an owner
    // to be filled. Memory given to the clipboard is freed by it; what it
    // refuses is freed here.
    unsafe {
        let Ok(owner) = CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            None,
            Default::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        ) else {
            return;
        };
        if open(Some(owner)) {
            let _ = EmptyClipboard();
            for (format, bytes) in &copied.raw {
                let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else {
                    continue;
                };
                let at = GlobalLock(memory).cast::<u8>();
                if !at.is_null() {
                    at.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
                    let _ = GlobalUnlock(memory);
                }
                if SetClipboardData(*format, Some(HANDLE(memory.0))).is_err() {
                    let _ = GlobalFree(Some(memory));
                }
            }
            let _ = CloseClipboard();
        }
        let _ = DestroyWindow(owner);
    }
}

/// Opens the clipboard, which another program may be using for a moment.
fn open(owner: Option<HWND>) -> bool {
    (0..20).any(|_| {
        // SAFETY: closed again by whoever called this.
        let ok = unsafe { OpenClipboard(owner) }.is_ok();
        if !ok {
            sleep(Duration::from_millis(25));
        }
        ok
    })
}

/// A copy of what the clipboard has in a format that is kept in plain memory.
///
/// # Safety
/// The clipboard must be open, and the format of that kind.
unsafe fn bytes(format: u32) -> Option<Vec<u8>> {
    // SAFETY: by contract; the size is that of the memory.
    unsafe {
        let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
        let at = GlobalLock(memory).cast::<u8>();
        if at.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(at, GlobalSize(memory)).to_vec();
        let _ = GlobalUnlock(memory);
        Some(bytes)
    }
}

/// # Safety
/// `drop` must be a valid list of dropped or copied files.
unsafe fn names(drop: HDROP) -> Vec<PathBuf> {
    // SAFETY: valid by contract, and every buffer has room for the length
    // reported plus the final NUL.
    let name = |i| unsafe {
        let mut name = vec![0; DragQueryFileW(drop, i, None) as usize + 1];
        let n = DragQueryFileW(drop, i, Some(&mut name)) as usize;
        OsString::from_wide(&name[..n]).into()
    };
    // SAFETY: as above; this index asks for the count.
    (0..unsafe { DragQueryFileW(drop, u32::MAX, None) })
        .map(name)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_file_lists() {
        let long = format!(r"C:\{}", "x".repeat(400));
        let text: Vec<u16> = format!("C:\\tệp.txt\0D:\\\0{long}\0\0")
            .encode_utf16()
            .collect();
        let header = size_of::<DROPFILES>();
        // SAFETY: the block holds the header and the text right after it.
        let found = unsafe {
            let memory = GlobalAlloc(GPTR, header + 2 * text.len()).unwrap();
            memory.0.cast::<DROPFILES>().write_unaligned(DROPFILES {
                pFiles: header as u32,
                fWide: true.into(),
                ..Default::default()
            });
            let at = memory.0.cast::<u8>().add(header);
            at.copy_from_nonoverlapping(text.as_ptr().cast(), 2 * text.len());
            let found = names(HDROP(memory.0));
            let _ = GlobalFree(Some(memory));
            found
        };
        assert_eq!(found, [r"C:\tệp.txt", r"D:\", &long].map(PathBuf::from));
    }
}
