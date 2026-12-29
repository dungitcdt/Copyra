//! Installs Copyra for the current user, without administrator rights.
//!
//! `copyra-setup [/quiet]` installs; the copy it leaves behind as
//! `uninstall.exe` removes everything again (`/uninstall`).
#![windows_subsystem = "windows"]

use std::error::Error;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Interface};
use windows_registry::CURRENT_USER;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const GUI: &[u8] = include_bytes!(concat!(env!("COPYRA_DIST"), r"\copyra-gui.exe"));
const CLI: &[u8] = include_bytes!(concat!(env!("COPYRA_DIST"), r"\copyra.exe"));

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Copyra";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const CLASSES: &str = r"Software\Classes";
const PASTE: (&str, &str) = ("Copyra.Paste", "Dán bằng Copyra");
/// Entries of earlier versions, to be removed.
const OLD_MENUS: [&str; 2] = [r"Directory\shell\Copyra.Copy", r"*\shell\Copyra.Copy"];

/// Where each menu entry goes, and how Explorer names the item clicked.
/// The dot keeps `D:\` from ending in `\"`, which would swallow the quote.
const MENUS: [(&str, (&str, &str), &str); 3] = [
    (r"Directory\Background", PASTE, r#"--paste "%V\.""#),
    ("Directory", PASTE, r#"--paste "%1\.""#),
    ("Drive", PASTE, r#"--paste "%1\.""#),
];

fn folder(variable: &str) -> Result<PathBuf> {
    env::var_os(variable)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| format!("Thiếu biến môi trường {variable}").into())
}

fn install_dir() -> Result<PathBuf> {
    Ok(folder("LOCALAPPDATA")?.join(r"Programs\Copyra"))
}

fn shortcut() -> Result<PathBuf> {
    Ok(folder("APPDATA")?.join(r"Microsoft\Windows\Start Menu\Programs\Copyra.lnk"))
}

/// Whether Ctrl+V in Explorer goes to Copyra.
fn ctrl_v() -> bool {
    let key = CURRENT_USER.open(RUN);
    key.is_ok_and(|k| k.get_string("Copyra").is_ok())
}

/// Has the app turn that on or off, which also starts or stops its
/// background process.
fn set_ctrl_v(on: bool) -> Result<()> {
    let status = Command::new(install_dir()?.join("copyra-gui.exe"))
        .args(["--ctrl-v", if on { "on" } else { "off" }])
        .current_dir(env::temp_dir())
        .status()?;
    if !status.success() {
        return Err("Không đổi được cách xử lý Ctrl+V.".into());
    }
    Ok(())
}

/// Does `work` while the background process is stopped, as a running program
/// cannot be replaced or deleted. Starts it again if that fails.
fn without_agent(work: fn() -> Result<()>) -> Result<()> {
    let was_on = ctrl_v() && install_dir()?.join("copyra-gui.exe").exists();
    if was_on {
        set_ctrl_v(false)?;
    }
    let result = work();
    if result.is_err() && was_on {
        let _ = set_ctrl_v(true);
    }
    result
}

fn install() -> Result<()> {
    // Someone who turned Ctrl+V off keeps it off after an update.
    let known = CURRENT_USER.open(UNINSTALL);
    let turned_off = !ctrl_v() && known.is_ok_and(|k| k.get_u32("CtrlV").is_ok());
    without_agent(install_files)?;
    if !turned_off {
        set_ctrl_v(true)?;
    }
    Ok(())
}

fn install_files() -> Result<()> {
    let dir = install_dir()?;
    fs::create_dir_all(&dir)?;
    let gui = dir.join("copyra-gui.exe");
    let uninstaller = dir.join("uninstall.exe");
    let own = fs::read(env::current_exe()?)?;
    for (path, data) in [
        (&gui, GUI),
        (&dir.join("copyra.exe"), CLI),
        (&uninstaller, &own),
    ] {
        // Complete before it replaces the old version.
        let new = path.with_extension("new");
        fs::write(&new, data)?;
        fs::rename(&new, path).map_err(|e| {
            let _ = fs::remove_file(&new);
            format!(
                "Không ghi được {}. Hãy đóng Copyra rồi cài lại.\n\n{e}",
                path.display()
            )
        })?;
    }

    create_shortcut(&shortcut()?, &gui)?;

    remove_old_menus();
    for (class, (verb, text), arguments) in MENUS {
        let key = CURRENT_USER.create(format!(r"{CLASSES}\{class}\shell\{verb}"))?;
        key.set_string("", text)?;
        key.set_string("Icon", format!("\"{}\"", gui.display()))?;
        // Offers the entry for any number of selected items, not just 15.
        key.set_string("MultiSelectModel", "Player")?;
        key.create("command")?
            .set_string("", format!("\"{}\" {arguments}", gui.display()))?;
    }

    let key = CURRENT_USER.create(UNINSTALL)?;
    key.set_string("DisplayName", "Copyra")?;
    key.set_string("DisplayVersion", env!("CARGO_PKG_VERSION"))?;
    key.set_string("DisplayIcon", gui.display().to_string())?;
    key.set_string("InstallLocation", dir.display().to_string())?;
    let command = format!("\"{}\" /uninstall", uninstaller.display());
    key.set_string("UninstallString", &command)?;
    key.set_string("QuietUninstallString", format!("{command} /quiet"))?;
    let size = (GUI.len() + CLI.len() + own.len()) / 1024;
    key.set_u32("EstimatedSize", size as u32)?;
    key.set_u32("NoModify", 1)?;
    key.set_u32("NoRepair", 1)?;
    // Tells later versions that this one knew about Ctrl+V.
    key.set_u32("CtrlV", 1)?;
    refresh_explorer();
    Ok(())
}

fn uninstall() -> Result<()> {
    without_agent(uninstall_files)
}

fn uninstall_files() -> Result<()> {
    let dir = install_dir()?;
    // Fails while the app is open, so this comes before anything is undone.
    for name in ["copyra-gui.exe", "copyra.exe"] {
        let path = dir.join(name);
        if path.exists() {
            fs::remove_file(&path)
                .map_err(|e| format!("Hãy đóng Copyra rồi gỡ lại.\n\n{}: {e}", path.display()))?;
        }
    }
    for (class, (verb, _), _) in MENUS {
        let _ = CURRENT_USER.remove_tree(format!(r"{CLASSES}\{class}\shell\{verb}"));
    }
    remove_old_menus();
    let _ = CURRENT_USER.remove_tree(UNINSTALL);
    let _ = fs::remove_file(shortcut()?);
    refresh_explorer();

    // A running program cannot delete itself; a hidden prompt does it shortly
    // after. `rmdir` without /s only ever removes an empty folder.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let own = dir.join("uninstall.exe");
    if own.exists() {
        Command::new("cmd")
            .raw_arg(format!(
                "/d /c ping -n 3 127.0.0.1 >nul & del \"{}\" & rmdir \"{}\"",
                own.display(),
                dir.display()
            ))
            .current_dir(env::temp_dir())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
    }
    Ok(())
}

fn remove_old_menus() {
    for path in OLD_MENUS {
        let _ = CURRENT_USER.remove_tree(format!(r"{CLASSES}\{path}"));
    }
}

fn create_shortcut(at: &Path, target: &Path) -> Result<()> {
    if let Some(dir) = at.parent() {
        fs::create_dir_all(dir)?;
    }
    // SAFETY: COM is initialised first on this, the only thread, and every
    // string outlives the call it is passed to.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(target))?;
        link.SetDescription(&HSTRING::from("Copy file và thư mục siêu nhanh"))?;
        let file: IPersistFile = link.cast()?;
        file.Save(&HSTRING::from(at), true)?;
    }
    Ok(())
}

fn refresh_explorer() {
    // SAFETY: this event takes no further arguments.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

fn message(text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    // SAFETY: both strings outlive the call.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            &HSTRING::from("Copyra"),
            style | MB_SETFOREGROUND,
        )
    }
}

