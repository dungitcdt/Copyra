use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::System::DataExchange::{
    CloseClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_HDROP, DROPEFFECT_MOVE};
use windows::Win32::UI::Shell::{CFSTR_PREFERREDDROPEFFECT, DragQueryFileW, HDROP};

#[derive(Default)]
pub struct Copied {
    pub files: Vec<PathBuf>,
    /// Ctrl+X: they should be moved, not copied.
    pub cut: bool,
}

/// The files and folders copied or cut in Explorer.
pub fn copied() -> Copied {
    // Another program may be using the clipboard for a moment.
    // SAFETY: opened without an owner window and closed below.
    let open = (0..20).any(|_| {
        let ok = unsafe { OpenClipboard(None) }.is_ok();
        if !ok {
            sleep(Duration::from_millis(25));
        }
        ok
    });
    if !open {
        return Copied::default();
    }
    // SAFETY: the clipboard stays open while its data is read, and the effect
    // is a number of four bytes, checked against the size of the data.
    unsafe {
        let files = match GetClipboardData(u32::from(CF_HDROP.0)) {
            Ok(data) => names(HDROP(data.0)),
            Err(_) => Vec::new(),
        };
        let format = RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT);
        let cut = GetClipboardData(format).is_ok_and(|data| {
            let data = HGLOBAL(data.0);
            let at = GlobalLock(data).cast::<u32>();
            let fits = !at.is_null() && GlobalSize(data) >= size_of::<u32>();
            let cut = fits && at.read_unaligned() & DROPEFFECT_MOVE.0 != 0;
            let _ = GlobalUnlock(data);
            cut
        });
        let _ = CloseClipboard();
        Copied { files, cut }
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
    use windows::Win32::Foundation::GlobalFree;
    use windows::Win32::System::Memory::*;
    use windows::Win32::UI::Shell::DROPFILES;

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
