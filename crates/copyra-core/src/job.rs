use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded};

use crate::copy::{Context, Counted, Outcome, Task, copy_one, remove};
use crate::disk::{DiskKind, default_threads};
use crate::journal::{Journal, Pending, Slot};
use crate::path;

/// Scanned files waiting to be copied. Bounds memory on huge trees.
const QUEUE: usize = 100_000;

/// First wait before trying failed files again; it doubles each time.
const RETRY_AFTER: Duration = Duration::from_millis(500);

/// What to do when the destination file already exists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Conflict {
    #[default]
    Skip,
    Overwrite,
    /// Overwrite only when the source was modified more recently.
    Newer,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub conflict: Conflict,
    /// `None` picks a count from the kinds of disk involved.
    pub threads: Option<usize>,
    /// Force each file onto the disk before giving it its final name, so that
    /// even a power cut cannot leave a damaged file. Slow for small files.
    pub flush: bool,
    /// Read every file back from the disk and compare hashes with the source.
    pub verify: bool,
    /// How many more times to try files that fail for a passing reason, such
    /// as being in use or the network dropping out.
    pub retries: u32,
    /// Folder for the notes that let an interrupted job carry on.
    /// `None` keeps no notes.
    pub journal: Option<PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            conflict: Conflict::Skip,
            threads: None,
            flush: false,
            verify: false,
            retries: 3,
            journal: None,
        }
    }
}

/// What to copy where. Each source goes *into* the folder `dest`, as in
/// Explorer.
#[derive(Clone, Debug)]
pub struct Request {
    pub sources: Vec<PathBuf>,
    pub dest: PathBuf,
    pub options: Options,
}

#[derive(Clone, Debug)]
pub struct Failure {
    pub path: String,
    pub message: String,
}

#[derive(Debug)]
pub enum StartError {
    NoSource,
    Source(PathBuf, io::Error),
    Destination(PathBuf, io::Error),
    /// The source already is in the destination folder.
    SameFolder(PathBuf),
    /// The destination is inside the source folder.
    InsideItself(PathBuf),
    /// Two sources would get the same name.
    DuplicateName(String),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::NoSource => write!(f, "Chưa chọn file hoặc thư mục nguồn"),
            Self::Source(p, e) => write!(f, "Không đọc được nguồn {}: {e}", path::display(p)),
            Self::Destination(p, e) => {
                write!(f, "Không dùng được thư mục đích {}: {e}", path::display(p))
            }
            Self::SameFolder(p) => {
                write!(f, "{} đã nằm sẵn trong thư mục đích", path::display(p))
            }
            Self::InsideItself(p) => {
                write!(f, "Thư mục đích nằm bên trong nguồn {}", path::display(p))
            }
            Self::DuplicateName(n) => write!(f, "Có nhiều nguồn cùng tên \"{n}\""),
        }
    }
}

impl std::error::Error for StartError {}

/// A snapshot of a running or finished job.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    /// Totals keep growing until this is set.
    pub scan_done: bool,
    pub finished: bool,
    pub cancelled: bool,
    pub total_files: u64,
    pub total_bytes: u64,
    pub copied_files: u64,
    pub copied_bytes: u64,
    pub skipped_files: u64,
    pub skipped_bytes: u64,
    /// Symbolic links and junctions, which are not copied.
    pub skipped_links: u64,
    /// Failed files and folders.
    pub failed: u64,
    pub failed_bytes: u64,
    /// Set when files are read back and compared.
    pub verify: bool,
    pub verified_bytes: u64,
    /// Files waiting for another try.
    pub retrying: u64,
    pub paused: bool,
    /// Without the time spent paused.
    pub elapsed: Duration,
    pub threads: usize,
}

impl Progress {
    /// Work done and work in all, in bytes, or in files if all are empty.
    pub fn work(&self) -> (u64, u64) {
        if self.total_bytes > 0 {
            // Verifying reads everything again, so it counts as much as copying.
            let settled = self.skipped_bytes + self.failed_bytes;
            if self.verify {
                let done = self.copied_bytes + self.verified_bytes + 2 * settled;
                (done, 2 * self.total_bytes)
            } else {
                (self.copied_bytes + settled, self.total_bytes)
            }
        } else {
            (self.copied_files + self.skipped_files, self.total_files)
        }
    }

