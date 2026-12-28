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
const CLASSES: &str = r"Software\Classes";
const PASTE: (&str, &str) = ("Copyra.Paste", "Dán bằng Copyra");
const COPY: (&str, &str) = ("Copyra.Copy", "Copy bằng Copyra…");

/// Where each menu entry goes, and how Explorer names the item clicked.
/// The dot keeps `D:\` from ending in `\"`, which would swallow the quote.
const MENUS: [(&str, (&str, &str), &str); 5] = [
    (r"Directory\Background", PASTE, r#"--paste "%V\.""#),
    ("Directory", PASTE, r#"--paste "%1\.""#),
    ("Drive", PASTE, r#"--paste "%1\.""#),
    ("Directory", COPY, r#""%1""#),
    ("*", COPY, r#""%1""#),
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

fn install() -> Result<()> {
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
    refresh_explorer();
    Ok(())
}

fn uninstall() -> Result<()> {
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
        "Cài Copyra cho tài khoản này?\n\nBộ cài sẽ thêm Copyra vào menu Start và vào menu chuột phải của Explorer."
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
            let text = "Đã cài xong.\n\nTrong Explorer: chọn file, bấm Ctrl+C, rồi bấm chuột phải vào thư mục đích và chọn \"Dán bằng Copyra\". Trên Windows 11, mục này nằm trong \"Show more options\" (Shift+F10).";
            message(text, MB_OK | MB_ICONINFORMATION);
        }
    }
}
