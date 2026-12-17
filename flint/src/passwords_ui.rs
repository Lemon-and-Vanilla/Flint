//! The password manager in the browser: offering to save logins (a bar above the
//! page), filling them in automatically, the key button menu, and the Passwords page.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND},
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW,
                SetClipboardData,
            },
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::CF_UNICODETEXT,
        },
        UI::Shell::{Common::COMDLG_FILTERSPEC, FOS_FILEMUSTEXIST, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH},
    },
    core::{HSTRING, w},
};

use crate::{
    app::{App, after, dispatch},
    passwords::{Saved, Vault, generate_password, origin_of},
    window::{MenuItem, client_to_screen, popup_menu},
};

pub const AUTOFILL_JS: &str = include_str!("../pages/autofill.js");

/// A pending "Save password?" question for a tab.
#[derive(Clone, Debug)]
pub struct PwPrompt {
    pub origin: String,
    pub username: String,
    pub password: String,
    pub update: bool,
    pub since: Instant,
}

impl PwPrompt {
    /// The site name shown to the user: "github.com".
    pub fn site(&self) -> String {
        self.origin.split_once("://").map(|(_, h)| h).unwrap_or(&self.origin).trim_start_matches("www.").to_string()
    }
}

/// What a button on the password bar does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InfoAction {
    Save,
    Never,
    Dismiss,
}

impl App {
    pub fn vault(&mut self) -> &mut Vault {
        let dir = self.data_dir.clone();
        self.vault.get_or_insert_with(|| Vault::load(&dir))
    }

    /// Messages from the password helper script in a website.
    pub fn on_password_message(&mut self, tab_id: u64, source: &str, msg: &Value) {
        let Some(origin) = origin_of(source) else { return };
        let Some((wi, ti)) = self.find_tab(tab_id) else { return };
        let private = self.windows[wi].private;
        match msg.get("type").and_then(Value::as_str) {
            Some("form") => {
                let tab = &mut self.windows[wi].tabs[ti];
                tab.pw_form = true;
                tab.pw_signup = msg.get("signup").and_then(Value::as_bool).unwrap_or(false);
                self.windows[wi].invalidate();
                if self.settings.autofill_passwords {
                    self.autofill(tab_id, &origin);
                }
            }
            Some("username") => {
                let v = msg.get("value").and_then(Value::as_str).unwrap_or("").trim().to_string();
                if !v.is_empty() && v.len() < 300 {
                    self.windows[wi].tabs[ti].pw_username = Some((origin, v, Instant::now()));
                }
            }
            Some("submit") => {
                // Private windows save nothing on their own, but they do ask: the Save
                // bar appears and only a click on Save keeps the password.
                let s = |k: &str| msg.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                let (mut username, password, new_password) = (s("username"), s("password"), s("newPassword"));
                // A password change form: current, new, confirm -> keep the new one.
                let password = if !new_password.is_empty() && new_password != password { new_password } else { password };
                if password.is_empty() || password.len() > 1000 || username.len() > 300 {
                    return;
                }
                let tab = &mut self.windows[wi].tabs[ti];
                if username.trim().is_empty() {
                    if let Some((o, u, t)) = &tab.pw_username {
                        if *o == origin && t.elapsed() < Duration::from_secs(600) {
                            username = u.clone();
                        }
                    }
                }
                let generated = tab.pw_generated.as_deref() == Some(password.as_str());
                if generated && !private {
                    // A password Flint made up: save it without asking, even with saving
                    // offers off or "never" chosen for this site, or it would be lost.
                    self.vault().save_login(&origin, username.trim(), &password);
                    self.windows[wi].tabs[ti].pw_generated = None;
                    return;
                }
                // (A suggested password in a private window is always offered, so it isn't lost.)
                if !generated && (!self.settings.offer_save_passwords || self.vault().is_never(&origin)) {
                    return;
                }
                if generated {
                    self.windows[wi].tabs[ti].pw_generated = None;
                }
                let check = self.vault().check(&origin, username.trim(), &password);
                if check == Saved::Unchanged {
                    return;
                }
                self.windows[wi].tabs[ti].pw_prompt = Some(PwPrompt {
                    origin,
                    username: username.trim().to_string(),
                    password,
                    update: check == Saved::Updated,
                    since: Instant::now(),
                });
                self.layout(wi);
            }
            _ => {}
        }
    }

