# Copyra

**Blazing-fast file copy for Windows.**

Copyra copies files and folders in parallel, with a modern desktop app, an
entry in Explorer's right-click menu, and a command line tool.

> 🚧 Early development. Not ready for production use yet.

## Use

Copy files in Explorer with Ctrl+C, right-click the destination folder and
choose **Dán bằng Copyra**. On Windows 11 the entry is under *Show more
options* (Shift+F10). Or open Copyra and drop files on its window.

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
