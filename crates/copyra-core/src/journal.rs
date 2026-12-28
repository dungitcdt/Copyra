//! Notes on disk that let an interrupted job carry on later.
//!
//! Each job has a `.job` file with its request, held open while it runs, and
//! one `.slot` file per worker naming the file being written at the moment.
//! Everything already copied is recognised by its size and timestamp instead,
//! so the notes stay tiny however many files there are.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::Win32::System::SystemInformation::GetTickCount64;

use crate::job::{Conflict, Options, Request};

const VERSION: &str = "copyra-job 1";

/// Where the apps keep their notes.
pub fn default_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Copyra\jobs"))
}

/// A job that stopped before the end.
#[derive(Clone, Debug)]
pub struct Pending {
    pub request: Request,
    pub started: SystemTime,
    booted: SystemTime,
    file: PathBuf,
}

/// Facts about the interrupted run that decide which files can be trusted.
#[derive(Clone, Debug)]
pub(crate) struct Resume {
    pub started: SystemTime,
    /// The computer restarted since, so cached data may never have reached the
    /// disk even where names, sizes and timestamps look right.
    pub rebooted: bool,
}

impl Pending {
    pub(crate) fn resume(&self) -> Resume {
        let gap = |a: SystemTime, b: SystemTime| a.duration_since(b).unwrap_or_default();
        let now = boot_time();
        // Clock adjustments shift the result a little without any restart.
        let shift = gap(now, self.booted).max(gap(self.booted, now));
        Resume {
            started: self.started,
            rebooted: shift > Duration::from_secs(30),
        }
    }

    /// Forgets the job and removes the files it was in the middle of writing.
    pub fn discard(&self) {
        for partial in self.salvage(false) {
            crate::copy::remove(&partial.temp);
        }
        self.forget();
    }

    /// Removes half-written files, except large ones that can be continued.
    pub(crate) fn salvage(&self, rebooted: bool) -> Vec<Partial> {
        let mut partials = Vec::new();
        for slot in slots(&self.file) {
            let Some((path, partial)) = read_slot(&slot) else {
                continue;
            };
            let ours = fs::symlink_metadata(&path).is_ok_and(|meta| {
                // Whatever is older than the job was not written by it.
                meta.is_file() && meta.created().is_ok_and(|t| t >= self.started)
            });
            match partial {
                _ if !ours => {}
                // After a restart, the data may never have reached the disk.
                Some(partial) if !rebooted => partials.push(partial),
                _ => crate::copy::remove(&path),
            }
        }
        partials
    }

    pub(crate) fn forget(&self) {
        for slot in slots(&self.file) {
            let _ = fs::remove_file(slot);
        }
        let _ = fs::remove_file(&self.file);
    }
}

/// A large file that was being copied when the job was interrupted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Partial {
    pub temp: PathBuf,
    pub target: PathBuf,
    /// The source as it was then: anything else means starting over.
    pub size: u64,
    pub modified: u128,
    /// Bytes from the start that are known to be written.
    pub done: u64,
}

fn slots(job: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(stem)) = (job.parent(), job.file_stem()) else {
        return Vec::new();
    };
    let prefix = format!("{}.", stem.to_string_lossy());
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with(&prefix) && name.ends_with(".slot")
        })
        .map(|e| e.path())
        .collect()
}

/// The file a worker was writing, with details if it was a large one.
fn read_slot(slot: &Path) -> Option<(PathBuf, Option<Partial>)> {
    let text = fs::read_to_string(slot).ok()?;
    // Longer notes may have been here before; the blank line ends this one.
    let (note, _) = text.split_once("\n\n")?;
    let mut lines = note.lines();
    let path = PathBuf::from(lines.next().filter(|l| !l.is_empty())?);
    let partial = (|| {
        Some(Partial {
            temp: path.clone(),
            target: lines.next()?.into(),
            size: lines.next()?.parse().ok()?,
            modified: lines.next()?.parse().ok()?,
            done: lines.next()?.parse().ok()?,
        })
    })();
    Some((path, partial))
}

fn boot_time() -> SystemTime {
    // SAFETY: takes no arguments and cannot fail.
    let up = Duration::from_millis(unsafe { GetTickCount64() });
    SystemTime::now() - up
}

fn millis(t: SystemTime) -> u128 {
    t.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis()
}

/// Interrupted jobs, newest first. Jobs still running are left out.
pub fn pending(dir: &Path) -> Vec<Pending> {
    let mut found: Vec<Pending> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "job"))
        .filter_map(|p| read(&p))
        .collect();
    found.sort_by_key(|p| std::cmp::Reverse(p.started));
    found
}

