//! What the Settings, History and Bookmarks pages can ask Flint to do.

use serde_json::{Value, json};
use webview2_com::{
    ClearBrowsingDataCompletedHandler, GetNonDefaultPermissionSettingsCompletedHandler, Microsoft::Web::WebView2::Win32::*,
    SetPermissionStateCompletedHandler,
};
use windows::{
    Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos},
    core::Interface,
};

use crate::{
    app::App,
    bookmarks::Parent,
    settings::{SEARCH_ENGINES, TOOLBAR_BUTTONS},
    theme::{PRESETS, Theme},
    util::now_secs,
};

/// Names for the permission kinds the Settings page lists.
const PERMISSION_NAMES: &[(COREWEBVIEW2_PERMISSION_KIND, &str)] = &[
    (COREWEBVIEW2_PERMISSION_KIND_CAMERA, "Camera"),
    (COREWEBVIEW2_PERMISSION_KIND_MICROPHONE, "Microphone"),
    (COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION, "Location"),
    (COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS, "Notifications"),
    (COREWEBVIEW2_PERMISSION_KIND_OTHER_SENSORS, "Motion sensors"),
    (COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ, "Read the clipboard"),
    (COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS, "Several downloads at once"),
    (COREWEBVIEW2_PERMISSION_KIND_FILE_READ_WRITE, "Files and folders"),
    (COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY, "Play sound automatically"),
    (COREWEBVIEW2_PERMISSION_KIND_LOCAL_FONTS, "Fonts on this PC"),
    (COREWEBVIEW2_PERMISSION_KIND_MIDI_SYSTEM_EXCLUSIVE_MESSAGES, "MIDI devices"),
    (COREWEBVIEW2_PERMISSION_KIND_WINDOW_MANAGEMENT, "Window placement"),
];

fn parent_of(v: &Value) -> Option<Parent> {
    match v {
        Value::String(s) if s == "bar" => Some(Parent::Bar),
        Value::String(s) if s == "other" => Some(Parent::Other),
        Value::Number(n) => n.as_u64().map(Parent::Folder),
        _ => None,
    }
}

fn str_arg<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(Value::as_str).unwrap_or("")
}

impl App {
    fn settings_json(&self) -> Value {
        let s = &self.settings;
        json!({
            "show_bookmarks_bar": s.show_bookmarks_bar,
            "search_engine": s.search_engine,
            "engines": SEARCH_ENGINES.iter().map(|(id, name, _)| json!({"id": id, "name": name})).collect::<Vec<_>>(),
            "restore_session": s.restore_session,
            "suspend_minutes": s.suspend_minutes,
            "discard_minutes": s.discard_minutes,
            "offer_save_passwords": s.offer_save_passwords,
            "popups_need_click": s.popups_need_click,
            "new_tab_page": s.new_tab_page,
            "autofill_passwords": s.autofill_passwords,
            "hello_before_fill": s.hello_before_fill,
            "tab_layout": s.tab_layout,
            "sidebar_collapsed": s.sidebar_collapsed,
            "theme_mode": s.theme_mode,
            "theme_preset": s.theme_preset,
            "presets": PRESETS.iter().map(|(id, name, _)| {
                let t = Theme::build(&s.theme_mode, id, &s.accent);
                json!({"id": id, "name": name, "frame": t.frame.hex(), "toolbar": t.toolbar.hex(), "omnibox": t.omnibox.hex(), "accent": t.accent.hex()})
            }).collect::<Vec<_>>(),
            "accent": s.accent,
            "windows_accent": Theme::build("system", "default", "").accent.hex(),
            "accent_color": self.theme.accent.hex(),
            "accent_text": self.theme.on_accent.hex(),
            "density": s.density,
            "toolbar": TOOLBAR_BUTTONS.iter().map(|(id, name)| json!({"id": id, "name": name, "shown": s.shows(id)})).collect::<Vec<_>>(),
            "version": env!("CARGO_PKG_VERSION"),
            "installed": crate::winshell::is_installed_copy(),
            "is_default": crate::winshell::is_default_browser(),
            "blocker_version": self.blocker.version,
            "update": crate::updater::status(),
        })
    }

