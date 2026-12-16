//! Flint's place in Windows: the Start menu shortcut, "Installed apps" (with Uninstall),
//! and the registration that lets Windows offer Flint as the default browser and in
//! "Open with" for web pages and PDFs. Everything is per user (HKEY_CURRENT_USER), so no
//! admin rights are needed.
//!
//! `flint.exe --register` and `--uninstall` run these (the setup program calls the first).

use std::path::{Path, PathBuf};

use windows::{
    Win32::{
        Foundation::ERROR_SUCCESS,
        Storage::EnhancedStorage::PKEY_AppUserModel_ID,
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile,
                StructuredStorage::PROPVARIANT,
            },
            Registry::*,
        },
        UI::{
            Shell::{
                IShellLinkW, PropertiesSystem::IPropertyStore, SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify,
                SetCurrentProcessExplicitAppUserModelID, ShellExecuteW, ShellLink,
            },
            WindowsAndMessaging::{
                IDYES, MB_DEFBUTTON2, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MessageBoxW, SW_SHOWNORMAL,
            },
        },
    },
    core::{HSTRING, Interface, PCWSTR, w},
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const APP: &str = "Flint";
/// Windows' ID for Flint (ties the Start menu entry, taskbar button and browser registration together).
const APP_ID: &str = "Flint.Browser";
const CLIENT_KEY: &str = r"Software\Clients\StartMenuInternet\Flint";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Flint";
const APP_PATH_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\App Paths\flint.exe";
const HTML_PROGID: &str = "FlintHTML";
const URL_PROGID: &str = "FlintURL";
const FILE_TYPES: &[&str] = &[".htm", ".html", ".shtml", ".xht", ".xhtml", ".pdf", ".svg", ".webp"];
const URL_TYPES: &[&str] = &["http", "https"];

/// Gives the installed copy its Windows app ID (call before any window opens).
pub fn set_app_id() {
    if is_installed_copy() {
        unsafe {
            let _ = SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(APP_ID));
        }
    }
}

/// Where the setup program puts Flint: %LOCALAPPDATA%\Programs\Flint.
pub fn install_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Programs").join(APP))
}

/// Whether this copy is the installed one (test copies never touch the registry).
pub fn is_installed_copy() -> bool {
    let (Ok(exe), Some(dir)) = (std::env::current_exe(), install_dir()) else { return false };
    exe.parent().is_some_and(|p| p.to_string_lossy().eq_ignore_ascii_case(&dir.to_string_lossy()))
}

fn set(key: &str, name: Option<&str>, value: &str) {
    let mut h = HKEY::default();
    unsafe {
        if RegCreateKeyExW(HKEY_CURRENT_USER, &HSTRING::from(key), None, None, REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut h, None)
            != ERROR_SUCCESS
        {
            return;
        }
        let data: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2);
        let name = name.map(HSTRING::from);
        let _ = RegSetValueExW(h, name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr())), None, REG_SZ, Some(bytes));
        let _ = RegCloseKey(h);
    }
}

fn set_dword(key: &str, name: &str, value: u32) {
    let mut h = HKEY::default();
    unsafe {
        if RegCreateKeyExW(HKEY_CURRENT_USER, &HSTRING::from(key), None, None, REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut h, None)
            != ERROR_SUCCESS
        {
            return;
        }
        let _ = RegSetValueExW(h, &HSTRING::from(name), None, REG_DWORD, Some(&value.to_le_bytes()));
        let _ = RegCloseKey(h);
    }
}

fn get(key: &str, name: Option<&str>) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let name = name.map(HSTRING::from);
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr())),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    };
    (r == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]))
}

fn delete_tree(key: &str) {
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key));
        let _ = RegDeleteKeyW(HKEY_CURRENT_USER, &HSTRING::from(key));
    }
}

fn delete_value(key: &str, name: &str) {
    let mut h = HKEY::default();
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(key), None, KEY_SET_VALUE, &mut h) == ERROR_SUCCESS {
            let _ = RegDeleteValueW(h, &HSTRING::from(name));
            let _ = RegCloseKey(h);
        }
    }
}

fn start_menu_shortcut() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs").join("Flint.lnk"))
}

