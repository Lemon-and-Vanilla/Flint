//! Tabs: each one owns (at most) one WebView2 controller. A tab without a
//! controller is "unloaded": it keeps its URL and title and loads when shown.

use std::time::{Duration, Instant};

use webview2_com::{
    AcceleratorKeyPressedEventHandler, ContainsFullScreenElementChangedEventHandler,
    CreateCoreWebView2ControllerCompletedHandler, DocumentTitleChangedEventHandler, FaviconChangedEventHandler,
    FocusChangedEventHandler, GetFaviconCompletedHandler, HistoryChangedEventHandler,
    IsDocumentPlayingAudioChangedEventHandler, Microsoft::Web::WebView2::Win32::*, NavigationCompletedEventHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler, ProcessFailedEventHandler,
    SourceChangedEventHandler, TrySuspendCompletedHandler, WebMessageReceivedEventHandler,
    WindowCloseRequestedEventHandler, take_pwstr,
};
use windows::{
    Win32::{
        Foundation::POINT,
        Graphics::{Direct2D::ID2D1Bitmap, Imaging::IWICBitmapSource},
        System::Com::IStream,
        UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT},
    },
    core::{BOOL, HSTRING, Interface, PWSTR},
};

use crate::{
    app::{App, ClosedTab, dispatch},
    log,
    shortcuts,
    theme::Theme,
    util::{host_of, is_blank, is_web_url},
};

pub struct View {
    pub controller: ICoreWebView2Controller,
    pub webview: ICoreWebView2,
}

pub struct Tab {
    pub id: u64,
    pub url: String,
    pub title: String,
    /// The "Add to Flint" bar, on Chrome Web Store extension pages.
    pub store_offer: Option<crate::ext_ui::StoreOffer>,
    pub pinned: bool,
    pub loading: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub audible: bool,
    pub muted: bool,
    pub favicon: Option<IWICBitmapSource>,
    pub favicon_bmp: Option<(u64, ID2D1Bitmap)>,
    pub view: Option<View>,
    pub creating: bool,
    /// Navigate here once the view exists and the ad blocker is ready.
    pub pending_nav: Option<String>,
    pub new_window: Option<(ICoreWebView2NewWindowRequestedEventArgs, ICoreWebView2Deferral)>,
    pub hidden_since: Option<Instant>,
    pub suspended: bool,
    pub typed_nav: bool,
    /// Text typed into the address bar but not yet submitted.
    pub draft: Option<String>,
    pub crashed: bool,
    /// When Flint last reloaded this tab after its page crashed (to stop a crash loop).
    pub crash_reloaded: Option<Instant>,
    /// "Restart this tab?" is on screen, or was last answered "No" at this time.
    pub restart_asking: bool,
    pub restart_declined: Option<Instant>,
    /// The page has a login form (the password helper reported one).
    pub pw_form: bool,
    pub pw_signup: bool,
    /// A username typed on the first step of a two-step sign-in: (origin, name, when).
    pub pw_username: Option<(String, String, Instant)>,
    /// The last password Flint generated for this tab (saved without asking when submitted).
    pub pw_generated: Option<String>,
    /// "Save password?" waiting for an answer.
    pub pw_prompt: Option<crate::passwords_ui::PwPrompt>,
}

impl Tab {
    pub fn new(id: u64, url: &str) -> Tab {
        Tab {
            id,
            url: url.to_string(),
            title: String::new(),
            store_offer: None,
            pinned: false,
            loading: false,
            can_back: false,
            can_forward: false,
            audible: false,
            muted: false,
            favicon: None,
            favicon_bmp: None,
            view: None,
            creating: false,
            pending_nav: if is_blank(url) { None } else { Some(url.to_string()) },
            new_window: None,
            hidden_since: Some(Instant::now()),
            suspended: false,
            typed_nav: false,
            draft: None,
            crashed: false,
            crash_reloaded: None,
            restart_asking: false,
            restart_declined: None,
            pw_form: false,
            pw_signup: false,
            pw_username: None,
            pw_generated: None,
            pw_prompt: None,
        }
    }

    pub fn display_title(&self) -> String {
        if !self.title.is_empty() {
            self.title.clone()
        } else if let Some(t) = crate::internal::title_of(&self.url) {
            t.into()
        } else if is_blank(&self.url) {
            "New tab".into()
        } else {
            crate::util::strip_scheme(&self.url).to_string()
        }
    }

    pub fn close_view(&mut self) {
        if let Some(view) = self.view.take() {
            unsafe {
                let _ = view.controller.Close();
            }
        }
        if let Some((_, deferral)) = self.new_window.take() {
            unsafe {
                let _ = deferral.Complete();
            }
        }
        self.creating = false;
        self.loading = false;
        self.suspended = false;
        self.audible = false;
        if !is_blank(&self.url) {
            self.pending_nav = Some(self.url.clone());
        }
    }

    pub fn set_visible(&mut self, visible: bool) {
        let Some(view) = &self.view else {
            self.hidden_since = if visible { None } else { Some(Instant::now()) };
            return;
        };
        unsafe {
            if visible {
                if self.suspended {
                    if let Ok(wv3) = view.webview.cast::<ICoreWebView2_3>() {
                        let _ = wv3.Resume();
                    }
                    self.suspended = false;
                }
                let _ = view.controller.SetIsVisible(true);
                if let Ok(wv19) = view.webview.cast::<ICoreWebView2_19>() {
                    let _ = wv19.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
                }
                self.hidden_since = None;
            } else {
                let _ = view.controller.SetIsVisible(false);
                if let Ok(wv19) = view.webview.cast::<ICoreWebView2_19>() {
                    let _ = wv19.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
                }
                self.hidden_since = Some(Instant::now());
            }
        }
    }