    fn autofill(&mut self, tab_id: u64, origin: &str) {
        let Some(login) = self.vault().for_origin(origin).first().map(|l| (*l).clone()) else { return };
        if self.settings.hello_before_fill {
            let Some((wi, _)) = self.find_tab(tab_id) else { return };
            let hwnd = self.windows[wi].hwnd;
            let site = origin.to_string();
            self.with_hello(hwnd, &format!("Flint wants to fill in your password for {site}"), move |app, ok| {
                if ok {
                    app.fill_login(tab_id, login.id);
                }
            });
        } else {
            self.fill_login(tab_id, login.id);
        }
    }

    /// Types a saved login into the page (only if the page is still on that site).
    pub fn fill_login(&mut self, tab_id: u64, login_id: u64) {
        let Some(login) = self.vault().get(login_id).cloned() else { return };
        let Some(tab) = self.tab_mut(tab_id) else { return };
        let Some(view) = &tab.view else { return };
        // Check the page actually showing, not the address a navigation is heading to.
        if origin_of(&crate::tab::shown_url(view)).is_none_or(|o| o.replacen("://www.", "://", 1) != login.origin.replacen("://www.", "://", 1)) {
            return;
        }
        let script = format!(
            "window.__flintPw && window.__flintPw.fill({}, {})",
            serde_json::to_string(&login.username).unwrap_or_default(),
            serde_json::to_string(&login.password).unwrap_or_default()
        );
        unsafe {
            let _ = view.webview.ExecuteScript(&HSTRING::from(script), None);
        }
        self.vault().mark_used(login_id);
    }

    fn fill_generated(&mut self, tab_id: u64) {
        let pw = generate_password();
        let Some(tab) = self.tab_mut(tab_id) else { return };
        let Some(view) = &tab.view else { return };
        let script = format!("window.__flintPw && window.__flintPw.generate({})", serde_json::to_string(&pw).unwrap_or_default());
        unsafe {
            let _ = view.webview.ExecuteScript(&HSTRING::from(script), None);
        }
        tab.pw_generated = Some(pw);
    }

    /// A button on the "Save password?" bar.
    pub fn info_action(&mut self, wi: usize, action: InfoAction) {
        let ti = self.windows[wi].active;
        if self.windows[wi].tabs[ti].pw_prompt.is_none() {
            if self.windows[wi].notice.is_some() {
                return self.crash_notice_action(wi, action);
            }
            if self.visible_bar(wi).is_some() {
                return self.bar_action(wi, action);
            }
            return self.store_offer_action(wi, action);
        }
        let Some(p) = self.windows[wi].tabs[ti].pw_prompt.take() else { return };
        match action {
            InfoAction::Save => {
                self.vault().save_login(&p.origin, &p.username, &p.password);
                self.notify_pages("passwords");
            }
            InfoAction::Never => self.vault().add_never(&p.origin),
            InfoAction::Dismiss => {}
        }
        self.layout(wi);
    }

    /// Whether the key button shows for the active tab (it has a login form or saved logins).
    pub fn key_visible(&mut self, wi: usize) -> bool {
        let w = &self.windows[wi];
        let Some(tab) = w.tabs.get(w.active) else { return false };
        if tab.pw_form {
            return true;
        }
        let Some(origin) = origin_of(&tab.url) else { return false };
        // Only look in the vault if it's already loaded (don't decrypt just to paint).
        self.vault.as_ref().is_some_and(|v| !v.for_origin(&origin).is_empty())
    }

    /// The key button: pick a saved login to fill, suggest a password, or manage passwords.
    pub fn key_menu(&mut self, wi: usize) {
        let w = &self.windows[wi];
        let tab_id = w.tabs[w.active].id;
        let url = w.tabs[w.active].view.as_ref().map(crate::tab::shown_url).unwrap_or_default();
        let has_form = w.tabs[w.active].pw_form;
        let hwnd = w.hwnd;
        let r = w.layout.key;
        let (sx, sy) = client_to_screen(hwnd, r.l, r.b + 2.0, w.layout.scale);
        let logins: Vec<(u64, String)> = origin_of(&url)
            .map(|o| self.vault().for_origin(&o).iter().map(|l| (l.id, l.username.clone())).collect())
            .unwrap_or_default();
        let mut items: Vec<MenuItem> = Vec::new();
        if logins.is_empty() {
            items.push(MenuItem { enabled: false, ..MenuItem::new(9000, "No saved passwords for this site") });
        }
        for (i, (_, user)) in logins.iter().enumerate() {
            let name = if user.is_empty() { "(no username)" } else { user };
            items.push(MenuItem::new(i as u32 + 1, &format!("Fill in {}", name.replace('&', "&&"))));
        }
        items.push(MenuItem::separator());
        items.push(MenuItem { enabled: has_form, ..MenuItem::new(1000, "Suggest a strong password") });
        items.push(MenuItem::new(1001, "Manage passwords"));
        after(move || {
            let choice = popup_menu(hwnd, &items, sx, sy) as usize;
            dispatch(move |app| {
                let Some(wi) = app.window_index(hwnd) else { return };
                match choice {
                    1000 => app.fill_generated(tab_id),
                    1001 => app.open_internal(wi, "flint://passwords"),
                    n if n >= 1 && n <= logins.len() => {
                        let id = logins[n - 1].0;
                        if app.settings.hello_before_fill {
                            app.with_hello(hwnd, "Flint wants to fill in a saved password", move |app, ok| {
                                if ok {
                                    app.fill_login(tab_id, id);
                                }
                            });
                        } else {
                            app.fill_login(tab_id, id);
                        }
                    }
                    _ => {}
                }
            });
        });
    }