fn make_shortcut(exe: &Path, lnk: &Path) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(link) = CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER) else { return };
        let _ = link.SetPath(&HSTRING::from(exe.as_os_str()));
        if let Some(dir) = exe.parent() {
            let _ = link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()));
        }
        let _ = link.SetDescription(w!("Flint browser"));
        if let Ok(props) = link.cast::<IPropertyStore>() {
            let _ = props.SetValue(&PKEY_AppUserModel_ID, &PROPVARIANT::from(APP_ID));
            let _ = props.Commit();
        }
        if let Ok(file) = link.cast::<IPersistFile>() {
            let _ = file.Save(&HSTRING::from(lnk.as_os_str()), true);
        }
    }
}

fn folder_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => folder_size(&e.path()),
            _ => e.metadata().map(|m| m.len()).unwrap_or(0),
        })
        .sum()
}

/// Registers this flint.exe with Windows (Start menu, Installed apps, default browser
/// choices, "Open with").
pub fn register() {
    let Ok(exe) = std::env::current_exe() else { return };
    let exe_s = exe.to_string_lossy().to_string();
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let open = format!("\"{exe_s}\" \"%1\"");
    let icon = format!("{exe_s},0");

    // The browser itself (Windows' "Default apps" list).
    set(CLIENT_KEY, None, APP);
    set(&format!(r"{CLIENT_KEY}\DefaultIcon"), None, &icon);
    set(&format!(r"{CLIENT_KEY}\shell\open\command"), None, &format!("\"{exe_s}\""));
    let caps = format!(r"{CLIENT_KEY}\Capabilities");
    set(&caps, Some("ApplicationName"), APP);
    set(&caps, Some("ApplicationDescription"), "A fast, lightweight browser");
    set(&caps, Some("ApplicationIcon"), &icon);
    set(&format!(r"{caps}\StartMenu"), Some("StartMenuInternet"), APP);
    for ext in FILE_TYPES {
        set(&format!(r"{caps}\FileAssociations"), Some(ext), HTML_PROGID);
        set(&format!(r"Software\Classes\{ext}\OpenWithProgids"), Some(HTML_PROGID), "");
    }
    for scheme in URL_TYPES {
        set(&format!(r"{caps}\URLAssociations"), Some(scheme), URL_PROGID);
    }
    set(r"Software\RegisteredApplications", Some(APP), &caps);

    // What opening a file or link with Flint runs.
    for (progid, name) in [(HTML_PROGID, "Flint web page"), (URL_PROGID, "Flint link")] {
        let key = format!(r"Software\Classes\{progid}");
        set(&key, None, name);
        set(&format!(r"{key}\DefaultIcon"), None, &icon);
        set(&format!(r"{key}\shell\open\command"), None, &open);
        set(&format!(r"{key}\Application"), Some("ApplicationName"), APP);
        set(&format!(r"{key}\Application"), Some("ApplicationIcon"), &icon);
        set(&format!(r"{key}\Application"), Some("AppUserModelId"), APP_ID);
    }
    set(&format!(r"Software\Classes\{URL_PROGID}"), Some("URL Protocol"), "");

    // "flint" in the Run box, the Start menu, and Installed apps.
    set(APP_PATH_KEY, None, &exe_s);
    set(APP_PATH_KEY, Some("Path"), &dir.to_string_lossy());
    if let Some(lnk) = start_menu_shortcut() {
        make_shortcut(&exe, &lnk);
    }
    set(UNINSTALL_KEY, Some("DisplayName"), APP);
    set(UNINSTALL_KEY, Some("DisplayVersion"), VERSION);
    set(UNINSTALL_KEY, Some("Publisher"), APP);
    set(UNINSTALL_KEY, Some("DisplayIcon"), &icon);
    set(UNINSTALL_KEY, Some("InstallLocation"), &dir.to_string_lossy());
    set(UNINSTALL_KEY, Some("UninstallString"), &format!("\"{exe_s}\" --uninstall"));
    set_dword(UNINSTALL_KEY, "NoModify", 1);
    set_dword(UNINSTALL_KEY, "NoRepair", 1);
    set_dword(UNINSTALL_KEY, "EstimatedSize", (folder_size(&dir) / 1024) as u32);

    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

/// Runs Windows shell work on its own thread: called from inside the browser's message
/// handling, it can re-enter Flint deeply enough to run out of stack.
fn in_background(f: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name("winshell".into()).stack_size(4 << 20).spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        f();
    });
}