    /// Applies one setting from the Settings or Passwords page.
    pub fn set_setting(&mut self, key: &str, value: &Value) -> bool {
        let b = value.as_bool();
        let n = value.as_u64().map(|n| n.min(24 * 60) as u32);
        let s = &mut self.settings;
        match (key, b, n) {
            ("show_bookmarks_bar", Some(v), _) => {
                s.show_bookmarks_bar = v;
                self.settings.save();
                self.relayout_all();
                return true;
            }
            ("search_engine", _, _) => {
                let id = value.as_str().unwrap_or("");
                if !SEARCH_ENGINES.iter().any(|(e, _, _)| *e == id) {
                    return false;
                }
                s.search_engine = id.to_string();
                self.settings.save();
                for w in &self.windows {
                    crate::omnibox::set_cue(w.edit);
                }
                return true;
            }
            ("tab_layout", _, _) | ("density", _, _) | ("sidebar_collapsed", _, _) => {
                let v = value.as_str().unwrap_or("");
                match (key, b) {
                    ("tab_layout", _) if v == "top" || v == "vertical" => s.tab_layout = v.into(),
                    ("density", _) if v == "comfortable" || v == "compact" => s.density = v.into(),
                    ("sidebar_collapsed", Some(c)) => s.sidebar_collapsed = c,
                    _ => return false,
                }
                self.settings.save();
                for w in &mut self.windows {
                    w.side_scroll = 0.0;
                    // The drawing surface changes size with the layout.
                    w.target = None;
                }
                self.relayout_all();
                for wi in 0..self.windows.len() {
                    self.reveal_active_tab(wi);
                }
                self.notify_pages("settings");
                return true;
            }
            ("theme_mode", _, _) | ("theme_preset", _, _) | ("accent", _, _) => {
                let v = value.as_str().unwrap_or("").to_string();
                match key {
                    "theme_mode" if ["system", "light", "dark"].contains(&v.as_str()) => s.theme_mode = v,
                    "theme_preset" if PRESETS.iter().any(|(id, _, _)| *id == v) => s.theme_preset = v,
                    "accent" if v.is_empty() || crate::theme::parse_hex(&v).is_some() => s.accent = v.to_lowercase(),
                    _ => return false,
                }
                self.settings.save();
                self.on_theme_changed();
                return true;
            }
            (k, Some(v), _) if k.starts_with("toolbar_") => {
                let id = &k["toolbar_".len()..];
                if !TOOLBAR_BUTTONS.iter().any(|(b, _)| *b == id) {
                    return false;
                }
                s.hidden_buttons.retain(|b| b != id);
                if !v {
                    s.hidden_buttons.push(id.to_string());
                }
                self.settings.save();
                self.relayout_all();
                return true;
            }
            ("restore_session", Some(v), _) => s.restore_session = v,
            ("suspend_minutes", _, Some(v)) => s.suspend_minutes = v,
            ("discard_minutes", _, Some(v)) => s.discard_minutes = v,
            ("offer_save_passwords", Some(v), _) => s.offer_save_passwords = v,
            ("popups_need_click", Some(v), _) => s.popups_need_click = v,
            ("new_tab_page", Some(v), _) => s.new_tab_page = v,
            ("autofill_passwords", Some(v), _) => s.autofill_passwords = v,
            ("hello_before_fill", Some(v), _) => s.hello_before_fill = v,
            _ => return false,
        }
        self.settings.save();
        true
    }

    /// The engine profile behind the page in tab `tab_id` (for site data and permissions).
    fn page_profile(&mut self, tab_id: u64) -> Option<ICoreWebView2Profile> {
        let view = self.tab_mut(tab_id).and_then(|t| t.view.as_ref())?;
        unsafe { view.webview.cast::<ICoreWebView2_13>().ok()?.Profile().ok() }
    }

