//! The parts of the window that Windows draws or knows about.

use std::path::Path;

use eframe::egui::Color32;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::core::HSTRING;

pub struct Window {
    handle: HWND,
    border: Option<Color32>,
}

impl Window {
    /// Rounds the corners, which Windows 11 does not do by itself for windows
    /// without its title bar. Windows 10 has no such setting.
    pub fn new(window: &impl HasWindowHandle) -> Option<Self> {
        let RawWindowHandle::Win32(raw) = window.window_handle().ok()?.as_raw() else {
            return None;
        };
        let handle = HWND(raw.hwnd.get() as *mut _);
        set(handle, DWMWA_WINDOW_CORNER_PREFERENCE, &DWMWCP_ROUND);
        Some(Self {
            handle,
            border: None,
        })
    }

    pub fn set_border(&mut self, color: Color32) {
        if self.border != Some(color) {
            self.border = Some(color);
            let [r, g, b, _] = color.to_array();
            let color = COLORREF(u32::from_le_bytes([r, g, b, 0]));
            set(self.handle, DWMWA_BORDER_COLOR, &color);
        }
    }
}

fn set<T>(window: HWND, attribute: DWMWINDOWATTRIBUTE, value: &T) {
    // SAFETY: points to a value of the size stated, which outlives the call.
    // Older versions of Windows refuse attributes they do not know.
    let _ = unsafe {
        let value = std::ptr::from_ref(value).cast();
        DwmSetWindowAttribute(window, attribute, value, size_of::<T>() as u32)
    };
}

/// Bytes free where `path` is, or will be.
pub fn free_space(path: &Path) -> Option<u64> {
    let existing = path.ancestors().find(|p| p.is_dir())?;
    let mut free = 0;
    // SAFETY: the string outlives the call, which writes one number.
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(existing), Some(&mut free), None, None) }.ok()?;
    Some(free)
}