    pub fn fraction(&self) -> f32 {
        let (done, total) = self.work();
        if total == 0 {
            return if self.finished { 1.0 } else { 0.0 };
        }
        (done as f64 / total as f64).min(1.0) as f32
    }
}

#[derive(Default)]
pub(crate) struct Shared {
    cancel: AtomicBool,
    stopped: AtomicBool,
    scan_done: AtomicBool,
    total_files: AtomicU64,
    total_bytes: AtomicU64,
    copied_files: AtomicU64,
    pub copied_bytes: AtomicU64,
    skipped_files: AtomicU64,
    skipped_bytes: AtomicU64,
    skipped_links: AtomicU64,
    failed: AtomicU64,
    failed_bytes: AtomicU64,
    pub verified_bytes: AtomicU64,
    retry: Mutex<Vec<(Task, io::Error)>>,
    pause: Mutex<Pause>,
    resumed: Condvar,
    failures: Mutex<Vec<Failure>>,
    elapsed: Mutex<Option<Duration>>,
    pending: OnceLock<Pending>,
}

#[derive(Default)]
struct Pause {
    since: Option<Instant>,
    total: Duration,
}

impl Pause {
    fn time(&self) -> Duration {
        self.total + self.since.map_or(Duration::ZERO, |t| t.elapsed())
    }
}

impl Shared {
    fn fail(&self, path: &Path, error: &io::Error) {
        self.failed.fetch_add(1, Relaxed);
        self.failures.lock().unwrap().push(Failure {
            path: path::display(path),
            message: error.to_string(),
        });
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Relaxed)
    }

    /// Waits while the job is paused. Returns `false` once it is cancelled.
    pub fn proceed(&self) -> bool {
        let mut pause = self.pause.lock().unwrap();
        while pause.since.is_some() && !self.cancelled() {
            pause = self.resumed.wait(pause).unwrap();
        }
        !self.cancelled()
    }

    /// Sleeps unless the job is cancelled first.
    fn sleep(&self, time: Duration) {
        let until = Instant::now() + time;
        while Instant::now() < until && !self.cancelled() {
            thread::sleep(Duration::from_millis(20));
        }
    }
}

pub struct Job {
    shared: Arc<Shared>,
    started: Instant,
    threads: usize,
    verify: bool,
    supervisor: Option<JoinHandle<()>>,
}

impl Job {
    pub fn progress(&self) -> Progress {
        let s = &*self.shared;
        let elapsed = *s.elapsed.lock().unwrap();
        let (paused, pause_time) = {
            let pause = s.pause.lock().unwrap();
            (pause.since.is_some(), pause.time())
        };
        Progress {
            scan_done: s.scan_done.load(Relaxed),
            finished: elapsed.is_some(),
            cancelled: s.stopped.load(Relaxed),
            total_files: s.total_files.load(Relaxed),
            total_bytes: s.total_bytes.load(Relaxed),
            copied_files: s.copied_files.load(Relaxed),
            copied_bytes: s.copied_bytes.load(Relaxed),
            skipped_files: s.skipped_files.load(Relaxed),
            skipped_bytes: s.skipped_bytes.load(Relaxed),
            skipped_links: s.skipped_links.load(Relaxed),
            failed: s.failed.load(Relaxed),
            failed_bytes: s.failed_bytes.load(Relaxed),
            verify: self.verify,
            verified_bytes: s.verified_bytes.load(Relaxed),
            retrying: s.retry.lock().unwrap().len() as u64,
            paused,
            elapsed: elapsed.unwrap_or_else(|| self.started.elapsed().saturating_sub(pause_time)),
            threads: self.threads,
        }
    }

    pub fn failures(&self) -> Vec<Failure> {
        self.shared.failures.lock().unwrap().clone()
    }

