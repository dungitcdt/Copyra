//! The background half: sees Ctrl+V in Explorer's file lists and in Glint, and hands the
//! paste to Copyra. Whatever Copyra should not handle goes back to them.

use std::cell::Cell;
use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::IsClipboardFormatAvailable;
use windows::Win32::System::Ole::CF_HDROP;
use windows::Win32::System::Threading::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, PCWSTR, w};
use windows_registry::CURRENT_USER;

use crate::clipboard::{self, Copied};
use crate::glint;

/// Exists for as long as the agent runs; setting it asks the agent to stop.
const STOP: PCWSTR = w!(r"Local\CopyraAgentStop");
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "Copyra";
/// A key code that is not assigned to anything.
const NOTHING: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);
/// Marks the keys this program sends, so that it lets them through.
const OURS: usize = 0x436f_7079;

/// Whether the agent starts with Windows.
pub fn enabled() -> bool {
    let key = CURRENT_USER.open(RUN);
    key.is_ok_and(|k| k.get_string(NAME).is_ok())
}

/// Turns Ctrl+V on or off, now and for the next sign-ins.
pub fn set_enabled(on: bool) -> io::Result<()> {
    let key = CURRENT_USER.create(RUN).map_err(io::Error::from)?;
    if on {
        let exe = std::env::current_exe()?;
        key.set_string(NAME, format!("\"{}\" --agent", exe.display()))?;
        Command::new(exe).arg("--agent").spawn()?;
    } else {
        if enabled() {
            key.remove_value(NAME)?;
        }
        stop();
    }
    Ok(())
}