/// Re-registers (in the background) when the installed copy moved or was updated.
pub fn refresh_registration() {
    if is_installed_copy() {
        in_background(refresh_now);
    }
}

fn refresh_now() {
    let Ok(exe) = std::env::current_exe() else { return };
    let expected = format!("\"{}\"", exe.to_string_lossy());
    let current = get(&format!(r"{CLIENT_KEY}\shell\open\command"), None);
    let version = get(UNINSTALL_KEY, Some("DisplayVersion"));
    if current.as_deref() != Some(expected.as_str()) || version.as_deref() != Some(VERSION) {
        register();
    }
}

fn unregister() {
    for key in [CLIENT_KEY, UNINSTALL_KEY, APP_PATH_KEY] {
        delete_tree(key);
    }
    for progid in [HTML_PROGID, URL_PROGID] {
        delete_tree(&format!(r"Software\Classes\{progid}"));
    }
    for ext in FILE_TYPES {
        delete_value(&format!(r"Software\Classes\{ext}\OpenWithProgids"), HTML_PROGID);
    }
    delete_value(r"Software\RegisteredApplications", APP);
    if let Some(lnk) = start_menu_shortcut() {
        let _ = std::fs::remove_file(lnk);
    }
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

/// Whether Windows opens web links with Flint.
pub fn is_default_browser() -> bool {
    let choice = |scheme: &str| {
        get(&format!(r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\{scheme}\UserChoice"), Some("ProgId"))
    };
    choice("https").as_deref() == Some(URL_PROGID)
}

/// Opens Windows' Default apps page for Flint, where one click makes it the default.
/// (Windows doesn't let apps make themselves the default.)
pub fn open_default_apps() {
    let installed = is_installed_copy();
    in_background(move || {
        if installed {
            register();
        }
        unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                w!("ms-settings:defaultapps?registeredAppUser=Flint"),
                None,
                None,
                SW_SHOWNORMAL,
            );
        }
    });
}

/// `flint.exe --uninstall` (from Installed apps): removes Flint and, if asked, the
/// browsing data. Flint must be closed first.
pub fn uninstall(data_dir: &Path) {
    let title = w!("Uninstall Flint");
    let running = crate::single_instance::is_running(data_dir);
    if running {
        unsafe {
            MessageBoxW(None, w!("Flint is open. Close every Flint window, then try again."), title, MB_OK | MB_ICONINFORMATION);
        }
        return;
    }
    let sure = unsafe { MessageBoxW(None, w!("Remove Flint from this PC?"), title, MB_YESNO | MB_ICONQUESTION) } == IDYES;
    if !sure {
        return;
    }
    let wipe = unsafe {
        MessageBoxW(
            None,
            w!("Also delete your Flint browsing data (bookmarks, history, saved passwords, extensions)?\n\nChoose No to keep it in case you install Flint again."),
            title,
            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
        )
    } == IDYES;
    unregister();
    let Ok(exe) = std::env::current_exe() else { return };
    let Some(dir) = exe.parent().map(Path::to_path_buf) else { return };
    // A running program can't delete itself: a short-lived helper does it a moment later.
    let mut targets = vec![dir];
    if wipe {
        // The profile folder sits in %LOCALAPPDATA%\Flint ("User Data" inside it).
        targets.push(data_dir.parent().filter(|p| p.ends_with(APP)).map(Path::to_path_buf).unwrap_or_else(|| data_dir.to_path_buf()));
    }
    unsafe {
        MessageBoxW(None, w!("Flint was removed."), title, MB_OK | MB_ICONINFORMATION);
    }
    let mut script = String::from("ping -n 3 127.0.0.1 >nul");
    for t in targets {
        script.push_str(&format!(" & rmdir /s /q \"{}\"", t.to_string_lossy()));
    }
    use std::os::windows::process::CommandExt;
    let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let _ = std::process::Command::new(system.join(r"System32\cmd.exe"))
        .raw_arg(format!("/d /c {script}"))
        .current_dir(std::env::temp_dir())
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .spawn();
    // Exit straight away so the helper can delete flint.exe.
}
