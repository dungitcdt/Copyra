//! Copyra's copy engine: scans and copies in parallel and never overwrites by
//! default. Large files and replacements only get their final name when complete.

mod copy;
mod disk;
pub mod human;
mod job;
mod journal;
mod path;
mod verify;
mod win;

pub use disk::DiskKind;
pub use job::{Conflict, Failure, Job, Options, Progress, Request, StartError, start};
pub use journal::{Pending, default_dir, pending};
