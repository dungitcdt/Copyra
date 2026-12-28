use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use copyra_core::{Conflict, Job, Options, Progress, Request, StartError, pending};
use tempfile::{TempDir, tempdir};

fn write(path: &Path, data: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

fn start(sources: &[PathBuf], dest: &Path, options: Options) -> Result<Job, StartError> {
    copyra_core::start(Request {
        sources: sources.to_vec(),
        dest: dest.to_owned(),
        options,
    })
}

fn run(sources: &[PathBuf], dest: &Path, options: Options) -> (Progress, Job) {
    let mut job = start(sources, dest, options).unwrap();
    let p = job.wait();
    assert!(p.finished);
    (p, job)
}

fn with(conflict: Conflict) -> Options {
    Options {
        conflict,
        ..Default::default()
    }
}

fn dirs() -> (TempDir, PathBuf, PathBuf) {
    let t = tempdir().unwrap();
    let (src, dst) = (t.path().join("src"), t.path().join("dst"));
    (t, src, dst)
}

fn temp_files(dir: &Path) -> usize {
    let mut n = 0;
    for e in fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        if e.path().is_dir() {
            n += temp_files(&e.path());
        } else if e.file_name().to_string_lossy().ends_with(".tmp") {
            n += 1;
        }
    }
    n
}

#[test]
fn copies_a_tree() {
    let (_t, src, dst) = dirs();
    for i in 0..300 {
        write(
            &src.join(format!("d{}/tệp {i}.txt", i % 7)),
            format!("nội dung {i}").as_bytes(),
        );
    }
    write(&src.join("empty.bin"), b"");
    fs::create_dir_all(src.join("empty dir")).unwrap();
    let big: Vec<u8> = (0..5_000_000u32).map(|i| (i * 31 % 251) as u8).collect();
    write(&src.join("big.bin"), &big);

    let (p, _job) = run(std::slice::from_ref(&src), &dst, Options::default());
    assert_eq!((p.copied_files, p.total_files, p.failed), (302, 302, 0));
    assert_eq!(p.copied_bytes, p.total_bytes);
    assert!(p.scan_done && !p.cancelled && p.fraction() == 1.0);
    let out = dst.join("src");
    for i in 0..300 {
        let got = fs::read_to_string(out.join(format!("d{}/tệp {i}.txt", i % 7))).unwrap();
        assert_eq!(got, format!("nội dung {i}"));
    }
    assert_eq!(fs::read(out.join("big.bin")).unwrap(), big);
    assert!(out.join("empty.bin").exists() && out.join("empty dir").is_dir());
    assert_eq!(temp_files(&dst), 0);
}

#[test]
fn conflict_modes() {
    let (_t, src, dst) = dirs();
    let (old, new) = (dst.join("src/old.txt"), dst.join("src/new.txt"));
    let reset = || {
        for (name, there) in [("old.txt", &old), ("new.txt", &new)] {
            write(&src.join(name), b"source");
            write(there, b"existing");
        }
        // The existing "new.txt" is more recent than its source.
        let future = SystemTime::now() + Duration::from_secs(3600);
        let past = SystemTime::now() - Duration::from_secs(3600);
        fs::File::options()
            .write(true)
            .open(&new)
            .unwrap()
            .set_modified(future)
            .unwrap();
        fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(past)
            .unwrap();
    };
    for (mode, want_old, want_new, copied) in [
        (Conflict::Skip, "existing", "existing", 0),
        (Conflict::Newer, "source", "existing", 1),
        (Conflict::Overwrite, "source", "source", 2),
    ] {
        reset();
        let (p, _job) = run(std::slice::from_ref(&src), &dst, with(mode));
        assert_eq!(
            (p.copied_files, p.skipped_files, p.failed),
            (copied, 2 - copied, 0)
        );
        assert_eq!(fs::read_to_string(&old).unwrap(), want_old);
        assert_eq!(fs::read_to_string(&new).unwrap(), want_new);
        assert_eq!(temp_files(&dst), 0);
    }
}

#[test]
fn keeps_timestamps_attributes_and_streams() {
    let (_t, src, dst) = dirs();
    let file = src.join("a.txt");
    write(&file, b"main");
    fs::write(src.join("a.txt:extra"), b"stream").unwrap();
    let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_500_000_000);
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(when)
        .unwrap();
    let mut perms = fs::metadata(&file).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&file, perms).unwrap();

    for flush in [false, true] {
        let dst = dst.join(flush.to_string());
        let (p, _job) = run(
            std::slice::from_ref(&file),
            &dst,
            Options {
                flush,
                ..Default::default()
            },
        );
        assert_eq!((p.copied_files, p.failed), (1, 0));
        let meta = fs::metadata(dst.join("a.txt")).unwrap();
        assert!(meta.permissions().readonly());
        assert_eq!(meta.modified().unwrap(), when);
        assert_eq!(fs::read(dst.join("a.txt:extra")).unwrap(), b"stream");
    }
}

