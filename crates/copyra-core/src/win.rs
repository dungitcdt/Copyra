//! Thin safe wrappers over the Win32 calls the engine needs.

use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use windows::Win32::Storage::FileSystem::*;
use windows::core::PCWSTR;

pub fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Turns `HRESULT_FROM_WIN32` values back into plain OS error codes.
fn to_io(e: windows::core::Error) -> io::Error {
    let hr = e.code().0 as u32;
    if hr >> 16 == 0x8007 {
        io::Error::from_raw_os_error((hr & 0xFFFF) as i32)
    } else {
        io::Error::from_raw_os_error(hr as i32)
    }
}

/// Copies one file with its attributes, timestamps and alternate streams.
/// Fails if `to` exists. `on_progress` gets the bytes copied so far and
/// returns `false` to cancel.
pub fn copy_file(
    from: &Path,
    to: &Path,
    mut on_progress: &mut dyn FnMut(u64) -> bool,
) -> io::Result<()> {
    unsafe extern "system" fn routine(
        msg: *const COPYFILE2_MESSAGE,
        ctx: *const c_void,
    ) -> COPYFILE2_MESSAGE_ACTION {
        // SAFETY: `ctx` is the `&mut &mut dyn FnMut` below, which outlives the
        // CopyFile2 call, and CopyFile2 makes its callbacks one at a time.
        let (msg, f) = unsafe { (&*msg, &mut *(ctx as *mut &mut dyn FnMut(u64) -> bool)) };
        if msg.Type != COPYFILE2_CALLBACK_CHUNK_FINISHED {
            return COPYFILE2_PROGRESS_CONTINUE;
        }
        // SAFETY: the message type selects this union member.
        let done = unsafe { msg.Info.ChunkFinished.uliTotalBytesTransferred };
        match catch_unwind(AssertUnwindSafe(|| f(done))) {
            Ok(true) => COPYFILE2_PROGRESS_CONTINUE,
            _ => COPYFILE2_PROGRESS_CANCEL,
        }
    }

    let params = COPYFILE2_EXTENDED_PARAMETERS {
        dwSize: size_of::<COPYFILE2_EXTENDED_PARAMETERS>() as u32,
        dwCopyFlags: COPY_FILE_FAIL_IF_EXISTS,
        pProgressRoutine: Some(routine),
        pvCallbackContext: (&raw mut on_progress).cast(),
        ..Default::default()
    };
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both strings are NUL-terminated and, like `params`, outlive the call.
    unsafe { CopyFile2(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), Some(&params)) }.map_err(to_io)
}

/// Renames within one folder. Without `replace`, fails if `to` exists.
pub fn rename(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    let flags = if replace {
        MOVEFILE_REPLACE_EXISTING
    } else {
        MOVE_FILE_FLAGS(0)
    };
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both strings are NUL-terminated and outlive the call.
    unsafe { MoveFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), flags) }.map_err(to_io)
}

/// Whether a file is nothing but its content: no alternate streams, and not
/// encrypted, compressed or sparse.
pub fn plain(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    let special = FILE_ATTRIBUTE_ENCRYPTED | FILE_ATTRIBUTE_COMPRESSED | FILE_ATTRIBUTE_SPARSE_FILE;
    if !std::fs::metadata(path).is_ok_and(|m| m.file_attributes() & special.0 == 0) {
        return false;
    }
    let name = wide(path);
    let mut data = WIN32_FIND_STREAM_DATA::default();
    // SAFETY: `name` is NUL-terminated, `data` is the struct that the info
    // level asks for, and the search handle is closed once.
    unsafe {
        let find = FindFirstStreamW(
            PCWSTR(name.as_ptr()),
            FindStreamInfoStandard,
            (&raw mut data).cast(),
            None,
        );
        let Ok(find) = find else {
            return false;
        };
        let more = FindNextStreamW(find, (&raw mut data).cast()).is_ok();
        let _ = FindClose(find);
        !more
    }
}

/// Finishes a copy whose first `start` bytes are already in `to`, a file left
/// by an interrupted [`copy_file`].
pub fn continue_file(
    from: &Path,
    to: &Path,
    start: u64,
    on_progress: &mut dyn FnMut(u64) -> bool,
) -> io::Result<()> {
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};

    let mut source = std::fs::OpenOptions::new()
        .read(true)
        // Nobody may change the source meanwhile, as with CopyFile2.
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_SEQUENTIAL_SCAN.0)
        .open(from)?;
    let meta = source.metadata()?;
    let mut target = std::fs::OpenOptions::new().write(true).open(to)?;
    source.seek(SeekFrom::Start(start))?;
    target.seek(SeekFrom::Start(start))?;
    let mut block = vec![0; 1024 * 1024];
    let mut done = start;
    loop {
        if !on_progress(done) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = source.read(&mut block)?;
        if n == 0 {
            break;
        }
        target.write_all(&block[..n])?;
        done += n as u64;
    }
    target.set_len(done)?;
    target.set_modified(meta.modified()?)?;
    drop(target);
    let name = wide(to);
    let attributes = FILE_FLAGS_AND_ATTRIBUTES(meta.file_attributes());
    // SAFETY: `name` is NUL-terminated and outlives the call.
    unsafe { SetFileAttributesW(PCWSTR(name.as_ptr()), attributes) }.map_err(to_io)
}
