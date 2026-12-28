use std::path::Path;

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::*;
use windows::core::PCWSTR;

use crate::win::wide;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskKind {
    Ssd,
    Hdd,
    /// Network shares, and drives that do not say.
    Unknown,
}

impl DiskKind {
    pub fn of(path: &Path) -> Self {
        match seek_penalty(path) {
            Some(true) => Self::Hdd,
            Some(false) => Self::Ssd,
            None => Self::Unknown,
        }
    }
}

/// Small files gain from a few parallel copies even on a hard disk; large ones
/// take turns there, see `ALONE_FROM`. Measured with `scripts/bench.ps1`.
pub fn default_threads(disks: &[DiskKind]) -> usize {
    if disks.contains(&DiskKind::Hdd) {
        4
    } else if disks.contains(&DiskKind::Unknown) {
        // Network round trips leave a lot of waiting to fill.
        8
    } else {
        std::thread::available_parallelism()
            .map_or(4, |n| n.get())
            .clamp(4, 16)
    }
}

fn seek_penalty(path: &Path) -> Option<bool> {
    let mut root = [0u16; 1024];
    let mut volume = [0u16; 64];
    let path = wide(path);
    // SAFETY: every pointer refers to a live local buffer of the size passed,
    // and the handle is closed exactly once.
    unsafe {
        GetVolumePathNameW(PCWSTR(path.as_ptr()), &mut root).ok()?;
        GetVolumeNameForVolumeMountPointW(PCWSTR(root.as_ptr()), &mut volume).ok()?;
        // `\\?\Volume{guid}\` names the root folder; without the last
        // backslash it names the volume device.
        let end = volume.iter().position(|&c| c == 0)?;
        volume[end.checked_sub(1)?] = 0;
        let device = CreateFileW(
            PCWSTR(volume.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
        .ok()?;
        let query = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceSeekPenaltyProperty,
            QueryType: PropertyStandardQuery,
            ..Default::default()
        };
        let mut out = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
        let mut returned = 0;
        let result = DeviceIoControl(
            device,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some((&raw const query).cast()),
            size_of_val(&query) as u32,
            Some((&raw mut out).cast()),
            size_of_val(&out) as u32,
            Some(&mut returned),
            None,
        );
        let _ = CloseHandle(device);
        result.ok()?;
        Some(out.IncursSeekPenalty != 0)
    }
}