#[test]
fn long_paths() {
    let (t, _, dst) = dirs();
    let mut src = PathBuf::from(format!(r"\\?\{}", t.path().join("src").display()));
    let root = src.clone();
    for _ in 0..8 {
        src.push("x".repeat(60));
    }
    write(&src.join("deep.txt"), b"deep");
    let (p, _job) = run(std::slice::from_ref(&root), &dst, Options::default());
    assert_eq!((p.copied_files, p.failed), (1, 0));
    let rel = src.strip_prefix(&root).unwrap().join("deep.txt");
    let out = PathBuf::from(format!(r"\\?\{}", dst.join("src").display())).join(rel);
    assert_eq!(fs::read(out).unwrap(), b"deep");
}

#[test]
fn refuses_dangerous_requests() {
    let (_t, src, dst) = dirs();
    write(&src.join("a.txt"), b"a");
    write(&dst.join("a.txt"), b"b");
    let go = |s: &[PathBuf], d: &Path| start(s, d, with(Conflict::Overwrite)).err();
    assert!(matches!(go(&[], &dst), Some(StartError::NoSource)));
    assert!(matches!(
        go(&[src.join("no")], &dst),
        Some(StartError::Source(..))
    ));
    assert!(matches!(
        go(std::slice::from_ref(&src), Path::new("")),
        Some(StartError::Destination(..))
    ));
    assert!(matches!(
        go(&[src.join("a.txt")], &src),
        Some(StartError::SameFolder(_))
    ));
    let upper = PathBuf::from(src.to_string_lossy().to_uppercase());
    assert!(matches!(
        go(std::slice::from_ref(&src), &upper.join("new/sub")),
        Some(StartError::InsideItself(_))
    ));
    let twice = [src.join("a.txt"), dst.join("a.txt")];
    assert!(matches!(
        go(&twice, &dst.join("out")),
        Some(StartError::DuplicateName(_))
    ));
    assert_eq!(fs::read(src.join("a.txt")).unwrap(), b"a");
    assert!(!src.join("new").exists());
}

#[test]
fn reports_locked_files_and_goes_on() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_t, src, dst) = dirs();
    write(&src.join("ok.txt"), b"ok");
    write(&src.join("locked.txt"), b"locked");
    let _lock = fs::File::options()
        .read(true)
        .share_mode(0)
        .open(src.join("locked.txt"))
        .unwrap();
    let options = Options {
        retries: 1,
        ..Default::default()
    };
    let (p, job) = run(std::slice::from_ref(&src), &dst, options);
    assert_eq!((p.copied_files, p.failed), (1, 1));
    assert!(job.failures()[0].path.ends_with("locked.txt"));
    assert!(!dst.join("src/locked.txt").exists());
    assert_eq!(temp_files(&dst), 0);
}

#[test]
fn cancel_leaves_no_partial_file() {
    let (_t, src, dst) = dirs();
    fs::create_dir_all(&src).unwrap();
    for i in 0..4 {
        let f = fs::File::create(src.join(format!("{i}.bin"))).unwrap();
        f.set_len(200 << 20).unwrap();
    }
    let options = Options {
        threads: Some(2),
        ..Default::default()
    };
    let mut job = start(std::slice::from_ref(&src), &dst, options).unwrap();
    while job.progress().copied_bytes == 0 {
        std::thread::yield_now();
    }
    job.cancel();
    let p = job.wait();
    assert!(p.cancelled && p.copied_files < 4 && p.failed == 0, "{p:?}");
    assert_eq!(temp_files(&dst), 0);
    for e in fs::read_dir(dst.join("src")).unwrap() {
        assert_eq!(e.unwrap().metadata().unwrap().len(), 200 << 20);
    }
}

#[test]
fn does_not_follow_junctions() {
    let (t, src, dst) = dirs();
    write(&src.join("a.txt"), b"a");
    write(&t.path().join("outside/b.txt"), b"b");
    let made = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(src.join("link"))
        .arg(t.path().join("outside"))
        .output()
        .unwrap();
    assert!(made.status.success());
    let (p, _job) = run(std::slice::from_ref(&src), &dst, Options::default());
    assert_eq!((p.copied_files, p.skipped_links, p.failed), (1, 1, 0));
    assert!(!dst.join("src/link").exists());
}

#[test]
fn verifies_content() {
    let (_t, src, dst) = dirs();
    // Around the block size of the comparison, and not a whole sector.
    for n in [0, 1, 511, 512, 4096, 1 << 20, (1 << 20) + 1, 3_333_333] {
        write(&src.join(format!("{n}.bin")), &vec![7; n]);
    }
    let options = Options {
        verify: true,
        ..Default::default()
    };
    let (p, _job) = run(std::slice::from_ref(&src), &dst, options);
    assert_eq!((p.copied_files, p.failed), (8, 0));
    assert_eq!(p.verified_bytes, p.total_bytes);
    assert_eq!(p.fraction(), 1.0);
    assert_eq!(temp_files(&dst), 0);
}

