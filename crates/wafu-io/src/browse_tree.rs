use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use wafu_core::{IoError, TreeRoot, TreeRootError};
use windows::Win32::Foundation::{HWND, LPARAM, MAX_PATH, WPARAM};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BFFM_ENABLEOK, BFFM_INITIALIZED, BFFM_SELCHANGED, BFFM_SETSELECTIONW, BIF_NEWDIALOGSTYLE,
    BIF_NONEWFOLDERBUTTON, BROWSEINFOW, FOLDERID_NetworkFolder, GPFIDL_DEFAULT, ILFree,
    SHBrowseForFolderW, SHGetKnownFolderIDList, SHGetPathFromIDListEx, SHParseDisplayName,
};
use windows::Win32::UI::WindowsAndMessaging::SendMessageW;
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use crate::com::ComScope;
use crate::shell_menu::plain_path;

// Long enough for any path Windows can return.
const PATH_CAPACITY: usize = 32768;

// `None` is a cancel, or a pick that has no path.
#[allow(unsafe_code)]
pub(crate) fn pick_directory_in_tree(
    root: TreeRoot,
    selected: Option<&Path>,
    owner: Option<isize>,
) -> Result<Option<PathBuf>, TreeRootError> {
    let _com = ComScope::enter();
    let root_pidl = root_pidl(root)?;
    let selected = selected.map(|path| HSTRING::from(plain_path(path).as_os_str()));
    let title = HSTRING::from(root.title());
    let mut display_name = [0u16; MAX_PATH as usize];
    let info = BROWSEINFOW {
        hwndOwner: HWND(owner.unwrap_or(0) as *mut _),
        pidlRoot: root_pidl,
        pszDisplayName: PWSTR(display_name.as_mut_ptr()),
        lpszTitle: PCWSTR(title.as_ptr()),
        // Not `BIF_RETURNONLYFSDIRS`: it drops the folder of the WSL
        // distributions from the tree, after which preselecting a directory
        // in WSL fails intermittently and the folder cannot be the root.
        // An `IFolderFilter` that hides the items without a path brings the
        // same failure back, so they stay in the tree, and `on_message`
        // keeps OK to the directories instead.
        ulFlags: BIF_NEWDIALOGSTYLE | BIF_NONEWFOLDERBUTTON,
        lpfn: Some(on_message),
        lParam: LPARAM(selected.as_ref().map_or(0, |path| path.as_ptr() as isize)),
        ..Default::default()
    };
    // SAFETY: `info` is fully initialized, and the buffer, the root and the
    // strings it points to outlive the call, which runs the dialog on this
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

// `selected` is the path to select, as `pick_directory_in_tree` passed it,
// or null.
#[allow(unsafe_code)]
unsafe extern "system" fn on_message(
    hwnd: HWND,
    msg: u32,
    lparam: LPARAM,
    selected: LPARAM,
) -> i32 {
    match msg {
        BFFM_INITIALIZED if selected.0 != 0 => {
            // SAFETY: `hwnd` is the dialog, and the path outlives it.
            unsafe { SendMessageW(hwnd, BFFM_SETSELECTIONW, Some(WPARAM(1)), Some(selected)) };
        }
        BFFM_SELCHANGED => {
            let enable = path_of(lparam.0 as *const ITEMIDLIST).is_some();
            // SAFETY: `hwnd` is the dialog; the message takes no pointers.
            unsafe { SendMessageW(hwnd, BFFM_ENABLEOK, None, Some(LPARAM(isize::from(enable)))) };
        }
        _ => {}
    }
    0
}
