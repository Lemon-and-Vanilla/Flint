//! Crash reports. When Flint crashes it writes a short report to <profile>/crashes (what
//! went wrong, where, and the last lines of the log). Nothing is sent anywhere: the next
//! start shows "Flint closed unexpectedly" with a button that opens an email with the
//! report filled in (and copies it), for you to send to whoever helps you with Flint.

use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

use windows::{
    Win32::{
        Foundation::HMODULE,
        System::{
            Diagnostics::Debug::{EXCEPTION_POINTERS, SetUnhandledExceptionFilter},
            LibraryLoader::{
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
                GetModuleHandleExW,
            },
        },
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::{HSTRING, PCWSTR, w},
};

use crate::app::App;

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// The bar shown after a crash.
#[derive(Clone, Debug)]
pub struct Notice {
    pub report: PathBuf,
}

/// Starts watching for crashes (Rust panics and Windows exceptions).
pub fn install(data_dir: &Path) {
    let _ = DIR.set(data_dir.join("crashes"));
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let place = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        write_report(&format!("Problem: {message}\nWhere: {place}"));
        previous(info);
    }));
    unsafe {
        SetUnhandledExceptionFilter(Some(on_exception));
    }
}

unsafe extern "system" fn on_exception(info: *const EXCEPTION_POINTERS) -> i32 {
    let mut what = String::from("Problem: Windows stopped Flint");
    if let Some(record) = unsafe { info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()) } {
        let address = record.ExceptionAddress as usize;
        let mut module = HMODULE::default();
        let mut name = [0u16; 260];
        let found = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                PCWSTR(address as *const u16),
                &mut module,
            )
            .is_ok()
        };
        let place = if found {
            let n = unsafe { GetModuleFileNameW(Some(module), &mut name) } as usize;
            let file = String::from_utf16_lossy(&name[..n]);
            let file = file.rsplit('\\').next().unwrap_or("").to_string();
            format!("{file}+0x{:x}", address - module.0 as usize)
        } else {
            format!("0x{address:x}")
        };
        what = format!("Problem: exception 0x{:08X}\nWhere: {place}", record.ExceptionCode.0 as u32);
    }
    write_report(&what);
    0 // EXCEPTION_CONTINUE_SEARCH: Windows ends the process as usual.
}

fn windows_version() -> String {
    let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let read = |name: &str| -> Option<String> {
        use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
        let mut buf = [0u16; 128];
        let mut size = (buf.len() * 2) as u32;
        let r = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                &HSTRING::from(key),
                &HSTRING::from(name),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr() as *mut _),
                Some(&mut size),
            )
        };
        r.is_ok().then(|| String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]))
    };
    format!(
        "{} (build {})",
        read("DisplayVersion").unwrap_or_default(),
        read("CurrentBuild").unwrap_or_default()
    )
}

fn write_report(what: &str) {
    let Some(dir) = DIR.get() else { return };
    let _ = std::fs::create_dir_all(dir);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let log = dir.parent().map(|d| d.join("flint.log")).and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let tail: Vec<String> =
        log.lines().rev().take(40).collect::<Vec<_>>().into_iter().rev().map(|l| scrub(l, &home)).collect();
    let report = format!(
        "Flint crash report\nFlint version: {}\nWindows: {}\nTime: {now}\n{}\n\nLast log lines:\n{}\n",
        crate::winshell::VERSION,
        windows_version(),
        scrub(what, &home),
        tail.join("\n")
    );
    let _ = std::fs::write(dir.join(format!("crash-{now}.txt")), report);
}

/// A crash report may be shared, so it shows no web addresses and no Windows
/// username: addresses become "<address>" and the home folder "%USERPROFILE%".
fn scrub(line: &str, home: &str) -> String {
    let mut out: String =
        line.split(' ').map(|w| if w.contains("://") { "<address>" } else { w }).collect::<Vec<_>>().join(" ");
    if home.len() < 4 {
        return out;
    }
    if out.is_ascii() && home.is_ascii() {
        // Windows paths ignore case, so match the home folder in any case.
        let home_l = home.to_ascii_lowercase();
        while let Some(i) = out.to_ascii_lowercase().find(&home_l) {
            out.replace_range(i..i + home.len(), "%USERPROFILE%");
        }
    } else {
        out = out.replace(home, "%USERPROFILE%");
    }
    out
}

