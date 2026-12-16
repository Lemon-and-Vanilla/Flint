//! An extension's popup: its own page in a small window under its toolbar button,
//! sized to fit the page (like Chrome's, at most 800 x 600), closed by clicking
//! elsewhere or pressing Esc. Extensions with a side panel instead get one docked at the
//! right of the window (the page makes room), with a header to close it.

use std::time::Instant;

use webview2_com::{
    AcceleratorKeyPressedEventHandler, CreateCoreWebView2ControllerCompletedHandler, ExecuteScriptCompletedHandler,
    Microsoft::Web::WebView2::Win32::*, NavigationCompletedEventHandler, WindowCloseRequestedEventHandler,
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute},
            Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
        },
        UI::WindowsAndMessaging::*,
    },
    core::{HSTRING, Interface},
};

use crate::{
    app::{App, dispatch},
    render::RectF,
    tab::View,
    window::client_to_screen,
};

pub const CLASS: &str = "Flint.ExtPopup";
/// How wide a docked side panel is (DIPs; at most half the window).
const SIDE_PANEL_WIDTH: f32 = 400.0;
const TIMER_MEASURE: usize = 1;
const TIMER_SHOW: usize = 2;
const TIMER_CLOSE: usize = 3;

/// Measures the page's natural size (CSS pixels): its widest content, and its height.
const MEASURE_JS: &str = "(() => { const d = document.documentElement, b = document.body; if (!b) return null; \
    const s = d.style.width; d.style.width = 'max-content'; \
    const w = Math.ceil(Math.max(d.getBoundingClientRect().width, b.scrollWidth)); d.style.width = s; \
    return [w, Math.ceil(Math.max(d.scrollHeight, b.scrollHeight))]; })()";

pub struct ExtPopup {
    pub hwnd: HWND,
    pub owner: HWND,
    pub id: String,
    pub view: Option<View>,
    /// Screen pixels: the button's right edge and the popup's top.
    anchor: (i32, i32),
    side: bool,
    /// The invisible page that "clicks" the toolbar button of an extension without a popup.
    pub hidden: bool,
    scale: f32,
    measures: u8,
    shown: bool,
}

