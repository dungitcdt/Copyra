//! Finds the folder open in Glint, a file manager that draws everything itself
//! and tells other programs nothing about it, except through its buttons.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HWND, MAX_PATH};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
use windows::core::PWSTR;

use crate::clipboard::{self, Copied};

/// The class of its windows, which other programs made with the same toolkit
/// have too.
pub const CLASS: &str = "Zed::Window";

/// What its button is called, before the shortcut if there is one.
const BUTTON: &str = "Copy folder path";

/// What the part with the files is called.
const FILES: &str = "Files";

pub fn is_glint(window: HWND) -> bool {
    let mut path = [0; MAX_PATH as usize];
    let mut length = MAX_PATH;
    // SAFETY: the handle is closed again, and the buffer has the length given.
    unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(window, Some(&mut id));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) else {
            return false;
        };
        let name = PWSTR(path.as_mut_ptr());
        let found = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, name, &mut length);
        let _ = CloseHandle(process);
        if found.is_err() {
            return false;
        }
    }
    let path = String::from_utf16_lossy(&path[..length as usize]);
    path.to_lowercase().ends_with(r"\glint.exe")
}

/// Presses the button that copies the path of the open folder, reads it, and
/// puts `copied` back on the clipboard.
///
/// # Safety
/// COM must be initialised.
pub unsafe fn open_folder(window: HWND, copied: &Copied) -> Option<PathBuf> {
    // SAFETY: by contract.
    let (ui, files, button) = unsafe { find_button(window) }?;
    // SAFETY: only a query.
    let before = unsafe { GetClipboardSequenceNumber() };
    // SAFETY: by contract.
    unsafe {
        let pattern: IUIAutomationInvokePattern =
            button.GetCurrentPatternAs(UIA_InvokePatternId).ok()?;
        pattern.Invoke().ok()?;
    }
    let until = Instant::now() + Duration::from_millis(800);
    let mut path = None;
    while path.is_none() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
        // SAFETY: only a query.
        if unsafe { GetClipboardSequenceNumber() } != before {
            path = clipboard::text();
        }
    }
    // SAFETY: by contract.
    unsafe { give_focus(&ui, &files, &button) };
    // SAFETY: only a query.
    if unsafe { GetClipboardSequenceNumber() } != before {
        clipboard::put_back(copied);
    }
    path.map(PathBuf::from).filter(|p| p.is_absolute())
}

/// The button, and the file list that is to have the focus again after it.
///
/// # Safety
/// COM must be initialised.
unsafe fn find_button(
    window: HWND,
) -> Option<(IUIAutomation, IUIAutomationElement, IUIAutomationElement)> {
    // SAFETY: by contract.
    unsafe {
        let ui: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        // In a text box, Ctrl+V belongs to the text.
        let focus = ui.GetFocusedElement().ok()?;
        if focus.CurrentControlType().ok()? == UIA_EditControlTypeId {
            return None;
        }
        let all = ui
            .ElementFromHandle(window)
            .and_then(|root| root.FindAll(TreeScope_Descendants, &ui.ControlViewCondition()?))
            .ok()?;
        let mut buttons = (0..all.Length().ok()?)
            .filter_map(|i| all.GetElement(i).ok())
            .filter(|e| {
                let name = e.CurrentName().unwrap_or_default();
                String::from_utf16_lossy(&name).starts_with(BUTTON)
            });
        let button = buttons.next()?;
        // With two panes side by side it is not clear which one is meant.
        buttons.next().is_none().then_some(())?;
        let files = file_list(&ui, &focus, &all)?;
        Some((ui, files, button))
    }
}

/// What has the focus, or is around it, that can be given the focus again. A
/// single file cannot.
///
/// # Safety
/// COM must be initialised.
unsafe fn file_list(
    ui: &IUIAutomation,
    focus: &IUIAutomationElement,
    all: &IUIAutomationElementArray,
) -> Option<IUIAutomationElement> {
    // SAFETY: by contract.
    unsafe {
        let can = |e: &IUIAutomationElement| {
            let kind = e.CurrentControlType().unwrap_or_default();
            kind != UIA_ListItemControlTypeId
                && e.CurrentIsKeyboardFocusable()
                    .is_ok_and(|can| can.as_bool())
        };
        let walker = ui.ControlViewWalker().ok()?;
        let around =
            std::iter::successors(Some(focus.clone()), |e| walker.GetParentElement(e).ok());
        // Right after it starts, nothing in its window has the focus.
        let named = (0..all.Length().ok()?)
            .filter_map(|i| all.GetElement(i).ok())
            .filter(|e| String::from_utf16_lossy(&e.CurrentName().unwrap_or_default()) == FILES);
        around.take(8).chain(named).find(can)
    }
}

/// Gives the focus back, as the button keeps it, and the file list would get
/// no more keys.
///
/// # Safety
/// COM must be initialised.
unsafe fn give_focus(
    ui: &IUIAutomation,
    files: &IUIAutomationElement,
    button: &IUIAutomationElement,
) {
    // Glint tells of a change of focus only a moment later.
    let mut given = false;
    for _ in 0..20 {
        // SAFETY: by contract.
        let on_button = unsafe {
            let now = ui.GetFocusedElement();
            now.and_then(|now| ui.CompareElements(&now, button))
        };
        if on_button.is_ok_and(|on| on.as_bool()) {
            // SAFETY: by contract.
            given = unsafe { files.SetFocus() }.is_ok();
        } else if given {
            return;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}
