use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use wafu_core::{IoError, TreeRoot, TreeRootError};
use windows::Win32::Foundation::{HWND, LPARAM, MAX_PATH, WPARAM};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BFFM_ENABLEOK, BFFM_INITIALIZED, BFFM_SELCHANGED, BFFM_SETSELECTIONW, BIF_NEWDIALOGSTYLE,
    BIF_NONEWFOLDERBUTTON, BIF_RETURNONLYFSDIRS, BROWSEINFOW, FOLDERID_NetworkFolder,
    GPFIDL_DEFAULT, ILFree, SHBrowseForFolderW, SHGetKnownFolderIDList, SHGetPathFromIDListEx,
    SHParseDisplayName,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SendMessageW};
use windows::core::{HSTRING, PWSTR, w};

use crate::com::ComScope;
use crate::shell_menu::plain_path;

// Long enough for any path Windows can return.
const PATH_CAPACITY: usize = 32768;

// `None` is a cancel, or a pick that has no path.
#[allow(unsafe_code)]
pub(crate) fn pick_directory_in_tree(
    root: TreeRoot,
    dir: &Path,
    owner: Option<isize>,
) -> Result<Option<PathBuf>, TreeRootError> {
    let _com = ComScope::enter();
    let root_pidl = root_pidl(root)?;
    let initial = HSTRING::from(plain_path(dir).as_os_str());
    let mut display_name = [0u16; MAX_PATH as usize];
    let info = BROWSEINFOW {
        hwndOwner: HWND(owner.unwrap_or(0) as *mut _),
        pidlRoot: root_pidl,
        pszDisplayName: PWSTR(display_name.as_mut_ptr()),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE | BIF_NONEWFOLDERBUTTON,
        lpfn: Some(on_message),
        lParam: LPARAM(initial.as_ptr() as isize),
        ..Default::default()
    };
    // SAFETY: `info` is fully initialized, and the buffer, the root and the
    // path it points to outlive the call, which runs the dialog on this
    // thread.
    let picked = unsafe { SHBrowseForFolderW(&raw const info) };
    let path = path_of(picked);
    // SAFETY: both item lists were allocated by the shell for the caller and
    // are used no more; a null one is ignored.
    unsafe {
        ILFree(Some(picked));
        ILFree(Some(root_pidl));
    }
    Ok(path)
}

#[allow(unsafe_code)]
fn root_pidl(root: TreeRoot) -> Result<*mut ITEMIDLIST, TreeRootError> {
    match root {
        TreeRoot::Desktop => Ok(std::ptr::null_mut()),
        TreeRoot::Network => {
            // SAFETY: the folder id outlives the call, and the item list
            // returned is owned by the caller.
            unsafe { SHGetKnownFolderIDList(&FOLDERID_NetworkFolder, 0, None) }
                .map_err(|error| TreeRootError::Failed(IoError::new(error.to_string())))
        }
        TreeRoot::Linux => {
            let mut pidl = std::ptr::null_mut();
            // The folder of the WSL distributions, which the WSL installer
            // registers under the desktop.
            // SAFETY: the name is a NUL-terminated constant, and `pidl`
            // receives an item list owned by the caller.
            unsafe {
                SHParseDisplayName(
                    w!("::{B2B4A4D1-2754-4140-A2EB-9A76D9D7CDC6}"),
                    None,
                    &raw mut pidl,
                    0,
                    None,
                )
            }
            .map_err(|_| TreeRootError::NoWsl)?;
            Ok(pidl)
        }
    }
}

#[allow(unsafe_code)]
fn path_of(pidl: *const ITEMIDLIST) -> Option<PathBuf> {
    if pidl.is_null() {
        return None;
    }
    let mut buffer = vec![0u16; PATH_CAPACITY];
    // SAFETY: `pidl` is a valid item list and `buffer` is writable for its length.
    let converted = unsafe { SHGetPathFromIDListEx(pidl, &mut buffer, GPFIDL_DEFAULT) };
    if !converted.as_bool() {
        return None;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(PathBuf::from(OsString::from_wide(&buffer[..len])))
}

// `initial` is the path to select, as `pick_directory_in_tree` passed it.
#[allow(unsafe_code)]
unsafe extern "system" fn on_message(hwnd: HWND, msg: u32, lparam: LPARAM, initial: LPARAM) -> i32 {
    match msg {
        BFFM_INITIALIZED => {
            // SAFETY: `hwnd` is the dialog, and the path outlives it; a
            // message left when the dialog closes is dropped with it.
            unsafe {
                SendMessageW(hwnd, BFFM_SETSELECTIONW, Some(WPARAM(1)), Some(initial));
                // With the new dialog style, the first selection is made but
                // not scrolled into view; selecting it again once the dialog
                // is up scrolls to it.
                let _ = PostMessageW(Some(hwnd), BFFM_SETSELECTIONW, WPARAM(1), initial);
            }
        }
        BFFM_SELCHANGED => {
            // The dialog leaves OK enabled on an item without a path, such
            // as a `\\server` in the network.
            let enable = path_of(lparam.0 as *const ITEMIDLIST).is_some();
            // SAFETY: `hwnd` is the dialog; the message takes no pointers.
            unsafe { SendMessageW(hwnd, BFFM_ENABLEOK, None, Some(LPARAM(isize::from(enable)))) };
        }
        _ => {}
    }
    0
}
