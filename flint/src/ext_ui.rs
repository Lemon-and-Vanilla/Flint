//! Extensions in Flint's interface: the "Add to Flint" bar on Chrome Web Store pages,
//! the puzzle-piece menu, pinned buttons, the extensions page, and keeping the engine's
//! normal and private profiles in step with Flint's list.

use std::path::PathBuf;

use serde_json::{Value, json};
use webview2_com::{
    BrowserExtensionEnableCompletedHandler, BrowserExtensionRemoveCompletedHandler, Microsoft::Web::WebView2::Win32::*,
    ProfileAddBrowserExtensionCompletedHandler, ProfileGetBrowserExtensionsCompletedHandler,
};
use windows::{
    Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MessageBoxW},
    core::{HSTRING, Interface, PWSTR},
};

use crate::{
    app::{App, after, dispatch},
    extensions::{self, Ext, Extensions},
    log,
    render::RectF,
    window::{MenuItem, client_to_screen, popup_menu},
};

#[derive(Clone, PartialEq, Debug)]
pub enum OfferState {
    Ask,
    Installing,
    Done,
    Failed(String),
}

/// The "Add to Flint" bar on an extension's Chrome Web Store page.
#[derive(Clone, Debug)]
pub struct StoreOffer {
    pub id: String,
    pub state: OfferState,
    pub dismissed: bool,
}

impl StoreOffer {
    pub fn visible(&self) -> bool {
        !self.dismissed
    }
    /// Whether the bar has a button (Add, or Try again).
    pub fn has_button(&self) -> bool {
        matches!(self.state, OfferState::Ask | OfferState::Failed(_))
    }
}

fn ext_id(e: &ICoreWebView2BrowserExtension) -> String {
    let mut p = PWSTR::null();
    unsafe {
        let _ = e.Id(&mut p);
    }
    webview2_com::take_pwstr(p)
}

fn profile_of(webview: &ICoreWebView2) -> Option<ICoreWebView2Profile7> {
    unsafe { webview.cast::<ICoreWebView2_13>().and_then(|w| w.Profile()).and_then(|p| p.cast::<ICoreWebView2Profile7>()).ok() }
}

/// Adds (or, if it's there already, reloads) an extension, then turns it on or off.
fn add_to_profile(profile: &ICoreWebView2Profile7, dir: PathBuf, what: String, enabled: bool) {
    let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |r, ext| {
        match (r, ext) {
            (Err(e), _) => log!("extensions: adding {what} failed: {e}"),
            (Ok(()), Some(e)) => {
                let mut on = windows::core::BOOL(0);
                unsafe {
                    let _ = e.IsEnabled(&mut on);
                    if on.as_bool() != enabled {
                        let _ = e.Enable(enabled, &noop_enable());
                    }
                }
                log!("extensions: added {what} to a profile (was on: {}, now {enabled})", on.as_bool());
            }
            (Ok(()), None) => log!("extensions: added {what} to a profile"),
        }
        Ok(())
    }));
    unsafe {
        let _ = profile.AddBrowserExtension(&HSTRING::from(dir.as_os_str()), &handler);
    }
}

fn noop_enable() -> ICoreWebView2BrowserExtensionEnableCompletedHandler {
    BrowserExtensionEnableCompletedHandler::create(Box::new(|_| Ok(())))
}

/// The store page's title without " - Chrome Web Store".
pub fn store_name(title: &str) -> String {
    let t = title.trim();
    t.strip_suffix("- Chrome Web Store").map(str::trim).unwrap_or(t).to_string()
}

impl App {
    /// A loaded view in a normal (or private) window, to reach that profile.
    fn ext_profile(&self, private: bool) -> Option<ICoreWebView2Profile7> {
        self.windows
            .iter()
            .filter(|w| w.private == private)
            .flat_map(|w| w.tabs.iter())
            .find_map(|t| t.view.as_ref())
            .and_then(|v| profile_of(&v.webview))
    }