    pub fn try_suspend(&mut self) {
        let Some(view) = &self.view else { return };
        let id = self.id;
        unsafe {
            if let Ok(wv3) = view.webview.cast::<ICoreWebView2_3>() {
                let _ = wv3.TrySuspend(&TrySuspendCompletedHandler::create(Box::new(move |r, ok| {
                    let ok = r.is_ok() && ok;
                    dispatch(move |app| {
                        if let Some(t) = app.tab_mut(id) {
                            t.suspended = ok;
                        }
                    });
                    Ok(())
                })));
            }
        }
    }

    pub fn apply_theme(&self, theme: &Theme) {
        if let Some(view) = &self.view {
            set_background(&view.controller, theme);
            set_color_scheme(&view.webview, theme);
        }
    }
}

/// Pages (and Flint's own) follow Flint's light / dark choice.
fn set_color_scheme(webview: &ICoreWebView2, theme: &Theme) {
    unsafe {
        if let Ok(profile) = webview.cast::<ICoreWebView2_13>().and_then(|w| w.Profile()) {
            let _ = profile.SetPreferredColorScheme(COREWEBVIEW2_PREFERRED_COLOR_SCHEME(theme.scheme));
        }
    }
}

fn set_background(controller: &ICoreWebView2Controller, theme: &Theme) {
    let (r, g, b) = if theme.dark { theme.toolbar.to_u8() } else { (255, 255, 255) };
    unsafe {
        if let Ok(c2) = controller.cast::<ICoreWebView2Controller2>() {
            let _ = c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: r, G: g, B: b });
        }
    }
}

pub fn read_string(f: impl FnOnce(&mut PWSTR) -> windows::core::Result<()>) -> String {
    let mut p = PWSTR::null();
    if f(&mut p).is_ok() { take_pwstr(p) } else { String::new() }
}

/// The URL of the document a view is showing right now. `Tab::url` runs ahead of it
/// while a navigation is starting, so anything that trusts the site uses this.
pub fn shown_url(view: &crate::tab::View) -> String {
    read_string(|p| unsafe { view.webview.Source(p) })
}

impl App {
    /// Adds a tab to window `wi` at `at` (default: end) and returns its id.
    pub fn add_tab(&mut self, wi: usize, url: &str, at: Option<usize>, activate: bool) -> u64 {
        let id = self.new_id();
        let tab = Tab::new(id, url);
        let w = &mut self.windows[wi];
        let pinned_count = w.tabs.iter().filter(|t| t.pinned).count();
        let at = at.unwrap_or(w.tabs.len()).clamp(pinned_count, w.tabs.len());
        w.tabs.insert(at, tab);
        if at <= w.active && w.tabs.len() > 1 {
            w.active += 1;
        }
        if activate {
            self.activate_tab(wi, at);
        } else if self.env.is_some() {
            self.ensure_view(wi, at);
        }
        self.layout(wi);
        self.mark_session_dirty();
        id
    }

    pub fn new_tab(&mut self, wi: usize) {
        let n = self.windows[wi].tabs.len();
        self.add_tab(wi, "about:blank", Some(n), true);
        self.focus_omnibox(wi, true);
    }

