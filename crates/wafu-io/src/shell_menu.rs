use std::borrow::Cow;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf, Prefix};

use thiserror::Error;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_SFUIObject, CMF_NORMAL, CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX,
    DefSubclassProc, IContextMenu, IContextMenu2, IContextMenu3, ILFree, IShellItemArray,
    RemoveWindowSubclass, SEE_MASK_UNICODE, SHCreateShellItemArrayFromIDLists, SHParseDisplayName,
    SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, HMENU, MSG, PM_REMOVE, PeekMessageW, SW_SHOWNORMAL,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_DRAWITEM, WM_INITMENUPOPUP,
    WM_LBUTTONDOWN, WM_MEASUREITEM, WM_MENUCHAR, WM_RBUTTONDBLCLK,
};
use windows::core::{GUID, HSTRING, Interface, PCSTR, PCWSTR};

use crate::com::ComScope;

// The command ids the menu may use; the shell numbers its items from the first.
const FIRST_COMMAND: u32 = 1;
const LAST_COMMAND: u32 = 0x7FFF;
// Identifies the subclass; any value works as long as it is unique on the window.
const SUBCLASS_ID: usize = 0x7761_6675;

/// Why the shell menu could not be shown.
#[derive(Debug, Error)]
pub enum ShellMenuError {
    #[error("no items")]
    Empty,
    #[error("{0}")]
    Windows(#[from] windows::core::Error),
}

/// Shows the shell's context menu for the paths and runs what the user picks.
/// `window` is the HWND of the owning window; `x` and `y` are in physical
/// pixels of its client area. Blocks until the menu closes.
// Everything here is Win32; the menu runs its own message loop on this thread,
// which must be the one that made the window, as the owner of a tracked menu
// has to be. Showing it elsewhere would take an invisible owner window, a
// message loop and foregrounding of its own; Explorer itself nests the loop
// on its UI thread, and wafu takes no input while the menu is up anyway.
#[allow(unsafe_code)]
pub fn shell_menu(
    window: isize,
    paths: &[impl AsRef<Path>],
    x: i32,
    y: i32,
) -> Result<(), ShellMenuError> {
    if paths.is_empty() {
        return Err(ShellMenuError::Empty);
    }
    let hwnd = HWND(window as *mut _);
    let _com = ComScope::enter();
    let menu: IContextMenu = bind_items(paths, &BHID_SFUIObject)?;
    // SAFETY: the function takes no arguments and returns an owned menu handle.
    let hmenu = unsafe { CreatePopupMenu() }?;
    let result = track(hwnd, &menu, hmenu, paths[0].as_ref(), x, y);
    // SAFETY: `hmenu` was created above and is no longer tracked.
    let _ = unsafe { DestroyMenu(hmenu) };
    result
}

// A handler of the paths, which all lie in the same directory, such as their
// context menu or data object. An item array binds the handler for several
// items at once, without the parent folder and child item lists that
// `IShellFolder::GetUIObjectOf` wants.
#[allow(unsafe_code)]
pub(crate) fn bind_items<T: Interface>(
    paths: &[impl AsRef<Path>],
    handler: &GUID,
) -> windows::core::Result<T> {
    let mut pidls: Vec<*const ITEMIDLIST> = Vec::with_capacity(paths.len());
    let parse = |path: &Path| -> windows::core::Result<*const ITEMIDLIST> {
        let name = HSTRING::from(plain_path(path).as_os_str());
        let mut pidl = std::ptr::null_mut();
        // SAFETY: `name` is NUL-terminated and outlives the call; `pidl` receives
        // an item list that is freed below.
        unsafe { SHParseDisplayName(&name, None, &raw mut pidl, 0, None) }?;
        Ok(pidl.cast_const())
    };
    let array = (|| {
        for path in paths {
            pidls.push(parse(path.as_ref())?);
        }
        // SAFETY: every pointer in `pidls` is a valid item list.
        let array: IShellItemArray = unsafe { SHCreateShellItemArrayFromIDLists(&pidls) }?;
        // SAFETY: a bind context is optional and the callers pass a documented handler id.
        unsafe { array.BindToHandler::<_, T>(None, handler) }
    })();
    for pidl in pidls {
        // SAFETY: each item list came from `SHParseDisplayName` and is used no more.
        unsafe { ILFree(Some(pidl)) };
    }
    array
}

// The shell rejects a path that starts with `\\?\`, which a pane has when the
// user typed its path that way, so the path is given in its usual spelling.
pub(crate) fn plain_path(path: &Path) -> Cow<'_, Path> {
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Cow::Borrowed(path);
    };
    let mut plain = match prefix.kind() {
        Prefix::VerbatimDisk(letter) => OsString::from(format!("{}:", char::from(letter))),
        Prefix::VerbatimUNC(server, share) => {
            let mut plain = OsString::from(r"\\");
            plain.push(server);
            plain.push(r"\");
            plain.push(share);
            plain
        }
        _ => return Cow::Borrowed(path),
    };
    plain.push(components.as_path());
    Cow::Owned(PathBuf::from(plain))
}

enum Handler {
    V3(IContextMenu3),
    V2(IContextMenu2),
}

