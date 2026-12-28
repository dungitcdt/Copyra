//! Copying a single file safely.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::job::{Conflict, Options, Shared};
use crate::journal::{Partial, Resume, Slot};
use crate::{verify, win};

/// New files smaller than this are written under their final name. A temporary
/// name would only matter if the process were killed within those few
/// milliseconds, and renaming makes small files take about three times as long.
/// Replacing an existing file always goes through a temporary one.
const TEMP_FROM: u64 = 1024 * 1024;
/// Interrupted files at least this big carry on where they stopped.
const CONTINUE_FROM: u64 = 128 * 1024 * 1024;
/// How often to note the position in such a file.
const NOTE_EVERY: u64 = 32 * 1024 * 1024;
/// CopyFile2 has several blocks in flight, so the last few may have gaps.
const IN_FLIGHT: u64 = 32 * 1024 * 1024;
/// On a hard disk, files this big are copied one at a time.
const ALONE_FROM: u64 = 8 * 1024 * 1024;

pub struct Task {
    pub from: PathBuf,
    pub to: PathBuf,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// This job created the folder, so nothing can be in the way.
    pub fresh: bool,
}

pub enum Outcome {
    Copied,
    Skipped,
}

/// Bytes this file has added to the shared counters, to be settled at the end.
#[derive(Default)]
pub struct Counted {
    pub copied: u64,
    pub verified: u64,
}

/// What stays the same for every file of a job.
pub struct Context<'a> {
    pub s: &'a Shared,
    pub options: &'a Options,
    pub resume: Option<&'a Resume>,
    /// Large files to carry on with, by target.
    pub partials: Mutex<HashMap<PathBuf, (Partial, Slot)>>,
    /// Held while copying a large file if a hard disk is involved.
    pub alone: Option<Mutex<()>>,
}

pub fn copy_one(c: &Context, t: &Task, slot: &Slot, counted: &mut Counted) -> io::Result<Outcome> {
    let Context {
        s, options, resume, ..
    } = *c;
    let existing = if t.fresh {
        None
    } else {
        fs::symlink_metadata(&t.to).ok()
    };
    if let Some(existing) = &existing
        && !replace(s, t, existing, options, resume)?
    {
        return Ok(Outcome::Skipped);
    }
    // Replacing a file the interrupted run left damaged is not a conflict.
    let overwrite = existing.is_some();

    let direct = !overwrite && t.size < TEMP_FROM && !options.flush && !options.verify;
    if direct {
        slot.set(&t.to);
        let result = win::copy_file(&t.from, &t.to, &mut on_progress(s, t, counted));
        slot.clear();
        match result {
            // Someone else created it since the check.
            Err(e) if is_exists(&e) => {
                return match options.conflict {
                    Conflict::Skip => Ok(Outcome::Skipped),
                    _ => Err(e),
                };
            }
            other => return other.map(|()| Outcome::Copied),
        }
    }

    let _alone = c
        .alone
        .as_ref()
        .filter(|_| t.size >= ALONE_FROM)
        .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()));

    let modified = t.modified.map_or(0, nanos);
    let previous = c.partials.lock().unwrap().remove(&t.to);
    let (mut partial, own_slot, carry_on) = match previous {
        Some((p, own)) if p.size == t.size && p.modified == modified && win::plain(&t.from) => {
            (p, Some(own), true)
        }
        other => {
            if let Some((stale, _)) = other {
                remove(&stale.temp);
            }
            let new = Partial {
                temp: temp_path(&t.to),
                target: t.to.clone(),
                size: t.size,
                modified,
                done: 0,
            };
            (new, None, false)
        }
    };
    let slot = own_slot.as_ref().unwrap_or(slot);
    let temp = partial.temp.clone();
    if carry_on {
        slot.set_partial(&partial);
    } else {
        slot.set(&temp);
    }
    let copied = {
        let start = partial.done;
        let mut progress = on_progress(s, t, counted);
        let mut progress = |done: u64| {
            let safe = done.saturating_sub(IN_FLIGHT);
            if t.size >= CONTINUE_FROM && safe >= partial.done + NOTE_EVERY {
                partial.done = safe;
                slot.set_partial(&partial);
            }
            progress(done)
        };
        if carry_on {
            win::continue_file(&t.from, &temp, start, &mut progress)
        } else {
            win::copy_file(&t.from, &temp, &mut progress)
        }
    };
    let result = copied.and_then(|()| {
        if options.verify {
            let same = verify::same_content(&t.from, &temp, &mut |n| {
                counted.verified += n;
                s.verified_bytes.fetch_add(n, Relaxed);
                s.proceed()
            })?;
            if !same {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Nội dung sau khi copy không khớp với file gốc",
                ));
            }
        }
        if options.flush {
            flush(&temp)?;
        }
        match win::rename(&temp, &t.to, overwrite) {
            // Someone else created it while we were copying.
            Err(e) if is_exists(&e) && options.conflict == Conflict::Skip => {
                remove(&temp);
                Ok(Outcome::Skipped)
            }
            other => other.map(|()| Outcome::Copied),
        }
    });
    if result.is_err() {
        remove(&temp);
    }
    slot.clear();
    result
}

