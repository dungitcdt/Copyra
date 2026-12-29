# Copyra

**Blazing-fast file copy for Windows.**

<p>
  <img src="docs/copying-dark.png" width="430" alt="Copyra copying a file, dark theme">
  <img src="docs/copying-light.png" width="430" alt="Copyra copying a file, light theme">
  <img src="docs/question.png" width="430" alt="Copyra asking what to do with files that already exist">
</p>

Copyra copies files and folders in parallel, with a modern desktop app, an
entry in Explorer's right-click menu, and a command line tool.

> 🚧 Early development. Not ready for production use yet.

## Use

Once installed, Ctrl+C and Ctrl+V in Explorer or Glint copy with Copyra. Short
copies finish without a window; longer ones show their progress, and Copyra asks
what to do when files already exist. A small background process watches for
Ctrl+V in the file lists of these two only; turn it off in Copyra's window.

Glint does not tell which folder is open, so Copyra presses its "Copy folder
path" button and then puts the clipboard back. This needs Glint in English and a
single pane; otherwise Glint pastes by itself.

Still done by Explorer or Glint: moving (Ctrl+X), duplicating within a folder, folders
that need administrator rights, and pasting with the toolbar or the regular
menu entry. Ctrl+Z does not undo what Copyra copied.

You can also right-click a folder and choose **Dán bằng Copyra** (on Windows 11
under *Show more options*, Shift+F10).

```powershell
copyra D:\Photos E:\Backup            # copies into E:\Backup\Photos
copyra D:\Photos E:\Backup --verify   # reads everything back and compares hashes
copyra --resume                       # carries on with an interrupted copy
copyra --help
```

## Build

Needs Rust (MSVC toolchain).

```powershell
cargo test
powershell -ExecutionPolicy Bypass -File scripts\package.ps1   # dist\copyra-setup.exe
powershell -ExecutionPolicy Bypass -File scripts\bench.ps1 -From C: -To E: -Kind small
```

## Good to know

- Existing files are skipped unless you ask to overwrite them.
- Symbolic links and junctions are not copied; the summary counts them.
- Files of 1 MB or more, and files being replaced, are written under a
  temporary name and renamed when complete.
- Files that are in use, or cut off by the network, are tried again three times.
- An interrupted job can be continued. Finished files are recognised by size
  and timestamp, or by content if Windows restarted in between. Files of 128 MB
  or more carry on where they stopped if Copyra was killed.
- A power cut can still damage files that Windows had not yet written to disk.
  `copyra --flush` prevents that, at a large cost in speed.

The app uses the font [Be Vietnam Pro](crates/copyra-gui/assets/be-vietnam-pro),
licensed under the SIL Open Font License.
