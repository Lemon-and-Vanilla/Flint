//! Backing up and restoring your Flint data (Settings > Your data).
//!
//! A backup is a plain folder, "Flint backup <date>", with copies of the files that
//! hold your data. Restoring copies a backup into "restore-pending" in the data
//! folder; the next start moves it into place before anything is loaded, so no file
//! is replaced while Flint is using it.

use std::path::{Path, PathBuf};

use windows::{
    Win32::{
        Foundation::HWND,
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            SystemInformation::GetLocalTime,
        },
        UI::Shell::{FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH},
    },
    core::HSTRING,
};

use crate::log;

/// Files and folders that make up your data (the engine's own folder, with cookies
/// and site data, is left out: it's large and tied to this PC).
const ITEMS: &[&str] = &[
    "settings.json",
    "bookmarks.json",
    "history.db",
    "passwords.dat",
    "blocker-sites.json",
    "session.json",
    "extensions", // the extensions and their list; re-added to the engine at start
];

const PENDING: &str = "restore-pending";
/// Where a restore moves the data it replaced.
const BEFORE: &str = "before-restore";

const NOTE: &str = "This is a backup of your Flint browser data: bookmarks, history, saved passwords,
settings, open tabs, ad-blocker site choices and extensions.

To restore it: open Flint, go to Settings > Your data > Restore, and pick this folder.

Saved passwords are locked to the Windows account that saved them, so they come back
only on that same account. On a new PC, everything else restores, and you'll need to
sign in to websites again.
";

/// Asks for a folder. Pumps messages: call only via `after`.
pub fn pick_folder(hwnd: HWND, title: &str) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        dialog.SetTitle(&HSTRING::from(title)).ok()?;
        let opts = dialog.GetOptions().ok()?;
        dialog.SetOptions(opts | FOS_PICKFOLDERS).ok()?;
        if let Err(e) = dialog.Show(Some(hwnd)) {
            log!("backup: folder dialog: {e}");
            return None;
        }
        let item = dialog.GetResult().ok()?;
        let path = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = path.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(path.0 as *const _));
        s.map(PathBuf::from)
    }
}