    /// Runs `f` on the engine's copy of extension `id` in the normal or private profile.
    fn with_engine_ext(&self, private: bool, id: &str, f: impl FnOnce(ICoreWebView2BrowserExtension) + 'static) {
        let Some(profile) = self.ext_profile(private) else { return };
        let id = id.to_string();
        let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |r, list| {
            if let (Ok(()), Some(list)) = (r, list) {
                let mut n = 0u32;
                unsafe {
                    let _ = list.Count(&mut n);
                    for i in 0..n {
                        if let Ok(e) = list.GetValueAtIndex(i) {
                            if ext_id(&e) == id {
                                f(e);
                                break;
                            }
                        }
                    }
                }
            }
            Ok(())
        }));
        unsafe {
            let _ = profile.GetBrowserExtensions(&handler);
        }
    }

    /// The first normal view: make sure the engine has every extension in Flint's list,
    /// switched on or off as the list says.
    pub fn extensions_on_first_view(&mut self, webview: &ICoreWebView2) {
        if self.extensions.list.is_empty() {
            return;
        }
        let Some(profile) = profile_of(webview) else { return };
        let wanted: Vec<(String, bool, PathBuf)> =
            self.extensions.list.iter().map(|e| (e.id.clone(), e.enabled, self.extensions.folder(e))).collect();
        let reload = std::mem::take(&mut self.extensions.reload);
        let profile2 = profile.clone();
        let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |r, list| {
            let mut present = Vec::new();
            if let (Ok(()), Some(list)) = (r, list) {
                let mut n = 0u32;
                unsafe {
                    let _ = list.Count(&mut n);
                    for i in 0..n {
                        let Ok(e) = list.GetValueAtIndex(i) else { continue };
                        let id = ext_id(&e);
                        let mut on = windows::core::BOOL(0);
                        let _ = e.IsEnabled(&mut on);
                        if let Some((_, want_on, _)) = wanted.iter().find(|(w, _, _)| *w == id) {
                            if on.as_bool() != *want_on {
                                let _ = e.Enable(*want_on, &noop_enable());
                            }
                        }
                        present.push(id);
                    }
                }
            }
            for (id, enabled, dir) in wanted {
                if !dir.join("manifest.json").exists() {
                    continue;
                }
                if !present.contains(&id) {
                    log!("extensions: {id} missing from the engine, adding it again");
                    add_to_profile(&profile2, dir, id, enabled);
                } else if reload.contains(&id) {
                    // Adding it again makes the engine reload its files (it keeps its own
                    // copy of the background script otherwise); its settings stay.
                    log!("extensions: {id} changed on disk, reloading it");
                    add_to_profile(&profile2, dir, id, enabled);
                }
            }
            Ok(())
        }));
        unsafe {
            let _ = profile.GetBrowserExtensions(&handler);
        }
    }

    /// A private view: add the extensions allowed in private windows to its profile.
    pub fn extensions_on_private_view(&mut self, webview: &ICoreWebView2) {
        let Some(profile) = profile_of(webview) else { return };
        let todo: Vec<Ext> = self
            .extensions
            .list
            .iter()
            .filter(|e| Extensions::active_in(e, true) && !self.extensions.private_added.contains(&e.id))
            .cloned()
            .collect();
        for e in todo {
            log!("extensions: adding {} to the private profile", e.name);
            self.extensions.private_added.push(e.id.clone());
            add_to_profile(&profile, self.extensions.folder(&e), e.id.clone(), true);
        }
    }

    // ---- The Web Store bar ----

    /// Shows or hides the "Add to Flint" bar after a tab's address changed.
    pub fn refresh_store_offer(&mut self, wi: usize, ti: usize) {
        let private = self.windows[wi].private;
        let tab = &self.windows[wi].tabs[ti];
        let want = if private { None } else { extensions::store_id(&tab.url) };
        let next = match (want, &tab.store_offer) {
            (None, _) => None,
            (Some(id), Some(o)) if o.id == id => Some(o.clone()),
            (Some(id), _) if self.extensions.installed_from_store(&id) => None,
            (Some(id), _) => {
                let state = if self.extensions.installing.contains(&id) { OfferState::Installing } else { OfferState::Ask };
                Some(StoreOffer { id, state, dismissed: false })
            }
        };
        let changed = next.as_ref().map(|o| (o.id.clone(), o.state.clone())) != tab.store_offer.as_ref().map(|o| (o.id.clone(), o.state.clone()));
        self.windows[wi].tabs[ti].store_offer = next;
        if changed && self.windows[wi].active == ti {
            self.layout(wi);
        }
    }

    fn set_offer_state(&mut self, id: &str, state: OfferState) {
        for wi in 0..self.windows.len() {
            let mut touched = false;
            for t in &mut self.windows[wi].tabs {
                if let Some(o) = &mut t.store_offer {
                    if o.id == id {
                        o.state = state.clone();
                        o.dismissed = false;
                        touched = true;
                    }
                }
            }
            if touched {
                self.layout(wi);
            }
        }
    }

    /// A button on the store bar.
    pub fn store_offer_action(&mut self, wi: usize, action: crate::passwords_ui::InfoAction) {
        use crate::passwords_ui::InfoAction;
        let ti = self.windows[wi].active;
        let Some(offer) = self.windows[wi].tabs[ti].store_offer.clone() else { return };
        match action {
            InfoAction::Save if offer.has_button() => self.install_extension(offer.id),
            InfoAction::Dismiss => {
                if let Some(o) = &mut self.windows[wi].tabs[ti].store_offer {
                    o.dismissed = true;
                }
                self.layout(wi);
            }
            _ => {}
        }
    }

    /// The engine's version number, e.g. "143.0.3650.80" (empty before it has started).
    fn engine_version(&self) -> String {
        let version = self
            .env
            .as_ref()
            .map(|env| {
                let mut p = PWSTR::null();
                unsafe {
                    let _ = env.BrowserVersionString(&mut p);
                }
                webview2_com::take_pwstr(p)
            })
            .unwrap_or_default();
        version.split_whitespace().next().unwrap_or("").to_string()
    }

    /// The daily extension update check (TIMER_EXT_UPDATES, a minute after launch).
    pub fn check_extension_updates(&mut self) {
        if self.env.is_none() || !self.extensions.update_check_due() {
            return;
        }
        log!("extensions: checking for updates");
        extensions::start_update_check(self.extensions.root.clone(), self.extensions.update_items(), self.engine_version());
    }

    fn install_extension(&mut self, store_id: String) {
        if self.extensions.installing.contains(&store_id) {
            return;
        }
        self.extensions.installing.push(store_id.clone());
        self.set_offer_state(&store_id, OfferState::Installing);
        let version = self.engine_version();
        log!("extensions: installing {store_id} (engine {version})");
        extensions::start_install(store_id, self.extensions.root.clone(), version, self.msg_hwnd.0 as isize);
    }

    /// Downloads finished on the worker thread (WM_APP_EXT_DONE).
    pub fn on_extensions_unpacked(&mut self) {
        for u in extensions::take_finished() {
            let id = u.store_id;
            self.extensions.installing.retain(|i| *i != id);
            let dir = match u.result {
                Ok(d) => d,
                Err(e) => {
                    self.set_offer_state(&id, OfferState::Failed(e));
                    continue;
                }
            };
            let Some(profile) = self.ext_profile(false) else {
                self.set_offer_state(&id, OfferState::Failed("open a normal window and try again".into()));
                continue;
            };
            let store_id = id.clone();
            let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |r, ext| {
                let result = match (r, ext) {
                    (Ok(()), Some(e)) => Ok(ext_id(&e)),
                    (Err(e), _) => Err(e.message().to_string()),
                    _ => Err("no extension came back".into()),
                };
                dispatch(move |app| app.on_extension_added(store_id, result));
                Ok(())
            }));
            if let Err(e) = unsafe { profile.AddBrowserExtension(&HSTRING::from(dir.as_os_str()), &handler) } {
                self.set_offer_state(&id, OfferState::Failed(format!("Flint couldn't load it ({})", e.message())));
            }
        }
    }

    fn on_extension_added(&mut self, store_id: String, result: Result<String, String>) {
        let folder = self.extensions.root.join(&store_id);
        let engine_id = match result {
            Ok(id) => id,
            Err(e) => {
                log!("extensions: engine refused {store_id}: {e}");
                let _ = std::fs::remove_dir_all(&folder);
                self.set_offer_state(&store_id, OfferState::Failed(format!("Flint couldn't load it ({e})")));
                return;
            }
        };
        let mut e = extensions::read_manifest(&folder).unwrap_or_default();
        if engine_id != store_id {
            log!("extensions: {store_id} loaded with a different ID, {engine_id}");
        }
        e.id = engine_id.clone();
        e.dir = store_id.clone();
        if e.name.is_empty() {
            e.name = store_id.clone();
        }
        log!("extensions: added {} {} as {engine_id}", e.name, e.version);
        self.extensions.list.retain(|x| x.id != engine_id);
        self.extensions.list.push(e);
        self.extensions.save();
        self.set_offer_state(&store_id, OfferState::Done);
        self.relayout_all();
        self.notify_pages("extensions");
    }

    // ---- Changing installed extensions ----

    pub fn set_extension_enabled(&mut self, id: &str, on: bool) {
        let Some(e) = self.extensions.get_mut(id) else { return };
        e.enabled = on;
        self.extensions.save();
        self.with_engine_ext(false, id, move |e| unsafe {
            let _ = e.Enable(on, &noop_enable());
        });
        if self.extensions.private_added.iter().any(|x| x == id) {
            let allowed = self.extensions.get(id).is_some_and(|e| e.private);
            self.with_engine_ext(true, id, move |e| unsafe {
                let _ = e.Enable(on && allowed, &noop_enable());
            });
        }
        if !on {
            self.close_ext_popup_for(id);
        }
        self.after_extension_change();
    }

    pub fn set_extension_pinned(&mut self, id: &str, on: bool) {
        let Some(e) = self.extensions.get_mut(id) else { return };
        e.pinned = on;
        self.extensions.save();
        self.after_extension_change();
    }

    pub fn set_extension_private(&mut self, id: &str, on: bool) {
        let Some(e) = self.extensions.get_mut(id) else { return };
        e.private = on;
        let e = e.clone();
        self.extensions.save();
        let in_private = self.extensions.private_added.iter().any(|x| *x == e.id);
        if on && e.enabled {
            if in_private {
                self.with_engine_ext(true, id, |e| unsafe {
                    let _ = e.Enable(true, &noop_enable());
                });
            } else if let Some(profile) = self.ext_profile(true) {
                self.extensions.private_added.push(e.id.clone());
                add_to_profile(&profile, self.extensions.folder(&e), e.id.clone(), true);
            }
        } else if !on && in_private {
            self.with_engine_ext(true, id, |e| unsafe {
                let _ = e.Enable(false, &noop_enable());
            });
        }
        self.after_extension_change();
    }

    pub fn remove_extension(&mut self, id: &str) {
        let Some(pos) = self.extensions.list.iter().position(|e| e.id == id) else { return };
        let e = self.extensions.list.remove(pos);
        self.extensions.save();
        self.close_ext_popup_for(id);
        log!("extensions: removing {} ({id})", e.name);
        let folder = self.extensions.folder(&e);
        self.with_engine_ext(false, id, move |x| unsafe {
            let _ = x.Remove(&BrowserExtensionRemoveCompletedHandler::create(Box::new(move |_| {
                // The engine has let go of the files.
                let _ = std::fs::remove_dir_all(&folder);
                Ok(())
            })));
        });
        if self.extensions.private_added.iter().any(|x| x == id) {
            self.extensions.private_added.retain(|x| x != id);
            self.with_engine_ext(true, id, |x| unsafe {
                let _ = x.Remove(&BrowserExtensionRemoveCompletedHandler::create(Box::new(|_| Ok(()))));
            });
        }
        // Store pages for it can offer it again.
        for wi in 0..self.windows.len() {
            for ti in 0..self.windows[wi].tabs.len() {
                if self.windows[wi].tabs[ti].store_offer.is_none() {
                    self.refresh_store_offer(wi, ti);
                }
            }
        }
        self.after_extension_change();
    }

    fn after_extension_change(&mut self) {
        self.relayout_all();
        self.notify_pages("extensions");
    }

    // ---- Opening extensions ----

    /// Opens an extension's popup (or side panel page, or options) under `anchor`.
    pub fn open_extension(&mut self, wi: usize, id: &str, anchor: RectF) {
        let Some(e) = self.extensions.get(id).cloned() else { return };
        if let Some(p) = &e.popup {
            self.show_ext_popup(wi, id, format!("chrome-extension://{id}/{p}"), anchor, false, false);
        } else if let Some(p) = &e.side_panel {
            self.show_ext_popup(wi, id, format!("chrome-extension://{id}/{p}"), anchor, true, false);
        } else if e.background && self.extensions.file(&e, extensions::ACTION_PAGE).is_some_and(|p| p.exists()) {
            let url = format!("chrome-extension://{id}/{}", extensions::ACTION_PAGE);
            self.show_ext_popup(wi, id, url, anchor, false, true);
        } else if let Some(o) = &e.options {
            self.navigate(wi, format!("chrome-extension://{id}/{o}"), false, true);
        } else {
            let hwnd = self.windows[wi].hwnd;
            let text = HSTRING::from(format!("{} works by itself on web pages. It has no window to open.", e.name));
            after(move || unsafe {
                MessageBoxW(Some(hwnd), &text, &HSTRING::from("Extensions"), MB_OK | MB_ICONINFORMATION);
            });
        }
    }

    /// An extension's keyboard shortcut: open its popup or side panel, or tell its
    /// background (chrome.commands.onCommand) through the hidden button page.
    pub fn run_extension_command(&mut self, wi: usize, id: &str, name: &str) {
        let Some(e) = self.extensions.get(id).cloned() else { return };
        let w = &self.windows[wi];
        if !extensions::Extensions::active_in(&e, w.private) {
            return;
        }
        log!("extensions: shortcut {name} for {}", e.name);
        // Under its button if it has one, else under the puzzle piece.
        let anchor = w.layout.ext_pins.iter().find(|(_, x)| x == id).map(|(r, _)| *r).unwrap_or(w.layout.ext_menu);
        match name {
            "_execute_action" | "_execute_browser_action" | "_execute_page_action" => self.open_extension(wi, id, anchor),
            "_execute_side_panel" => match &e.side_panel {
                Some(p) => self.show_ext_popup(wi, id, format!("chrome-extension://{id}/{p}"), anchor, true, false),
                None => self.open_extension(wi, id, anchor),
            },
            _ if e.background && self.extensions.file(&e, extensions::ACTION_PAGE).is_some_and(|p| p.exists()) => {
                let command: String = name
                    .bytes()
                    .map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
                    .collect();
                let url = format!("chrome-extension://{id}/{}?command={command}", extensions::ACTION_PAGE);
                self.show_ext_popup(wi, id, url, anchor, false, true);
            }
            _ => {}
        }
    }

    pub fn open_extension_options(&mut self, wi: usize, id: &str) {
        if let Some(o) = self.extensions.get(id).and_then(|e| e.options.clone()) {
            self.navigate(wi, format!("chrome-extension://{id}/{o}"), false, true);
        }
    }

    /// The puzzle-piece button.
    pub fn extensions_menu(&mut self, wi: usize) {
        let w = &self.windows[wi];
        let hwnd = w.hwnd;
        let private = w.private;
        let anchor = w.layout.ext_menu;
        let (sx, sy) = client_to_screen(hwnd, anchor.r, anchor.b + 2.0, w.layout.scale);
        let list = self.extensions.list.clone();
        let mut items = Vec::new();
        if list.is_empty() {
            items.push(MenuItem { enabled: false, ..MenuItem::new(1, "No extensions yet") });
        }
        for (i, e) in list.iter().enumerate() {
            let active = Extensions::active_in(e, private);
            // "&" in a menu marks a shortcut letter; double it to show the name as is.
            let name = e.name.replace('&', "&&");
            let label = if !e.enabled {
                format!("{name} (off)")
            } else if !active {
                format!("{name} (not in private windows)")
            } else {
                name
            };
            items.push(MenuItem { enabled: active, ..MenuItem::new(1000 + i as u32, &label) });
        }
        items.push(MenuItem::separator());
        if !list.is_empty() {
            let pins = list
                .iter()
                .enumerate()
                .map(|(i, e)| MenuItem { checked: e.pinned, ..MenuItem::new(2000 + i as u32, &e.name.replace('&', "&&")) })
                .collect();
            items.push(MenuItem { children: pins, ..MenuItem::new(3, "Pin to toolbar") });
        }
        items.push(MenuItem::new(4, "Manage extensions"));
        items.push(MenuItem::new(5, "Get extensions from the Chrome Web Store"));
        // Menus open below-left of the button, so align their right edge with it.
        after(move || {
            let choice = crate::window::popup_menu_right(hwnd, &items, sx, sy);
            dispatch(move |app| {
                let Some(wi) = app.window_index(hwnd) else { return };
                match choice {
                    4 => app.open_internal(wi, "flint://extensions"),
                    5 => app.navigate(wi, extensions::STORE_URL.to_string(), false, true),
                    1000..2000 => {
                        if let Some(e) = list.get((choice - 1000) as usize) {
                            let anchor = app.windows[wi].layout.ext_menu;
                            app.open_extension(wi, &e.id, anchor);
                        }
                    }
                    2000..3000 => {
                        if let Some(e) = list.get((choice - 2000) as usize) {
                            app.set_extension_pinned(&e.id, !e.pinned);
                        }
                    }
                    _ => {}
                }
            });
        });
    }

    /// Right-click on a pinned extension button.
    pub fn ext_pin_menu(&mut self, wi: usize, i: usize, x: f32, y: f32) {
        let w = &self.windows[wi];
        let Some((_, id)) = w.layout.ext_pins.get(i).cloned() else { return };
        let Some(e) = self.extensions.get(&id).cloned() else { return };
        let hwnd = w.hwnd;
        let (sx, sy) = client_to_screen(hwnd, x, y, w.layout.scale);
        let mut items = vec![MenuItem::new(1, &format!("Open {}", e.name.replace('&', "&&"))), MenuItem::separator()];
        if e.options.is_some() {
            items.push(MenuItem::new(2, "Options"));
        }
        items.push(MenuItem::new(3, "Unpin from toolbar"));
        items.push(MenuItem { checked: e.private, ..MenuItem::new(4, "Allow in private windows") });
        items.push(MenuItem::new(5, "Turn off"));
        items.push(MenuItem::new(6, "Remove from Flint..."));
        items.push(MenuItem::separator());
        items.push(MenuItem::new(7, "Manage extensions"));
        after(move || {
            let choice = popup_menu(hwnd, &items, sx, sy);
            if choice == 6 {
                let text = HSTRING::from(format!("Remove {} from Flint?", e.name));
                let yes = unsafe { MessageBoxW(Some(hwnd), &text, &HSTRING::from("Remove extension"), MB_YESNO | MB_ICONQUESTION) } == IDYES;
                if !yes {
                    return;
                }
            }
            dispatch(move |app| {
                let Some(wi) = app.window_index(hwnd) else { return };
                match choice {
                    1 => {
                        let anchor = app.windows[wi].layout.ext_pins.iter().find(|(_, p)| *p == id).map(|(r, _)| *r);
                        if let Some(r) = anchor {
                            app.open_extension(wi, &id, r);
                        }
                    }
                    2 => app.open_extension_options(wi, &id),
                    3 => app.set_extension_pinned(&id, false),
                    4 => app.set_extension_private(&id, !e.private),
                    5 => app.set_extension_enabled(&id, false),
                    6 => app.remove_extension(&id),
                    7 => app.open_internal(wi, "flint://extensions"),
                    _ => {}
                }
            });
        });
    }

    // ---- flint://extensions ----

    fn extensions_json(&self) -> Value {
        let list: Vec<Value> = self
            .extensions
            .list
            .iter()
            .map(|e| {
                let icon = e
                    .icon
                    .as_deref()
                    .and_then(|i| self.extensions.file(e, i))
                    .and_then(|p| {
                        let mime = match p.extension().and_then(|x| x.to_str()).map(str::to_lowercase).as_deref() {
                            Some("jpg") | Some("jpeg") => "image/jpeg",
                            Some("svg") => "image/svg+xml",
                            Some("webp") => "image/webp",
                            _ => "image/png",
                        };
                        std::fs::read(p).ok().map(|b| format!("data:{mime};base64,{}", extensions::base64(&b)))
                    });
                json!({
                    "id": e.id, "name": e.name, "description": e.description, "version": e.version,
                    "enabled": e.enabled, "pinned": e.pinned, "private": e.private, "icon": icon,
                    "options": e.options.is_some(),
                    "shortcuts": e.commands.iter().map(|c| {
                        let what = match c.name.as_str() {
                            "_execute_action" | "_execute_browser_action" | "_execute_page_action" => "Open".to_string(),
                            "_execute_side_panel" => "Open its side panel".to_string(),
                            _ if c.description.is_empty() => c.name.clone(),
                            _ => c.description.clone(),
                        };
                        json!({ "key": c.key, "what": what })
                    }).collect::<Vec<_>>(),
                })
            })
            .collect();
        json!({ "extensions": list, "installing": self.extensions.installing.len() })
    }

    pub fn extensions_page(&mut self, tab_id: u64, cmd: &str, args: &Value) -> Option<Value> {
        let id = args.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let on = args.get("value").and_then(Value::as_bool).unwrap_or(false);
        match cmd {
            "list" => return Some(self.extensions_json()),
            "set" => match args.get("key").and_then(Value::as_str).unwrap_or("") {
                "enabled" => self.set_extension_enabled(&id, on),
                "pinned" => self.set_extension_pinned(&id, on),
                "private" => self.set_extension_private(&id, on),
                _ => return Some(json!({ "ok": false })),
            },
            "remove" => self.remove_extension(&id),
            "options" => {
                let (wi, _) = self.find_tab(tab_id)?;
                self.open_extension_options(wi, &id);
            }
            "store" => {
                let (wi, _) = self.find_tab(tab_id)?;
                self.navigate(wi, extensions::STORE_URL.to_string(), false, true);
            }
            _ => return None,
        }
        Some(json!({ "ok": true }))
    }
}
