//! Built-in ad blocking with uBlock Origin Lite, which runs inside the engine's
//! network stack (declarativeNetRequest), so blocking costs Flint nothing.
//!
//! First run: the extension is installed into the profile before any page loads.
//! Per-site on/off: Flint talks to the extension's background worker through a
//! hidden "bridge" view showing one of the extension's own pages.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Instant,
};

use serde::{Deserialize, Serialize};
use webview2_com::{
    CreateCoreWebView2ControllerCompletedHandler, ExecuteScriptCompletedHandler, Microsoft::Web::WebView2::Win32::*,
    NavigationCompletedEventHandler, ProfileAddBrowserExtensionCompletedHandler,
    ProfileGetBrowserExtensionsCompletedHandler,
};
use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        UI::WindowsAndMessaging::{KillTimer, SetTimer},
    },
    core::{HSTRING, Interface},
};

use crate::{
    app::{App, TIMER_BRIDGE, after, dispatch},
    log,
    render::glyph,
    tab::{View, site_of},
    window::{MenuItem, popup_menu},
};

const MODE_OFF: u8 = 0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum State {
    /// Extension files not found: run without a blocker.
    Disabled,
    NeedsInstall,
    Installing,
    Ready,
}

#[derive(Serialize, Deserialize, PartialEq)]
struct Marker {
    dir: String,
    version: String,
    /// The engine gives an unpacked extension an ID derived from its folder.
    #[serde(default)]
    id: String,
}

type Callback = Box<dyn FnOnce(&mut App, Option<serde_json::Value>)>;

struct Call {
    id: u64,
    request: String,
    callback: Callback,
    started: Option<Instant>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PrivateBlocker {
    #[default]
    NotStarted,
    Installing,
    Done,
}

pub struct Blocker {
    pub state: State,
    pub dir: Option<PathBuf>,
    pub version: String,
    /// The extension's ID inside the engine (empty until installed).
    pub ext_id: String,
    marker_path: PathBuf,
    sites_path: PathBuf,
    /// Known filtering level per site (0 = off).
    pub modes: HashMap<String, u8>,
    bridge: Option<View>,
    bridge_parent: HWND,
    bridge_loaded: bool,
    bridge_creating: bool,
    bridge_idle_since: Option<Instant>,
    calls: Vec<Call>,
    next_call: u64,
    polling: bool,
}

impl std::fmt::Debug for Blocker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.state)
    }
}

fn find_extension_dir() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let candidates = [
        exe_dir.join("extensions").join("ubol"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources").join("extensions").join("ubol"),
    ];
    candidates.into_iter().find(|p| p.join("manifest.json").exists())
}