fn main() {
    let has = |flag: &str| env::args().skip(1).any(|a| a.eq_ignore_ascii_case(flag));
    let (quiet, removing) = (has("/quiet"), has("/uninstall"));
    let question = if removing {
        "Gỡ Copyra khỏi máy này?"
    } else {
        "Cài Copyra cho tài khoản này?\n\nBộ cài sẽ thêm Copyra vào menu Start và menu chuột phải của Explorer, đồng thời chạy nền để Ctrl+V trong Explorer copy bằng Copyra."
    };
    if !quiet && message(question, MB_YESNO | MB_ICONQUESTION) != IDYES {
        return;
    }
    let result = if removing { uninstall() } else { install() };
    match result {
        Err(e) => {
            if !quiet {
                message(&e.to_string(), MB_OK | MB_ICONERROR);
            }
            std::process::exit(1);
        }
        Ok(()) if quiet => {}
        Ok(()) if removing => {
            message("Đã gỡ Copyra.", MB_OK | MB_ICONINFORMATION);
        }
        Ok(()) => {
            let text = "Đã cài xong.\n\nTừ giờ Ctrl+C rồi Ctrl+V trong Explorer sẽ copy bằng Copyra. Muốn tắt, mở Copyra và bỏ chọn \"Dùng Copyra khi bấm Ctrl+V trong Explorer\".";
            message(text, MB_OK | MB_ICONINFORMATION);
        }
    }
}