/// "Flint backup 2026-12-17 0935" in `parent` (with " (2)" etc. if it exists).
fn new_backup_dir(parent: &Path) -> PathBuf {
    let t = unsafe { GetLocalTime() };
    let base = format!("Flint backup {:04}-{:02}-{:02} {:02}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute);
    let mut dir = parent.join(&base);
    let mut n = 2;
    while dir.exists() {
        dir = parent.join(format!("{base} ({n})"));
        n += 1;
    }
    dir
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Copies your data into a new backup folder in `parent`. `history` writes a
/// consistent copy of the history database to the path it's given (it's open).
pub fn back_up(data_dir: &Path, parent: &Path, mut history: impl FnMut(&Path) -> bool) -> Result<(PathBuf, Vec<&'static str>), String> {
    let mut skipped = Vec::new();
    let dir = new_backup_dir(parent);
    std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't create the folder: {e}"))?;
    for item in ITEMS {
        let from = data_dir.join(item);
        let to = dir.join(item);
        let r = if *item == "history.db" {
            // Without history the backup is still worth having; the reply says so.
            if !history(&to) {
                skipped.push("history");
            }
            Ok(())
        } else if from.is_dir() {
            copy_dir(&from, &to).map_err(|e| e.to_string())
        } else if from.is_file() {
            std::fs::copy(&from, &to).map(|_| ()).map_err(|e| e.to_string())
        } else {
            Ok(()) // not there yet (no passwords saved, say)
        };
        if let Err(e) = r {
            log!("backup: {item} failed: {e}");
            let _ = std::fs::remove_dir_all(&dir); // never leave a half backup
            return Err(format!("{item}: {e}"));
        }
    }
    let _ = std::fs::write(dir.join("About this backup.txt"), NOTE.replace('\n', "\r\n"));
    log!("backup: done");
    Ok((dir, skipped))
}

/// Whether `dir` looks like a Flint backup.
pub fn is_backup(dir: &Path) -> bool {
    ["settings.json", "bookmarks.json", "history.db"].iter().any(|f| dir.join(f).is_file())
}

/// Copies a backup into place for the next start.
pub fn stage_restore(data_dir: &Path, backup: &Path) -> Result<(), String> {
    let pending = data_dir.join(PENDING);
    let _ = std::fs::remove_dir_all(&pending);
    std::fs::create_dir_all(&pending).map_err(|e| e.to_string())?;
    for item in ITEMS {
        let from = backup.join(item);
        let to = pending.join(item);
        let r = if from.is_dir() {
            copy_dir(&from, &to)
        } else if from.is_file() {
            std::fs::copy(&from, &to).map(|_| ())
        } else {
            Ok(())
        };
        if let Err(e) = r {
            let _ = std::fs::remove_dir_all(&pending);
            return Err(format!("{item}: {e}"));
        }
    }
    Ok(())
}

/// Whether a restore is waiting for the next start.
pub fn pending(data_dir: &Path) -> bool {
    data_dir.join(PENDING).is_dir()
}

/// At start-up, before anything is loaded: moves a staged restore into place. The
/// data it replaces (including items the backup doesn't have) is moved aside into
/// "before-restore", so nothing is deleted and a failed step loses nothing.
pub fn apply_pending(data_dir: &Path) {
    let pending = data_dir.join(PENDING);
    if !pending.is_dir() {
        return;
    }
    log!("restore: applying a backup");
    let aside = data_dir.join(BEFORE);
    let _ = std::fs::remove_dir_all(&aside);
    let _ = std::fs::create_dir_all(&aside);
    let mut failed = false;
    for item in ITEMS {
        let (from, to) = (pending.join(item), data_dir.join(item));
        // Move the current one aside first.
        if to.exists() {
            if let Err(e) = std::fs::rename(&to, aside.join(item)) {
                log!("restore: {item} is in use, left as it was: {e}");
                failed = true;
                continue;
            }
        }
        if *item == "history.db" {
            // The old database's journal belongs to it, not to the restored one.
            for j in ["history.db-wal", "history.db-shm"] {
                let _ = std::fs::rename(data_dir.join(j), aside.join(j));
            }
        }
        if from.exists() {
            if let Err(e) = std::fs::rename(&from, &to) {
                log!("restore: {item} failed, put back: {e}");
                let _ = std::fs::rename(aside.join(item), &to);
                failed = true;
            }
        }
    }
    if failed {
        // Keep what's left, to try again at the next start.
        log!("restore: not finished; will try again at the next start");
    } else {
        let _ = std::fs::remove_dir_all(&pending);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_then_restore_round_trip() {
        let root = std::env::temp_dir().join(format!("flint-backup-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (data, out) = (root.join("data"), root.join("out"));
        std::fs::create_dir_all(data.join("extensions").join("abc")).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(data.join("bookmarks.json"), "old marks").unwrap();
        std::fs::write(data.join("extensions").join("abc").join("manifest.json"), "{}").unwrap();
        std::fs::write(data.join("passwords.dat"), "newer passwords").unwrap();
        let (dir, skipped) = back_up(&data, &out, |to| std::fs::write(to, "history copy").is_ok()).unwrap();
        assert!(skipped.is_empty());
        std::fs::remove_file(dir.join("passwords.dat")).unwrap(); // as if made before any were saved
        assert!(is_backup(&dir));
        assert_eq!(std::fs::read_to_string(dir.join("history.db")).unwrap(), "history copy");
        assert!(dir.join("extensions").join("abc").join("manifest.json").is_file());
        // Change the data, then restore the backup.
        std::fs::write(data.join("bookmarks.json"), "new marks").unwrap();
        std::fs::write(data.join("history.db-wal"), "stale").unwrap();
        stage_restore(&data, &dir).unwrap();
        assert_eq!(std::fs::read_to_string(data.join("bookmarks.json")).unwrap(), "new marks", "nothing changes until restart");
        apply_pending(&data);
        assert_eq!(std::fs::read_to_string(data.join("bookmarks.json")).unwrap(), "old marks");
        assert_eq!(std::fs::read_to_string(data.join("history.db")).unwrap(), "history copy");
        assert!(!data.join("history.db-wal").exists());
        assert!(!data.join(PENDING).exists());
        // What it replaced, and what the backup didn't have, is kept aside.
        assert!(!data.join("passwords.dat").exists());
        assert_eq!(std::fs::read_to_string(data.join(BEFORE).join("passwords.dat")).unwrap(), "newer passwords");
        assert_eq!(std::fs::read_to_string(data.join(BEFORE).join("bookmarks.json")).unwrap(), "new marks");
        assert!(data.join("extensions").join("abc").join("manifest.json").is_file());
        let _ = std::fs::remove_dir_all(root);
    }
}