/// The newest report not yet shown or dismissed.
pub fn pending(data_dir: &Path) -> Option<Notice> {
    let dir = data_dir.join("crashes");
    let mut reports: Vec<PathBuf> = std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "txt"))
        .collect();
    reports.sort();
    // Keep the last 10.
    let done: Vec<&PathBuf> = reports.iter().filter(|p| p.to_string_lossy().ends_with(".done.txt")).collect();
    if done.len() > 10 {
        for p in &done[..done.len() - 10] {
            let _ = std::fs::remove_file(p);
        }
    }
    let mut open: Vec<PathBuf> = reports.into_iter().filter(|p| !p.to_string_lossy().ends_with(".done.txt")).collect();
    let report = open.pop()?;
    // Only the newest crash is offered; older ones would otherwise pop up one by one
    // on later starts after this one is dismissed.
    for older in &open {
        mark_done(older);
    }
    Some(Notice { report })
}

fn mark_done(report: &Path) {
    let done = report.with_extension("done.txt");
    let _ = std::fs::rename(report, done);
}

/// Encodes text for a mailto: link.
fn mail_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl App {
    /// After startup: offer last time's crash report in the first window.
    pub fn show_crash_notice(&mut self) {
        if self.bench {
            return;
        }
        let Some(notice) = pending(&self.data_dir) else { return };
        let Some(wi) = self.windows.iter().position(|w| !w.private) else { return };
        // Only offer one report per crash, even if this start is closed early.
        self.windows[wi].notice = Some(notice);
        self.layout(wi);
    }

    pub fn crash_notice_action(&mut self, wi: usize, action: crate::passwords_ui::InfoAction) {
        use crate::passwords_ui::InfoAction;
        let Some(notice) = self.windows[wi].notice.take() else { return };
        if action == InfoAction::Save {
            let text = std::fs::read_to_string(&notice.report).unwrap_or_default();
            crate::passwords_ui::copy_text(self.windows[wi].hwnd, &text);
            // Email bodies get cut off past a couple of thousand characters; the whole
            // report is on the clipboard too.
            let mut body: String = text.chars().take(1500).collect();
            if body.len() < text.len() {
                body.push_str("\n\n(The full report is copied: paste it here.)");
            }
            let url = format!("mailto:?subject={}&body={}", mail_encode("Flint crash report"), mail_encode(&body));
            // Opening the mail app is shell work: keep it off the browser's thread.
            std::thread::spawn(move || unsafe {
                ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL);
            });
        }
        mark_done(&notice.report);
        self.layout(wi);
    }
}

#[cfg(test)]
mod tests {
    use super::scrub;

    #[test]
    fn only_the_newest_crash_is_offered() {
        let dir = std::env::temp_dir().join(format!("flint-crash-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("crashes")).unwrap();
        for n in ["crash-1000.txt", "crash-2000.txt", "crash-3000.txt"] {
            std::fs::write(dir.join("crashes").join(n), "x").unwrap();
        }
        let notice = super::pending(&dir).unwrap();
        assert!(notice.report.ends_with("crash-3000.txt"));
        assert!(dir.join("crashes").join("crash-1000.done.txt").exists());
        assert!(dir.join("crashes").join("crash-2000.done.txt").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn crash_reports_hide_addresses_and_username() {
        let home = r"C:\Users\Sam Smith";
        let line = r"[1.0] startup: data=c:\users\sam smith\AppData\Local\Flint\User Data blocker=Ready";
        assert_eq!(scrub(line, home), r"[1.0] startup: data=%USERPROFILE%\AppData\Local\Flint\User Data blocker=Ready");
        let line = "[2.0] sleep: unloading tab 3 (https://mail.example.com/inbox?id=42)";
        assert_eq!(scrub(line, home), "[2.0] sleep: unloading tab 3 <address>");
        assert_eq!(scrub("nothing private here", home), "nothing private here");
        let home = r"C:\Users\Zoë";
        assert_eq!(scrub(r"path C:\Users\Zoë\x", home), r"path %USERPROFILE%\x");
    }
}