fn read(file: &Path) -> Option<Pending> {
    let mut text = String::new();
    // A running job shares its file with nobody, so this fails for those.
    let mut handle = OpenOptions::new().read(true).write(true).open(file).ok()?;
    handle.read_to_string(&mut text).ok()?;
    let mut lines = text.lines();
    if lines.next()? != VERSION {
        return None;
    }
    let time = |v: &str| Some(UNIX_EPOCH + Duration::from_millis(v.parse().ok()?));
    let (mut started, mut booted, mut dest, mut ended) = (None, None, None, false);
    let mut sources = Vec::new();
    let mut options = Options::default();
    for line in lines {
        let Some((key, value)) = line.split_once('=') else {
            ended = line == "end";
            continue;
        };
        match key {
            "started" => started = time(value),
            "booted" => booted = time(value),
            "conflict" => {
                options.conflict = match value {
                    "skip" => Conflict::Skip,
                    "newer" => Conflict::Newer,
                    "overwrite" => Conflict::Overwrite,
                    _ => return None,
                }
            }
            "threads" => options.threads = value.parse().ok(),
            "flush" => options.flush = value == "true",
            "verify" => options.verify = value == "true",
            "retries" => options.retries = value.parse().ok()?,
            "source" => sources.push(value.into()),
            "dest" => dest = Some(value.into()),
            _ => {}
        }
    }
    if !ended {
        return None;
    }
    options.journal = file.parent().map(Path::to_owned);
    Some(Pending {
        request: Request {
            sources,
            dest: dest?,
            options,
        },
        started: started?,
        booted: booted?,
        file: file.to_owned(),
    })
}

/// The notes of a running job.
pub(crate) struct Journal {
    pending: Pending,
    /// Open with no sharing, which marks the job as running.
    handle: Option<File>,
}

impl Journal {
    /// Paths must be absolute: a later run may have another current folder.
    pub fn create(
        dir: &Path,
        request: Request,
        first_started: Option<SystemTime>,
    ) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let now = SystemTime::now();
        let started = first_started.unwrap_or(now);
        let name = format!("{}-{}.job", millis(now), std::process::id());
        let file = dir.join(name);
        let (o, booted) = (&request.options, boot_time());
        let mut text = format!(
            "{VERSION}\nstarted={}\nbooted={}\nconflict={}\nflush={}\nverify={}\nretries={}\n",
            millis(started),
            millis(booted),
            match o.conflict {
                Conflict::Skip => "skip",
                Conflict::Newer => "newer",
                Conflict::Overwrite => "overwrite",
            },
            o.flush,
            o.verify,
            o.retries,
        );
        if let Some(n) = o.threads {
            text += &format!("threads={n}\n");
        }
        let unicode = |p: &Path| {
            p.to_str()
                .map(str::to_owned)
                .ok_or(io::Error::from(io::ErrorKind::InvalidFilename))
        };
        for s in &request.sources {
            text += &format!("source={}\n", unicode(s)?);
        }
        text += &format!("dest={}\nend\n", unicode(&request.dest)?);
        let mut handle = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&file)?;
        handle.write_all(text.as_bytes())?;
        handle.sync_all()?;
        Ok(Self {
            pending: Pending {
                request,
                started,
                booted,
                file,
            },
            handle: Some(handle),
        })
    }

    pub fn slot(&self, name: impl std::fmt::Display) -> Slot {
        let path = self.pending.file.with_extension(format!("{name}.slot"));
        Slot(File::create(path).ok())
    }

    /// Ends the job. Returns what is needed to carry on if it is not complete.
    pub fn close(mut self, complete: bool) -> Option<Pending> {
        self.handle = None;
        if complete {
            self.pending.forget();
            return None;
        }
        // Workers clean up after themselves, so no slot matters any more.
        for slot in slots(&self.pending.file) {
            let _ = fs::remove_file(slot);
        }
        Some(self.pending)
    }
}

/// Names the file one worker is writing. Notes survive the process being
/// killed; they are not forced to the disk, which would cost too much.
pub(crate) struct Slot(Option<File>);

impl Slot {
    pub fn none() -> Self {
        Self(None)
    }

    pub fn set(&self, path: &Path) {
        if let Some(path) = path.to_str() {
            self.write(&format!("{path}\n\n"));
        }
    }

    pub fn set_partial(&self, p: &Partial) {
        if let (Some(temp), Some(target)) = (p.temp.to_str(), p.target.to_str()) {
            let (size, modified, done) = (p.size, p.modified, p.done);
            self.write(&format!("{temp}\n{target}\n{size}\n{modified}\n{done}\n\n"));
        }
    }

    /// One write, so that being killed cannot leave half a note.
    fn write(&self, note: &str) {
        if let Some(f) = &self.0 {
            let _ = f.seek_write(note.as_bytes(), 0);
        }
    }

    pub fn clear(&self) {
        self.write("\n\n");
    }
}