    /// Asks the job to stop. Files already copied stay.
    pub fn cancel(&self) {
        self.shared.cancel.store(true, Relaxed);
        // Taking the lock makes sure a worker about to wait sees the change.
        drop(self.shared.pause.lock().unwrap());
        self.shared.resumed.notify_all();
    }

    pub fn set_paused(&self, paused: bool) {
        let mut pause = self.shared.pause.lock().unwrap();
        if paused && pause.since.is_none() {
            pause.since = Some(Instant::now());
        } else if !paused && let Some(since) = pause.since.take() {
            pause.total += since.elapsed();
            self.shared.resumed.notify_all();
        }
    }

    /// After the job ended early or with failures: what [`Pending::start`]
    /// needs to carry on. Only with [`Options::journal`].
    pub fn pending(&self) -> Option<Pending> {
        self.shared.pending.get().cloned()
    }

    pub fn wait(&mut self) -> Progress {
        if let Some(t) = self.supervisor.take() {
            t.join().expect("copy supervisor panicked");
        }
        self.progress()
    }
}

impl Drop for Job {
    /// Stops and waits, so that no temporary file is left behind.
    fn drop(&mut self) {
        self.cancel();
        if let Some(t) = self.supervisor.take() {
            let _ = t.join();
        }
    }
}

struct Root {
    from: PathBuf,
    to: PathBuf,
    meta: fs::Metadata,
}

pub fn start(request: Request) -> Result<Job, StartError> {
    launch(request, None)
}

impl Pending {
    /// Carries on with the job: files already copied are recognised and left.
    pub fn start(self) -> Result<Job, StartError> {
        launch(self.request.clone(), Some(self))
    }
}

fn launch(request: Request, previous: Option<Pending>) -> Result<Job, StartError> {
    let Request {
        sources,
        dest,
        options,
    } = &request;
    if sources.is_empty() {
        return Err(StartError::NoSource);
    }
    let dest_err = |e| StartError::Destination(dest.to_owned(), e);
    if dest.as_os_str().is_empty() {
        return Err(dest_err(io::ErrorKind::NotFound.into()));
    }
    let full_dest = std::path::absolute(dest).map_err(dest_err)?;
    let dest = path::verbatim(dest).map_err(dest_err)?;
    let real_dest = path::key(&path::resolve(&dest).map_err(dest_err)?);

    let mut roots = Vec::new();
    let mut names = HashSet::new();
    for source in sources {
        let src_err = |e| StartError::Source(source.clone(), e);
        let from = path::verbatim(source).map_err(src_err)?;
        let meta = fs::metadata(&from).map_err(src_err)?;
        let real = path::key(&from.canonicalize().map_err(src_err)?);
        // A whole drive has no name: its contents go straight into `dest`.
        let to = from
            .file_name()
            .map_or_else(|| dest.clone(), |n| dest.join(n));
        let real_to = from
            .file_name()
            .map_or_else(|| real_dest.clone(), |n| path::key(&real_dest.join(n)));
        if real_to == real {
            return Err(StartError::SameFolder(from));
        }
        if meta.is_dir() && real_dest.starts_with(&real) {
            return Err(StartError::InsideItself(from));
        }
        if !names.insert(real_to) {
            let name = from.file_name().unwrap_or(from.as_os_str());
            return Err(StartError::DuplicateName(
                name.to_string_lossy().into_owned(),
            ));
        }
        roots.push(Root { from, to, meta });
    }
    fs::create_dir_all(&dest).map_err(dest_err)?;

    let resume = previous.as_ref().map(Pending::resume);
    let rebooted = resume.as_ref().is_some_and(|r| r.rebooted);
    let partials = previous
        .as_ref()
        .map_or(Vec::new(), |p| p.salvage(rebooted));
    // Notes are a convenience: a job that cannot keep them still runs.
    let journal = options.journal.as_ref().and_then(|dir| {
        let mut request = request.clone();
        request.dest = full_dest;
        for source in &mut request.sources {
            *source = std::path::absolute(&*source).ok()?;
        }
        // Trust only what is newer than the very first run.
        let first = resume.as_ref().map(|r| r.started);
        Journal::create(dir, request, first).ok()
    });
    // The new notes must cover the unfinished files before the old ones go.
    let partials: HashMap<_, _> = partials
        .into_iter()
        .enumerate()
        .map(|(n, partial)| {
            let slot = journal
                .as_ref()
                .map_or(Slot::none(), |j| j.slot(format_args!("p{n}")));
            slot.set_partial(&partial);
            (partial.target.clone(), (partial, slot))
        })
        .collect();
    if let Some(previous) = &previous {
        previous.forget();
    }

    let kinds: Vec<_> = roots
        .iter()
        .map(|r| DiskKind::of(&r.from))
        .chain([DiskKind::of(&dest)])
        .collect();
    let threads = options.threads.unwrap_or_else(|| default_threads(&kinds));
    let threads = threads.clamp(1, 64);
    let alone = kinds.contains(&DiskKind::Hdd).then(Mutex::default);

    let shared = Arc::new(Shared::default());
    let started = Instant::now();
    let supervisor = {
        let shared = shared.clone();
        let options = options.clone();
        thread::spawn(move || {
            let context = Context {
                s: &shared,
                options: &options,
                resume: resume.as_ref(),
                partials: Mutex::new(partials),
                alone,
            };
            run(&context, roots, journal, threads, started);
        })
    };
    Ok(Job {
        shared,
        started,
        threads,
        verify: request.options.verify,
        supervisor: Some(supervisor),
    })
}