/// Asks the agent to stop and waits until it has.
fn stop() {
    for _ in 0..60 {
        // SAFETY: a constant name; the handle is closed right away, so that
        // the event disappears together with the agent.
        unsafe {
            let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, STOP) else {
                return;
            };
            let _ = SetEvent(event);
            let _ = CloseHandle(event);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A Ctrl+V that was kept from Explorer.
struct Paste {
    window: HWND,
    place: Place,
}

enum Place {
    /// A file list of Explorer.
    Explorer(HWND),
    Glint,
}

// SAFETY: window handles are plain numbers, valid in every thread.
unsafe impl Send for Paste {}

static PASTES: OnceLock<Sender<Paste>> = OnceLock::new();

thread_local! {
    /// When the V key now held down was last seen, if it was kept.
    static KEPT: Cell<Option<u32>> = const { Cell::new(None) };
}

/// Runs until asked to stop. Returns at once if an agent already runs.
pub fn run() {
    // SAFETY: a constant name, and the last error is read right after.
    let (event, exists) = unsafe {
        let event = CreateEventW(None, false, false, STOP);
        (event, GetLastError() == ERROR_ALREADY_EXISTS)
    };
    let Ok(event) = event else { return };
    if exists {
        return;
    }
    let (send, pastes) = channel();
    let _ = PASTES.set(send);
    // Without this the folder it was started in could not be deleted.
    let _ = std::env::set_current_dir(std::env::temp_dir());
    // Windows drops slow hooks, so the real work has a thread of its own.
    std::thread::spawn(move || work(pastes));

    // SAFETY: the callback matches the hook type, and this thread keeps
    // taking messages, which is what makes Windows call it.
    unsafe {
        let Ok(hook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), None, 0) else {
            return;
        };
        while MsgWaitForMultipleObjects(Some(&[event]), false, INFINITE, QS_ALLINPUT)
            != WAIT_OBJECT_0
        {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
        let _ = UnhookWindowsHookEx(hook);
    }
}

/// Called for every key press on the system. Looks at V and nothing else.
unsafe extern "system" fn on_key(code: i32, kind: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: Windows passes a valid structure with this code.
        let key = unsafe { *(data.0 as *const KBDLLHOOKSTRUCT) };
        if key.vkCode == u32::from(VK_V.0) && key.dwExtraInfo != OURS && keep(kind, &key) {
            return LRESULT(1);
        }
    }
    // SAFETY: passes on what came in.
    unsafe { CallNextHookEx(None, code, kind, data) }
}

/// Whether this event of the V key is Copyra's and not for Explorer.
fn keep(kind: WPARAM, key: &KBDLLHOOKSTRUCT) -> bool {
    let kept = KEPT.take();
    if !matches!(kind.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
        return kept.is_some();
    }
    let others = [VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN];
    if !is_held(VK_CONTROL) || others.into_iter().any(is_held) {
        return false;
    }
    // Holding the keys repeats them, but must not paste again.
    let repeats = kept.is_some_and(|t| key.time.wrapping_sub(t) < 1200);
    if !repeats {
        let Some(paste) = file_list() else {
            return false;
        };
        if PASTES.get().is_none_or(|p| p.send(paste).is_err()) {
            return false;
        }
    }
    KEPT.set(Some(key.time));
    true
}

fn is_held(key: VIRTUAL_KEY) -> bool {
    // SAFETY: takes a plain value.
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

/// The file list with the keyboard focus, if files are on the clipboard.
/// While a file is being renamed the focus is on a text box instead.
fn file_list() -> Option<Paste> {
    // SAFETY: only queries, with a structure of the size it states.
    unsafe {
        IsClipboardFormatAvailable(u32::from(CF_HDROP.0)).ok()?;
        let window = GetForegroundWindow();
        let class_name = class(window);
        if class_name == glint::CLASS && glint::is_glint(window) {
            let place = Place::Glint;
            return Some(Paste { window, place });
        }
        if !["CabinetWClass", "Progman", "WorkerW"].contains(&class_name.as_str()) {
            return None;
        }
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        GetGUIThreadInfo(GetWindowThreadProcessId(window, None), &mut info).ok()?;
        let view = GetParent(info.hwndFocus).ok()?;
        if class(view) != "SHELLDLL_DefView" {
            return None;
        }
        let place = Place::Explorer(view);
        Some(Paste { window, place })
    }
}

fn class(window: HWND) -> String {
    let mut name = [0; 64];
    // SAFETY: writes no more than the buffer holds.
    let n = unsafe { GetClassNameW(window, &mut name) };
    String::from_utf16_lossy(&name[..n as usize])
}

fn work(pastes: Receiver<Paste>) {
    for paste in pastes {
        let copied = clipboard::copied();
        let dest = if copied.cut || copied.files.is_empty() {
            None
        } else {
            folder_of(&paste, &copied).filter(|dest| suits(&copied, dest))
        };
        let started = dest.is_some_and(|dest| {
            // Windows lets a program open windows in front only if it was the
            // last to receive input, so press a key that does nothing.
            send(&[(NOTHING, false), (NOTHING, true)]);
            std::env::current_exe()
                .and_then(|exe| Command::new(exe).arg("--paste").arg(dest).spawn())
                .is_ok()
        });
        if !started {
            give_back(&paste);
        }
    }
}

/// Whether Copyra does with these files what the user expects of Explorer.
fn suits(copied: &Copied, dest: &Path) -> bool {
    // Moving, and duplicating within a folder, are left to Explorer.
    !copied.cut
        && !copied.files.is_empty()
        && copied.files.iter().all(|f| {
            f.symlink_metadata().is_ok_and(|m| !m.is_symlink())
                && f.parent().is_some_and(|p| !same(p, dest))
                && !dest.ancestors().any(|a| same(a, f))
        })
        && writable(dest)
}

/// Compares names only. Another spelling of the same folder is caught when
/// the copy starts.
fn same(a: &Path, b: &Path) -> bool {
    a.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase()
}

/// Explorer can ask for administrator rights where they are needed.
fn writable(dir: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    let name = format!(".copyra-{}.probe", std::process::id());
    dir.is_dir()
        && std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .open(dir.join(name))
            .is_ok()
}

/// The folder that is open, unless it is a virtual one such as "This PC".
fn folder_of(paste: &Paste, copied: &Copied) -> Option<PathBuf> {
    // SAFETY: COM is initialised around its use, and every interface is
    // released before that ends.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        let folder = match paste.place {
            Place::Explorer(view) => find_folder(view),
            Place::Glint => glint::open_folder(paste.window, copied),
        };
        CoUninitialize();
        folder
    }
}