impl App {
    pub fn show_ext_popup(&mut self, wi: usize, id: &str, url: String, anchor: RectF, side: bool, hidden: bool) {
        // The button (or shortcut) of an extension whose side panel is open closes it.
        if (side || hidden) && self.ext_panel.as_ref().is_some_and(|p| p.id == id) {
            self.close_ext_panel();
            return;
        }
        // The click that hit the button of the open popup already closed it: leave it closed.
        if let Some((last, t)) = &self.ext_popup_closed {
            if last == id && t.elapsed().as_millis() < 400 {
                self.ext_popup_closed = None;
                return;
            }
        }
        // One popup, and one side panel, at a time.
        if side {
            self.close_ext_panel();
        } else {
            self.close_ext_popup();
        }
        let Some(env) = self.env.clone() else { return };
        let w = &self.windows[wi];
        let (owner, private, scale) = (w.hwnd, w.private, w.layout.scale);
        let (ax, ay) = client_to_screen(owner, anchor.r, anchor.b + 4.0, scale);
        let (pw, ph) = ((380.0 * scale) as i32, (60.0 * scale) as i32);
        let hwnd = unsafe {
            if side {
                // Docked: a child of the browser window, placed by its layout.
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    &HSTRING::from(CLASS),
                    &HSTRING::from("Extension"),
                    WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                    0,
                    0,
                    pw,
                    ph,
                    Some(owner),
                    None,
                    None,
                    None,
                )
            } else {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    &HSTRING::from(CLASS),
                    &HSTRING::from("Extension"),
                    WS_POPUP | WS_CLIPCHILDREN,
                    ax - pw,
                    ay,
                    pw,
                    ph,
                    Some(owner),
                    None,
                    None,
                    None,
                )
            }
        };
        let Ok(hwnd) = hwnd else { return };
        if !side {
            unsafe {
                let round = DWMWCP_ROUND;
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    &round as *const _ as *const _,
                    std::mem::size_of_val(&round) as u32,
                );
            }
        }
        let popup = ExtPopup {
            hwnd,
            owner,
            id: id.to_string(),
            view: None,
            anchor: (ax, ay),
            side,
            hidden,
            scale,
            measures: 0,
            shown: false,
        };
        if side {
            self.ext_panel = Some(popup);
            self.dock_side_panel(wi);
        } else {
            self.ext_popup = Some(popup);
        }
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |r, controller| {
            dispatch(move |app| app.on_ext_popup_view(hwnd, r.ok().and(controller), url));
            Ok(())
        }));
        let r = unsafe {
            if private {
                env.cast::<ICoreWebView2Environment10>().and_then(|env10| {
                    let options = env10.CreateCoreWebView2ControllerOptions()?;
                    options.SetIsInPrivateModeEnabled(true)?;
                    env10.CreateCoreWebView2ControllerWithOptions(hwnd, &options, &handler)
                })
            } else {
                env.CreateCoreWebView2Controller(hwnd, &handler)
            }
        };
        if r.is_err() {
            self.close_ext_popup_hwnd(hwnd);
        }
    }

    /// The popup or side panel with this window.
    fn slot(&mut self, hwnd: HWND) -> Option<&mut ExtPopup> {
        if self.ext_popup.as_ref().is_some_and(|p| p.hwnd == hwnd) {
            return self.ext_popup.as_mut();
        }
        self.ext_panel.as_mut().filter(|p| p.hwnd == hwnd)
    }

    fn on_ext_popup_view(&mut self, hwnd: HWND, controller: Option<ICoreWebView2Controller>, url: String) {
        let current = self.slot(hwnd).is_some();
        let Some(controller) = controller else {
            if current {
                self.close_ext_popup_hwnd(hwnd);
            }
            return;
        };
        if !current {
            unsafe {
                let _ = controller.Close();
            }
            return;
        }
        let Ok(webview) = (unsafe { controller.CoreWebView2() }) else { return };
        let owner = self.slot(hwnd).map(|p| p.owner).unwrap_or_default();
        let bg = if self.theme.dark { self.theme.popup.to_u8() } else { (255, 255, 255) };
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let _ = controller.SetBounds(rc);
            let _ = controller.SetIsVisible(true);
            if let Ok(c2) = controller.cast::<ICoreWebView2Controller2>() {
                let _ = c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: bg.0, G: bg.1, B: bg.2 });
            }
            if let Ok(settings) = webview.Settings() {
                let _ = settings.SetIsStatusBarEnabled(false);
            }
            if let Ok(profile) = webview.cast::<ICoreWebView2_13>().and_then(|w| w.Profile()) {
                let _ = profile.SetPreferredColorScheme(COREWEBVIEW2_PREFERRED_COLOR_SCHEME(self.theme.scheme));
            }
            let mut token = 0i64;
            let _ = webview.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |_, _| {
                    dispatch(move |app| app.measure_ext_popup(hwnd));
                    Ok(())
                })),
                &mut token,
            );
            let _ = webview.add_WindowCloseRequested(
                &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                    dispatch(move |app| app.close_ext_popup_hwnd(hwnd));
                    Ok(())
                })),
                &mut token,
            );
            let _ = controller.add_AcceleratorKeyPressed(
                &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args: Option<ICoreWebView2AcceleratorKeyPressedEventArgs>| {
                    if let Some(a) = args {
                        let mut key = 0u32;
                        let mut kind = COREWEBVIEW2_KEY_EVENT_KIND(0);
                        let _ = a.VirtualKey(&mut key);
                        let _ = a.KeyEventKind(&mut kind);
                        let down = kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN;
                        if key == 0x1B && kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN {
                            let _ = a.SetHandled(true);
                            dispatch(move |app| app.close_ext_popup_hwnd(hwnd));
                        } else if down {
                            // Flint's and extensions' shortcuts work here too.
                            use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};
                            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                            let alt = GetKeyState(VK_MENU.0 as i32) < 0;
                            if let Some(cmd) = crate::shortcuts::match_key(key, ctrl, shift, alt, false) {
                                let _ = a.SetHandled(true);
                                dispatch(move |app| {
                                    if let Some(wi) = app.window_index(owner) {
                                        app.exec(wi, cmd);
                                    }
                                });
                            }
                        }
                    }
                    Ok(())
                })),
                &mut token,
            );
            let _ = webview.Navigate(&HSTRING::from(url));
            let hidden = self.slot(hwnd).is_some_and(|p| p.hidden);
            if hidden {
                // The page closes itself once the extension answered; this is the backstop.
                SetTimer(Some(hwnd), TIMER_CLOSE, 4000, None);
            } else {
                // Show it even if the page never finishes loading.
                SetTimer(Some(hwnd), TIMER_SHOW, 1500, None);
            }
        }
        if let Some(p) = self.slot(hwnd) {
            p.view = Some(View { controller, webview });
        }
    }

    fn measure_ext_popup(&mut self, hwnd: HWND) {
        let Some(p) = self.slot(hwnd) else { return };
        if p.hidden {
            // The button page went on to the extension's side panel page: show it.
            let source = p.view.as_ref().map(|v| {
                let mut s = windows::core::PWSTR::null();
                unsafe {
                    let _ = v.webview.Source(&mut s);
                }
                webview2_com::take_pwstr(s)
            });
            if source.is_none_or(|s| s.contains(crate::extensions::ACTION_PAGE)) {
                return;
            }
            p.hidden = false;
            p.side = true;
            let owner = p.owner;
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_CLOSE);
                // From hidden popup to docked panel.
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, 0);
                SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS).0 as isize);
                let _ = SetParent(hwnd, Some(owner));
            }
            if self.ext_popup.as_ref().is_some_and(|p| p.hwnd == hwnd) {
                let panel = self.ext_popup.take();
                self.close_ext_panel();
                self.ext_panel = panel;
            }
            if let Some(wi) = self.windows.iter().position(|w| w.hwnd == owner) {
                self.dock_side_panel(wi);
            }
            return;
        }
        let p = &*p;
        if p.side {
            self.place_ext_popup(hwnd, None);
            return;
        }
        let Some(v) = &p.view else { return };
        unsafe {
            let _ = v.webview.ExecuteScript(
                &HSTRING::from(MEASURE_JS),
                &ExecuteScriptCompletedHandler::create(Box::new(move |r, result: String| {
                    let size = r.ok().and_then(|_| serde_json::from_str::<Vec<f32>>(&result).ok()).filter(|v| v.len() == 2);
                    dispatch(move |app| app.place_ext_popup(hwnd, size.map(|v| (v[0], v[1]))));
                    Ok(())
                })),
            );
        }
    }

    /// Sizes the popup to its page and shows it under the button, inside the screen.
    fn place_ext_popup(&mut self, hwnd: HWND, size: Option<(f32, f32)>) {
        let Some(p) = self.slot(hwnd) else { return };
        if p.hidden {
            return;
        }
        if p.side {
            let owner = p.owner;
            if let Some(wi) = self.windows.iter().position(|w| w.hwnd == owner) {
                self.place_side_panel(wi);
            }
            return;
        }
        let mut rc = RECT::default();
        unsafe {
            let _ = GetWindowRect(hwnd, &mut rc);
        }
        let (mut w, mut h) = (rc.right - rc.left, rc.bottom - rc.top);
        if let Some((cw, ch)) = size {
            w = (cw.clamp(25.0, 800.0) * p.scale).ceil() as i32;
            h = (ch.clamp(25.0, 600.0) * p.scale).ceil() as i32;
        }
        let (ax, ay) = p.anchor;
        let mut x = ax - w;
        let mut y = ay;
        unsafe {
            let monitor = MonitorFromPoint(POINT { x: ax, y: ay }, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(monitor, &mut mi).as_bool() {
                let wa = mi.rcWork;
                x = x.clamp(wa.left, (wa.right - w).max(wa.left));
                y = y.clamp(wa.top, (wa.bottom - h).max(wa.top));
                h = h.min(wa.bottom - y);
            }
            let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            if let Some(v) = &p.view {
                let _ = v.controller.SetBounds(RECT { left: 0, top: 0, right: w, bottom: h });
            }
            if !p.shown {
                p.shown = true;
                let _ = KillTimer(Some(hwnd), TIMER_SHOW);
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
                if let Some(v) = &p.view {
                    let _ = v.controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                }
            }
            // Pages often fill in after loading: measure again a couple of times.
            if !p.side && p.measures < 3 {
                p.measures += 1;
                SetTimer(Some(hwnd), TIMER_MEASURE, 250 + 300 * p.measures as u32, None);
            }
        }
    }

    /// A popup closes when its window moves or changes size (a docked side panel moves
    /// with the window by itself).
    pub fn follow_ext_popup(&mut self, wi: usize) {
        let w = &self.windows[wi];
        if self.ext_popup.as_ref().is_some_and(|p| p.owner == w.hwnd && !p.side) {
            self.close_ext_popup();
        }
    }

    /// Makes room for the side panel in window `wi` (its layout then places it).
    fn dock_side_panel(&mut self, wi: usize) {
        self.windows[wi].panel_w = SIDE_PANEL_WIDTH;
        self.layout(wi);
    }

    /// Puts the docked side panel where window `wi`'s layout keeps room for it.
    pub fn place_side_panel(&mut self, wi: usize) {
        let w = &self.windows[wi];
        let Some(p) = self.ext_panel.as_mut().filter(|p| p.owner == w.hwnd) else { return };
        let r = w.layout.panel_view.to_px(w.layout.scale);
        let (pw, ph) = ((r.right - r.left).max(1), (r.bottom - r.top).max(1));
        unsafe {
            let _ = SetWindowPos(p.hwnd, None, r.left, r.top, pw, ph, SWP_NOZORDER | SWP_NOACTIVATE);
            if let Some(v) = &p.view {
                let _ = v.controller.SetBounds(RECT { left: 0, top: 0, right: pw, bottom: ph });
                if !p.shown {
                    p.shown = true;
                    let _ = KillTimer(Some(p.hwnd), TIMER_SHOW);
                    let _ = ShowWindow(p.hwnd, SW_SHOWNA);
                    let _ = v.controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                }
            }
        }
    }

    /// Closes the popup (not the side panel).
    pub fn close_ext_popup(&mut self) {
        let Some(p) = self.ext_popup.take() else { return };
        self.ext_popup_closed = Some((p.id.clone(), Instant::now()));
        destroy(&p);
    }

    /// Closes the side panel; the page gets its room back.
    pub fn close_ext_panel(&mut self) {
        let Some(p) = self.ext_panel.take() else { return };
        destroy(&p);
        if let Some(wi) = self.windows.iter().position(|w| w.hwnd == p.owner && w.panel_w > 0.0) {
            self.windows[wi].panel_w = 0.0;
            self.layout(wi);
        }
    }

    fn close_ext_popup_hwnd(&mut self, hwnd: HWND) {
        if self.ext_popup.as_ref().is_some_and(|p| p.hwnd == hwnd) {
            self.close_ext_popup();
        } else if self.ext_panel.as_ref().is_some_and(|p| p.hwnd == hwnd) {
            self.close_ext_panel();
        }
    }

    /// An extension was turned off or removed.
    pub fn close_ext_popup_for(&mut self, id: &str) {
        if self.ext_popup.as_ref().is_some_and(|p| p.id == id) {
            self.close_ext_popup();
        }
        if self.ext_panel.as_ref().is_some_and(|p| p.id == id) {
            self.close_ext_panel();
        }
    }

    /// Before a browser window closes: its popup and panel go too.
    pub fn close_ext_popup_of(&mut self, owner: HWND) {
        if self.ext_popup.as_ref().is_some_and(|p| p.owner == owner) {
            self.close_ext_popup();
        }
        if self.ext_panel.as_ref().is_some_and(|p| p.owner == owner) {
            self.close_ext_panel();
        }
    }
}

fn destroy(p: &ExtPopup) {
    unsafe {
        if let Some(v) = &p.view {
            let _ = v.controller.Close();
        }
        let _ = DestroyWindow(p.hwnd);
    }
}

pub extern "system" fn popup_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ACTIVATE => {
            // Popups close when something else is clicked; side panels stay.
            if (wp.0 & 0xffff) as u32 == WA_INACTIVE {
                dispatch(move |app| {
                    if app.ext_popup.as_ref().is_some_and(|p| p.hwnd == hwnd && !p.side) {
                        app.close_ext_popup();
                    }
                });
            }
            LRESULT(0)
        }
        WM_TIMER => {
            unsafe {
                let _ = KillTimer(Some(hwnd), wp.0);
            }
            let which = wp.0;
            dispatch(move |app| {
                if which == TIMER_CLOSE {
                    app.close_ext_popup_hwnd(hwnd);
                } else if which == TIMER_SHOW {
                    app.place_ext_popup(hwnd, None);
                } else {
                    app.measure_ext_popup(hwnd);
                }
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            dispatch(move |app| app.close_ext_popup_hwnd(hwnd));
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
