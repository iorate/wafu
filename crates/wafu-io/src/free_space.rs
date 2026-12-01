use std::io;
use std::path::Path;

use wafu_core::FreeSpace;

#[cfg(windows)]
// std has no call that reports the space on a volume.
#[allow(unsafe_code)]
pub(crate) fn free_space(path: &Path) -> io::Result<FreeSpace> {
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::core::HSTRING;

    // A UNC name is accepted only with a trailing backslash.
    let mut dir = crate::fs_ops::long_path(path).into_owned().into_os_string();
    if !dir.as_encoded_bytes().ends_with(b"\\") {
        dir.push("\\");
    }
    let dir = HSTRING::from(dir.as_os_str());
    let mut free = 0;
    let mut total = 0;
    // SAFETY: `dir` is NUL-terminated and outlives the call, and both counts
    // are writable `u64`s that outlive it.
    unsafe { GetDiskFreeSpaceExW(&dir, Some(&raw mut free), Some(&raw mut total), None) }?;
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
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn a_directory_with_a_long_path_is_read() {
        let dir = TempDir::new().unwrap();
        let long = dir
            .path()
            .join("d".repeat(100))
            .join("d".repeat(100))
            .join("d".repeat(100));
        std::fs::create_dir_all(&long).unwrap();

        assert!(free_space(&long).is_ok());
    }
}
