//! Flint Setup: installs (or updates) Flint for the current user, with no admin prompt.
//!
//! Flint and its ad blocker ride inside this program as a zip (made by
//! scripts\build-setup.ps1). Setup unpacks them to %LOCALAPPDATA%\Programs\Flint, asks
//! Flint to register itself with Windows (Start menu, Installed apps, default browser
//! choices), then opens Flint. Browsing data lives elsewhere and is never touched.
//!
//! `--silent`: no window and Flint isn't opened afterwards.
//! `--wait`: if Flint is still open, wait for it to close (up to two minutes). Flint's
//! automatic updates use `--silent --wait` as it exits.
#![windows_subsystem = "windows"]

use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicIsize, Ordering},
};

use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{
            BeginPaint, CLEARTYPE_QUALITY, CreateFontW, CreateSolidBrush, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteObject,
            DrawTextW, EndPaint, FillRect, HGDIOBJ, PAINTSTRUCT, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::GetDpiForSystem,
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

#[cfg(not(no_payload))]
static PAYLOAD: &[u8] = include_bytes!(env!("FLINT_PAYLOAD"));
#[cfg(no_payload)]
static PAYLOAD: &[u8] = &[];

const WM_DONE: u32 = WM_APP + 1;
static RESULT: AtomicIsize = AtomicIsize::new(0);

fn main() {
    let silent = std::env::args().any(|a| a == "--silent" || a == "/silent");
    let wait = std::env::args().any(|a| a == "--wait");
    if PAYLOAD.is_empty() {
        fail(silent, "This copy of Flint Setup is empty. Build it with scripts\\build-setup.ps1.");
        return;
    }
    let Some(dest) = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Programs").join("Flint")) else {
        fail(silent, "Couldn't find your AppData folder.");
        return;
    };
    recover(&dest);
    // Flint has to be closed to replace it.
    if wait {
        for _ in 0..240 {
            if !in_use(&dest.join("flint.exe")) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
    while in_use(&dest.join("flint.exe")) {
        if silent {
            return;
        }
        let r = unsafe {
            MessageBoxW(
                None,
                w!("Flint is open. Close every Flint window, then click Retry."),
                w!("Flint Setup"),
                MB_RETRYCANCEL | MB_ICONINFORMATION,
            )
        };
        if r != IDRETRY {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1500));
    }

    let result = if silent { install(&dest) } else { install_with_window(&dest) };
    match result {
        Ok(()) => {
            if !silent {
                let _ = std::process::Command::new(dest.join("flint.exe")).current_dir(&dest).spawn();
            }
        }
        Err(e) => fail(silent, &format!("Flint couldn't be installed.\n\n{e}")),
    }
}

fn fail(silent: bool, message: &str) {
    if !silent {
        unsafe {
            MessageBoxW(None, &HSTRING::from(message), w!("Flint Setup"), MB_OK | MB_ICONERROR);
        }
    }
}

/// Whether flint.exe is running (Windows won't let a running program be opened for writing).
fn in_use(exe: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    exe.exists() && std::fs::OpenOptions::new().write(true).share_mode(0).open(exe).is_err()
}

/// If an earlier install was cut off between moving the old copy aside and putting the
/// new one in place, put the old copy back.
fn recover(dest: &Path) {
    if let Some(parent) = dest.parent()
        && !dest.join("flint.exe").exists()
        && parent.join("Flint.old").join("flint.exe").exists()
    {
        let _ = std::fs::remove_dir_all(dest);
        let _ = std::fs::rename(parent.join("Flint.old"), dest);
    }
}

/// Renames, retrying for a while: just after Flint closes, the engine may still be
/// reading files in its folder (the ad blocker) for a moment.
fn rename_retrying(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if tries >= 40 => return Err(e),
            Err(_) => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        }
    }
}

fn hidden(cmd: &mut std::process::Command) -> &mut std::process::Command {
    cmd.creation_flags(0x0800_0000) // CREATE_NO_WINDOW
}