    pub fn activate_tab(&mut self, wi: usize, ti: usize) {
        let w = &mut self.windows[wi];
        if ti >= w.tabs.len() {
            return;
        }
        let prev = w.active;
        if prev != ti && prev < w.tabs.len() {
            // Keep the page's typed-but-unsent address text with its tab.
            w.tabs[prev].set_visible(false);
        }
        w.active = ti;
        w.tabs[ti].set_visible(true);
        if w.tabs[ti].crashed {
            w.tabs[ti].crashed = false;
            if let Some(v) = &w.tabs[ti].view {
                unsafe {
                    let _ = v.webview.Reload();
                }
            }
        }
        self.ensure_view(wi, ti);
        self.hide_suggestions(wi);
        self.sync_omnibox(wi);
        self.windows[wi].update_title();
        self.layout(wi);
        self.reveal_active_tab(wi);
        self.windows[wi].invalidate();
        let blank = is_blank(&self.windows[wi].tabs[ti].url);
        if blank {
            self.focus_omnibox(wi, true);
        } else {
            let w = &mut self.windows[wi];
            w.omnibox.focused = false;
            w.omnibox_had_focus = false;
            if w.tabs[ti].view.is_some() {
                self.focus_page(wi);
            } else {
                // The page is still being created; it takes focus once ready.
                unsafe {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(w.hwnd));
                }
            }
        }
        self.mark_session_dirty();
    }

    pub fn close_tab(&mut self, wi: usize, ti: usize) {
        if ti >= self.windows[wi].tabs.len() {
            return;
        }
        let hwnd = self.windows[wi].hwnd;
        let mut tab = self.windows[wi].tabs.remove(ti);
        if !is_blank(&tab.url) && !self.windows[wi].private {
            let seq = self.new_id();
            self.closed_tabs.push(ClosedTab { url: tab.url.clone(), title: tab.title.clone(), window: hwnd, index: ti, seq });
            if self.closed_tabs.len() > 25 {
                self.closed_tabs.remove(0);
            }
        }
        tab.close_view();
        if self.windows[wi].tabs.is_empty() {
            self.on_window_closed(wi);
            return;
        }
        let w = &mut self.windows[wi];
        let new_active = if ti < w.active {
            w.active - 1
        } else if ti == w.active {
            ti.min(w.tabs.len() - 1)
        } else {
            w.active
        };
        // Force activation of the new active tab.
        w.active = usize::MAX;
        self.activate_tab_fresh(wi, new_active);
        self.set_loading_spinner();
    }

    /// Takes tab `ti` out of window `wi` (to move it to another window) without
    /// closing its page. The window must keep at least one other tab.
    pub fn take_tab(&mut self, wi: usize, ti: usize) -> Tab {
        let w = &mut self.windows[wi];
        let mut tab = w.tabs.remove(ti);
        tab.set_visible(false);
        if w.bar.as_ref().is_some_and(|b| b.tab == Some(tab.id)) {
            w.bar = None;
        }
        w.hover = crate::window::Hit::None;
        let new_active = if ti < w.active {
            w.active - 1
        } else if ti == w.active {
            ti.min(w.tabs.len().saturating_sub(1))
        } else {
            w.active
        };
        if ti == w.active {
            w.active = usize::MAX;
            self.activate_tab_fresh(wi, new_active);
        } else {
            w.active = new_active;
            self.layout(wi);
            self.windows[wi].update_title();
        }
        self.mark_session_dirty();
        tab
    }

    pub(crate) fn activate_tab_fresh(&mut self, wi: usize, ti: usize) {
        self.windows[wi].active = ti;
        self.activate_tab(wi, ti);
    }

    pub fn close_tab_by_id(&mut self, id: u64) {
        if let Some((wi, ti)) = self.find_tab(id) {
            self.close_tab(wi, ti);
        }
    }

    /// Ctrl+Shift+T: brings back whatever was closed last, a tab or a whole window.
    pub fn reopen_closed_tab(&mut self, wi: usize) {
        let last_tab = self.closed_tabs.last().map_or(0, |t| t.seq);
        let last_window = self.closed_windows.last().map_or(0, |w| w.seq);
        if last_window > last_tab {
            if let Some(closed) = self.closed_windows.pop() {
                self.open_saved_window(closed.window);
            }
            return;
        }
        let Some(closed) = self.closed_tabs.pop() else { return };
        let target = self.window_index(closed.window).unwrap_or(wi);
        let id = self.add_tab(target, &closed.url, Some(closed.index), true);
        if let Some(t) = self.tab_mut(id) {
            t.title = closed.title;
        }
        if target != wi {
            crate::window::bring_to_front(self.windows[target].hwnd);
        }
    }

    /// Throws away the tab's page engine and starts a fresh one on the same page.
    /// Recovers a tab that stopped reacting, even to Reload.
    pub fn restart_tab(&mut self, wi: usize, ti: usize) {
        let Some(tab) = self.windows[wi].tabs.get_mut(ti) else { return };
        log!("restarting tab {}", tab.id);
        tab.close_view();
        tab.restart_declined = None;
        if self.windows[wi].active == ti {
            // Shown again from scratch: a new view is created and loads the page.
            self.windows[wi].active = usize::MAX;
            self.activate_tab_fresh(wi, ti);
        }
        self.set_loading_spinner();
        self.windows[wi].invalidate();
    }

    /// The engine says the page in tab `id` stopped reacting to input: offer a restart
    /// (only for the tab on screen, once at a time, and not again soon after a "No").
    fn offer_restart(&mut self, id: u64) {
        let Some((wi, ti)) = self.find_tab(id) else { return };
        if self.windows[wi].active != ti {
            return;
        }
        let hwnd = self.windows[wi].hwnd;
        let tab = &mut self.windows[wi].tabs[ti];
        if tab.restart_asking || tab.restart_declined.is_some_and(|t| t.elapsed().as_secs() < 60) {
            return;
        }
        tab.restart_asking = true;
        let site = host_of(&tab.url).unwrap_or_else(|| "This page".into());
        let text = HSTRING::from(format!(
            "{site} isn't responding.\n\nRestart this tab? The page loads again from scratch; \
             anything typed into it that wasn't sent may be lost."
        ));
        crate::app::after(move || {
            use windows::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONWARNING, MB_YESNO, MessageBoxW};
            let yes = unsafe { MessageBoxW(Some(hwnd), &text, &HSTRING::from("Page not responding"), MB_YESNO | MB_ICONWARNING) } == IDYES;
            dispatch(move |app| {
                let Some((wi, ti)) = app.find_tab(id) else { return };
                let tab = &mut app.windows[wi].tabs[ti];
                tab.restart_asking = false;
                if yes {
                    app.restart_tab(wi, ti);
                } else {
                    tab.restart_declined = Some(Instant::now());
                }
            });
        });
    }

    pub fn duplicate_tab(&mut self, wi: usize, ti: usize) {
        let url = self.windows[wi].tabs[ti].url.clone();
        self.add_tab(wi, &url, Some(ti + 1), true);
    }

    pub fn toggle_pin(&mut self, wi: usize, ti: usize) {
        let w = &mut self.windows[wi];
        let active_id = w.tabs.get(w.active).map(|t| t.id);
        let mut tab = w.tabs.remove(ti);
        tab.pinned = !tab.pinned;
        let pinned_count = w.tabs.iter().filter(|t| t.pinned).count();
        // Pinning puts the tab last among the pinned; unpinning, first among the rest.
        w.tabs.insert(pinned_count, tab);
        if let Some(id) = active_id {
            w.active = w.tabs.iter().position(|t| t.id == id).unwrap_or(0);
        }
        self.layout(wi);
        self.reveal_active_tab(wi);
        self.windows[wi].invalidate();
        self.mark_session_dirty();
    }

    pub fn toggle_mute(&mut self, wi: usize, ti: usize) {
        let tab = &mut self.windows[wi].tabs[ti];
        tab.muted = !tab.muted;
        if let Some(v) = &tab.view {
            unsafe {
                if let Ok(wv8) = v.webview.cast::<ICoreWebView2_8>() {
                    let _ = wv8.SetIsMuted(tab.muted);
                }
            }
        }
        self.windows[wi].invalidate();
    }

    pub fn close_other_tabs(&mut self, wi: usize, keep: usize) {
        let keep_id = self.windows[wi].tabs[keep].id;
        let ids: Vec<u64> =
            self.windows[wi].tabs.iter().filter(|t| t.id != keep_id && !t.pinned).map(|t| t.id).collect();
        for id in ids {
            self.close_tab_by_id(id);
        }
    }

    /// Creates the tab's engine view if it doesn't have one yet.
    pub fn ensure_view(&mut self, wi: usize, ti: usize) {
        let Some(env) = self.env.clone() else { return };
        let hwnd = self.windows[wi].hwnd;
        let tab = &mut self.windows[wi].tabs[ti];
        if tab.view.is_some() || tab.creating {
            return;
        }
        tab.creating = true;
        let id = tab.id;
        let private = self.windows[wi].private;
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |result, controller| {
            dispatch(move |app| app.on_controller_created(id, result, controller));
            Ok(())
        }));
        let r = unsafe {
            if private {
                // InPrivate: a throwaway profile that keeps no cookies, cache or history.
                env.cast::<ICoreWebView2Environment10>().and_then(|env10| {
                    let options = env10.CreateCoreWebView2ControllerOptions()?;
                    options.SetIsInPrivateModeEnabled(true)?;
                    env10.CreateCoreWebView2ControllerWithOptions(hwnd, &options, &handler)
                })
            } else {
                env.CreateCoreWebView2Controller(hwnd, &handler)
            }
        };
        if let Err(e) = r {
            let tab = &mut self.windows[wi].tabs[ti];
            log!("create view failed: {e}");
            tab.creating = false;
        }
    }

    fn on_controller_created(
        &mut self,
        id: u64,
        result: windows::core::Result<()>,
        controller: Option<ICoreWebView2Controller>,
    ) {
        let controller = match (result, controller) {
            (Ok(()), Some(c)) => c,
            (r, _) => {
                log!("view creation failed for tab {id}: {r:?}");
                if let Some(t) = self.tab_mut(id) {
                    t.creating = false;
                }
                return;
            }
        };
        let Some((wi, ti)) = self.find_tab(id) else {
            unsafe {
                let _ = controller.Close();
            }
            return;
        };
        // The tab may have been dragged to another window while its page was being made.
        unsafe {
            let parent = self.windows[wi].hwnd;
            let mut now = windows::Win32::Foundation::HWND::default();
            if controller.ParentWindow(&mut now).is_ok() && now != parent {
                let _ = controller.SetParentWindow(parent);
            }
        }
        if !self.marks.iter().any(|(k, _)| *k == "first_tab_ready") {
            self.marks.push(("first_tab_ready", crate::app::ms_since_start()));
        }
        let webview = match unsafe { controller.CoreWebView2() } {
            Ok(w) => w,
            Err(e) => {
                log!("CoreWebView2 failed: {e}");
                unsafe {
                    let _ = controller.Close();
                }
                // Let the tab try again the next time it's shown.
                self.windows[wi].tabs[ti].creating = false;
                return;
            }
        };
        let is_active = self.windows[wi].active == ti;
        let private = self.windows[wi].private;
        configure_view(&controller, &webview, &self.theme);
        if let Err(e) = attach_events(id, &controller, &webview) {
            log!("attach events failed: {e}");
        }
        if let Some(env) = self.env.clone() {
            if let Err(e) = crate::internal::attach(&webview, env, self.data_dir.clone()) {
                log!("internal pages: attach failed: {e}");
            }
        }
        unsafe {
            let _ = controller.SetBounds(self.windows[wi].layout.content.to_px(self.windows[wi].layout.scale));
            let _ = controller.SetIsVisible(is_active);
            if let Ok(wv19) = webview.cast::<ICoreWebView2_19>() {
                if !is_active {
                    let _ = wv19.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
                }
            }
        }
        let tab = &mut self.windows[wi].tabs[ti];
        tab.creating = false;
        tab.view = Some(View { controller, webview: webview.clone() });
        if tab.muted {
            unsafe {
                if let Ok(wv8) = webview.cast::<ICoreWebView2_8>() {
                    let _ = wv8.SetIsMuted(true);
                }
            }
        }

        if let Some((args, deferral)) = tab.new_window.take() {
            unsafe {
                let _ = args.SetNewWindow(&webview);
                let _ = deferral.Complete();
            }
        } else if private {
            self.blocker_on_private_view(&webview);
            self.extensions_on_private_view(&webview);
            self.want_new_tab_page(wi, ti);
            self.flush_pending_navigation(id);
        } else {
            self.blocker_on_first_view(&webview);
            if !self.extensions.synced {
                self.extensions.synced = true;
                self.extensions_on_first_view(&webview);
            }
            self.want_new_tab_page(wi, ti);
            self.flush_pending_navigation(id);
        }
        if is_active {
            if is_blank(&self.windows[wi].tabs[ti].url) {
                self.focus_omnibox(wi, false);
            } else if !self.windows[wi].omnibox.focused {
                self.focus_page(wi);
            }
        }
    }

    /// An empty tab with nowhere to go shows the new tab page (if it's turned on).
    fn want_new_tab_page(&mut self, wi: usize, ti: usize) {
        let on = self.settings.new_tab_page;
        let tab = &mut self.windows[wi].tabs[ti];
        if on && tab.pending_nav.is_none() && is_blank(&tab.url) {
            tab.pending_nav = Some(crate::util::NEW_TAB.to_string());
        }
    }

    /// Navigates a tab to its pending URL once it has a view and the blocker is ready.
    pub fn flush_pending_navigation(&mut self, id: u64) {
        if !self.blocker.ready() {
            return;
        }
        let Some((wi, _)) = self.find_tab(id) else { return };
        if self.windows[wi].private && !self.private_blocker_ready() {
            return;
        }
        let Some(tab) = self.tab_mut(id) else { return };
        let Some(view) = &tab.view else { return };
        if let Some(url) = tab.pending_nav.take() {
            let r = unsafe { view.webview.Navigate(&HSTRING::from(url.as_str())) };
            if let Err(e) = r {
                log!("navigate failed: {e}");
            }
        }
    }

    pub fn flush_all_pending(&mut self) {
        let ids: Vec<u64> = self.windows.iter().flat_map(|w| w.tabs.iter().map(|t| t.id)).collect();
        for id in ids {
            self.flush_pending_navigation(id);
        }
    }

    /// Loads `url` in the active tab of window `wi` (or a new tab).
    pub fn navigate(&mut self, wi: usize, url: String, typed: bool, new_tab: bool) {
        let ti = if new_tab {
            let n = self.windows[wi].tabs.len();
            let id = self.add_tab(wi, "about:blank", Some(n), true);
            self.find_tab(id).map(|(_, ti)| ti).unwrap_or(0)
        } else {
            self.windows[wi].active
        };
        let tab = &mut self.windows[wi].tabs[ti];
        tab.url = url.clone();
        tab.draft = None;
        tab.typed_nav = typed;
        tab.pending_nav = Some(url);
        let id = tab.id;
        self.ensure_view(wi, ti);
        self.flush_pending_navigation(id);
        self.sync_omnibox(wi);
        self.focus_page(wi);
        self.windows[wi].invalidate();
    }

    pub fn go_back(&mut self, wi: usize) {
        if let Some(v) = self.active_view(wi) {
            unsafe {
                let _ = v.webview.GoBack();
            }
        }
    }

    pub fn go_forward(&mut self, wi: usize) {
        if let Some(v) = self.active_view(wi) {
            unsafe {
                let _ = v.webview.GoForward();
            }
        }
    }

    pub fn reload_or_stop(&mut self, wi: usize) {
        let ti = self.windows[wi].active;
        let loading = self.windows[wi].tabs[ti].loading;
        if let Some(v) = self.active_view(wi) {
            unsafe {
                let _ = if loading { v.webview.Stop() } else { v.webview.Reload() };
            }
        } else {
            self.ensure_view(wi, ti);
        }
    }

    pub fn active_view(&self, wi: usize) -> Option<&View> {
        let w = self.windows.get(wi)?;
        w.tabs.get(w.active)?.view.as_ref()
    }

    pub fn focus_page(&mut self, wi: usize) {
        let Some(w) = self.windows.get_mut(wi) else { return };
        w.omnibox_had_focus = false;
        // Focusing a page brings its window to the front, so only the active window's
        // page takes focus now; another window's page gets it once that window is
        // activated (WM_SETFOCUS). Otherwise two windows can keep taking the focus
        // from each other (seen after dragging a tab out into its own window).
        if unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow() } != w.hwnd {
            return;
        }
        if let Some(v) = self.active_view(wi) {
            unsafe {
                let _ = v.controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            }
        }
    }

    pub fn zoom(&mut self, wi: usize, delta: f64) {
        if let Some(v) = self.active_view(wi) {
            unsafe {
                let mut z = 1.0;
                let _ = v.controller.ZoomFactor(&mut z);
                let nz = if delta == 0.0 { 1.0 } else { (z + delta).clamp(0.25, 5.0) };
                let _ = v.controller.SetZoomFactor(nz);
            }
        }
    }

    pub fn print(&mut self, wi: usize) {
        if let Some(v) = self.active_view(wi) {
            unsafe {
                if let Ok(wv16) = v.webview.cast::<ICoreWebView2_16>() {
                    let _ = wv16.ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_BROWSER);
                }
            }
        }
    }

    pub fn dev_tools(&mut self, wi: usize) {
        if let Some(v) = self.active_view(wi) {
            unsafe {
                let _ = v.webview.OpenDevToolsWindow();
            }
        }
    }

    pub fn toggle_downloads(&mut self, wi: usize) {
        let scale = self.windows[wi].layout.scale;
        let content = self.windows[wi].layout.content;
        let button = self.windows[wi].layout.downloads;
        if let Some(v) = self.active_view(wi) {
            unsafe {
                if let Ok(wv9) = v.webview.cast::<ICoreWebView2_9>() {
                    let mut open = BOOL(0);
                    let _ = wv9.IsDefaultDownloadDialogOpen(&mut open);
                    if open.as_bool() {
                        let _ = wv9.CloseDefaultDownloadDialog();
                    } else {
                        let _ = wv9.SetDefaultDownloadDialogCornerAlignment(
                            COREWEBVIEW2_DEFAULT_DOWNLOAD_DIALOG_CORNER_ALIGNMENT_TOP_RIGHT,
                        );
                        let margin_x = ((content.r - button.r) * scale).max(0.0) as i32;
                        let _ = wv9.SetDefaultDownloadDialogMargin(POINT { x: margin_x, y: 0 });
                        let _ = wv9.OpenDefaultDownloadDialog();
                    }
                }
            }
        }
    }

    // ---------- engine events ----------

    fn on_nav_starting(&mut self, id: u64, uri: String) {
        let Some((wi, ti)) = self.find_tab(id) else { return };
        let tab = &mut self.windows[wi].tabs[ti];
        tab.loading = true;
        tab.crashed = false;
        if !uri.starts_with("chrome-extension:") {
            tab.url = uri;
        }
        // A new document: forget the old page's login form. A "Save password?" question
        // survives the navigation a sign-in causes, but not later browsing.
        tab.pw_form = false;
        tab.pw_signup = false;
        let stale = tab.pw_prompt.as_ref().is_some_and(|p| p.since.elapsed().as_secs() > 45);
        if stale {
            tab.pw_prompt = None;
        }
        // A bar about the old page (a blocked pop-up) doesn't belong to the new one.
        if self.windows[wi].bar.as_ref().is_some_and(|b| b.tab == Some(id)) {
            self.windows[wi].bar = None;
            self.layout(wi);
        }
        self.refresh_key(wi, stale);
        self.set_loading_spinner();
        self.windows[wi].invalidate();
    }

    fn on_source_changed(&mut self, id: u64) {
        let Some((wi, ti)) = self.find_tab(id) else { return };
        let tab = &mut self.windows[wi].tabs[ti];
        let Some(view) = &tab.view else { return };
        let src = read_string(|p| unsafe { view.webview.Source(p) });
        if src != tab.url {
            tab.url = src;
            tab.favicon = None;
            tab.favicon_bmp = None;
            // The page moved on (a link, a redirect): drop text typed earlier and left
            // in the address bar, unless the user is typing there right now.
            let typing = self.windows[wi].active == ti && self.windows[wi].omnibox.focused;
            if !typing {
                self.windows[wi].tabs[ti].draft = None;
            }
        }
        if self.windows[wi].active == ti {
            self.sync_omnibox(wi);
            self.refresh_shield(wi);
            self.refresh_key(wi, false);
        }
        self.refresh_store_offer(wi, ti);
        self.windows[wi].invalidate();
        self.mark_session_dirty();
    }

    /// Re-lays out the window if the key button should appear or disappear.
    pub fn refresh_key(&mut self, wi: usize, force: bool) {
        let want = self.key_visible(wi);
        if force || want == self.windows[wi].layout.key.is_empty() {
            self.layout(wi);
            self.windows[wi].invalidate();
        }
    }

    fn on_nav_completed(&mut self, id: u64, success: bool) {
        let Some((wi, ti)) = self.find_tab(id) else { return };
        let tab = &mut self.windows[wi].tabs[ti];
        tab.loading = false;
        // A navigation that didn't replace the page (a download, an empty answer, one
        // that was stopped) leaves the address it started for: go back to the page's own.
        let mut moved = false;
        if let Some(view) = &tab.view {
            let src = shown_url(view);
            if !src.is_empty() && src != tab.url && !src.starts_with("chrome-extension:") {
                tab.url = src;
                moved = true;
            }
        }
        if moved && self.windows[wi].active == ti {
            self.sync_omnibox(wi);
            self.refresh_shield(wi);
            self.refresh_key(wi, false);
        }
        let tab = &mut self.windows[wi].tabs[ti];
        let typed = std::mem::take(&mut tab.typed_nav);
        // The loaded page's own title: the tab may still show the previous page's
        // (the title event comes later, or never for a page without one).
        let title = match &tab.view {
            Some(view) => {
                let t = read_string(|p| unsafe { view.webview.DocumentTitle(p) });
                if t == tab.url || t.starts_with("about:") { String::new() } else { t.chars().take(500).collect() }
            }
            None => String::new(),
        };
        let url = tab.url.clone();
        let private = self.windows[wi].private;
        if success && is_web_url(&url) && !private {
            if let Some(h) = self.history() {
                h.record_visit(&url, &title, typed);
            }
        }
        self.update_history_state(wi, ti);
        self.set_loading_spinner();
        self.windows[wi].invalidate();
        self.bench_mark_page_loaded();
    }

    fn update_history_state(&mut self, wi: usize, ti: usize) {
        let tab = &mut self.windows[wi].tabs[ti];
        if let Some(view) = &tab.view {
            let (mut b, mut f) = (BOOL(0), BOOL(0));
            unsafe {
                let _ = view.webview.CanGoBack(&mut b);
                let _ = view.webview.CanGoForward(&mut f);
            }
            tab.can_back = b.as_bool();
            tab.can_forward = f.as_bool();
        }
    }

    fn on_title_changed(&mut self, id: u64) {
        let Some((wi, ti)) = self.find_tab(id) else { return };
        let tab = &mut self.windows[wi].tabs[ti];
        let Some(view) = &tab.view else { return };
        let title = read_string(|p| unsafe { view.webview.DocumentTitle(p) });
        // The page the title belongs to: during a navigation tab.url already holds the
        // next address, and a late title from the old page mustn't be filed under it.
        let page = shown_url(view);
        // Pages without a <title> report their URL; show that as no title.
        let mut title = if title == tab.url || title == page || title.starts_with("about:") { String::new() } else { title };
        // A page can set an enormous title; keep what fits in any tab or window caption.
        if let Some((cut, _)) = title.char_indices().nth(500) {
            title.truncate(cut);
        }
        if title == tab.title {
            // Nothing changed: skip the history write, the redraw and the session save.
            return;
        }
        tab.title = title;
        let (url, title) = (page, tab.title.clone());
        if is_web_url(&url) && !title.is_empty() && !self.windows[wi].private {
            if let Some(h) = self.history() {
                h.update_title(&url, &title);
            }
        }
        if self.windows[wi].active == ti {
            self.windows[wi].update_title();
        }
        self.windows[wi].invalidate_tab_row();
        self.mark_session_dirty();
    }

    fn on_favicon_changed(&mut self, id: u64) {
        let Some(tab) = self.tab_mut(id) else { return };
        let Some(view) = &tab.view else { return };
        // The icon belongs to the page showing now; remember which one that was.
        let page = shown_url(view);
        unsafe {
            let Ok(wv15) = view.webview.cast::<ICoreWebView2_15>() else { return };
            let _ = wv15.GetFavicon(
                COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG,
                &GetFaviconCompletedHandler::create(Box::new(move |r, stream| {
                    let stream = if r.is_ok() { stream } else { None };
                    dispatch(move |app| app.on_favicon(id, page, stream));
                    Ok(())
                })),
            );
        }
    }

    fn on_favicon(&mut self, id: u64, url: String, stream: Option<IStream>) {
        let Some((wi, ti)) = self.find_tab(id) else { return };
        // The tab moved to another site while the icon was on its way: it isn't this one's.
        let now = self.windows[wi].tabs[ti].view.as_ref().map(shown_url).unwrap_or_default();
        if crate::util::icon_key(&now) != crate::util::icon_key(&url) {
            return;
        }
        let private = self.windows[wi].private;
        let image = stream.and_then(|s| {
            if private {
                self.gfx.decode_image(&s).ok()
            } else {
                self.favicons.store(&self.gfx, &url, &s)
            }
        });
        // Bookmarks bar items for this site pick up the new icon too.
        if let Some(host) = crate::util::icon_key(&url) {
            for w in &mut self.windows {
                w.site_icons.remove(&host);
            }
        }
        let tab = &mut self.windows[wi].tabs[ti];
        tab.favicon = image;
        tab.favicon_bmp = None;
        self.windows[wi].invalidate_tab_row();
    }

    fn on_new_window(
        &mut self,
        opener: u64,
        args: ICoreWebView2NewWindowRequestedEventArgs,
        deferral: ICoreWebView2Deferral,
    ) {
        let Some((wi, ti)) = self.find_tab(opener) else {
            unsafe {
                let _ = deferral.Complete();
            }
            return;
        };
        let uri = read_string(|p| unsafe { args.Uri(p) });
        // A pop-up the user didn't click for: block it, and offer to open it anyway.
        let mut clicked = BOOL(1);
        unsafe {
            let _ = args.IsUserInitiated(&mut clicked);
        }
        if self.settings.popups_need_click && !clicked.as_bool() {
            unsafe {
                let _ = args.SetHandled(true);
                let _ = deferral.Complete();
            }
            log!("popup blocked");
            let text = match crate::util::host_of(&uri) {
                Some(h) => format!("Blocked a pop-up from this page (to {h})"),
                None => "Blocked a pop-up from this page".to_string(),
            };
            let bar = crate::bar::Bar::message(crate::render::glyph::INFO, text);
            // A pop-up with no address is filled in by the page itself, which can't
            // happen any more: nothing worth opening.
            let bar = if crate::util::is_blank(&uri) {
                bar
            } else {
                bar.with_button("Open it", move |app, wi| {
                    let Some((_, ti)) = app.find_tab(opener) else {
                        app.add_tab(wi, &uri, None, true);
                        return;
                    };
                    app.add_tab(wi, &uri, Some(ti + 1), true);
                })
            };
            let bar = bar.for_tab(opener);
            self.show_bar(wi, bar);
            return;
        }
        // New tabs open next to their opener (after any tabs it opened before).
        let id = self.add_tab(wi, &uri, Some(ti + 1), true);
        if let Some(tab) = self.tab_mut(id) {
            tab.pending_nav = None;
            tab.new_window = Some((args, deferral));
        }
    }

    fn on_fullscreen_element(&mut self, id: u64) {
        let Some((wi, ti)) = self.find_tab(id) else { return };
        let Some(view) = &self.windows[wi].tabs[ti].view else { return };
        let mut full = BOOL(0);
        unsafe {
            let _ = view.webview.ContainsFullScreenElement(&mut full);
        }
        self.set_fullscreen(wi, full.as_bool());
    }

    fn on_audio_changed(&mut self, id: u64) {
        let Some((wi, ti)) = self.find_tab(id) else { return };
        let tab = &mut self.windows[wi].tabs[ti];
        let Some(view) = &tab.view else { return };
        let mut playing = BOOL(0);
        unsafe {
            if let Ok(wv8) = view.webview.cast::<ICoreWebView2_8>() {
                let _ = wv8.IsDocumentPlayingAudio(&mut playing);
            }
        }
        tab.audible = playing.as_bool();
        self.windows[wi].invalidate_tab_row();
    }

    fn on_process_failed(&mut self, id: u64, kind: COREWEBVIEW2_PROCESS_FAILED_KIND) {
        log!("process failed for tab {id}: kind {}", kind.0);
        let Some((wi, ti)) = self.find_tab(id) else { return };
        if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
            // The whole engine went away: drop every view; tabs reload when shown.
            for w in &mut self.windows {
                for t in &mut w.tabs {
                    t.close_view();
                }
            }
            self.env = None;
            log!("engine exited; starting it again");
            self.restart_engine_soon();
            return;
        }
        if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE {
            return self.offer_restart(id);
        }
        // Only the page's own process going away means the page is gone. The engine
        // recovers from a graphics or helper process exiting by itself, a crashed ad
        // frame doesn't take the page with it, and a page that's busy may come back.
        if kind != COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED {
            return;
        }
        let active = self.windows[wi].active == ti;
        let tab = &mut self.windows[wi].tabs[ti];
        tab.loading = false;
        // A page that crashes again right after being reloaded would loop forever:
        // leave it on the engine's error page, where Reload still works.
        let looping = tab.crash_reloaded.is_some_and(|t| t.elapsed() < Duration::from_secs(30));
        if active && !looping {
            tab.crash_reloaded = Some(Instant::now());
            if let Some(v) = &tab.view {
                unsafe {
                    let _ = v.webview.Reload();
                }
            }
        } else {
            tab.crashed = true;
        }
        self.set_loading_spinner();
    }

    fn on_view_focused(&mut self, id: u64) {
        if let Some((wi, _)) = self.find_tab(id) {
            self.windows[wi].omnibox.focused = false;
            self.hide_suggestions(wi);
        }
    }
}