impl Blocker {
    pub fn new(data_dir: &Path) -> Blocker {
        let dir = find_extension_dir();
        let version = dir
            .as_ref()
            .and_then(|d| std::fs::read_to_string(d.join("FLINT_VERSION")).ok())
            .unwrap_or_default()
            .trim()
            .to_string();
        let marker_path = data_dir.join("blocker.json");
        let sites_path = data_dir.join("blocker-sites.json");
        // Sites where the user turned blocking off, so the shield is right after a restart.
        let allowed: Vec<String> =
            std::fs::read_to_string(&sites_path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let mut ext_id = String::new();
        let state = match &dir {
            None => State::Disabled,
            Some(d) => {
                let have: Option<Marker> =
                    std::fs::read_to_string(&marker_path).ok().and_then(|s| serde_json::from_str(&s).ok());
                match have {
                    Some(m) if m.dir == d.to_string_lossy() && m.version == version && !m.id.is_empty() => {
                        ext_id = m.id;
                        State::Ready
                    }
                    _ => State::NeedsInstall,
                }
            }
        };
        Blocker {
            state,
            dir,
            version,
            ext_id,
            marker_path,
            sites_path,
            modes: allowed.into_iter().map(|h| (h, MODE_OFF)).collect(),
            bridge: None,
            bridge_parent: HWND::default(),
            bridge_loaded: false,
            bridge_creating: false,
            bridge_idle_since: None,
            calls: Vec::new(),
            next_call: 1,
            polling: false,
        }
    }

    pub fn ready(&self) -> bool {
        matches!(self.state, State::Ready | State::Disabled)
    }

    fn write_marker(&self) {
        if let Some(d) = &self.dir {
            let m = Marker { dir: d.to_string_lossy().into(), version: self.version.clone(), id: self.ext_id.clone() };
            if let Ok(s) = serde_json::to_string(&m) {
                let _ = std::fs::write(&self.marker_path, s);
            }
        }
    }

    /// Records a site's blocking level; the list of "off" sites is saved to disk.
    pub fn remember(&mut self, site: String, level: u8) {
        let was_off = self.modes.get(&site) == Some(&MODE_OFF);
        self.modes.insert(site, level);
        if was_off != (level == MODE_OFF) {
            let mut off: Vec<&String> = self.modes.iter().filter(|(_, l)| **l == MODE_OFF).map(|(h, _)| h).collect();
            off.sort();
            if let Ok(s) = serde_json::to_string(&off) {
                let _ = std::fs::write(&self.sites_path, s);
            }
        }
    }

    pub fn release_bridge_for(&mut self, hwnd: HWND) {
        if self.bridge_parent == hwnd {
            self.close_bridge();
        }
    }

    pub fn close_bridge(&mut self) {
        if let Some(v) = self.bridge.take() {
            unsafe {
                let _ = v.controller.Close();
            }
        }
        self.bridge_loaded = false;
        self.bridge_creating = false;
        self.bridge_parent = HWND::default();
    }
}

impl App {
    /// Called with the first view the engine creates: installs the extension if needed.
    pub fn blocker_on_first_view(&mut self, webview: &ICoreWebView2) {
        if self.blocker.state == State::Ready {
            self.verify_blocker(webview);
            return;
        }
        if self.blocker.state != State::NeedsInstall {
            return;
        }
        let Some(dir) = self.blocker.dir.clone() else { return };
        self.blocker.state = State::Installing;
        log!("blocker: installing uBlock Origin Lite {} from {}", self.blocker.version, dir.display());
        let profile = unsafe { webview.cast::<ICoreWebView2_13>().and_then(|w| w.Profile()).and_then(|p| p.cast::<ICoreWebView2Profile7>()) };
        let Ok(profile) = profile else {
            log!("blocker: profile does not support extensions");
            self.blocker.state = State::Disabled;
            self.flush_all_pending();
            return;
        };
        let path = HSTRING::from(dir.as_os_str());
        let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(|r, ext| {
            let mut ext_id = String::new();
            if let Some(e) = &ext {
                let mut id = windows::core::PWSTR::null();
                unsafe {
                    let _ = e.Id(&mut id);
                    ext_id = id.to_string().unwrap_or_default();
                    windows::Win32::System::Com::CoTaskMemFree(Some(id.0 as *const _));
                }
            }
            let ok = r.is_ok() && !ext_id.is_empty();
            if let Err(e) = &r {
                log!("blocker: install failed: {e}");
            }
            dispatch(move |app| app.on_blocker_installed(ok, ext_id));
            Ok(())
        }));
        if let Err(e) = unsafe { profile.AddBrowserExtension(&path, &handler) } {
            log!("blocker: install call failed: {e}");
            self.on_blocker_installed(false, String::new());
        }
    }

