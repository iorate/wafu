//! Throwaway diagnostic for the directory tree dialog (`SHBrowseForFolderW`)
//! and the WSL "Linux" shell folder. Run on Windows:
//!
//! `cargo run -p wafu-io --example tree_probe -- [--facts] [--path <dir>] [--dialogs]
//! [--only 1,7,9] [--repeat <n>]`
//!
//! `--facts` runs Part 1 (registry, shell items, enumerations); `--only`
//! implies `--dialogs`; `--repeat` runs the selected dialogs n times.

#[cfg(not(windows))]
fn main() {
    println!("[tp] tree_probe is Windows only");
}

#[cfg(windows)]
fn main() {
    probe::main();
}

#[cfg(windows)]
mod probe {
    use std::cell::{Cell, RefCell};
    use std::ffi::c_void;
    use std::panic::AssertUnwindSafe;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{
        E_NOINTERFACE, E_POINTER, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, HWND, LPARAM,
        MAX_PATH, S_FALSE, S_OK, WIN32_ERROR, WPARAM,
    };
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_BINARY, REG_DWORD,
        REG_EXPAND_SZ, REG_MULTI_SZ, REG_QWORD, REG_SZ, REG_VALUE_TYPE, RRF_NOEXPAND, RRF_RT_ANY,
        RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegGetValueW, RegOpenKeyExW,
    };
    use windows::Win32::System::SystemServices::{
        SFGAO_FILESYSANCESTOR, SFGAO_FILESYSTEM, SFGAO_FLAGS,
    };
    use windows::Win32::UI::Shell::Common::{ITEMIDLIST, STRRET};
    use windows::Win32::UI::Shell::{
        BFFM_ENABLEOK, BFFM_INITIALIZED, BFFM_IUNKNOWN, BFFM_SELCHANGED, BFFM_SETSELECTIONW,
        BFFM_VALIDATEFAILEDW, BHID_EnumItems, BHID_SFObject, BIF_NEWDIALOGSTYLE,
        BIF_NONEWFOLDERBUTTON, BIF_RETURNONLYFSDIRS, BROWSEINFOW, FOLDERID_ComputerFolder,
        FOLDERID_Desktop, FOLDERID_NetworkFolder, GPFIDL_DEFAULT, IEnumIDList, IEnumShellItems,
        IFolderFilter, IFolderFilter_Vtbl, IFolderFilterSite, ILCombine, ILFree, ILIsEqual,
        ILIsParent, IShellFolder, IShellItem, SHBrowseForFolderW, SHCONTF_FOLDERS,
        SHCONTF_INCLUDEHIDDEN, SHCreateItemFromIDList, SHGDN_FORPARSING, SHGDN_NORMAL, SHGDNF,
        SHGetDesktopFolder, SHGetIDListFromObject, SHGetKnownFolderIDList, SHGetNameFromIDList,
        SHGetPathFromIDListEx, SHParseDisplayName, SIGDN, SIGDN_DESKTOPABSOLUTEPARSING,
        SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY, StrRetToStrW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SendMessageW;
    use windows::core::{
        GUID, HRESULT, HSTRING, IUnknown, IUnknown_Vtbl, Interface, PCWSTR, PWSTR,
    };

    // Every line goes to stdout with a prefix and is flushed at once; write
    // errors are ignored so that printing never panics inside the callback.
    macro_rules! out {
        ($($arg:tt)*) => {{
            use std::io::Write as _;
            let mut stdout = std::io::stdout();
            let _ = writeln!(stdout, "[tp] {}", format_args!($($arg)*));
            let _ = stdout.flush();
        }};
    }

    const LINUX_CLSID: &str = "{B2B4A4D1-2754-4140-A2EB-9A76D9D7CDC6}";
    const LXSS: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";

    const ATTRIBUTES: &[(u32, &str)] = &[
        (0x8000_0000, "HASSUBFOLDER"),
        (0x4000_0000, "FILESYSTEM"),
        (0x2000_0000, "FOLDER"),
        (0x1000_0000, "FILESYSANCESTOR"),
        (0x0800_0000, "BROWSABLE"),
        (0x0400_0000, "COMPRESSED"),
        (0x0200_0000, "REMOVABLE"),
        (0x0080_0000, "STORAGEANCESTOR"),
        (0x0040_0000, "STREAM"),
        (0x0020_0000, "NEWCONTENT"),
        (0x0010_0000, "NONENUMERATED"),
        (0x0008_0000, "HIDDEN"),
        (0x0004_0000, "READONLY"),
        (0x0002_0000, "SHARE"),
        (0x0001_0000, "LINK"),
        (0x0000_8000, "GHOSTED"),
        (0x0000_4000, "ISSLOW"),
        (0x0000_2000, "ENCRYPTED"),
        (0x0000_0100, "DROPTARGET"),
        (0x0000_0040, "HASPROPSHEET"),
        (0x0000_0020, "CANDELETE"),
        (0x0000_0010, "CANRENAME"),
        (0x0000_0008, "STORAGE"),
        (0x0000_0004, "CANLINK"),
        (0x0000_0002, "CANMOVE"),
        (0x0000_0001, "CANCOPY"),
    ];

    fn attribute_mask() -> u32 {
        ATTRIBUTES.iter().fold(0, |mask, (bit, _)| mask | bit)
    }

    fn attribute_names(value: u32) -> String {
        let names: Vec<&str> = ATTRIBUTES
            .iter()
            .filter(|(bit, _)| value & bit != 0)
            .map(|(_, name)| *name)
            .collect();
        names.join("|")
    }

    fn hr(code: HRESULT) -> String {
        // `{:08X}` on an i32 prints its two's complement, as HRESULTs are usually written.
        format!("0x{:08X} ({})", code.0, code.message().trim_end())
    }

    fn err(error: &windows::core::Error) -> String {
        hr(error.code())
    }

    fn win32(error: WIN32_ERROR) -> String {
        format!("win32 error {} = {}", error.0, hr(error.to_hresult()))
    }

    fn ms(start: Instant) -> String {
        format!("{} ms", start.elapsed().as_millis())
    }

    // An item list owned by this program, freed on drop.
    struct Pidl(*mut ITEMIDLIST);

    impl Pidl {
        fn ptr(&self) -> *const ITEMIDLIST {
            self.0
        }
    }

    impl Drop for Pidl {
        #[allow(unsafe_code)]
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: the list was allocated by the shell for this program
                // and is used no more.
                unsafe { ILFree(Some(self.0)) };
            }
        }
    }

    // Takes a string the shell allocated with the task allocator.
    #[allow(unsafe_code)]
    fn take_pwstr(p: PWSTR) -> String {
        if p.is_null() {
            return "<null>".to_owned();
        }
        // SAFETY: `p` is a NUL-terminated string returned by the shell.
        let s = unsafe { p.to_string() }.unwrap_or_else(|e| format!("<bad utf-16: {e}>"));
        // SAFETY: the shell allocated the string with the task allocator for the caller.
        unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
        s
    }

    fn wide_to_string(wide: &[u16]) -> String {
        let len = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
        String::from_utf16_lossy(&wide[..len])
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        out!("tree_probe args: {args:?}");
        let mut facts = false;
        let mut dialogs = false;
        let mut path: Option<String> = None;
        let mut only: Option<Vec<u32>> = None;
        let mut repeat = 1u32;
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "--facts" => facts = true,
                "--dialogs" => dialogs = true,
                "--repeat" => {
                    repeat = iter.next().and_then(|n| n.trim().parse().ok()).unwrap_or(1);
                }
                "--path" => path = iter.next().cloned(),
                "--only" => {
                    only = iter.next().map(|list| {
                        list.split(',')
                            .filter_map(|n| n.trim().parse().ok())
                            .collect()
                    });
                }
                other => out!("unknown argument ignored: {other}"),
            }
        }
        dialogs |= only.is_some();
        out!("facts={facts} dialogs={dialogs} path={path:?} only={only:?} repeat={repeat}");
        init_com();
        let distros = if facts {
            part1_registry()
        } else {
            distributions()
        };
        let distro = distros.first().cloned();
        out!("chosen <distro> = {distro:?}");
        if facts {
            part1_shell(&distros, path.as_deref());
        } else {
            out!("(Part 1 skipped: pass --facts to run it)");
        }
        if dialogs {
            let mut rows = Vec::new();
            for run in 1..=repeat {
                let mut ctx = Ctx {
                    run,
                    rows: &mut rows,
                };
                part2_dialogs(
                    &mut ctx,
                    distro.as_deref(),
                    path.as_deref(),
                    only.as_deref(),
                );
            }
            print_summary(&rows);
        } else {
            out!("(Part 2 skipped: pass --dialogs to run the dialog variants)");
        }
        out!("=== done ===");
    }

    #[allow(unsafe_code)]
    fn init_com() {
        // SAFETY: initializes COM on this thread for the rest of the program.
        let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        out!("CoInitializeEx(STA) = {}", hr(result));
    }

    // ---------------------------------------------------------------- registry

    fn hive_name(root: HKEY) -> &'static str {
        if root == HKEY_LOCAL_MACHINE {
            "HKLM"
        } else {
            "HKCU"
        }
    }

    #[allow(unsafe_code)]
    fn reg_read(
        root: HKEY,
        subkey: &str,
        value: Option<&str>,
    ) -> Result<(REG_VALUE_TYPE, Vec<u8>), WIN32_ERROR> {
        let sub = HSTRING::from(subkey);
        let name = value.map(HSTRING::from);
        let name_ptr = name.as_ref().map_or(PCWSTR::null(), |h| PCWSTR(h.as_ptr()));
        let flags = RRF_RT_ANY | RRF_NOEXPAND;
        let mut ty = REG_VALUE_TYPE::default();
        let mut size = 0u32;
        // SAFETY: the strings are NUL-terminated and outlive the call; only the
        // size is asked for.
        let status = unsafe {
            RegGetValueW(
                root,
                PCWSTR(sub.as_ptr()),
                name_ptr,
                flags,
                Some(&raw mut ty),
                None,
                Some(&raw mut size),
            )
        };
        if status.is_err() {
            return Err(status);
        }
        let mut data = vec![0u8; size as usize + 8];
        let mut size = u32::try_from(data.len()).unwrap_or(u32::MAX);
        // SAFETY: `data` is writable for `size` bytes, and the strings outlive the call.
        let status = unsafe {
            RegGetValueW(
                root,
                PCWSTR(sub.as_ptr()),
                name_ptr,
                flags,
                Some(&raw mut ty),
                Some(data.as_mut_ptr().cast()),
                Some(&raw mut size),
            )
        };
        if status.is_err() {
            return Err(status);
        }
        data.truncate(size as usize);
        Ok((ty, data))
    }

    fn utf16_of_bytes(data: &[u8]) -> Vec<u16> {
        data.as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect()
    }

    fn format_reg(ty: REG_VALUE_TYPE, data: &[u8]) -> String {
        if ty == REG_SZ || ty == REG_EXPAND_SZ {
            format!(
                "(type {}) \"{}\"",
                ty.0,
                wide_to_string(&utf16_of_bytes(data))
            )
        } else if ty == REG_DWORD && data.len() >= 4 {
            let v = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
            format!("(DWORD) 0x{v:08X} = {v} [{}]", attribute_names(v))
        } else if ty == REG_QWORD && data.len() >= 8 {
            let mut bytes = [0u8; 8];
            bytes.copy_from_slice(&data[..8]);
            let v = u64::from_le_bytes(bytes);
            format!("(QWORD) 0x{v:016X} = {v}")
        } else if ty == REG_MULTI_SZ {
            let wide = utf16_of_bytes(data);
            let parts: Vec<String> = wide
                .split(|&c| c == 0)
                .filter(|s| !s.is_empty())
                .map(String::from_utf16_lossy)
                .collect();
            format!("(MULTI_SZ) {parts:?}")
        } else {
            let hex: Vec<String> = data.iter().map(|b| format!("{b:02X}")).collect();
            let kind = if ty == REG_BINARY { "BINARY" } else { "type" };
            format!("({kind} {}) {}", ty.0, hex.join(" "))
        }
    }

    fn print_value(root: HKEY, subkey: &str, value: Option<&str>) {
        let shown = value.unwrap_or("(default)");
        let text = match reg_read(root, subkey, value) {
            Ok((ty, data)) => format_reg(ty, &data),
            Err(e) if e == ERROR_FILE_NOT_FOUND => "absent".to_owned(),
            Err(e) => win32(e),
        };
        out!("  {}\\{subkey} : {shown} = {text}", hive_name(root));
    }

    #[allow(unsafe_code)]
    fn open_key(root: HKEY, subkey: &str) -> Result<HKEY, WIN32_ERROR> {
        let sub = HSTRING::from(subkey);
        let mut key = HKEY::default();
        // SAFETY: `sub` outlives the call and `key` receives a handle closed by the caller.
        let status = unsafe { RegOpenKeyExW(root, &sub, None, KEY_READ, &raw mut key) };
        if status.is_err() {
            return Err(status);
        }
        Ok(key)
    }

    #[allow(unsafe_code)]
    fn close_key(key: HKEY) {
        // SAFETY: `key` was opened by `open_key` and is used no more.
        let _ = unsafe { RegCloseKey(key) };
    }

    fn print_key_presence(root: HKEY, subkey: &str) {
        let text = match open_key(root, subkey) {
            Ok(key) => {
                close_key(key);
                "PRESENT".to_owned()
            }
            Err(e) if e == ERROR_FILE_NOT_FOUND => "absent".to_owned(),
            Err(e) => win32(e),
        };
        out!("  {}\\{subkey} : key {text}", hive_name(root));
    }

    #[allow(unsafe_code)]
    fn print_all_values(root: HKEY, subkey: &str) {
        let key = match open_key(root, subkey) {
            Ok(key) => key,
            Err(e) if e == ERROR_FILE_NOT_FOUND => {
                out!("  {}\\{subkey} : key absent", hive_name(root));
                return;
            }
            Err(e) => {
                out!(
                    "  {}\\{subkey} : open failed: {}",
                    hive_name(root),
                    win32(e)
                );
                return;
            }
        };
        out!("  {}\\{subkey} : all values:", hive_name(root));
        for index in 0u32.. {
            let mut name = vec![0u16; 16384];
            let mut name_len = u32::try_from(name.len()).unwrap_or(u32::MAX);
            let mut data = vec![0u8; 65536];
            let mut data_len = u32::try_from(data.len()).unwrap_or(u32::MAX);
            let mut ty = 0u32;
            // SAFETY: the buffers are writable for the lengths given.
            let status = unsafe {
                RegEnumValueW(
                    key,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &raw mut name_len,
                    None,
                    Some(&raw mut ty),
                    Some(data.as_mut_ptr()),
                    Some(&raw mut data_len),
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                out!("    ({index} values)");
                break;
            }
            if status.is_err() {
                out!("    enum failed at {index}: {}", win32(status));
                break;
            }
            let name = String::from_utf16_lossy(&name[..name_len as usize]);
            let text = format_reg(REG_VALUE_TYPE(ty), &data[..data_len as usize]);
            out!("    {name:?} = {text}");
        }
        close_key(key);
    }

    #[allow(unsafe_code)]
    fn subkeys(root: HKEY, subkey: &str) -> Vec<String> {
        let key = match open_key(root, subkey) {
            Ok(key) => key,
            Err(e) => {
                out!(
                    "  {}\\{subkey} : open failed: {}",
                    hive_name(root),
                    win32(e)
                );
                return Vec::new();
            }
        };
        let mut names = Vec::new();
        for index in 0u32.. {
            let mut name = vec![0u16; 512];
            let mut name_len = u32::try_from(name.len()).unwrap_or(u32::MAX);
            // SAFETY: the buffer is writable for the length given.
            let status = unsafe {
                RegEnumKeyExW(
                    key,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &raw mut name_len,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            if status.is_err() {
                out!("    enum keys failed at {index}: {}", win32(status));
                break;
            }
            names.push(String::from_utf16_lossy(&name[..name_len as usize]));
        }
        close_key(key);
        names
    }

    // Returns the registered WSL distribution names, in enumeration order.
    fn part1_registry() -> Vec<String> {
        out!("=== Part 1.1: registry ===");
        for (root, classes) in [
            (HKEY_LOCAL_MACHINE, r"SOFTWARE\Classes\CLSID"),
            (HKEY_CURRENT_USER, r"Software\Classes\CLSID"),
        ] {
            let key = format!(r"{classes}\{LINUX_CLSID}");
            print_key_presence(root, &key);
            print_value(root, &key, None);
            print_value(root, &key, Some("System.IsPinnedToNameSpaceTree"));
            print_value(root, &key, Some("SortOrderIndex"));
            print_value(root, &format!(r"{key}\ShellFolder"), Some("Attributes"));
            print_value(
                root,
                &format!(r"{key}\ShellFolder"),
                Some("FolderValueFlags"),
            );
            print_value(root, &format!(r"{key}\Instance"), Some("CLSID"));
            print_all_values(root, &format!(r"{key}\Instance\InitPropertyBag"));
        }
        let explorer = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer";
        for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
            print_key_presence(
                root,
                &format!(r"{explorer}\Desktop\NameSpace\{LINUX_CLSID}"),
            );
            print_value(
                root,
                &format!(r"{explorer}\HideDesktopIcons\NewStartPanel"),
                Some(LINUX_CLSID),
            );
        }
        print_value(
            HKEY_CURRENT_USER,
            &format!(r"{explorer}\CLSID\{LINUX_CLSID}\ShellFolder"),
            Some("Attributes"),
        );
        out!("  WSL distributions ({LXSS}):");
        print_value(HKEY_CURRENT_USER, LXSS, Some("DefaultDistribution"));
        let mut distros = Vec::new();
        for sub in subkeys(HKEY_CURRENT_USER, LXSS) {
            let key = format!(r"{LXSS}\{sub}");
            out!("  - {sub}");
            print_value(HKEY_CURRENT_USER, &key, Some("DistributionName"));
            print_value(HKEY_CURRENT_USER, &key, Some("State"));
            print_value(HKEY_CURRENT_USER, &key, Some("Version"));
            if let Ok((ty, data)) = reg_read(HKEY_CURRENT_USER, &key, Some("DistributionName"))
                && ty == REG_SZ
            {
                distros.push(wide_to_string(&utf16_of_bytes(&data)));
            }
        }
        out!("  distributions found: {distros:?}");
        distros
    }

    // The registered WSL distribution names, read without printing Part 1.
    fn distributions() -> Vec<String> {
        let distros: Vec<String> = subkeys(HKEY_CURRENT_USER, LXSS)
            .into_iter()
            .filter_map(|sub| {
                let key = format!(r"{LXSS}\{sub}");
                match reg_read(HKEY_CURRENT_USER, &key, Some("DistributionName")) {
                    Ok((ty, data)) if ty == REG_SZ => Some(wide_to_string(&utf16_of_bytes(&data))),
                    _ => None,
                }
            })
            .collect();
        out!("distributions found: {distros:?}");
        distros
    }

    // ------------------------------------------------------------- shell items

    #[allow(unsafe_code)]
    fn name_of(pidl: *const ITEMIDLIST, sigdn: SIGDN) -> String {
        // SAFETY: `pidl` is a valid item list; the returned string is freed by `take_pwstr`.
        match unsafe { SHGetNameFromIDList(pidl, sigdn) } {
            Ok(p) => format!("{:?}", take_pwstr(p)),
            Err(e) => format!("FAILED {}", err(&e)),
        }
    }

    // The file system path, as `browse_tree.rs` gets it.
    #[allow(unsafe_code)]
    fn fs_path(pidl: *const ITEMIDLIST) -> Option<String> {
        let mut buffer = vec![0u16; 32768];
        // SAFETY: `pidl` is a valid item list and `buffer` is writable for its length.
        let ok = unsafe { SHGetPathFromIDListEx(pidl, &mut buffer, GPFIDL_DEFAULT) };
        ok.as_bool().then(|| wide_to_string(&buffer))
    }

    fn path_of(pidl: *const ITEMIDLIST) -> String {
        fs_path(pidl).map_or_else(|| "FALSE".to_owned(), |p| format!("ok {p:?}"))
    }

    #[allow(unsafe_code)]
    fn attributes_of(pidl: *const ITEMIDLIST) -> String {
        // SAFETY: `pidl` is a valid item list.
        let item = match unsafe { SHCreateItemFromIDList::<IShellItem>(pidl) } {
            Ok(item) => item,
            Err(e) => return format!("SHCreateItemFromIDList FAILED {}", err(&e)),
        };
        // SAFETY: the mask is a plain value.
        match unsafe { item.GetAttributes(SFGAO_FLAGS(attribute_mask())) } {
            Ok(v) => format!("0x{:08X} [{}]", v.0, attribute_names(v.0)),
            Err(e) => format!("GetAttributes FAILED {}", err(&e)),
        }
    }

    #[allow(unsafe_code)]
    fn is_empty_pidl(pidl: *const ITEMIDLIST) -> bool {
        // SAFETY: `pidl` is a valid, non-null item list, whose first two bytes
        // are the size of its first id; the struct is packed, so read unaligned.
        unsafe { std::ptr::addr_of!((*pidl).mkid.cb).read_unaligned() == 0 }
    }

    fn describe(label: &str, pidl: *const ITEMIDLIST) {
        out!("  [{label}]");
        if pidl.is_null() {
            out!("    NULL pidl");
            return;
        }
        out!("    empty (desktop root) pidl: {}", is_empty_pidl(pidl));
        for (name, sigdn) in [
            ("NORMALDISPLAY", SIGDN_NORMALDISPLAY),
            ("DESKTOPABSOLUTEPARSING", SIGDN_DESKTOPABSOLUTEPARSING),
            ("FILESYSPATH", SIGDN_FILESYSPATH),
        ] {
            let start = Instant::now();
            let text = name_of(pidl, sigdn);
            out!("    {name}: {text} ({})", ms(start));
        }
        let start = Instant::now();
        let text = path_of(pidl);
        out!("    SHGetPathFromIDListEx: {text} ({})", ms(start));
        let start = Instant::now();
        let text = attributes_of(pidl);
        out!("    attributes: {text} ({})", ms(start));
    }

    fn one_line(pidl: *const ITEMIDLIST) -> String {
        if pidl.is_null() {
            return "NULL pidl".to_owned();
        }
        let start = Instant::now();
        format!(
            "name={} parse={} fspath={} attrs={} path={} ({})",
            name_of(pidl, SIGDN_NORMALDISPLAY),
            name_of(pidl, SIGDN_DESKTOPABSOLUTEPARSING),
            name_of(pidl, SIGDN_FILESYSPATH),
            attributes_of(pidl),
            path_of(pidl),
            ms(start)
        )
    }

    #[allow(unsafe_code)]
    fn known_folder(label: &str, id: &GUID) -> Option<Pidl> {
        let start = Instant::now();
        // SAFETY: `id` outlives the call; the list returned is owned by the caller.
        match unsafe { SHGetKnownFolderIDList(id, 0, None) } {
            Ok(p) => {
                out!("  SHGetKnownFolderIDList({label}) ok ({})", ms(start));
                Some(Pidl(p))
            }
            Err(e) => {
                out!(
                    "  SHGetKnownFolderIDList({label}) FAILED {} ({})",
                    err(&e),
                    ms(start)
                );
                None
            }
        }
    }

    #[allow(unsafe_code)]
    fn parse(name: &str) -> Option<Pidl> {
        let wide = HSTRING::from(name);
        let mut pidl = std::ptr::null_mut();
        let start = Instant::now();
        // Called as the app calls it, with no attributes asked for.
        // SAFETY: `wide` outlives the call; `pidl` receives a list owned by the caller.
        let result = unsafe { SHParseDisplayName(&wide, None, &raw mut pidl, 0, None) };
        match result {
            Ok(()) => {
                out!("  SHParseDisplayName({name:?}) = S_OK ({})", ms(start));
                Some(Pidl(pidl))
            }
            Err(e) => {
                out!(
                    "  SHParseDisplayName({name:?}) FAILED {} ({})",
                    err(&e),
                    ms(start)
                );
                if !pidl.is_null() {
                    drop(Pidl(pidl));
                }
                None
            }
        }
    }

    #[allow(unsafe_code)]
    fn relation_to(node: Option<&Pidl>, pidl: &Pidl) {
        let Some(node) = node else {
            out!("    (no Linux node pidl to compare with)");
            return;
        };
        // SAFETY: both are valid item lists.
        let equal = unsafe { ILIsEqual(node.ptr(), pidl.ptr()) }.as_bool();
        // SAFETY: both are valid item lists.
        let child = unsafe { ILIsParent(node.ptr(), pidl.ptr(), false) }.as_bool();
        out!("    vs Linux node: ILIsEqual={equal} ILIsParent(node, this, FALSE)={child}");
    }

    fn wsl_paths(distros: &[String]) -> Vec<String> {
        let mut paths = vec![r"\\wsl.localhost".to_owned(), r"\\wsl$".to_owned()];
        for d in distros {
            paths.push(format!(r"\\wsl.localhost\{d}"));
            paths.push(format!(r"\\wsl.localhost\{d}\home"));
        }
        paths
    }

    fn part1_shell(distros: &[String], extra: Option<&str>) {
        out!("=== Part 1.2: shell item facts ===");
        let empty = ITEMIDLIST::default();
        describe("Desktop root (empty pidl)", &raw const empty);
        for (label, id) in [
            ("FOLDERID_Desktop", FOLDERID_Desktop),
            ("FOLDERID_ComputerFolder", FOLDERID_ComputerFolder),
            ("FOLDERID_NetworkFolder", FOLDERID_NetworkFolder),
        ] {
            if let Some(p) = known_folder(label, &id) {
                describe(label, p.ptr());
            }
        }
        let node = parse(&format!("::{LINUX_CLSID}"));
        if let Some(n) = &node {
            describe("Linux CLSID node", n.ptr());
        }
        let paths = wsl_paths(distros);
        for path in &paths {
            if let Some(p) = parse(path) {
                relation_to(node.as_ref(), &p);
                describe(path, p.ptr());
            }
        }
        if let Some(path) = extra
            && let Some(p) = parse(path)
        {
            relation_to(node.as_ref(), &p);
            describe(path, p.ptr());
        }

        out!("=== Part 1.3: enumerations ===");
        enumerate_desktop();
        if let Some(n) = &node {
            enumerate_node("Linux node", n);
        }

        out!("=== Part 1.4: repeated parses ===");
        let mut repeat: Vec<String> = paths.last().cloned().into_iter().collect();
        repeat.extend(extra.map(str::to_owned));
        for path in &repeat {
            out!("  repeating parse of {path:?} 10 times");
            for i in 1..=10 {
                out!("  try {i}:");
                let _ = parse(path);
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }

    // --------------------------------------------------------------- enumerate

    #[allow(unsafe_code)]
    fn enumerate_items(label: &str, item: &IShellItem) {
        out!("  --- {label}: IShellItem::BindToHandler(BHID_EnumItems) ---");
        let start = Instant::now();
        // SAFETY: a bind context is optional and the handler id is documented.
        let items: IEnumShellItems = match unsafe { item.BindToHandler(None, &BHID_EnumItems) } {
            Ok(items) => items,
            Err(e) => {
                out!("    bind FAILED {} ({})", err(&e), ms(start));
                return;
            }
        };
        out!("    bind ok ({})", ms(start));
        let mut found = false;
        let mut count = 0;
        loop {
            let mut slot = [None];
            let mut fetched = 0u32;
            let start = Instant::now();
            // SAFETY: `slot` holds one item and `fetched` is writable.
            let result = unsafe { items.Next(&mut slot, Some(&raw mut fetched)) };
            if let Err(e) = result {
                out!("    Next FAILED {} ({})", err(&e), ms(start));
                break;
            }
            let Some(child) = slot[0].take() else {
                out!("    end (fetched={fetched}) ({})", ms(start));
                break;
            };
            count += 1;
            // SAFETY: `child` is a valid shell item; the list returned is owned here.
            match unsafe { SHGetIDListFromObject(&child) } {
                Ok(p) => {
                    let p = Pidl(p);
                    let line = one_line(p.ptr());
                    found |= line.to_uppercase().contains("B2B4A4D1");
                    out!("    #{count} {line}");
                }
                Err(e) => out!("    #{count} SHGetIDListFromObject FAILED {}", err(&e)),
            }
        }
        out!("    {label} via EnumItems: {count} items, B2B4A4D1 found: {found}");
    }

    #[allow(unsafe_code)]
    fn enumerate_folder(label: &str, folder: &IShellFolder, parent: *const ITEMIDLIST, flags: i32) {
        out!("  --- {label}: IShellFolder::EnumObjects(flags 0x{flags:X}) ---");
        let mut list: Option<IEnumIDList> = None;
        let start = Instant::now();
        // SAFETY: no window is given and `list` receives the enumerator.
        let result =
            unsafe { folder.EnumObjects(HWND::default(), flags.cast_unsigned(), &raw mut list) };
        out!("    EnumObjects = {} ({})", hr(result), ms(start));
        let Some(list) = list else {
            out!("    no enumerator");
            return;
        };
        let mut found = false;
        let mut count = 0;
        loop {
            let mut slot = [std::ptr::null_mut::<ITEMIDLIST>()];
            let mut fetched = 0u32;
            let start = Instant::now();
            // SAFETY: `slot` holds one pointer and `fetched` is writable.
            let result = unsafe { list.Next(&mut slot, Some(&raw mut fetched)) };
            if result != S_OK || fetched == 0 || slot[0].is_null() {
                out!(
                    "    end: Next = {} fetched={fetched} ({})",
                    hr(result),
                    ms(start)
                );
                break;
            }
            let child = Pidl(slot[0]);
            count += 1;
            // SAFETY: both are valid item lists; the result is owned here.
            let full = Pidl(unsafe { ILCombine(Some(parent), Some(child.ptr())) });
            let line = one_line(full.ptr());
            found |= line.to_uppercase().contains("B2B4A4D1");
            out!("    #{count} {line}");
        }
        out!("    {label} via EnumObjects(0x{flags:X}): {count} items, B2B4A4D1 found: {found}");
    }

    #[allow(unsafe_code)]
    fn enumerate_desktop() {
        let empty = ITEMIDLIST::default();
        // SAFETY: `empty` is a valid, empty item list.
        match unsafe { SHCreateItemFromIDList::<IShellItem>(&raw const empty) } {
            Ok(item) => enumerate_items("Desktop", &item),
            Err(e) => out!("  Desktop item FAILED {}", err(&e)),
        }
        // SAFETY: the function takes no arguments.
        match unsafe { SHGetDesktopFolder() } {
            Ok(folder) => {
                for flags in [
                    SHCONTF_FOLDERS.0,
                    SHCONTF_FOLDERS.0 | SHCONTF_INCLUDEHIDDEN.0,
                ] {
                    enumerate_folder("Desktop", &folder, &raw const empty, flags);
                }
            }
            Err(e) => out!("  SHGetDesktopFolder FAILED {}", err(&e)),
        }
    }

    #[allow(unsafe_code)]
    fn enumerate_node(label: &str, node: &Pidl) {
        // SAFETY: `node` is a valid item list.
        let item = match unsafe { SHCreateItemFromIDList::<IShellItem>(node.ptr()) } {
            Ok(item) => item,
            Err(e) => {
                out!("  {label} item FAILED {}", err(&e));
                return;
            }
        };
        enumerate_items(label, &item);
        let start = Instant::now();
        // SAFETY: a bind context is optional and the handler id is documented.
        match unsafe { item.BindToHandler::<_, IShellFolder>(None, &BHID_SFObject) } {
            Ok(folder) => {
                out!("  {label} BindToHandler(BHID_SFObject) ok ({})", ms(start));
                for flags in [
                    SHCONTF_FOLDERS.0,
                    SHCONTF_FOLDERS.0 | SHCONTF_INCLUDEHIDDEN.0,
                ] {
                    enumerate_folder(label, &folder, node.ptr(), flags);
                }
            }
            Err(e) => out!(
                "  {label} BindToHandler(BHID_SFObject) FAILED {} ({})",
                err(&e),
                ms(start)
            ),
        }
    }

    // ----------------------------------------------------------------- dialogs

    enum Initial {
        None,
        Path(HSTRING),
        Pidl(Pidl),
    }

    // The mechanisms prototyped for the dialog without RETURNONLYFSDIRS.
    #[derive(Clone, Copy)]
    struct Mode {
        // Send BFFM_ENABLEOK on each BFFM_SELCHANGED, as `browse_tree.rs` does.
        enable_ok: bool,
        // Install an `IFolderFilter` on BFFM_IUNKNOWN.
        filter: bool,
    }

    const PLAIN: Mode = Mode {
        enable_ok: false,
        filter: false,
    };
    const OK_ONLY: Mode = Mode {
        enable_ok: true,
        filter: false,
    };
    const OK_FILTER: Mode = Mode {
        enable_ok: true,
        filter: true,
    };

    struct DialogState {
        initial: Initial,
        mode: Mode,
        // Kept here, besides the reference the site holds, until the dialog returns.
        filter: Option<IFolderFilter>,
        initialized: Cell<Option<Instant>>,
        // The last BFFM_SELCHANGED within `INITIAL_WINDOW` of BFFM_INITIALIZED.
        initially_selected: RefCell<Option<String>>,
    }

    const INITIAL_WINDOW: Duration = Duration::from_secs(3);

    struct Row {
        run: u32,
        variant: u32,
        initially_selected: String,
        returned: String,
    }

    struct Ctx<'a> {
        run: u32,
        rows: &'a mut Vec<Row>,
    }

    const FLAGS_NEW_FS: u32 = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE | BIF_NONEWFOLDERBUTTON;
    const FLAGS_NEW: u32 = BIF_NEWDIALOGSTYLE | BIF_NONEWFOLDERBUTTON;

    fn flags_text(flags: u32) -> String {
        let mut parts = Vec::new();
        if flags & BIF_RETURNONLYFSDIRS != 0 {
            parts.push("RETURNONLYFSDIRS");
        }
        if flags & BIF_NEWDIALOGSTYLE != 0 {
            parts.push("NEWDIALOGSTYLE");
        }
        if flags & BIF_NONEWFOLDERBUTTON != 0 {
            parts.push("NONEWFOLDERBUTTON");
        }
        format!("0x{flags:X} [{}]", parts.join("|"))
    }

    fn part2_dialogs(
        ctx: &mut Ctx,
        distro: Option<&str>,
        path: Option<&str>,
        only: Option<&[u32]>,
    ) {
        out!("=== Part 2: dialogs (run {}) ===", ctx.run);
        let wanted = |n: u32| only.is_none_or(|list| list.contains(&n));
        let initial_dir: Option<String> = path
            .map(str::to_owned)
            .or_else(|| distro.map(|d| format!(r"\\wsl.localhost\{d}\home")));
        out!("initial directory for variants 7-10, 13, 14: {initial_dir:?}");
        let linux = format!("::{LINUX_CLSID}");
        for (n, desc, flags) in [
            (
                1,
                "root=Linux node, new style + RETURNONLYFSDIRS",
                FLAGS_NEW_FS,
            ),
            (
                2,
                "root=Linux node, new style, no RETURNONLYFSDIRS",
                FLAGS_NEW,
            ),
            (
                3,
                "root=Linux node, old style + RETURNONLYFSDIRS",
                BIF_RETURNONLYFSDIRS,
            ),
            (4, "root=Linux node, old style, flags 0", 0),
        ] {
            if wanted(n) {
                if let Some(root) = parse(&linux) {
                    run_dialog(ctx, n, desc, Some(&root), flags, Initial::None, PLAIN);
                } else {
                    out!("=== variant {n} skipped: Linux node does not parse ===");
                }
            }
        }
        if wanted(5) {
            if let Some(root) = parse(r"\\wsl.localhost") {
                let desc = r"root=\\wsl.localhost";
                run_dialog(
                    ctx,
                    5,
                    desc,
                    Some(&root),
                    FLAGS_NEW_FS,
                    Initial::None,
                    PLAIN,
                );
            } else {
                out!(r"=== variant 5 skipped: \\wsl.localhost does not parse ===");
            }
        }
        if wanted(6) {
            if let Some(root) = distro.and_then(|d| parse(&format!(r"\\wsl.localhost\{d}"))) {
                let desc = r"root=\\wsl.localhost\<distro>";
                run_dialog(
                    ctx,
                    6,
                    desc,
                    Some(&root),
                    FLAGS_NEW_FS,
                    Initial::None,
                    PLAIN,
                );
            } else {
                out!("=== variant 6 skipped: no distribution or it does not parse ===");
            }
        }
        desktop_variants(ctx, initial_dir.as_deref(), &wanted);
        for (n, desc, flags) in [
            (
                11,
                "root=Network, new style + RETURNONLYFSDIRS",
                FLAGS_NEW_FS,
            ),
            (
                12,
                "root=Network, new style, no RETURNONLYFSDIRS",
                FLAGS_NEW,
            ),
        ] {
            if wanted(n) {
                if let Some(root) = known_folder("FOLDERID_NetworkFolder", &FOLDERID_NetworkFolder)
                {
                    run_dialog(ctx, n, desc, Some(&root), flags, Initial::None, PLAIN);
                } else {
                    out!("=== variant {n} skipped: no Network folder ===");
                }
            }
        }
        mechanism_variants(ctx, initial_dir.as_deref(), &wanted);
    }

    // Variants 7-10: the Desktop root with an initial selection.
    fn desktop_variants(ctx: &mut Ctx, initial_dir: Option<&str>, wanted: &dyn Fn(u32) -> bool) {
        if let Some(dir) = initial_dir {
            let by_path = || Initial::Path(HSTRING::from(dir));
            if wanted(7) {
                run_dialog(
                    ctx,
                    7,
                    "root=Desktop, select by path",
                    None,
                    FLAGS_NEW_FS,
                    by_path(),
                    PLAIN,
                );
            }
            if wanted(8) {
                run_dialog(
                    ctx,
                    8,
                    "root=Desktop, select by path (again)",
                    None,
                    FLAGS_NEW_FS,
                    by_path(),
                    PLAIN,
                );
            }
            if wanted(9) {
                let initial = parse(dir).map_or(Initial::None, Initial::Pidl);
                if matches!(initial, Initial::None) {
                    out!("variant 9: parse failed, running without an initial selection");
                }
                run_dialog(
                    ctx,
                    9,
                    "root=Desktop, select by PIDL",
                    None,
                    FLAGS_NEW_FS,
                    initial,
                    PLAIN,
                );
            }
            if wanted(10) {
                run_dialog(
                    ctx,
                    10,
                    "root=Desktop, no RETURNONLYFSDIRS, select by path",
                    None,
                    FLAGS_NEW,
                    by_path(),
                    PLAIN,
                );
            }
        } else {
            out!("=== variants 7-10 skipped: no distribution and no --path ===");
        }
    }

    // Variants 13-17: no RETURNONLYFSDIRS, with the OK and FILTER mechanisms.
    fn mechanism_variants(ctx: &mut Ctx, initial_dir: Option<&str>, wanted: &dyn Fn(u32) -> bool) {
        for (n, desc, mode) in [
            (13, "root=Desktop, OK, select by path", OK_ONLY),
            (14, "root=Desktop, OK + FILTER, select by path", OK_FILTER),
        ] {
            if wanted(n) {
                if let Some(dir) = initial_dir {
                    let initial = Initial::Path(HSTRING::from(dir));
                    run_dialog(ctx, n, desc, None, FLAGS_NEW, initial, mode);
                } else {
                    out!("=== variant {n} skipped: no distribution and no --path ===");
                }
            }
        }
        for (n, desc, mode) in [
            (15, "root=Linux node, OK", OK_ONLY),
            (16, "root=Linux node, OK + FILTER", OK_FILTER),
        ] {
            if wanted(n) {
                if let Some(root) = parse(&format!("::{LINUX_CLSID}")) {
                    run_dialog(ctx, n, desc, Some(&root), FLAGS_NEW, Initial::None, mode);
                } else {
                    out!("=== variant {n} skipped: Linux node does not parse ===");
                }
            }
        }
        if wanted(17) {
            if let Some(root) = known_folder("FOLDERID_NetworkFolder", &FOLDERID_NetworkFolder) {
                let desc = "root=Network, OK + FILTER";
                run_dialog(
                    ctx,
                    17,
                    desc,
                    Some(&root),
                    FLAGS_NEW,
                    Initial::None,
                    OK_FILTER,
                );
            } else {
                out!("=== variant 17 skipped: no Network folder ===");
            }
        }
    }

    #[allow(unsafe_code)]
    fn run_dialog(
        ctx: &mut Ctx,
        n: u32,
        desc: &str,
        root: Option<&Pidl>,
        flags: u32,
        initial: Initial,
        mode: Mode,
    ) {
        out!("=== run {} variant {n}: {desc} ===", ctx.run);
        out!("  flags {}", flags_text(flags));
        out!("  mechanisms: OK={} FILTER={}", mode.enable_ok, mode.filter);
        match &initial {
            Initial::None => out!("  initial selection: none"),
            Initial::Path(p) => out!("  initial selection: by path string {p}"),
            Initial::Pidl(p) => out!("  initial selection: by PIDL {}", one_line(p.ptr())),
        }
        if mode.enable_ok || mode.filter {
            out!(
                "  check: is the initial directory selected; is Linux in the tree; are Recycle \
                 Bin / Control Panel / Home / Gallery in the tree; select Linux and a normal \
                 folder and note whether OK is grey on Linux and enabled on the folder; then OK \
                 on a folder"
            );
        } else {
            out!(
                "  DO: look at whether an error box appears, what the tree shows, whether OK is \
                 enabled; expand the first item; then press OK if enabled, else Cancel"
            );
        }
        let state = DialogState {
            initial,
            mode,
            filter: mode.filter.then(new_tree_filter),
            initialized: Cell::new(None),
            initially_selected: RefCell::new(None),
        };
        let title = HSTRING::from(format!("tree_probe run {} variant {n}: {desc}", ctx.run));
        let mut display_name = [0u16; MAX_PATH as usize];
        let info = BROWSEINFOW {
            hwndOwner: HWND::default(),
            pidlRoot: root.map_or(std::ptr::null_mut(), |r| r.0),
            pszDisplayName: PWSTR(display_name.as_mut_ptr()),
            lpszTitle: PCWSTR(title.as_ptr()),
            ulFlags: flags,
            lpfn: Some(on_message),
            lParam: LPARAM(std::ptr::addr_of!(state) as isize),
            ..Default::default()
        };
        let start = Instant::now();
        // SAFETY: `info` is fully initialized, and the buffer, the title, the
        // root and `state` outlive the call, which runs the dialog on this thread.
        let picked = Pidl(unsafe { SHBrowseForFolderW(&raw const info) });
        out!("  dialog closed after {}", ms(start));
        out!("  pszDisplayName = {:?}", wide_to_string(&display_name));
        let returned = if picked.0.is_null() {
            out!("  result: NULL (cancel/failed)");
            "none".to_owned()
        } else {
            describe(&format!("variant {n} result"), picked.ptr());
            fs_path(picked.ptr()).map_or_else(|| "none".to_owned(), |p| format!("{p:?}"))
        };
        let initially_selected = state
            .initially_selected
            .take()
            .unwrap_or_else(|| "(no SELCHANGED within 3 s)".to_owned());
        ctx.rows.push(Row {
            run: ctx.run,
            variant: n,
            initially_selected,
            returned,
        });
        drop(state);
    }

    fn print_summary(rows: &[Row]) {
        out!("=== summary ===");
        out!("  run | variant | initially selected (last SELCHANGED within 3 s) | returned");
        for row in rows {
            out!(
                "  {} | {} | {} | {}",
                row.run,
                row.variant,
                row.initially_selected,
                row.returned
            );
        }
    }

    // `data` points to the `DialogState` of the running dialog.
    #[allow(unsafe_code)]
    unsafe extern "system" fn on_message(
        hwnd: HWND,
        msg: u32,
        lparam: LPARAM,
        data: LPARAM,
    ) -> i32 {
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: `run_dialog` passes a `DialogState` that outlives the dialog.
            let state = unsafe { &*(data.0 as *const DialogState) };
            handle_message(hwnd, msg, lparam, state);
        }));
        if result.is_err() {
            out!("  callback: PANIC caught (msg {msg})");
        }
        0
    }

    #[allow(unsafe_code)]
    fn handle_message(hwnd: HWND, msg: u32, lparam: LPARAM, state: &DialogState) {
        match msg {
            BFFM_INITIALIZED => {
                state.initialized.set(Some(Instant::now()));
                out!("  cb BFFM_INITIALIZED");
                let (wparam, lparam, what) = match &state.initial {
                    Initial::None => return,
                    Initial::Path(p) => (1, p.as_ptr() as isize, "path string, wParam TRUE"),
                    Initial::Pidl(p) => (0, p.0 as isize, "PIDL, wParam FALSE"),
                };
                let start = Instant::now();
                // SAFETY: `hwnd` is the dialog, and the path or list outlives it.
                let result = unsafe {
                    SendMessageW(
                        hwnd,
                        BFFM_SETSELECTIONW,
                        Some(WPARAM(wparam)),
                        Some(LPARAM(lparam)),
                    )
                };
                out!(
                    "  cb   SendMessageW(BFFM_SETSELECTIONW, {what}) = {} ({})",
                    result.0,
                    ms(start)
                );
            }
            BFFM_SELCHANGED => {
                let at = Instant::now();
                let pidl = lparam.0 as *const ITEMIDLIST;
                let line = one_line(pidl);
                out!("  cb BFFM_SELCHANGED {line}");
                if state.mode.enable_ok {
                    enable_ok(hwnd, pidl);
                }
                if let Some(init) = state.initialized.get()
                    && at.duration_since(init) <= INITIAL_WINDOW
                {
                    let name = if pidl.is_null() {
                        "NULL pidl".to_owned()
                    } else {
                        name_of(pidl, SIGDN_DESKTOPABSOLUTEPARSING)
                    };
                    *state.initially_selected.borrow_mut() = Some(name);
                }
            }
            BFFM_VALIDATEFAILEDW => {
                let text = PCWSTR(lparam.0 as *const u16);
                // SAFETY: the dialog passes the NUL-terminated text of its edit box.
                let text = unsafe { text.to_string() }.unwrap_or_default();
                out!("  cb BFFM_VALIDATEFAILEDW {text:?}");
            }
            BFFM_IUNKNOWN => {
                out!("  cb BFFM_IUNKNOWN (pointer 0x{:X})", lparam.0);
                if let Some(filter) = &state.filter
                    && lparam.0 != 0
                {
                    install_filter(lparam, filter);
                }
            }
            other => out!("  cb message {other} lparam 0x{:X}", lparam.0),
        }
    }

    // Mechanism OK: enable OK only on an item with a file system path.
    #[allow(unsafe_code)]
    fn enable_ok(hwnd: HWND, pidl: *const ITEMIDLIST) {
        let enable = !pidl.is_null() && fs_path(pidl).is_some();
        // SAFETY: `hwnd` is the dialog; the message takes no pointers.
        let result =
            unsafe { SendMessageW(hwnd, BFFM_ENABLEOK, None, Some(LPARAM(isize::from(enable)))) };
        out!(
            "  cb   SendMessageW(BFFM_ENABLEOK, wParam 0, lParam {}) = {}",
            u8::from(enable),
            result.0
        );
    }

    // Mechanism FILTER: hand our filter to the dialog's filter site.
    #[allow(unsafe_code)]
    fn install_filter(lparam: LPARAM, filter: &IFolderFilter) {
        let raw = lparam.0 as *mut c_void;
        // SAFETY: the dialog passes a valid `IUnknown`, borrowed for the
        // duration of the callback.
        let Some(unknown) = (unsafe { IUnknown::from_raw_borrowed(&raw) }) else {
            return;
        };
        let site = match unknown.cast::<IFolderFilterSite>() {
            Ok(site) => {
                out!("  cb   QueryInterface(IFolderFilterSite) = {}", hr(S_OK));
                site
            }
            Err(e) => {
                out!(
                    "  cb   QueryInterface(IFolderFilterSite) FAILED {}",
                    err(&e)
                );
                return;
            }
        };
        // SAFETY: `filter` is a live COM object; the site takes its own reference.
        let result = unsafe { site.SetFilter(filter) };
        let text = match result {
            Ok(()) => hr(S_OK),
            Err(e) => err(&e),
        };
        out!("  cb   IFolderFilterSite::SetFilter = {text}");
    }

    // ------------------------------------------------------------------ filter

    // Hand-written rather than with `windows_core::implement`, whose expansion
    // trips this workspace's `unsafe_code` and pedantic clippy lints.
    #[repr(C)]
    struct TreeFilter {
        vtable: *const IFolderFilter_Vtbl,
        refs: AtomicU32,
    }

    static TREE_FILTER_VTABLE: IFolderFilter_Vtbl = IFolderFilter_Vtbl {
        base__: IUnknown_Vtbl {
            QueryInterface: filter_query_interface,
            AddRef: filter_add_ref,
            Release: filter_release,
        },
        ShouldShow: filter_should_show,
        GetEnumFlags: filter_get_enum_flags,
    };

    #[allow(unsafe_code)]
    fn new_tree_filter() -> IFolderFilter {
        let object = Box::into_raw(Box::new(TreeFilter {
            vtable: &raw const TREE_FILTER_VTABLE,
            refs: AtomicU32::new(1),
        }));
        // SAFETY: `object` starts with the vtable pointer of `IFolderFilter`,
        // and its one reference passes to the interface returned.
        unsafe { IFolderFilter::from_raw(object.cast()) }
    }

    #[allow(unsafe_code)]
    unsafe extern "system" fn filter_query_interface(
        this: *mut c_void,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        if out.is_null() {
            return E_POINTER;
        }
        // SAFETY: the caller passes a valid interface id.
        let iid = unsafe { &*iid };
        if *iid == IUnknown::IID || *iid == IFolderFilter::IID {
            // SAFETY: `this` is a live `TreeFilter`, and `out` is writable.
            unsafe {
                filter_add_ref(this);
                out.write(this);
            }
            S_OK
        } else {
            // SAFETY: `out` is writable.
            unsafe { out.write(std::ptr::null_mut()) };
            E_NOINTERFACE
        }
    }

    #[allow(unsafe_code)]
    unsafe extern "system" fn filter_add_ref(this: *mut c_void) -> u32 {
        // SAFETY: `this` is a live `TreeFilter`.
        let filter = unsafe { &*this.cast::<TreeFilter>() };
        filter.refs.fetch_add(1, Ordering::Relaxed) + 1
    }

    #[allow(unsafe_code)]
    unsafe extern "system" fn filter_release(this: *mut c_void) -> u32 {
        let object = this.cast::<TreeFilter>();
        // SAFETY: `this` is a live `TreeFilter`.
        let left = unsafe { &*object }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            // SAFETY: the last reference is gone, and the object came from
            // `Box::into_raw` in `new_tree_filter`.
            drop(unsafe { Box::from_raw(object) });
        }
        left
    }

    #[allow(unsafe_code)]
    unsafe extern "system" fn filter_should_show(
        _this: *mut c_void,
        psf: *mut c_void,
        _pidl_folder: *const ITEMIDLIST,
        pidl_item: *const ITEMIDLIST,
    ) -> HRESULT {
        let show = std::panic::catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: the dialog passes an `IShellFolder` or null, borrowed for the call.
            let folder = unsafe { IShellFolder::from_raw_borrowed(&psf) };
            should_show(folder, pidl_item)
        }))
        .unwrap_or_else(|_| {
            out!("  filter ShouldShow: PANIC caught; show");
            true
        });
        // S_FALSE hides the item.
        if show { S_OK } else { S_FALSE }
    }

    #[allow(unsafe_code)]
    unsafe extern "system" fn filter_get_enum_flags(
        _this: *mut c_void,
        _psf: *mut c_void,
        _pidl_folder: *const ITEMIDLIST,
        _hwnd: *mut HWND,
        flags: *mut u32,
    ) -> HRESULT {
        if std::panic::catch_unwind(|| report_enum_flags(flags)).is_err() {
            out!("  filter GetEnumFlags: PANIC caught");
        }
        S_OK
    }

    #[allow(unsafe_code)]
    fn report_enum_flags(flags: *mut u32) {
        if flags.is_null() {
            out!("  filter GetEnumFlags: flags pointer NULL");
            return;
        }
        // SAFETY: the dialog passes a valid pointer to the flags it will use.
        let value = unsafe { flags.read() };
        out!("  filter GetEnumFlags: flags 0x{value:X} (left as given)");
    }

    #[allow(unsafe_code)]
    fn item_name(
        folder: &IShellFolder,
        item: *const ITEMIDLIST,
        flags: SHGDNF,
    ) -> Result<String, String> {
        let mut strret = STRRET::default();
        // SAFETY: `item` is a child of `folder`, valid during the call.
        unsafe { folder.GetDisplayNameOf(item, flags, &raw mut strret) }.map_err(|e| err(&e))?;
        let mut name = PWSTR::null();
        // SAFETY: `strret` was filled by the folder for `item`; the function
        // frees what it holds and returns a string freed by `take_pwstr`.
        unsafe { StrRetToStrW(&raw mut strret, Some(item), &raw mut name) }.map_err(|e| err(&e))?;
        Ok(take_pwstr(name))
    }

    #[allow(unsafe_code)]
    fn should_show(folder: Option<&IShellFolder>, item: *const ITEMIDLIST) -> bool {
        let Some(folder) = folder else {
            out!("  filter ShouldShow: no folder; show");
            return true;
        };
        if item.is_null() {
            out!("  filter ShouldShow: NULL item; show");
            return true;
        }
        let display = item_name(folder, item, SHGDN_NORMAL);
        let parsing = item_name(folder, item, SHGDN_FORPARSING);
        let mut attrs = SFGAO_FILESYSANCESTOR.0 | SFGAO_FILESYSTEM.0;
        // SAFETY: `item` is a child of `folder`, and `attrs` is writable.
        let attrs = unsafe { folder.GetAttributesOf(&[item], &raw mut attrs) }.map(|()| attrs);
        let linux = format!("::{LINUX_CLSID}");
        let (show, why) = match &attrs {
            Err(_) => (true, "attributes failed"),
            Ok(a) if a & (SFGAO_FILESYSANCESTOR.0 | SFGAO_FILESYSTEM.0) != 0 => {
                (true, "file system")
            }
            Ok(_)
                if parsing
                    .as_ref()
                    .is_ok_and(|p| p.eq_ignore_ascii_case(&linux)) =>
            {
                (true, "Linux node")
            }
            Ok(_) => (false, "no file system"),
        };
        let attrs_text = match &attrs {
            Ok(a) => format!("0x{a:08X} [{}]", attribute_names(*a)),
            Err(e) => format!("FAILED {}", err(e)),
        };
        out!(
            "  filter ShouldShow: name={display:?} parse={parsing:?} attrs={attrs_text} -> {} ({why})",
            if show { "SHOW" } else { "HIDE" }
        );
        show
    }
}