/// Whether to write over the file that is already there.
fn replace(
    s: &Shared,
    t: &Task,
    existing: &fs::Metadata,
    options: &Options,
    resume: Option<&Resume>,
) -> io::Result<bool> {
    if let Some(resume) = resume {
        let ours = existing.created().is_ok_and(|c| c >= resume.started);
        let alike = existing.len() == t.size && same_time(t.modified, existing.modified().ok());
        if alike && !resume.rebooted {
            return Ok(false);
        }
        // After a restart, looks prove nothing: compare the content.
        if resume.rebooted && (ours || (alike && options.conflict != Conflict::Skip)) {
            return Ok(!alike || !verify::same_content(&t.from, &t.to, &mut |_| s.proceed())?);
        }
    }
    Ok(match options.conflict {
        Conflict::Skip => false,
        Conflict::Newer => {
            matches!((t.modified, existing.modified()), (Some(a), Ok(b)) if a > b)
        }
        Conflict::Overwrite => true,
    })
}

/// FAT drives only keep timestamps to the nearest two seconds.
fn same_time(a: Option<SystemTime>, b: Option<SystemTime>) -> bool {
    let (Some(a), Some(b)) = (a, b) else {
        return false;
    };
    let gap = a.duration_since(b).unwrap_or_else(|e| e.duration());
    gap <= Duration::from_secs(2)
}

fn on_progress<'a>(
    s: &'a Shared,
    t: &'a Task,
    counted: &'a mut Counted,
) -> impl FnMut(u64) -> bool + 'a {
    move |done| {
        let done = done.min(t.size);
        s.copied_bytes
            .fetch_add(done.saturating_sub(counted.copied), Relaxed);
        counted.copied = done.max(counted.copied);
        s.proceed()
    }
}

fn nanos(t: SystemTime) -> u128 {
    t.duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos()
}

fn is_exists(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::AlreadyExists
}

/// A short unique name next to the target, so the rename stays on one volume.
fn temp_path(target: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Relaxed);
    // Process ids get reused; the time keeps leftovers of a crash apart.
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.unwrap_or_default().as_micros();
    target.with_file_name(format!(".copyra-{}-{now:x}-{n}.tmp", std::process::id()))
}

/// Read-only files cannot be opened for writing or deleted until the
/// attribute, copied from the source, is lifted.
fn set_readonly(path: &Path, readonly: bool) -> io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_readonly(readonly);
    fs::set_permissions(path, permissions)
}

fn flush(path: &Path) -> io::Result<()> {
    let readonly = fs::metadata(path)?.permissions().readonly();
    if readonly {
        set_readonly(path, false)?;
    }
    OpenOptions::new().write(true).open(path)?.sync_all()?;
    if readonly {
        set_readonly(path, true)?;
    }
    Ok(())
}

pub fn remove(path: &Path) {
    if fs::remove_file(path).is_err() && path.exists() {
        let _ = set_readonly(path, false);
        let _ = fs::remove_file(path);
    }
}