    /// Opens an internal page: switches to a tab already showing it, or opens a new tab.
    pub fn open_internal(&mut self, wi: usize, url: &str) {
        let page = crate::internal::page_of(url).map(str::to_string);
        for (i, t) in self.windows[wi].tabs.iter().enumerate() {
            if page.is_some() && crate::internal::page_of(&t.url).map(str::to_string) == page {
                self.activate_tab(wi, i);
                // A part of the page ("#profiles"): go there in the open copy.
                if url.contains('#') {
                    self.navigate(wi, url.to_string(), false, false);
                }
                return;
            }
        }
        let w = &self.windows[wi];
        let blank = w.tabs.get(w.active).is_some_and(|t| crate::util::is_blank(&t.url));
        self.navigate(wi, url.to_string(), false, !blank);
    }

    pub fn passwords_page(&mut self, tab_id: u64, cmd: &str, args: &Value, id: Value) -> Option<Value> {
        let login_id = args.get("id").and_then(Value::as_u64).unwrap_or(0);
        let hwnd = self.find_tab(tab_id).map(|(wi, _)| self.windows[wi].hwnd)?;
        let s = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        match cmd {
            "list" => {
                let settings = json!({
                    "offer_save_passwords": self.settings.offer_save_passwords,
                    "autofill_passwords": self.settings.autofill_passwords,
                    "hello_before_fill": self.settings.hello_before_fill,
                });
                let v = self.vault();
                let mut logins: Vec<Value> = v
                    .logins
                    .iter()
                    .map(|l| json!({ "id": l.id, "origin": l.origin, "username": l.username, "last_used": l.last_used }))
                    .collect();
                logins.sort_by_key(|l| l["origin"].as_str().unwrap_or("").replacen("://www.", "://", 1));
                Some(json!({ "logins": logins, "never": v.never, "unreadable": v.unreadable, "settings": settings }))
            }
            "set" => {
                let ok = self.set_setting(&s("key"), args.get("value").unwrap_or(&Value::Null));
                Some(json!({ "ok": ok }))
            }
            "reveal" | "copy" => {
                let copy = cmd == "copy";
                let reason = if copy { "Flint wants to copy a saved password" } else { "Flint wants to show a saved password" };
                self.with_hello(hwnd, reason, move |app, ok| {
                    let password = ok.then(|| app.vault().get(login_id).map(|l| l.password.clone())).flatten();
                    let data = match (password, copy) {
                        (Some(p), true) => {
                            let ok = set_clipboard(hwnd, &p);
                            if ok {
                                clear_clipboard_later();
                            }
                            json!({ "ok": ok })
                        }
                        (Some(p), false) => json!({ "ok": true, "password": p }),
                        (None, _) => json!({ "ok": false }),
                    };
                    app.reply_page(tab_id, "passwords", id, data);
                });
                None
            }
            "update" => {
                let (user, pass) = (s("username"), s("password"));
                self.with_hello(hwnd, "Flint wants to change a saved password", move |app, ok| {
                    let done = ok && app.vault().update(login_id, &user, &pass);
                    app.reply_page(tab_id, "passwords", id, json!({ "ok": done }));
                });
                None
            }
            "delete" => {
                let ok = self.vault().remove(login_id);
                Some(json!({ "ok": ok }))
            }
            "add" => {
                // Only a website address: anything else would become a search-engine
                // link, saving the password for the search engine instead.
                let raw = s("url");
                let raw = raw.trim();
                let is_address = raw.contains("://") || crate::util::looks_like_url(raw);
                let origin = if is_address { origin_of(&crate::util::input_to_url(raw)) } else { None };
                let pass = s("password");
                let ok = match origin {
                    Some(o) if !pass.is_empty() => {
                        self.vault().save_login(&o, s("username").trim(), &pass);
                        true
                    }
                    _ => false,
                };
                Some(json!({ "ok": ok }))
            }
            "remove_never" => {
                self.vault().remove_never(&s("origin"));
                Some(json!({ "ok": true }))
            }
            "lock" => {
                self.lock_vault();
                Some(json!({ "ok": true }))
            }
            "import" => {
                after(move || {
                    let path = pick_csv(hwnd);
                    dispatch(move |app| {
                        let data = match path {
                            None => json!({ "ok": false, "cancelled": true }),
                            Some(p) => match std::fs::read_to_string(&p) {
                                Err(e) => json!({ "ok": false, "error": e.to_string() }),
                                Ok(text) => match app.vault().import_csv(&text) {
                                    Ok((a, u, sk)) => json!({ "ok": true, "added": a, "kept": u, "skipped": sk, "file": p }),
                                    Err(e) => json!({ "ok": false, "error": e }),
                                },
                            },
                        };
                        app.reply_page(tab_id, "passwords", id, data);
                    });
                });
                None
            }
            _ => None,
        }
    }
}

