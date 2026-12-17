//! One Flint process per profile. A second launch hands its URLs to the running
//! process (which opens them instantly, because its engine is already warm) and exits.

use std::path::Path;

use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM, WPARAM},
        System::{
            DataExchange::COPYDATASTRUCT,
            Threading::{CreateMutexW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE},
        },
        UI::WindowsAndMessaging::{
            AllowSetForegroundWindow, ASFW_ANY, FindWindowExW, HWND_MESSAGE, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
            WM_COPYDATA,
        },
    },
    core::HSTRING,
};

use crate::util::hash_str;

pub const MESSAGE_CLASS: &str = "Flint.Message";
pub const COPYDATA_OPEN: usize = 0x464C_0001;

pub fn instance_key(data_dir: &Path) -> String {
    format!("Flint-{:016x}", hash_str(&data_dir.to_string_lossy()))
}

pub enum Status {
    Primary(MutexGuard),
    Forwarded,
    /// Another Flint has this profile open but isn't answering.
    NotResponding,
}

pub struct MutexGuard(HANDLE);

impl Drop for MutexGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Whether a Flint process is using this profile.
pub fn is_running(data_dir: &Path) -> bool {
    let name = HSTRING::from(format!("Local\\{}", instance_key(data_dir)));
    match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &name) } {
        Ok(h) => {
            unsafe {
                let _ = CloseHandle(h);
            }
            true
        }
        Err(_) => false,
    }
}

pub fn acquire(data_dir: &Path, urls: &[String]) -> Status {
    let key = instance_key(data_dir);
    // Try a few times: the other instance may be just starting, or just exiting.
    // About 6 s: long enough for a Flint that is just closing to finish.
    for _ in 0..120 {
        let name = HSTRING::from(format!("Local\\{key}"));
        let handle = unsafe { CreateMutexW(None, false, &name) };
        let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        match handle {
            Ok(h) if !already => return Status::Primary(MutexGuard(h)),
            Ok(h) => unsafe {
                let _ = CloseHandle(h);
            },
            Err(_) => {}
        }
        if forward(&key, urls) {
            return Status::Forwarded;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // The other process holds this profile but never answered: it's hung or stuck
    // closing. A second copy can't use the same profile, so say so instead of
    // quietly doing nothing.
    crate::log!("single instance: running instance not responding");
    Status::NotResponding
}

fn forward(key: &str, urls: &[String]) -> bool {
    unsafe {
        let Ok(target) = FindWindowExW(Some(HWND_MESSAGE), None, &HSTRING::from(MESSAGE_CLASS), &HSTRING::from(key))
        else {
            return false;
        };
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let payload: Vec<u16> = urls.join("\n").encode_utf16().collect();
        let data = COPYDATASTRUCT {
            dwData: COPYDATA_OPEN,
            cbData: (payload.len() * 2) as u32,
            lpData: payload.as_ptr() as *mut _,
        };
        let mut result = 0usize;
        let ok = SendMessageTimeoutW(
            target,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&data as *const _ as isize),
            SMTO_ABORTIFHUNG,
            5000,
            Some(&mut result),
        );
        ok.0 != 0 && result == 1
    }
}

pub fn parse_payload(data: &COPYDATASTRUCT) -> Option<Vec<String>> {
    if data.dwData != COPYDATA_OPEN {
        return None;
    }
    let len = data.cbData as usize / 2;
    let slice = unsafe { std::slice::from_raw_parts(data.lpData as *const u16, len) };
    let text = String::from_utf16_lossy(slice);
    Some(text.split('\n').filter(|s| !s.is_empty()).map(str::to_string).collect())
}