// Fills the menu, shows it, and runs the chosen command.
#[allow(unsafe_code)]
fn track(
    hwnd: HWND,
    menu: &IContextMenu,
    hmenu: HMENU,
    first: &Path,
    x: i32,
    y: i32,
) -> Result<(), ShellMenuError> {
    // SAFETY: `hmenu` is an empty popup menu owned by the caller.
    unsafe { menu.QueryContextMenu(hmenu, 0, FIRST_COMMAND, LAST_COMMAND, CMF_NORMAL) }.ok()?;

    // Submenus such as "Send to" are filled in reply to the menu messages,
    // which the shell wants forwarded from the owning window.
    let handler = menu
        .cast::<IContextMenu3>()
        .map(Handler::V3)
        .or_else(|_| menu.cast::<IContextMenu2>().map(Handler::V2))
        .ok();
    let subclassed = handler.as_ref().is_some_and(|handler| {
        // SAFETY: `handler` lives until the subclass is removed below, on this thread.
        unsafe {
            SetWindowSubclass(
                hwnd,
                Some(forward_menu_messages),
                SUBCLASS_ID,
                std::ptr::from_ref(handler) as usize,
            )
        }
        .as_bool()
    });

    let mut point = POINT { x, y };
    // SAFETY: `point` is a valid, writable point and `hwnd` is the caller's window.
    let _ = unsafe { ClientToScreen(hwnd, &raw mut point) };
    let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON;
    // SAFETY: the menu and the window are valid for the duration of the call,
    // which runs the menu's message loop on this thread.
    let chosen = unsafe { TrackPopupMenuEx(hmenu, flags.0, point.x, point.y, hwnd, None) }.0;
    discard_clicks(hwnd);

    if subclassed {
        // SAFETY: removes the subclass installed above before `handler` is dropped.
        let _ = unsafe { RemoveWindowSubclass(hwnd, Some(forward_menu_messages), SUBCLASS_ID) };
    }
    drop(handler);

    let Ok(chosen) = u32::try_from(chosen) else {
        return Ok(());
    };
    if chosen < FIRST_COMMAND {
        return Ok(());
    }
    let verb = (chosen - FIRST_COMMAND) as usize;
    let directory = plain_path(first.parent().unwrap_or(first));
    let directory = HSTRING::from(directory.as_os_str());
    let info = CMINVOKECOMMANDINFOEX {
        cbSize: u32::try_from(size_of::<CMINVOKECOMMANDINFOEX>()).unwrap_or(0),
        fMask: SEE_MASK_UNICODE | CMIC_MASK_PTINVOKE,
        hwnd,
        lpVerb: PCSTR(verb as *const u8),
        lpVerbW: PCWSTR(verb as *const u16),
        lpDirectoryW: PCWSTR(directory.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ptInvoke: point,
        ..Default::default()
    };
    // What the command does is not reported back; the listing follows it
    // through the watch.
    // SAFETY: `info` is a fully initialized extended structure, which the
    // interface accepts in place of the basic one, and `directory` outlives the call.
    let _ = unsafe { menu.InvokeCommand(std::ptr::from_ref(&info).cast::<CMINVOKECOMMANDINFO>()) };
    Ok(())
}

// The click that closed the menu reaches the window only after the menu has
// returned, and the window saw no mouse movement meanwhile, so the click
// would land on the row of the original right click and open the same menu
// again.
#[allow(unsafe_code)]
fn discard_clicks(hwnd: HWND) {
    let mut msg = MSG::default();
    // SAFETY: `msg` is a valid, writable message and `hwnd` is the caller's window.
    while unsafe {
        PeekMessageW(
            &raw mut msg,
            Some(hwnd),
            WM_LBUTTONDOWN,
            WM_RBUTTONDBLCLK,
            PM_REMOVE,
        )
    }
    .as_bool()
    {}
}

#[allow(unsafe_code)]
unsafe extern "system" fn forward_menu_messages(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    refdata: usize,
) -> LRESULT {
    if matches!(
        msg,
        WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR
    ) {
        // SAFETY: `refdata` is the `Handler` that `track` registered, which
        // outlives the subclass; the subclass runs on the registering thread.
        let handler = unsafe { &*(refdata as *const Handler) };
        let mut result = LRESULT(0);
        let forwarded = match handler {
            // SAFETY: the messages are forwarded unchanged from the window procedure.
            Handler::V3(menu) => {
                unsafe { menu.HandleMenuMsg2(msg, wparam, lparam, Some(&raw mut result)) }.is_ok()
            }
            // SAFETY: as above.
            Handler::V2(menu) => unsafe { menu.HandleMenuMsg(msg, wparam, lparam) }.is_ok(),
        };
        if forwarded {
            if matches!(handler, Handler::V2(_)) && matches!(msg, WM_DRAWITEM | WM_MEASUREITEM) {
                return LRESULT(1);
            }
            return result;
        }
    }
    // SAFETY: the standard continuation of a subclass chain.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_path_drops_the_mark_of_a_path_on_a_drive() {
        assert_eq!(
            plain_path(Path::new(r"\\?\C:\Users\me\a.txt")),
            Path::new(r"C:\Users\me\a.txt")
        );
        assert_eq!(plain_path(Path::new(r"\\?\C:\")), Path::new(r"C:\"));
    }

    #[test]
    fn plain_path_drops_the_mark_of_a_path_on_a_share() {
        assert_eq!(
            plain_path(Path::new(r"\\?\UNC\server\share\a.txt")),
            Path::new(r"\\server\share\a.txt")
        );
    }
}