fn run(c: &Context, roots: Vec<Root>, journal: Option<Journal>, threads: usize, started: Instant) {
    let Context { s, options, .. } = *c;
    let slots: Vec<Slot> = (0..threads)
        .map(|n| journal.as_ref().map_or(Slot::none(), |j| j.slot(n)))
        .collect();
    // Runs the workers on whatever `feed` sends.
    let pass = |last: bool, feed: &mut dyn FnMut(&Sender<Task>)| {
        let (tx, rx) = bounded(QUEUE);
        thread::scope(|scope| {
            for slot in &slots {
                let rx = rx.clone();
                scope.spawn(move || work(c, &rx, slot, last));
            }
            drop(rx);
            feed(&tx);
            drop(tx);
        });
    };
    let mut roots = Some(roots);
    pass(options.retries == 0, &mut |tx| {
        scan(s, roots.take().unwrap_or_default(), tx);
    });
    for n in 0..options.retries {
        if s.retry.lock().unwrap().is_empty() {
            break;
        }
        s.sleep(RETRY_AFTER * 2u32.pow(n.min(6)));
        if s.cancelled() {
            break;
        }
        let tasks = std::mem::take(&mut *s.retry.lock().unwrap());
        let mut tasks = tasks.into_iter();
        pass(n + 1 == options.retries, &mut |tx| {
            for (task, _) in tasks.by_ref() {
                let _ = tx.send(task);
            }
        });
    }
    // Left over only when cancelled: these did fail, so say why.
    for (task, error) in std::mem::take(&mut *s.retry.lock().unwrap()) {
        s.failed_bytes.fetch_add(task.size, Relaxed);
        s.fail(&task.from, &error);
        s.stopped.store(true, Relaxed);
    }
    // Unfinished files whose source is gone.
    for (_, (partial, _slot)) in c.partials.lock().unwrap().drain() {
        remove(&partial.temp);
    }
    drop(slots);
    let complete = !s.stopped.load(Relaxed) && s.failed.load(Relaxed) == 0;
    if let Some(pending) = journal.and_then(|j| j.close(complete)) {
        let _ = s.pending.set(pending);
    }
    let paused = s.pause.lock().unwrap().time();
    *s.elapsed.lock().unwrap() = Some(started.elapsed().saturating_sub(paused));
}

