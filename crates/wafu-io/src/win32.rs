use std::io;

use windows::Win32::Foundation::WIN32_ERROR;

// For the error of a function that reports through `GetLastError`. The `From`
// conversion passes the HRESULT that wraps the code on as the OS error number,
// which reads "os error -2147024891" instead of "os error 5" and leaves the
// kind unset.
pub(crate) fn win32_error(error: windows::core::Error) -> io::Error {
    WIN32_ERROR::from_error(&error)
        .and_then(|code| i32::try_from(code.0).ok())
        .map_or_else(|| error.into(), io::Error::from_raw_os_error)
}