#[test]
fn retries_files_that_become_free() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_t, src, dst) = dirs();
    write(&src.join("busy.txt"), b"busy");
    write(&src.join("free.txt"), b"free");
    let lock = fs::File::options()
        .read(true)
        .share_mode(0)
        .open(src.join("busy.txt"))
        .unwrap();
    let mut job = start(std::slice::from_ref(&src), &dst, Options::default()).unwrap();
    while job.progress().retrying == 0 {
        std::thread::yield_now();
    }
    assert_eq!(job.progress().failed, 0);
    drop(lock);
    let p = job.wait();
    assert_eq!((p.copied_files, p.failed, p.retrying), (2, 0, 0));
}

#[test]
fn pauses_and_goes_on() {
    let (_t, src, dst) = dirs();
    fs::create_dir_all(&src).unwrap();
    let f = fs::File::create(src.join("big.bin")).unwrap();
    f.set_len(400 << 20).unwrap();
    drop(f);
    let mut job = start(std::slice::from_ref(&src), &dst, Options::default()).unwrap();
    while job.progress().copied_bytes == 0 {
        std::thread::yield_now();
    }
    job.set_paused(true);
    // Blocks already on their way still finish.
    std::thread::sleep(Duration::from_millis(300));
    let before = job.progress();
    std::thread::sleep(Duration::from_millis(300));
    let after = job.progress();
    assert!(after.paused && !after.finished);
    assert_eq!(before.copied_bytes, after.copied_bytes);
    assert!(after.elapsed.saturating_sub(before.elapsed) < Duration::from_millis(50));
    job.set_paused(false);
    let p = job.wait();
    assert_eq!((p.copied_files, p.failed), (1, 0));

    // Cancelling must also work while paused.
    let mut job = start(&[src], &dst.join("again"), Options::default()).unwrap();
    job.set_paused(true);
    job.cancel();
    assert!(job.wait().finished);
}

#[test]
fn journal_goes_away_when_done_and_carries_on_after_failures() {
    use std::os::windows::fs::OpenOptionsExt;
    let (t, src, dst) = dirs();
    let notes = t.path().join("notes");
    let options = Options {
        conflict: Conflict::Overwrite,
        journal: Some(notes.clone()),
        retries: 0,
        ..Default::default()
    };
    for i in 0..20 {
        write(&src.join(format!("{i}.txt")), b"data");
    }
    let lock = fs::File::options()
        .read(true)
        .share_mode(0)
        .open(src.join("3.txt"))
        .unwrap();
    let (p, job) = run(std::slice::from_ref(&src), &dst, options);
    assert_eq!((p.copied_files, p.failed), (19, 1));
    drop(lock);

    assert!(job.pending().is_some());
    let found = pending(&notes);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].request.sources, std::slice::from_ref(&src));
    assert_eq!(found[0].request.options.conflict, Conflict::Overwrite);
    let mut job = found[0].clone().start().unwrap();
    let p = job.wait();
    // Even when overwriting, what the first run copied is not copied again.
    assert_eq!((p.copied_files, p.skipped_files, p.failed), (1, 19, 0));
    assert_eq!(fs::read_dir(&notes).unwrap().count(), 0);
}

#[test]
fn after_a_restart_content_decides() {
    use std::os::windows::fs::OpenOptionsExt;
    let (t, src, dst) = dirs();
    let notes = t.path().join("notes");
    write(&src.join("good.txt"), b"good");
    write(&src.join("lost.txt"), b"lost");
    write(&src.join("mine.txt"), b"from source");
    write(&src.join("held.txt"), b"held");
    // Already there before the job: skipping must leave it alone.
    write(&dst.join("src/mine.txt"), b"mine");
    std::thread::sleep(Duration::from_millis(50));
    let lock = fs::File::options()
        .read(true)
        .share_mode(0)
        .open(src.join("held.txt"))
        .unwrap();
    let options = Options {
        journal: Some(notes.clone()),
        retries: 0,
        ..Default::default()
    };
    run(std::slice::from_ref(&src), &dst, options);
    drop(lock);

    // What a power cut can leave: right size and time, but zeros inside.
    let lost = dst.join("src/lost.txt");
    let when = fs::metadata(&lost).unwrap().modified().unwrap();
    fs::write(&lost, [0; 4]).unwrap();
    let f = fs::File::options().write(true).open(&lost).unwrap();
    f.set_modified(when).unwrap();
    drop(f);
    let note = fs::read_dir(&notes)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let text = fs::read_to_string(&note).unwrap();
    let line = text.lines().find(|l| l.starts_with("booted=")).unwrap();
    fs::write(&note, text.replace(line, "booted=1000")).unwrap();

    let mut job = pending(&notes).remove(0).start().unwrap();
    let p = job.wait();
    assert_eq!((p.copied_files, p.skipped_files, p.failed), (2, 2, 0));
    assert_eq!(fs::read(&lost).unwrap(), b"lost");
    assert_eq!(fs::read(dst.join("src/mine.txt")).unwrap(), b"mine");
}