/// # Safety
/// COM must be initialised.
unsafe fn find_folder(view: HWND) -> Option<PathBuf> {
    // SAFETY: by contract; lists and strings from COM are freed once used.
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
        let none = VARIANT::default();
        let options = SWFO_NEEDDISPATCH;
        // The desktop is not on the list of windows.
        let desktop = windows.FindWindowSW(&none, &none, SWC_DESKTOP, &mut 0, options);
        let others = (0..windows.Count().ok()?).map(|i| windows.Item(&VARIANT::from(i)));
        let shell_view = others.chain([desktop]).flatten().find_map(|w| {
            let browser: IShellBrowser = IUnknown_QueryService(&w, &SID_STopLevelBrowser).ok()?;
            let found = browser.QueryActiveShellView().ok()?;
            // Tabs of one window differ only in this.
            (found.GetWindow().ok()? == view).then_some(found)
        })?;
        let folder: IPersistFolder2 = shell_view.cast::<IFolderView>().ok()?.GetFolder().ok()?;
        let id = folder.GetCurFolder().ok()?;
        let path = SHGetNameFromIDList(id, SIGDN_FILESYSPATH);
        CoTaskMemFree(Some(id as *const _));
        let path = path.ok()?;
        let text = OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.0 as *const _));
        Some(text.into())
    }
}

/// Lets the file manager have the Ctrl+V after all.
fn give_back(paste: &Paste) {
    // SAFETY: only a query.
    if unsafe { GetForegroundWindow() } != paste.window {
        return;
    }
    let v = [(VK_V, false), (VK_V, true)];
    if is_held(VK_CONTROL) {
        send(&v);
    } else {
        send(&[(VK_CONTROL, false), v[0], v[1], (VK_CONTROL, true)]);
    }
}

/// Presses (`false`) and releases (`true`) keys.
fn send(keys: &[(VIRTUAL_KEY, bool)]) {
    let inputs: Vec<_> = keys
        .iter()
        .map(|&(key, up)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key,
                    dwFlags: if up {
                        KEYEVENTF_KEYUP
                    } else {
                        Default::default()
                    },
                    dwExtraInfo: OURS,
                    ..Default::default()
                },
            },
        })
        .collect();
    // SAFETY: valid structures of the size stated.
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_to_explorer_what_it_does_better() {
        let temp = std::env::temp_dir().join(format!("copyra-agent-{}", std::process::id()));
        let (from, to) = (temp.join("from"), temp.join("to"));
        std::fs::create_dir_all(from.join("dir")).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(from.join("a.txt"), "a").unwrap();
        let copied = |cut, names: &[&str]| Copied {
            cut,
            files: names.iter().map(|n| from.join(n)).collect(),
            ..Default::default()
        };

        assert!(suits(&copied(false, &["a.txt", "dir"]), &to));
        assert!(!suits(&copied(true, &["a.txt"]), &to));
        assert!(!suits(&copied(false, &[]), &to));
        assert!(!suits(&copied(false, &["missing"]), &to));
        let upper = PathBuf::from(from.to_string_lossy().to_uppercase());
        assert!(!suits(&copied(false, &["a.txt"]), &upper));
        assert!(!suits(&copied(false, &["dir"]), &from.join("dir")));
        assert!(!suits(&copied(false, &["a.txt"]), &temp.join("none")));
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), 0);

        std::fs::remove_dir_all(&temp).unwrap();
    }
}
