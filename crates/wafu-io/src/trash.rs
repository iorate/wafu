use std::io;
use std::path::Path;

// The shell does the move so that it can warn when the trash cannot take the
// item and let the user choose between destroying it and keeping it; the
// `trash` crate suppresses that warning and destroys the item.
#[cfg(windows)]
pub(crate) fn trash(path: &Path, owner_window: Option<isize>) -> io::Result<()> {
    use windows::Win32::UI::Shell::COPYENGINE_E_USER_CANCELLED;

    let _com = crate::com::ComScope::enter();
    shell_delete(path, owner_window).map_err(|error| {
        if error.code() == COPYENGINE_E_USER_CANCELLED {
            io::Error::other("cancelled in the dialog")
        } else {
            io::Error::other(error.to_string())
        }
    })
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn shell_delete(path: &Path, owner_window: Option<isize>) -> windows::core::Result<()> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
    use windows::Win32::UI::Shell::{
        COPYENGINE_E_USER_CANCELLED, FOF_ALLOWUNDO, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING,
        FileOperation, IFileOperation, IShellItem, SHCreateItemFromParsingName,
    };
    use windows::core::HSTRING;

    // SAFETY: the class id is a documented constant and the thread is in an apartment.
    let operation: IFileOperation = unsafe { CoCreateInstance(&FileOperation, None, CLSCTX_ALL) }?;
    // Progress and errors are shown by wafu. `FOF_NOCONFIRMATION` is left out
    // because it also silences the warning that an item would be destroyed,
    // whatever its documentation says.
    let flags = FOF_ALLOWUNDO | FOF_WANTNUKEWARNING | FOF_SILENT | FOF_NOERRORUI;
    // SAFETY: a plain call on the object created above.
    unsafe { operation.SetOperationFlags(flags) }?;
    if let Some(window) = owner_window {
        // SAFETY: `window` is the handle of the application window, which outlives the operation.
        unsafe { operation.SetOwnerWindow(HWND(window as *mut _)) }?;
    }
    let name = HSTRING::from(crate::shell_menu::plain_path(path).as_os_str());
    // SAFETY: `name` is NUL-terminated and outlives the call; a bind context is optional.
    let item: IShellItem = unsafe { SHCreateItemFromParsingName(&name, None) }?;
    // SAFETY: `item` is a live shell item; a progress sink is optional.
    unsafe { operation.DeleteItem(&item, None) }?;
    // SAFETY: the operation is fully set up; the call blocks while the shell
    // works and shows its dialogs on this thread.
    unsafe { operation.PerformOperations() }?;
    // A permanent delete the user accepted in the shell's warning also
    // succeeds, so it cannot be told from a move to the trash here; that would
    // take `IFileOperationProgressSink::PostDeleteItem` (a null
    // `psiNewlyCreated`).
    // SAFETY: a query on the finished operation.
    if unsafe { operation.GetAnyOperationsAborted() }?.as_bool() {
        return Err(COPYENGINE_E_USER_CANCELLED.into());
    }
    Ok(())
}

// An unavailable trash is an error, never a fall back to permanent deletion.
#[cfg(not(windows))]
pub(crate) fn trash(path: &Path, _owner_window: Option<isize>) -> io::Result<()> {
    trash_context().delete(path).map_err(trash_error)
}

// The text of the crate's error is its debug form, around the OS error when
// there is one.
#[cfg(not(windows))]
fn trash_error(error: trash::Error) -> io::Error {
    #[cfg(not(target_os = "macos"))]
    if let trash::Error::FileSystem { source, .. } = error {
        return source;
    }
    io::Error::other(error)
}

// The default on macOS drives the Finder through AppleScript, which asks for
// permission to automate it and refuses symbolic links; NSFileManager does
// neither, at the cost of "Put Back" in the Finder.
#[cfg(target_os = "macos")]
fn trash_context() -> trash::TrashContext {
    use trash::macos::{DeleteMethod, TrashContextExtMacos};

    let mut context = trash::TrashContext::default();
    context.set_delete_method(DeleteMethod::NsFileManager);
    context
}

#[cfg(not(any(windows, target_os = "macos")))]
fn trash_context() -> trash::TrashContext {
    trash::TrashContext::default()
}

// No test moves an item to the trash, because the item would land in the
// trash of whoever runs the tests. Check that by hand.
//
// The error that carries an OS error exists only on these systems.
#[cfg(all(test, not(any(windows, target_os = "macos"))))]
mod tests {
    use super::*;

    #[test]
    fn trash_error_keeps_only_the_os_error() {
        let os_error = || io::Error::from_raw_os_error(13);
        let error = trash::Error::FileSystem {
            path: "a".into(),
            source: os_error(),
        };

        assert_eq!(trash_error(error).to_string(), os_error().to_string());
    }
}
