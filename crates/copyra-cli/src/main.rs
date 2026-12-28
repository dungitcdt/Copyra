use std::io::{IsTerminal, Write, stderr};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::thread::sleep;
use std::time::Duration;

use clap::{Parser, ValueEnum};
use copyra_core::{Conflict, Options, Progress, Request, default_dir, human, pending, start};

/// Copy file và thư mục siêu nhanh cho Windows.
///
/// Mỗi nguồn được copy vào bên trong thư mục đích, giống như Explorer.
#[derive(Parser)]
#[command(name = "copyra", version)]
struct Args {
    /// Các file hoặc thư mục nguồn, cuối cùng là thư mục đích (tự tạo nếu chưa có)
    #[arg(
        required_unless_present_any = ["resume", "forget"],
        num_args = 2..,
        value_names = ["NGUỒN", "ĐÍCH"]
    )]
    paths: Vec<PathBuf>,
    /// Khi file đích đã tồn tại
    #[arg(short = 'c', long, value_enum, default_value = "skip")]
    on_conflict: OnConflict,
    /// Số luồng copy (mặc định: tự chọn theo loại ổ)
    #[arg(short, long, value_parser = clap::value_parser!(u8).range(1..=64))]
    threads: Option<u8>,
    /// Ghi hẳn xuống đĩa từng file trước khi đổi tên, an toàn cả khi mất điện (chậm hơn)
    #[arg(long)]
    flush: bool,
    /// Đọc lại từng file từ ổ đĩa và so hash với file gốc
    #[arg(long)]
    verify: bool,
    /// Số lần thử lại với file đang bận hoặc khi mất kết nối
    #[arg(long, default_value_t = 3, value_name = "SỐ LẦN")]
    retries: u32,
    /// Chạy tiếp lần copy bị ngắt gần nhất
    #[arg(long, conflicts_with_all = ["paths", "forget"])]
    resume: bool,
    /// Bỏ các lần copy bị ngắt và xóa file đang ghi dở của chúng
    #[arg(long, conflicts_with = "paths")]
    forget: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum OnConflict {
    /// Giữ nguyên file đích
    Skip,
    /// Luôn ghi đè
    Overwrite,
    /// Chỉ ghi đè khi nguồn mới hơn
    Newer,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let options = Options {
        conflict: match args.on_conflict {
            OnConflict::Skip => Conflict::Skip,
            OnConflict::Overwrite => Conflict::Overwrite,
            OnConflict::Newer => Conflict::Newer,
        },
        threads: args.threads.map(usize::from),
        flush: args.flush,
        verify: args.verify,
        retries: args.retries,
        journal: default_dir(),
    };

    let interrupted = Arc::new(AtomicBool::new(false));
    let flag = interrupted.clone();
    if let Err(e) = ctrlc::set_handler(move || flag.store(true, Relaxed)) {
        eprintln!("Không bắt được Ctrl+C: {e}");
        return ExitCode::from(2);
    }

    let interrupted_jobs = || default_dir().map_or(Vec::new(), |dir| pending(&dir));
    if args.forget {
        let jobs = interrupted_jobs();
        jobs.iter().for_each(|job| job.discard());
        println!("Đã bỏ {} lần copy bị ngắt", jobs.len());
        return ExitCode::SUCCESS;
    }
    let started = if args.resume {
        let Some(job) = interrupted_jobs().into_iter().next() else {
            println!("Không có lần copy nào bị ngắt");
            return ExitCode::SUCCESS;
        };
        eprintln!("Chạy tiếp: copy vào {}", job.request.dest.display());
        job.start()
    } else {
        let mut sources = args.paths;
        let dest = sources.pop().unwrap_or_default();
        start(Request {
            sources,
            dest,
            options,
        })
    };
    let mut job = match started {
        Ok(job) => job,
        Err(e) => {
            eprintln!("Lỗi: {e}");
            return ExitCode::from(2);
        }
    };

    let live = stderr().is_terminal();
    let mut ticks = 0u32;
    loop {
        let p = job.progress();
        if p.finished {
            break;
        }
        if interrupted.load(Relaxed) {
            job.cancel();
        }
        if live && ticks % 10 == 9 {
            eprint!("\r\x1b[2K{}", status(&p));
            let _ = stderr().flush();
        }
        ticks += 1;
        sleep(Duration::from_millis(10));
    }
    let p = job.wait();
    if live {
        eprint!("\r\x1b[2K");
    }

    for f in job.failures() {
        eprintln!("Lỗi: {}: {}", f.path, f.message);
    }
    println!("{}", summary(&p));
    if job.pending().is_some() {
        println!("Chạy \"copyra --resume\" để làm tiếp phần còn lại.");
    }
    if p.failed > 0 {
        ExitCode::from(1)
    } else if p.cancelled {
        ExitCode::from(130)
    } else {
        ExitCode::SUCCESS
    }
}

fn speed(p: &Progress) -> String {
    let rate = p.copied_bytes as f64 / p.elapsed.as_secs_f64().max(0.001);
    format!("{}/s", human::bytes(rate as u64))
}

fn status(p: &Progress) -> String {
    let files = human::count(p.copied_files + p.skipped_files);
    let total = human::count(p.total_files);
    if p.scan_done {
        let percent = (p.fraction() * 100.0) as u32;
        format!("{percent:3}%  {files}/{total} file  {}", speed(p))
    } else {
        format!("Đang quét…  {files}/{total} file  {}", speed(p))
    }
}

fn summary(p: &Progress) -> String {
    let mut s = String::from(if p.cancelled { "Đã dừng" } else { "Xong" });
    s += &format!(
        ": {} file, {} trong {:.2} giây ({}, {} luồng)",
        human::count(p.copied_files),
        human::bytes(p.copied_bytes),
        p.elapsed.as_secs_f64(),
        speed(p),
        p.threads,
    );
    for (n, what) in [
        (p.skipped_files, "bỏ qua"),
        (p.skipped_links, "liên kết không copy"),
        (p.failed, "lỗi"),
    ] {
        if n > 0 {
            s += &format!(", {} {what}", human::count(n));
        }
    }
    s
}
