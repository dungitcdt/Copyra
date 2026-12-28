use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;

use windows::Win32::Storage::FileSystem::{FILE_FLAG_NO_BUFFERING, FILE_FLAG_SEQUENTIAL_SCAN};

const BLOCK: usize = 1024 * 1024;
/// Unbuffered reads need a buffer aligned to the disk's sector, at most 4 KB.
const ALIGN: usize = 4096;

/// Compares two files by BLAKE3 hash. `b` is read from the disk itself rather
/// than from the Windows cache, so this catches data that was written badly.
/// `on_read` gets the bytes compared since its last call and returns `false`
/// to cancel.
pub fn same_content(a: &Path, b: &Path, on_read: &mut dyn FnMut(u64) -> bool) -> io::Result<bool> {
    let open = |path, flags| OpenOptions::new().read(true).custom_flags(flags).open(path);
    let mut a = open(a, FILE_FLAG_SEQUENTIAL_SCAN.0)?;
    let mut b = open(b, FILE_FLAG_NO_BUFFERING.0)?;
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let mut memory = vec![0u8; 2 * BLOCK + ALIGN];
    let start = memory.as_ptr().align_offset(ALIGN);
    let (block_a, block_b) = memory[start..start + 2 * BLOCK].split_at_mut(BLOCK);
    let (mut hash_a, mut hash_b) = (blake3::Hasher::new(), blake3::Hasher::new());
    loop {
        let n = fill(&mut a, block_a)?;
        let m = fill(&mut b, block_b)?;
        hash_a.update(&block_a[..n]);
        hash_b.update(&block_b[..m]);
        if n != m {
            return Ok(false);
        }
        if !on_read(n as u64) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if n < BLOCK {
            return Ok(hash_a.finalize() == hash_b.finalize());
        }
    }
}

/// Reads whole blocks, so every unbuffered read starts at an aligned offset.
fn fill(file: &mut File, block: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < block.len() {
        match file.read(&mut block[n..]) {
            // An unbuffered read is only short at the end of the file.
            Ok(got) if got % 512 != 0 || got == 0 => return Ok(n + got),
            Ok(got) => n += got,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}