/// Puts ordinary text on the clipboard.
pub fn copy_text(hwnd: HWND, text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let ok = (|| {
            let mem = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2).ok()?;
            let p = GlobalLock(mem) as *mut u16;
            if p.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
            let _ = GlobalUnlock(mem);
            SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(mem.0))).ok()
        })()
        .is_some();
        let _ = CloseClipboard();
        ok
    }
}

/// Empties the clipboard in a minute, if it still holds what was just put there (a
/// copied password shouldn't sit there, but something copied since is left alone).
fn clear_clipboard_later() {
    let copied = unsafe { GetClipboardSequenceNumber() };
    COPIED_PASSWORD.store(copied, std::sync::atomic::Ordering::SeqCst);
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(60));
        clear_clipboard_if(copied);
    });
}

/// The clipboard's sequence number right after a password was copied (0: none waiting).
static COPIED_PASSWORD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn clear_clipboard_if(copied: u32) {
    unsafe {
        if copied != 0 && GetClipboardSequenceNumber() == copied && OpenClipboard(None).is_ok() {
            let _ = EmptyClipboard();
            let _ = CloseClipboard();
        }
    }
}

/// When Flint exits: a password copied less than a minute ago is cleared now, since
/// the timer goes with the process.
pub fn clear_copied_password() {
    clear_clipboard_if(COPIED_PASSWORD.swap(0, std::sync::atomic::Ordering::SeqCst));
}

/// Puts text on the clipboard, kept out of Windows' clipboard history and cloud sync.
fn set_clipboard(hwnd: HWND, text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let ok = (|| {
            let mem = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2).ok()?;
            let p = GlobalLock(mem) as *mut u16;
            if p.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
            let _ = GlobalUnlock(mem);
            SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(mem.0))).ok()?;
            // Ask clipboard history / sync to skip it.
            for name in [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("CanIncludeInClipboardHistory"), w!("CanUploadToCloudClipboard")] {
                let fmt = RegisterClipboardFormatW(name);
                if let Ok(m) = GlobalAlloc(GMEM_MOVEABLE, 4) {
                    let p = GlobalLock(m) as *mut u32;
                    if !p.is_null() {
                        *p = 0;
                        let _ = GlobalUnlock(m);
                    }
                    let _ = SetClipboardData(fmt, Some(HANDLE(m.0)));
                }
            }
            Some(())
        })()
        .is_some();
        let _ = CloseClipboard();
        ok
    }
}

/// Asks for a passwords CSV file. Pumps messages: call only via `after`.
fn pick_csv(hwnd: HWND) -> Option<String> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let filters = [
            COMDLG_FILTERSPEC { pszName: w!("Passwords file (*.csv)"), pszSpec: w!("*.csv") },
            COMDLG_FILTERSPEC { pszName: w!("All files"), pszSpec: w!("*.*") },
        ];
        dialog.SetFileTypes(&filters).ok()?;
        dialog.SetTitle(w!("Import passwords")).ok()?;
        let opts = dialog.GetOptions().ok()?;
        dialog.SetOptions(opts | FOS_FILEMUSTEXIST).ok()?;
        dialog.Show(Some(hwnd)).ok()?;
        let item = dialog.GetResult().ok()?;
        let path = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = path.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(path.0 as *const _));
        s
    }
}