fn configure_view(controller: &ICoreWebView2Controller, webview: &ICoreWebView2, theme: &Theme) {
    set_background(controller, theme);
    set_color_scheme(webview, theme);
    unsafe {
        if let Ok(settings) = webview.Settings() {
            let _ = settings.SetIsStatusBarEnabled(true);
            let _ = settings.SetAreDevToolsEnabled(true);
            // Pages talk to Flint (internal pages, the password helper) through web messages.
            let _ = settings.SetIsWebMessageEnabled(true);
            let _ = settings.SetIsZoomControlEnabled(true);
        }
        let _ = webview.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(crate::passwords_ui::AUTOFILL_JS), None);
        if let Ok(wv13) = webview.cast::<ICoreWebView2_13>() {
            if let Ok(profile) = wv13.Profile() {
                if let Ok(p6) = profile.cast::<ICoreWebView2Profile6>() {
                    // Flint has its own password manager; the engine's would ask twice.
                    let _ = p6.SetIsPasswordAutosaveEnabled(false);
                    let _ = p6.SetIsGeneralAutofillEnabled(true);
                }
            }
        }
    }
}

fn attach_events(id: u64, controller: &ICoreWebView2Controller, webview: &ICoreWebView2) -> windows::core::Result<()> {
    let mut token = 0i64;
    unsafe {
        webview.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                let uri = args.map(|a| read_string(|p| a.Uri(p))).unwrap_or_default();
                dispatch(move |app| app.on_nav_starting(id, uri));
                Ok(())
            })),
            &mut token,
        )?;
        webview.add_WebMessageReceived(
            &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let source = read_string(|p| args.Source(p));
                let json = read_string(|p| args.WebMessageAsJson(p));
                if json.len() < 64 * 1024 {
                    dispatch(move |app| app.on_web_message(id, source, json));
                }
                Ok(())
            })),
            &mut token,
        )?;
        webview.add_SourceChanged(
            &SourceChangedEventHandler::create(Box::new(move |_, _| {
                dispatch(move |app| app.on_source_changed(id));
                Ok(())
            })),
            &mut token,
        )?;
        webview.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                let mut ok = BOOL(0);
                if let Some(a) = args {
                    let _ = a.IsSuccess(&mut ok);
                }
                let ok = ok.as_bool();
                dispatch(move |app| app.on_nav_completed(id, ok));
                Ok(())
            })),
            &mut token,
        )?;
        webview.add_HistoryChanged(
            &HistoryChangedEventHandler::create(Box::new(move |_, _| {
                dispatch(move |app| {
                    if let Some((wi, ti)) = app.find_tab(id) {
                        app.update_history_state(wi, ti);
                        app.windows[wi].invalidate();
                    }
                });
                Ok(())
            })),
            &mut token,
        )?;
        webview.add_DocumentTitleChanged(
            &DocumentTitleChangedEventHandler::create(Box::new(move |_, _| {
                dispatch(move |app| app.on_title_changed(id));
                Ok(())
            })),
            &mut token,
        )?;
        webview.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let deferral = args.GetDeferral()?;
                    dispatch(move |app| app.on_new_window(id, args, deferral));
                }
                Ok(())
            })),
            &mut token,
        )?;
        webview.add_ContainsFullScreenElementChanged(
            &ContainsFullScreenElementChangedEventHandler::create(Box::new(move |_, _| {
                dispatch(move |app| app.on_fullscreen_element(id));
                Ok(())
            })),
            &mut token,
        )?;
        webview.add_WindowCloseRequested(
            &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                dispatch(move |app| app.close_tab_by_id(id));
                Ok(())
            })),
            &mut token,
        )?;
        webview.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                if let Some(a) = args {
                    let _ = a.ProcessFailedKind(&mut kind);
                }
                dispatch(move |app| app.on_process_failed(id, kind));
                Ok(())
            })),
            &mut token,
        )?;
        if let Ok(wv8) = webview.cast::<ICoreWebView2_8>() {
            wv8.add_IsDocumentPlayingAudioChanged(
                &IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |_, _| {
                    dispatch(move |app| app.on_audio_changed(id));
                    Ok(())
                })),
                &mut token,
            )?;
        }
        if let Ok(wv15) = webview.cast::<ICoreWebView2_15>() {
            wv15.add_FaviconChanged(
                &FaviconChangedEventHandler::create(Box::new(move |_, _| {
                    dispatch(move |app| app.on_favicon_changed(id));
                    Ok(())
                })),
                &mut token,
            )?;
        }
        controller.add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                let mut vk = 0u32;
                args.KeyEventKind(&mut kind)?;
                args.VirtualKey(&mut vk)?;
                if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN {
                    return Ok(());
                }
                let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                let alt = GetKeyState(VK_MENU.0 as i32) < 0;
                if let Some(cmd) = shortcuts::match_key(vk, ctrl, shift, alt, false) {
                    args.SetHandled(true)?;
                    dispatch(move |app| {
                        if let Some((wi, _)) = app.find_tab(id) {
                            app.exec(wi, cmd);
                        }
                    });
                }
                Ok(())
            })),
            &mut token,
        )?;
        controller.add_GotFocus(
            &FocusChangedEventHandler::create(Box::new(move |_, _| {
                dispatch(move |app| app.on_view_focused(id));
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
}

pub fn site_of(url: &str) -> Option<String> {
    host_of(url)
}