fn scan(s: &Shared, roots: Vec<Root>, tx: &Sender<Task>) {
    let mut dirs = Vec::new();
    let send = |from, to, meta: &fs::Metadata, fresh| {
        s.total_files.fetch_add(1, Relaxed);
        s.total_bytes.fetch_add(meta.len(), Relaxed);
        let modified = meta.modified().ok();
        // Workers drain the queue until it closes, so this cannot deadlock.
        let _ = tx.send(Task {
            from,
            to,
            size: meta.len(),
            modified,
            fresh,
        });
    };
    for r in roots {
        if r.meta.is_dir() {
            dirs.push((r.from, r.to));
        } else {
            send(r.from, r.to, &r.meta, false);
        }
    }
    while let Some((from, to)) = dirs.pop() {
        if !s.proceed() {
            s.stopped.store(true, Relaxed);
            return;
        }
        let fresh = match fs::create_dir(&to) {
            Ok(()) => true,
            Err(_) if to.is_dir() => false,
            Err(e) => {
                s.fail(&to, &e);
                continue;
            }
        };
        let entries = match fs::read_dir(&from) {
            Ok(entries) => entries,
            Err(e) => {
                s.fail(&from, &e);
                continue;
            }
        };
        for entry in entries {
            // On Windows this metadata comes with the listing, at no extra cost.
            let (entry, meta) = match entry.and_then(|e| e.metadata().map(|m| (e, m))) {
                Ok(found) => found,
                Err(e) => {
                    s.fail(&from, &e);
                    continue;
                }
            };
            let target = to.join(entry.file_name());
            if meta.is_symlink() {
                s.skipped_links.fetch_add(1, Relaxed);
            } else if meta.is_dir() {
                dirs.push((entry.path(), target));
            } else {
                send(entry.path(), target, &meta, fresh);
            }
        }
    }
    s.scan_done.store(true, Relaxed);
}

fn work(c: &Context, rx: &Receiver<Task>, slot: &Slot, last: bool) {
    let Context { s, options, .. } = *c;
    for task in rx {
        if !s.proceed() {
            s.stopped.store(true, Relaxed);
            continue;
        }
        let mut counted = Counted::default();
        let result = copy_one(c, &task, slot, &mut counted);
        // The size can differ from the scan's; settle on the scan's figure.
        s.copied_bytes.fetch_sub(counted.copied, Relaxed);
        s.verified_bytes.fetch_sub(counted.verified, Relaxed);
        match result {
            Ok(Outcome::Copied) => {
                s.copied_bytes.fetch_add(task.size, Relaxed);
                if options.verify {
                    s.verified_bytes.fetch_add(task.size, Relaxed);
                }
                s.copied_files.fetch_add(1, Relaxed);
            }
            Ok(Outcome::Skipped) => {
                s.skipped_bytes.fetch_add(task.size, Relaxed);
                s.skipped_files.fetch_add(1, Relaxed);
            }
            Err(_) if s.cancelled() => s.stopped.store(true, Relaxed),
            Err(e) if !last && is_passing(&e) => s.retry.lock().unwrap().push((task, e)),
            Err(e) => {
                s.failed_bytes.fetch_add(task.size, Relaxed);
                s.fail(&task.from, &e);
                // Every later file would fail the same way.
                if e.kind() == io::ErrorKind::StorageFull {
                    s.cancel.store(true, Relaxed);
                    s.stopped.store(true, Relaxed);
                }
            }
        }
    }
}

/// Errors that may go away by themselves.
fn is_passing(e: &io::Error) -> bool {
    // A failed comparison is worth another copy.
    e.kind() == io::ErrorKind::InvalidData
        || matches!(
            e.raw_os_error(),
            // Not ready, bad checksum, general failure.
            Some(
                21 | 23 | 31
            // In use by another program, or locked.
            | 32 | 33
            // The network or the server went away.
            | 51 | 53 | 54 | 55 | 59 | 64 | 67 | 71 | 121 | 170
            // I/O device error, device not connected.
            | 1117 | 1167
            | 1231 | 1232 | 1236 | 1450
            )
        )
}
