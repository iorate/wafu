use std::io;
use std::path::Path;

use wafu_core::FreeSpace;

#[cfg(windows)]
// std has no call that reports the space on a volume.
#[allow(unsafe_code)]
pub(crate) fn free_space(path: &Path) -> io::Result<FreeSpace> {
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::core::HSTRING;

    use crate::win32::win32_error;

    // A UNC name is accepted only with a trailing backslash.
    let mut dir = path.as_os_str().to_owned();
    if !dir.as_encoded_bytes().ends_with(b"\\") {
        dir.push("\\");
    }
    let dir = HSTRING::from(dir.as_os_str());
    let mut free = 0;
    let mut total = 0;
    // SAFETY: `dir` is NUL-terminated and outlives the call, and both counts
    // are writable `u64`s that outlive it.
    unsafe { GetDiskFreeSpaceExW(&dir, Some(&raw mut free), Some(&raw mut total), None) }
        .map_err(win32_error)?;
    Ok(FreeSpace { free, total })
}

#[cfg(target_os = "macos")]
pub(crate) fn free_space(path: &Path) -> io::Result<FreeSpace> {
    // Not `statvfs`: on macOS its block counts are 32-bit and wrap on large
    // volumes.
    let stat = rustix::fs::statfs(path)?;
    let block = u64::from(stat.f_bsize);
    Ok(FreeSpace {
        free: stat.f_bavail.saturating_mul(block),
        total: stat.f_blocks.saturating_mul(block),
    })
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) fn free_space(path: &Path) -> io::Result<FreeSpace> {
    let stat = rustix::fs::statvfs(path)?;
    Ok(FreeSpace {
        free: stat.f_bavail.saturating_mul(stat.f_frsize),
        total: stat.f_blocks.saturating_mul(stat.f_frsize),
    })
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn free_space_of_a_missing_directory_is_not_found() {
        let dir = tempfile::tempdir().unwrap();

        let error = free_space(&dir.path().join("missing")).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }
}
