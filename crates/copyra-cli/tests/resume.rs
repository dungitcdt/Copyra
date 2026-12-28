//! Kills a real copy half way and checks what the next run makes of it.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

fn copyra(home: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_copyra"));
    c.env("LOCALAPPDATA", home).stdout(Stdio::piped());
    c
}

fn noise(len: usize) -> Vec<u8> {
    let mut x = 1u32;
    let next = |_| {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x as u8
    };
    (0..len).map(next).collect()
}

fn position(home: &Path) -> Option<u64> {
    fs::read_dir(home.join(r"Copyra\jobs"))
        .ok()?
        .flatten()
        .filter_map(|e| fs::read_to_string(e.path()).ok())
        .find_map(|t| t.split("\n\n").next()?.lines().nth(4)?.parse().ok())
}

fn killed_copy(home: &Path, src: &Path, dst: &Path) {
    let mut child = copyra(home).arg(src).arg(dst).spawn().unwrap();
    for _ in 0..20_000 {
        if position(home).is_some_and(|n| n > 0) {
            break;
        }
        sleep(Duration::from_micros(200));
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn carries_on_in_the_middle_of_a_large_file() {
    let t = tempfile::tempdir().unwrap();
    let (home, src, dst) = (
        t.path().join("home"),
        t.path().join("src"),
        t.path().join("dst"),
    );
    fs::create_dir_all(&src).unwrap();
    let block = noise(1 << 20);
    let mut data = Vec::new();
    for i in 0..700 {
        data.extend_from_slice(&block[i * 1000..]);
        data.extend_from_slice(&block[..i * 1000]);
    }
    data.extend_from_slice(b"tail");
    fs::write(src.join("big.bin"), &data).unwrap();
    fs::write(src.join("small.txt"), b"small").unwrap();

    killed_copy(&home, &src, &dst);
    let at = position(&home).expect("killed too late or never noted");
    assert!(!dst.join("src/big.bin").exists());

    let out = copyra(&home).arg("--resume").output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(at >= 32 << 20);
    assert!(fs::read(dst.join("src/big.bin")).unwrap() == data);
    let modified = |p: &Path| fs::metadata(p).unwrap().modified().unwrap();
    assert_eq!(
        modified(&src.join("big.bin")),
        modified(&dst.join("src/big.bin"))
    );
    assert_eq!(fs::read_dir(dst.join("src")).unwrap().count(), 2);
    assert_eq!(fs::read_dir(home.join(r"Copyra\jobs")).unwrap().count(), 0);
}

#[test]
fn starts_over_when_the_source_changed_and_can_be_forgotten() {
    let t = tempfile::tempdir().unwrap();
    let (home, src, dst) = (
        t.path().join("home"),
        t.path().join("src"),
        t.path().join("dst"),
    );
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("big.bin"), vec![1; 700 << 20]).unwrap();
    killed_copy(&home, &src, &dst);
    assert!(position(&home).is_some());
    fs::write(src.join("big.bin"), vec![2; 700 << 20]).unwrap();
    let out = copyra(&home).arg("--resume").output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(
        fs::read(dst.join("src/big.bin"))
            .unwrap()
            .iter()
            .all(|&b| b == 2)
    );
    assert_eq!(fs::read_dir(dst.join("src")).unwrap().count(), 1);

    let dst = t.path().join("other");
    killed_copy(&home, &src, &dst);
    assert_eq!(fs::read_dir(dst.join("src")).unwrap().count(), 1);
    let out = copyra(&home).arg("--forget").output().unwrap();
    assert!(out.status.success());
    assert_eq!(fs::read_dir(dst.join("src")).unwrap().count(), 0);
    assert_eq!(fs::read_dir(home.join(r"Copyra\jobs")).unwrap().count(), 0);
}