    pub fn settings_page(&mut self, tab_id: u64, cmd: &str, args: &Value, id: Value) -> Option<Value> {
        match cmd {
            // Site permissions remembered by the engine (camera, location...): answered
            // when the engine has listed them.
            "permissions" => {
                let profile = self.page_profile(tab_id).and_then(|p| p.cast::<ICoreWebView2Profile4>().ok());
                let Some(profile) = profile else { return Some(json!({ "ok": false, "list": [] })) };
                let handler = GetNonDefaultPermissionSettingsCompletedHandler::create(Box::new(move |r, view| {
                    let mut list = Vec::new();
                    if let (Ok(()), Some(view)) = (r, view) {
                        let mut count = 0u32;
                        unsafe {
                            let _ = view.Count(&mut count);
                        }
                        for i in 0..count {
                            let Ok(s) = (unsafe { view.GetValueAtIndex(i) }) else { continue };
                            let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                            let mut state = COREWEBVIEW2_PERMISSION_STATE::default();
                            unsafe {
                                let _ = s.PermissionKind(&mut kind);
                                let _ = s.PermissionState(&mut state);
                            }
                            let origin = crate::tab::read_string(|p| unsafe { s.PermissionOrigin(p) });
                            let Some(&(_, name)) = PERMISSION_NAMES.iter().find(|(k, _)| *k == kind) else { continue };
                            let state = match state {
                                COREWEBVIEW2_PERMISSION_STATE_ALLOW => "Allowed",
                                COREWEBVIEW2_PERMISSION_STATE_DENY => "Blocked",
                                _ => continue,
                            };
                            list.push(json!({ "origin": origin, "kind": kind.0, "name": name, "state": state }));
                        }
                    }
                    let id = id.clone();
                    crate::app::dispatch(move |app| app.reply_page(tab_id, "settings", id, json!({ "ok": true, "list": list })));
                    Ok(())
                }));
                match unsafe { profile.GetNonDefaultPermissionSettings(&handler) } {
                    Ok(()) => None,
                    Err(_) => Some(json!({ "ok": false, "list": [] })),
                }
            }
            // Back up your data into a folder you pick.
            "backup" => {
                let (wi, _) = self.find_tab(tab_id)?;
                let hwnd = self.windows[wi].hwnd;
                crate::app::after(move || {
                    let parent = crate::backup::pick_folder(hwnd, "Choose where to save the backup");
                    crate::app::dispatch(move |app| {
                        let data = match parent {
                            None => json!({ "ok": false, "cancelled": true }),
                            Some(parent) => {
                                let data_dir = app.data_dir.clone();
                                let r = crate::backup::back_up(&data_dir, &parent, |to| {
                                    app.history().is_some_and(|h| h.copy_to(to))
                                });
                                match r {
                                    Ok((dir, skipped)) => {
                                        json!({ "ok": true, "folder": dir.to_string_lossy(), "skipped": skipped })
                                    }
                                    Err(e) => json!({ "ok": false, "error": e }),
                                }
                            }
                        };
                        app.reply_page(tab_id, "settings", id, data);
                    });
                });
                None
            }
            "profiles" => {
                crate::profiles::refresh();
                let me = crate::profiles::current_id();
                let list = crate::profiles::list();
                Some(json!({
                    "list": list.iter().map(|p| json!({
                        "id": p.id, "name": p.name, "color": p.color,
                        "current": p.id == me, "open": crate::profiles::is_open(&p.id),
                    })).collect::<Vec<_>>(),
                    "colors": crate::profiles::COLORS,
                }))
            }
            "profile_add" => {
                let r = crate::profiles::create(str_arg(args, "name"), &self.data_dir);
                self.profiles_changed();
                Some(match r {
                    Ok(p) => {
                        crate::profiles::open(&p.id);
                        json!({ "ok": true, "name": p.name })
                    }
                    Err(e) => json!({ "ok": false, "error": e }),
                })
            }
            "profile_rename" | "profile_color" => {
                let pid = str_arg(args, "id");
                let r = if cmd == "profile_rename" {
                    crate::profiles::rename(pid, str_arg(args, "name"))
                } else {
                    crate::profiles::set_color(pid, str_arg(args, "color"))
                };
                self.profiles_changed();
                Some(match r {
                    Ok(()) => json!({ "ok": true }),
                    Err(e) => json!({ "ok": false, "error": e }),
                })
            }
            "profile_open" => {
                let pid = str_arg(args, "id");
                if crate::profiles::list().iter().any(|p| p.id == pid) {
                    crate::profiles::open(pid);
                }
                Some(json!({ "ok": true }))
            }
            // Delete a profile (after asking): its folder goes to the Recycle Bin.
            "profile_delete" => {
                let Some((wi, _)) = self.find_tab(tab_id) else { return Some(json!({ "ok": false })) };
                let hwnd = self.windows[wi].hwnd;
                let pid = str_arg(args, "id").to_string();
                let Some(name) = crate::profiles::list().into_iter().find(|p| p.id == pid).map(|p| p.name) else {
                    return Some(json!({ "ok": false, "error": "That profile is gone." }));
                };
                crate::app::after(move || {
                    let yes = unsafe {
                        windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
                            Some(hwnd),
                            &windows::core::HSTRING::from(format!(
                                "Delete the profile \u{201c}{name}\u{201d}?\n\nIts history, bookmarks, saved passwords, sign-ins, settings and extensions are moved to the Recycle Bin. Your other profiles aren\u{2019}t affected."
                            )),
                            windows::core::w!("Delete profile"),
                            windows::Win32::UI::WindowsAndMessaging::MB_YESNO
                                | windows::Win32::UI::WindowsAndMessaging::MB_ICONWARNING
                                | windows::Win32::UI::WindowsAndMessaging::MB_DEFBUTTON2,
                        )
                    } == windows::Win32::UI::WindowsAndMessaging::IDYES;
                    crate::app::dispatch(move |app| {
                        let data = if !yes {
                            json!({ "ok": false, "cancelled": true })
                        } else {
                            match crate::profiles::delete(&pid) {
                                Ok(()) => json!({ "ok": true }),
                                Err(e) => json!({ "ok": false, "error": e }),
                            }
                        };
                        app.profiles_changed();
                        app.reply_page(tab_id, "settings", id, data);
                    });
                });
                None
            }
            // Restore a backup: it goes into place the next time Flint starts.
            "restore" => {
                let (wi, _) = self.find_tab(tab_id)?;
                let hwnd = self.windows[wi].hwnd;
                crate::app::after(move || {
                    let picked = crate::backup::pick_folder(hwnd, "Choose a Flint backup folder");
                    let data = match picked {
                        None => json!({ "ok": false, "cancelled": true }),
                        Some(dir) if !crate::backup::is_backup(&dir) => {
                            json!({ "ok": false, "error": "That folder isn\u{2019}t a Flint backup." })
                        }
                        Some(dir) => {
                            let yes = unsafe {
                                windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
                                    Some(hwnd),
                                    &windows::core::HSTRING::from(
                                        "Restore this backup?\n\nYour current bookmarks, history, saved passwords, settings, open tabs and extensions will be replaced by the ones in the backup. What you have now is moved to a \u{201c}before-restore\u{201d} folder in Flint\u{2019}s data folder, not deleted.\n\nThe backup is put in place the next time you open Flint.",
                                    ),
                                    windows::core::w!("Restore backup"),
                                    windows::Win32::UI::WindowsAndMessaging::MB_YESNO
                                        | windows::Win32::UI::WindowsAndMessaging::MB_ICONWARNING
                                        | windows::Win32::UI::WindowsAndMessaging::MB_DEFBUTTON2,
                                )
                            } == windows::Win32::UI::WindowsAndMessaging::IDYES;
                            if yes {
                                json!({ "pending": dir.to_string_lossy() })
                            } else {
                                json!({ "ok": false, "cancelled": true })
                            }
                        }
                    };
                    crate::app::dispatch(move |app| {
                        let data = match data.get("pending").and_then(Value::as_str) {
                            Some(dir) => match crate::backup::stage_restore(&app.data_dir, std::path::Path::new(dir)) {
                                Ok(()) => json!({ "ok": true }),
                                Err(e) => json!({ "ok": false, "error": e }),
                            },
                            None => data,
                        };
                        app.reply_page(tab_id, "settings", id, data);
                    });
                });
                None
            }
            "permission_reset" => {
                let origin = str_arg(args, "origin").to_string();
                let kind = COREWEBVIEW2_PERMISSION_KIND(args.get("kind").and_then(Value::as_i64).unwrap_or(-1) as i32);
                if !PERMISSION_NAMES.iter().any(|(k, _)| *k == kind) || origin.is_empty() {
                    return Some(json!({ "ok": false }));
                }
                let profile = self.page_profile(tab_id).and_then(|p| p.cast::<ICoreWebView2Profile4>().ok());
                let Some(profile) = profile else { return Some(json!({ "ok": false })) };
                let handler = SetPermissionStateCompletedHandler::create(Box::new(move |r| {
                    let ok = r.is_ok();
                    let id = id.clone();
                    crate::app::dispatch(move |app| app.reply_page(tab_id, "settings", id, json!({ "ok": ok })));
                    Ok(())
                }));
                let r = unsafe {
                    profile.SetPermissionState(
                        kind,
                        &windows::core::HSTRING::from(origin.as_str()),
                        COREWEBVIEW2_PERMISSION_STATE_DEFAULT,
                        &handler,
                    )
                };
                match r {
                    Ok(()) => None,
                    Err(_) => Some(json!({ "ok": false })),
                }
            }
            "get" => Some(self.settings_json()),
            "set" => {
                let ok = self.set_setting(str_arg(args, "key"), args.get("value").unwrap_or(&Value::Null));
                Some(json!({ "ok": ok, "settings": self.settings_json() }))
            }
            "check_updates" => {
                crate::updater::check_in_background(&self.data_dir);
                Some(json!({ "ok": true }))
            }
            "make_default" => {
                crate::winshell::open_default_apps();
                Some(json!({ "ok": true }))
            }
            "import" => {
                let (wi, _) = self.find_tab(tab_id)?;
                let mut pt = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                }
                self.show_import_menu(wi, (pt.x, pt.y));
                Some(json!({ "ok": true }))
            }
            "clear" => {
                let since = match str_arg(args, "range") {
                    "hour" => now_secs() - 3600,
                    "day" => now_secs() - 86_400,
                    "week" => now_secs() - 7 * 86_400,
                    _ => 0,
                };
                let flag = |k: &str| args.get(k).and_then(Value::as_bool).unwrap_or(false);
                // Find the engine first, so a failure doesn't leave the job half done.
                let profile = self.tab_mut(tab_id).and_then(|t| t.view.as_ref()).and_then(|v| unsafe {
                    v.webview.cast::<ICoreWebView2_13>().ok()?.Profile().ok()?.cast::<ICoreWebView2Profile2>().ok()
                });
                if profile.is_none() && (flag("cookies") || flag("cache")) {
                    return Some(json!({ "ok": false, "error": "The browser engine isn't ready. Try again in a moment." }));
                }
                if flag("history") {
                    if let Some(h) = self.history() {
                        h.clear_since(since);
                    }
                    self.closed_tabs.clear();
                    self.closed_windows.clear();
                }
                let mut kinds = 0;
                if flag("cookies") {
                    kinds |= COREWEBVIEW2_BROWSING_DATA_KINDS_COOKIES.0
                        | COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_DOM_STORAGE.0
                        | COREWEBVIEW2_BROWSING_DATA_KINDS_SERVICE_WORKERS.0;
                }
                if flag("cache") {
                    kinds |= COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE.0 | COREWEBVIEW2_BROWSING_DATA_KINDS_CACHE_STORAGE.0;
                }
                if kinds == 0 {
                    return Some(json!({ "ok": true }));
                }
                // Clearing site data is asynchronous: answer when the engine is done.
                let Some(profile) = profile else { return Some(json!({ "ok": false })) };
                let handler = ClearBrowsingDataCompletedHandler::create(Box::new(move |r| {
                    let ok = r.is_ok();
                    let id = id.clone();
                    crate::app::dispatch(move |app| app.reply_page(tab_id, "settings", id, json!({ "ok": ok })));
                    Ok(())
                }));
                let start = if since == 0 { 0.0 } else { since as f64 };
                let r = unsafe {
                    profile.ClearBrowsingDataInTimeRange(
                        COREWEBVIEW2_BROWSING_DATA_KINDS(kinds),
                        start,
                        now_secs() as f64 + 60.0,
                        &handler,
                    )
                };
                match r {
                    Ok(()) => None,
                    Err(e) => Some(json!({ "ok": false, "error": e.to_string() })),
                }
            }
            _ => None,
        }
    }

    /// After the list of profiles changed: window titles and the profile button.
    pub fn profiles_changed(&mut self) {
        for w in &self.windows {
            w.update_title();
            w.invalidate();
            crate::winshell::set_window_identity(w.hwnd);
        }
        self.notify_pages("settings");
    }

    /// The new tab page: most visited sites, and handing typing to the address bar.
    pub fn newtab_page(&mut self, tab_id: u64, cmd: &str, args: &Value) -> Option<Value> {
        let (wi, ti) = self.find_tab(tab_id)?;
        let private = self.windows[wi].private;
        match cmd {
            "data" => {
                let engine = crate::util::search_engine_name();
                // A private window doesn't show where you usually go.
                let hidden = self.settings.new_tab_hidden.clone();
                let sites = if private { Vec::new() } else { self.history().map(|h| h.top_sites(8, &hidden)).unwrap_or_default() };
                Some(json!({
                    "private": private,
                    "engine": engine,
                    "sites": sites.iter().map(|(host, url, name)| json!({"host": host, "url": url, "name": name})).collect::<Vec<_>>(),
                    "hidden": !private && !hidden.is_empty(),
                }))
            }
            "hide" => {
                let host = str_arg(args, "host").to_string();
                if !host.is_empty() && !self.settings.new_tab_hidden.contains(&host) {
                    self.settings.new_tab_hidden.push(host);
                    self.settings.save();
                }
                Some(json!({ "ok": true }))
            }
            "unhide" => {
                self.settings.new_tab_hidden.clear();
                self.settings.save();
                Some(json!({ "ok": true }))
            }
            "focus" => {
                if self.windows[wi].active == ti {
                    let text = str_arg(args, "text").chars().take(1).collect::<String>();
                    if text.is_empty() {
                        self.focus_omnibox(wi, true);
                    } else {
                        self.type_into_omnibox(wi, &text);
                    }
                }
                None
            }
            _ => None,
        }
    }

    pub fn history_page(&mut self, cmd: &str, args: &Value) -> Option<Value> {
        match cmd {
            "list" => {
                let before = args.get("before").and_then(Value::as_i64).unwrap_or(i64::MAX);
                let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(200).min(1000) as usize;
                let q = str_arg(args, "q").to_string();
                let after = args.get("after_url").and_then(Value::as_str);
                let rows = self.history().map(|h| h.list(&q, before, after, limit)).unwrap_or_default();
                Some(json!({
                    "rows": rows.iter().map(|(u, t, v)| json!({"url": u, "title": t, "t": v})).collect::<Vec<_>>()
                }))
            }
            "delete" => {
                let urls: Vec<String> = args
                    .get("urls")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(|u| u.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                if let Some(h) = self.history() {
                    for u in &urls {
                        h.delete(u);
                    }
                }
                Some(json!({ "ok": true }))
            }
            "clear" => {
                if let Some(h) = self.history() {
                    h.clear_since(0);
                }
                self.closed_tabs.clear();
                self.closed_windows.clear();
                Some(json!({ "ok": true }))
            }
            _ => None,
        }
    }

    pub fn bookmarks_page(&mut self, tab_id: u64, cmd: &str, args: &Value) -> Option<Value> {
        let id = args.get("id").and_then(Value::as_u64).unwrap_or(0);
        let ok = match cmd {
            "tree" => return Some(json!({ "bar": self.bookmarks.bar, "other": self.bookmarks.other })),
            "edit" => {
                // An emptied address keeps the old one (it would otherwise become a search).
                let url = args
                    .get("url")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|u| !u.is_empty())
                    .map(crate::util::input_to_url);
                self.bookmarks.edit(id, str_arg(args, "title"), url.as_deref())
            }
            "delete" => match self.bookmarks.remove(id) {
                Some(r) => {
                    if let Some((wi, _)) = self.find_tab(tab_id) {
                        self.offer_bookmark_undo(wi, vec![r]);
                    }
                    true
                }
                None => false,
            },
            "move" => {
                let parent = parent_of(args.get("parent").unwrap_or(&Value::Null))?;
                let index = args.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                self.bookmarks.move_to(id, &parent, index)
            }
            "add" => {
                let parent = parent_of(args.get("parent").unwrap_or(&Value::Null))?;
                let url = args.get("url").and_then(Value::as_str).filter(|u| !u.trim().is_empty());
                let url = url.map(crate::util::input_to_url);
                let title = str_arg(args, "title");
                let title = if title.trim().is_empty() && url.is_none() { "New folder" } else { title };
                self.bookmarks.insert(&parent, None, title, url.as_deref()).is_some()
            }
            _ => return None,
        };
        if ok {
            self.relayout_all();
        }
        Some(json!({ "ok": ok }))
    }
}