fn install(dest: &Path) -> Result<(), String> {
    let parent = dest.parent().ok_or("bad install folder")?;
    std::fs::create_dir_all(parent).map_err(|e| format!("Couldn't create {}: {e}", parent.display()))?;
    // Unpack next to the old copy, then swap, so a failure leaves the old Flint working.
    let staging = parent.join("Flint.new");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| format!("Couldn't create {}: {e}", staging.display()))?;
    let zip = std::env::temp_dir().join(format!("flint-setup-{}.zip", std::process::id()));
    std::fs::write(&zip, PAYLOAD).map_err(|e| format!("Couldn't write {}: {e}", zip.display()))?;
    let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let status = hidden(std::process::Command::new(system.join(r"System32\tar.exe")).arg("-xf").arg(&zip).arg("-C").arg(&staging))
        .status();
    let _ = std::fs::remove_file(&zip);
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => return Err(format!("Unpacking failed (tar exit code {:?}).", s.code())),
        Err(e) => return Err(format!("Unpacking failed: {e}")),
    }
    if !staging.join("flint.exe").exists() {
        return Err("The unpacked files are incomplete.".into());
    }
    let old = parent.join("Flint.old");
    let _ = std::fs::remove_dir_all(&old);
    if dest.exists() {
        rename_retrying(dest, &old).map_err(|e| format!("Couldn't replace the old Flint: {e}"))?;
    }
    if let Err(e) = rename_retrying(&staging, dest) {
        let _ = std::fs::rename(&old, dest);
        return Err(format!("Couldn't move Flint into place: {e}"));
    }
    let _ = std::fs::remove_dir_all(&old);
    // Flint registers itself (Start menu, Installed apps, default browser choices).
    let _ = hidden(std::process::Command::new(dest.join("flint.exe")).arg("--register")).status();
    Ok(())
}

/// Installs while showing a small "Installing Flint…" window.
fn install_with_window(dest: &Path) -> Result<(), String> {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let class = w!("Flint.Setup");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: LoadIconW(Some(instance.into()), PCWSTR(1 as _)).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let scale = GetDpiForSystem() as i32;
        let (w, h) = (380 * scale / 96, 130 * scale / 96);
        let sw = GetSystemMetrics(SM_CXSCREEN);
        let sh = GetSystemMetrics(SM_CYSCREEN);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            w!("Flint Setup"),
            WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            (sw - w) / 2,
            (sh - h) / 2,
            w,
            h,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .map_err(|e| e.to_string())?;
        let dest = dest.to_path_buf();
        let target = hwnd.0 as isize;
        let worker = std::thread::spawn(move || {
            let r = install(&dest);
            RESULT.store(if r.is_ok() { 1 } else { 2 }, Ordering::SeqCst);
            let _ = PostMessageW(Some(HWND(target as _)), WM_DONE, WPARAM(0), LPARAM(0));
            r
        });
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        worker.join().unwrap_or_else(|_| Err("Setup stopped unexpectedly.".into()))
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let bg = CreateSolidBrush(COLORREF(0x00FFFFFF));
                FillRect(hdc, &rc, bg);
                let _ = DeleteObject(HGDIOBJ(bg.0));
                let scale = GetDpiForSystem() as i32;
                let font = CreateFontW(
                    -15 * scale / 96, 0, 0, 0, 400, 0, 0, 0, Default::default(), Default::default(), Default::default(),
                    CLEARTYPE_QUALITY, 0, w!("Segoe UI"),
                );
                let old = SelectObject(hdc, HGDIOBJ(font.0));
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, COLORREF(0x00202020));
                let mut text: Vec<u16> = "Installing Flint\u{2026}".encode_utf16().collect();
                DrawTextW(hdc, &mut text, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                SelectObject(hdc, old);
                let _ = DeleteObject(HGDIOBJ(font.0));
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            // Closing mid-install would leave things half done: wait for it.
            WM_CLOSE if RESULT.load(Ordering::SeqCst) == 0 => LRESULT(0),
            WM_DONE => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