    /// Checks that the extension the marker says is installed really is loaded and on.
    fn verify_blocker(&mut self, webview: &ICoreWebView2) {
        let profile = unsafe { webview.cast::<ICoreWebView2_13>().and_then(|w| w.Profile()).and_then(|p| p.cast::<ICoreWebView2Profile7>()) };
        let Ok(profile) = profile else { return };
        let webview = webview.clone();
        let want = self.blocker.ext_id.clone();
        let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |r, list| {
            let mut found = None;
            if let (Ok(()), Some(list)) = (r, list) {
                let mut n = 0u32;
                unsafe {
                    let _ = list.Count(&mut n);
                    for i in 0..n {
                        let Ok(ext) = list.GetValueAtIndex(i) else { continue };
                        let mut id = windows::core::PWSTR::null();
                        let mut on = windows::core::BOOL(0);
                        let _ = ext.Id(&mut id);
                        let _ = ext.IsEnabled(&mut on);
                        let id_s = id.to_string().unwrap_or_default();
                        windows::Win32::System::Com::CoTaskMemFree(Some(id.0 as *const _));
                        if id_s == want {
                            if !on.as_bool() {
                                let _ = ext.Enable(true, &webview2_com::BrowserExtensionEnableCompletedHandler::create(Box::new(|_| Ok(()))));
                            }
                            found = Some(ext);
                        }
                    }
                }
            }
            if found.is_none() {
                log!("blocker: extension missing from engine, reinstalling");
                dispatch(move |app| {
                    app.blocker.state = State::NeedsInstall;
                    app.blocker_on_first_view(&webview);
                });
            }
            Ok(())
        }));
        unsafe {
            let _ = profile.GetBrowserExtensions(&handler);
        }
    }

    /// Private windows use a separate throwaway profile: the blocker is added to it
    /// the first time one opens (and again after all private windows have closed).
    pub fn blocker_on_private_view(&mut self, webview: &ICoreWebView2) {
        if self.private_blocker != PrivateBlocker::NotStarted {
            return;
        }
        let Some(dir) = self.blocker.dir.clone().filter(|_| self.blocker.state != State::Disabled) else {
            self.private_blocker = PrivateBlocker::Done;
            return;
        };
        let profile = unsafe { webview.cast::<ICoreWebView2_13>().and_then(|w| w.Profile()).and_then(|p| p.cast::<ICoreWebView2Profile7>()) };
        let Ok(profile) = profile else {
            self.private_blocker = PrivateBlocker::Done;
            return;
        };
        self.private_blocker = PrivateBlocker::Installing;
        let path = HSTRING::from(dir.as_os_str());
        let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(|r, _| {
            match &r {
                Ok(()) => log!("blocker: added to private profile"),
                Err(e) => log!("blocker: private profile install failed: {e}"),
            }
            dispatch(|app| {
                if app.private_blocker == PrivateBlocker::Installing {
                    app.private_blocker = PrivateBlocker::Done;
                }
                app.flush_all_pending();
            });
            Ok(())
        }));
        if let Err(e) = unsafe { profile.AddBrowserExtension(&path, &handler) } {
            log!("blocker: private install call failed: {e}");
            self.private_blocker = PrivateBlocker::Done;
        }
    }

    pub fn private_blocker_ready(&self) -> bool {
        self.private_blocker == PrivateBlocker::Done
    }

    fn on_blocker_installed(&mut self, ok: bool, ext_id: String) {
        if ok {
            log!("blocker: installed as {ext_id}");
            self.blocker.ext_id = ext_id;
            self.blocker.write_marker();
            self.blocker.state = State::Ready;
        } else {
            self.blocker.state = State::Disabled;
        }
        self.flush_all_pending();
    }

    fn active_site(&self, wi: usize) -> Option<String> {
        let w = self.windows.get(wi)?;
        site_of(&w.tabs.get(w.active)?.url)
    }

    pub fn shield_off(&self, wi: usize) -> bool {
        // Private windows always block (their own copy of the blocker); a site
        // allowed in normal windows doesn't apply there.
        if self.windows.get(wi).is_some_and(|w| w.private) {
            return self.blocker.state == State::Disabled;
        }
        self.blocker.state == State::Disabled
            || self.active_site(wi).and_then(|s| self.blocker.modes.get(&s).copied()) == Some(MODE_OFF)
    }

    pub fn shield_glyph(&self, wi: usize) -> char {
        let _ = wi;
        glyph::SHIELD
    }

    /// Learns the blocking mode of the active site so the shield icon is right.
    pub fn refresh_shield(&mut self, wi: usize) {
        if self.windows.get(wi).is_some_and(|w| w.private) {
            return;
        }
        let Some(site) = self.active_site(wi) else { return };
        if self.blocker.modes.contains_key(&site) || self.blocker.state != State::Ready {
            return;
        }
        // Only ask once a bridge exists (don't spin one up just for the icon).
        if self.blocker.bridge.is_none() {
            return;
        }
        let req = serde_json::json!({ "what": "getFilteringMode", "hostname": site }).to_string();
        self.bridge_call(req, move |app, v| {
            if let Some(level) = v.and_then(|v| v.as_u64()) {
                app.blocker.remember(site, level as u8);
                app.invalidate_all();
            }
        });
    }

    pub fn shield_clicked(&mut self, wi: usize) {
        let hwnd = self.windows[wi].hwnd;
        let site = self.active_site(wi);
        if self.blocker.state != State::Ready {
            let text = if self.blocker.state == State::Disabled {
                "Ad blocker unavailable (extension files not found)"
            } else {
                "Ad blocker is starting..."
            };
            self.show_shield_menu(wi, hwnd, None, text.into());
            return;
        }
        let Some(site) = site else {
            self.show_shield_menu(wi, hwnd, None, "Ad blocker: no website open".into());
            return;
        };
        // Private windows have their own copy of the blocker, which always blocks; a
        // site allowed here would also be written down, which private browsing mustn't do.
        if self.windows[wi].private {
            self.show_shield_menu(wi, hwnd, None, format!("Blocking ads and trackers on {site} (always on in private windows)"));
            return;
        }
        let req = serde_json::json!({ "what": "getFilteringMode", "hostname": site }).to_string();
        self.bridge_call(req, move |app, v| {
            let level = v.and_then(|v| v.as_u64()).map(|l| l as u8);
            if let Some(l) = level {
                app.blocker.remember(site.clone(), l);
            }
            if let Some(wi) = app.window_index(hwnd) {
                let label = match level {
                    Some(MODE_OFF) => format!("Ads are allowed on {site}"),
                    Some(_) => format!("Blocking ads and trackers on {site}"),
                    None => "Ad blocker didn't respond".to_string(),
                };
                app.show_shield_menu(wi, hwnd, level.map(|l| (site, l)), label);
                app.invalidate_all();
            }
        });
    }

    fn show_shield_menu(&mut self, wi: usize, hwnd: HWND, site: Option<(String, u8)>, label: String) {
        let w = &self.windows[wi];
        let r = w.layout.shield;
        let s = w.layout.scale;
        let mut pt = windows::Win32::Foundation::POINT { x: (r.l * s) as i32, y: ((r.b + 2.0) * s) as i32 };
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut pt);
        }
        let mut items = vec![MenuItem { enabled: false, ..MenuItem::new(1, &label) }, MenuItem::separator()];
        if let Some((host, level)) = &site {
            if *level == MODE_OFF {
                items.push(MenuItem::new(2, &format!("Turn blocking back on for {host}")));
            } else {
                items.push(MenuItem::new(3, &format!("Allow ads on {host}")));
            }
        }
        items.push(MenuItem::new(4, "Ad blocker settings"));
        let host = site.map(|(h, _)| h);
        after(move || {
            let choice = popup_menu(hwnd, &items, pt.x, pt.y);
            log!("blocker: shield menu choice {choice}");
            dispatch(move |app| {
                let Some(wi) = app.window_index(hwnd) else { return };
                match (choice, host) {
                    (2, Some(h)) => app.set_site_blocking(wi, h, true),
                    (3, Some(h)) => app.set_site_blocking(wi, h, false),
                    (4, _) => app.open_blocker_settings(wi),
                    _ => {}
                }
            });
        });
    }

    fn set_site_blocking(&mut self, wi: usize, site: String, on: bool) {
        let hwnd = self.windows[wi].hwnd;
        // "Optimal" (2) is uBlock Origin Lite's default; 0 turns filtering off.
        let level = if on { 2 } else { MODE_OFF };
        let req = serde_json::json!({ "what": "setFilteringMode", "hostname": site, "level": level }).to_string();
        // No site name in the log: it would record where the user browses.
        log!("blocker: set a site to level {level}");
        self.bridge_call(req, move |app, v| {
            log!("blocker: set reply {v:?}");
            // Only record what the blocker confirmed: if it didn't answer, nothing changed.
            let Some(level) = v.and_then(|v| v.as_u64()).map(|l| l as u8) else {
                app.invalidate_all();
                return;
            };
            app.blocker.remember(site, level);
            if let Some(wi) = app.window_index(hwnd) {
                app.reload_or_stop(wi);
            }
            app.invalidate_all();
        });
    }

    pub fn open_blocker_settings(&mut self, wi: usize) {
        let url = format!("chrome-extension://{}/dashboard.html", self.blocker.ext_id);
        self.navigate(wi, url, false, true);
    }

    /// Sends `request` to the extension's background worker; `callback` gets the reply.
    fn bridge_call(&mut self, request: String, callback: impl FnOnce(&mut App, Option<serde_json::Value>) + 'static) {
        let id = self.blocker.next_call;
        self.blocker.next_call += 1;
        self.blocker.calls.push(Call { id, request, callback: Box::new(callback), started: None });
        self.blocker.bridge_idle_since = None;
        self.ensure_bridge();
        self.pump_bridge();
    }

    fn ensure_bridge(&mut self) {
        if self.blocker.bridge.is_some() || self.blocker.bridge_creating {
            return;
        }
        let (Some(env), Some(w)) = (self.env.clone(), self.windows.first()) else { return };
        let parent = w.hwnd;
        self.blocker.bridge_creating = true;
        self.blocker.bridge_parent = parent;
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |r, controller| {
            dispatch(move |app| app.on_bridge_created(r.is_ok(), controller));
            Ok(())
        }));
        if unsafe { env.CreateCoreWebView2Controller(parent, &handler) }.is_err() {
            self.blocker.bridge_creating = false;
        }
    }

    fn on_bridge_created(&mut self, ok: bool, controller: Option<ICoreWebView2Controller>) {
        self.blocker.bridge_creating = false;
        let (true, Some(controller)) = (ok, controller) else {
            self.fail_bridge_calls();
            return;
        };
        let Ok(webview) = (unsafe { controller.CoreWebView2() }) else { return };
        unsafe {
            let _ = controller.SetIsVisible(false);
            let _ = controller.SetBounds(RECT::default());
            let mut token = 0i64;
            let _ = webview.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(|_, args: Option<ICoreWebView2NavigationCompletedEventArgs>| {
                    let mut ok = windows::core::BOOL(0);
                    let mut status = COREWEBVIEW2_WEB_ERROR_STATUS(0);
                    if let Some(a) = &args {
                        let _ = a.IsSuccess(&mut ok);
                        let _ = a.WebErrorStatus(&mut status);
                    }
                    if !ok.as_bool() {
                        log!("blocker: bridge page failed to load ({})", status.0);
                    }
                    dispatch(|app| {
                        app.blocker.bridge_loaded = true;
                        app.pump_bridge();
                    });
                    Ok(())
                })),
                &mut token,
            );
            let url = HSTRING::from(format!("chrome-extension://{}/popup.html", self.blocker.ext_id));
            let _ = webview.Navigate(&url);
        }
        self.blocker.bridge = Some(View { controller, webview });
    }

    fn fail_bridge_calls(&mut self) {
        let calls = std::mem::take(&mut self.blocker.calls);
        for c in calls {
            (c.callback)(self, None);
        }
    }

    /// Starts queued calls and polls for their results.
    fn pump_bridge(&mut self) {
        if !self.blocker.bridge_loaded {
            return;
        }
        let Some(bridge) = &self.blocker.bridge else { return };
        let webview = bridge.webview.clone();
        for call in &mut self.blocker.calls {
            if call.started.is_none() {
                call.started = Some(Instant::now());
                let js = format!(
                    "(() => {{ const R = (window.__flint = window.__flint || {{}}); \
                     chrome.runtime.sendMessage({req}).then(v => R[{id}] = JSON.stringify({{ ok: v === undefined ? null : v }}), \
                     e => R[{id}] = JSON.stringify({{ error: String(e) }})); return 1; }})()",
                    req = call.request,
                    id = call.id
                );
                unsafe {
                    let _ = webview.ExecuteScript(
                        &HSTRING::from(js),
                        &ExecuteScriptCompletedHandler::create(Box::new(|r, v: String| {
                            if r.is_err() || v != "1" {
                                log!("blocker: bridge send failed: {:?} {v}", r.err());
                            }
                            Ok(())
                        })),
                    );
                }
            }
        }
        if !self.blocker.calls.is_empty() && !self.blocker.polling {
            self.blocker.polling = true;
            unsafe { SetTimer(Some(self.msg_hwnd), TIMER_BRIDGE, 40, None) };
        }
    }

    pub fn poll_bridge(&mut self) {
        // Close an idle bridge after a minute to free its memory.
        if self.blocker.calls.is_empty() {
            match self.blocker.bridge_idle_since {
                None => self.blocker.bridge_idle_since = Some(Instant::now()),
                Some(t) if t.elapsed().as_secs() > 60 => {
                    self.blocker.close_bridge();
                    self.blocker.polling = false;
                    unsafe {
                        let _ = KillTimer(Some(self.msg_hwnd), TIMER_BRIDGE);
                    }
                }
                _ => {}
            }
            return;
        }
        let Some(bridge) = &self.blocker.bridge else {
            // The bridge went away (its window closed) and none is on its way: answer
            // the waiting calls with "no reply" rather than polling for them forever.
            if !self.blocker.bridge_creating {
                let ids: Vec<u64> = self.blocker.calls.iter().map(|c| c.id).collect();
                for id in ids {
                    self.finish_bridge_call(id, None);
                }
            }
            return;
        };
        if !self.blocker.bridge_loaded {
            return;
        }
        let webview = bridge.webview.clone();
        let ids: Vec<u64> = self.blocker.calls.iter().filter(|c| c.started.is_some()).map(|c| c.id).collect();
        for id in ids {
            let js = format!("(window.__flint || {{}})[{id}] || null");
            unsafe {
                let _ = webview.ExecuteScript(
                    &HSTRING::from(js),
                    &ExecuteScriptCompletedHandler::create(Box::new(move |r, result: String| {
                        if std::env::var_os("FLINT_DEBUG_BRIDGE").is_some() {
                            log!("blocker: poll {id} -> {:?} {result}", r.as_ref().err());
                        }
                        if r.is_ok() && result != "null" {
                            dispatch(move |app| app.on_bridge_result(id, result));
                        }
                        Ok(())
                    })),
                );
            }
        }
        // Give up on calls that take too long.
        let expired: Vec<u64> = self
            .blocker
            .calls
            .iter()
            .filter(|c| c.started.is_some_and(|t| t.elapsed().as_secs() > 3))
            .map(|c| c.id)
            .collect();
        for id in expired {
            log!("blocker: bridge call {id} timed out");
            self.finish_bridge_call(id, None);
        }
    }

    fn on_bridge_result(&mut self, id: u64, raw: String) {
        // ExecuteScript returns JSON; our value is itself a JSON string.
        let inner: Option<String> = serde_json::from_str(&raw).ok();
        let value: Option<serde_json::Value> = inner.and_then(|s| serde_json::from_str(&s).ok());
        let result = value.and_then(|v| {
            if let Some(e) = v.get("error") {
                log!("blocker: bridge error: {e}");
                None
            } else {
                v.get("ok").cloned()
            }
        });
        self.finish_bridge_call(id, result);
    }

    fn finish_bridge_call(&mut self, id: u64, value: Option<serde_json::Value>) {
        let Some(pos) = self.blocker.calls.iter().position(|c| c.id == id) else { return };
        let call = self.blocker.calls.remove(pos);
        if let Some(bridge) = &self.blocker.bridge {
            let js = HSTRING::from(format!("delete (window.__flint || {{}})[{id}]"));
            unsafe {
                let _ = bridge
                    .webview
                    .ExecuteScript(&js, &ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(()))));
            }
        }
        (call.callback)(self, value);
    }
}
