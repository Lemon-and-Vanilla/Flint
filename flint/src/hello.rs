//! Windows Hello (PIN, fingerprint or face) before showing saved passwords. After a
//! successful check, passwords stay unlocked for a few minutes.

use std::time::{Duration, Instant};

use windows::{
    Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier},
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::WinRT::IUserConsentVerifierInterop,
        UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MessageBoxW, PostMessageW},
    },
    core::{HSTRING, w},
};
use windows_future::IAsyncOperation;

use crate::app::{App, WM_APP_HELLO_DONE, after};

const UNLOCK_FOR: Duration = Duration::from_secs(5 * 60);

pub type HelloCallback = Box<dyn FnOnce(&mut App, bool)>;

impl App {
    /// Runs `f(app, true)` once the user has confirmed it's them with Windows Hello
    /// (immediately if they did so in the last few minutes), or `f(app, false)`.
    pub fn with_hello(&mut self, hwnd: HWND, reason: &str, f: impl FnOnce(&mut App, bool) + 'static) {
        if self.vault_unlocked_until.is_some_and(|t| Instant::now() < t) {
            return f(self, true);
        }
        self.hello_next += 1;
        let req = self.hello_next;
        let started = (|| -> windows::core::Result<()> {
            let interop: IUserConsentVerifierInterop =
                windows::core::factory::<UserConsentVerifier, IUserConsentVerifierInterop>()?;
            let op: IAsyncOperation<UserConsentVerificationResult> =
                unsafe { interop.RequestVerificationForWindowAsync(hwnd, &HSTRING::from(reason))? };
            let msg_hwnd = self.msg_hwnd.0 as isize;
            std::thread::spawn(move || {
                let code = match op.join() {
                    Ok(r) => r.0,
                    Err(e) => {
                        crate::log!("windows hello: wait failed: {e}");
                        -1
                    }
                };
                crate::log!("windows hello: finished with {code}");
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(msg_hwnd as *mut _)),
                        WM_APP_HELLO_DONE,
                        WPARAM(req as usize),
                        LPARAM(code as isize),
                    );
                }
            });
            Ok(())
        })();
        match started {
            Ok(()) => self.hello_pending.push((req, Box::new(f))),
            Err(e) => {
                crate::log!("windows hello failed to start: {e}");
                f(self, false);
            }
        }
    }

    pub fn on_hello_done(&mut self, req: u64, code: i32) {
        let Some(pos) = self.hello_pending.iter().position(|(r, _)| *r == req) else { return };
        let (_, f) = self.hello_pending.remove(pos);
        let ok = code == UserConsentVerificationResult::Verified.0;
        crate::log!("windows hello result: {code}");
        if ok {
            self.vault_unlocked_until = Some(Instant::now() + UNLOCK_FOR);
        } else if code == UserConsentVerificationResult::DeviceNotPresent.0
            || code == UserConsentVerificationResult::NotConfiguredForUser.0
        {
            after(|| unsafe {
                MessageBoxW(
                    None,
                    w!("To view saved passwords, set up Windows Hello first (a PIN is enough):\nSettings > Accounts > Sign-in options."),
                    w!("Flint passwords"),
                    MB_OK | MB_ICONINFORMATION,
                );
            });
        }
        f(self, ok);
    }

    pub fn lock_vault(&mut self) {
        self.vault_unlocked_until = None;
    }
}

#[cfg(test)]
mod tests {
    use windows::Security::Credentials::UI::{UserConsentVerifier, UserConsentVerifierAvailability};

    /// Waiting for a Windows Hello operation on a worker thread works (the same
    /// mechanism `with_hello` uses, with a call that shows no prompt).
    #[test]
    fn availability_from_worker_thread() {
        let op = UserConsentVerifier::CheckAvailabilityAsync().expect("start");
        let r = std::thread::spawn(move || op.join()).join().unwrap().expect("wait");
        println!("hello availability: {r:?}");
        assert!(r == UserConsentVerifierAvailability::Available || r.0 >= 0);
    }
}
