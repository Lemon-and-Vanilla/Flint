//! Dragging a tab out of its window into a new one, and dropping a dragged-out tab
//! onto another window's tabs to join it. The page moves with its tab (it isn't
//! reloaded): only its parent window changes.
//!
//! How a drag-out goes: the tab leaves the strip (window.rs `pulled_out`), Flint
//! opens a window holding just that tab with the tab under the pointer, and hands
//! the move to Windows (so dragging to a screen edge snaps it, as with any window).
//! The pointer decides both the marker and the final insertion point. The
//! window can lag behind or be snapped by Windows as the button goes up.

use windows::Win32::{
    Foundation::{LPARAM, POINT, RECT, WPARAM},
    Graphics::Gdi::{ClientToScreen, ScreenToClient},
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, ReleaseCapture, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON},
        WindowsAndMessaging::{
            GW_HWNDFIRST, GW_HWNDNEXT, GetCursorPos, GetSystemMetrics, GetWindow, GetWindowPlacement, GetWindowRect, IsIconic, IsWindowVisible,
            SM_SWAPBUTTON, SW_RESTORE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetForegroundWindow, SetWindowPos, ShowWindow,
            WINDOWPLACEMENT, WM_SYSCOMMAND,
        },
    },
};

use crate::{
    app::{App, after, dispatch},
    window::{BrowserWindow, Hit, Layout, Torn},
};

/// SC_MOVE with HTCAPTION: Windows' "move this window with the mouse" (the same
/// as pressing on a title bar).
const SC_DRAG_MOVE: usize = 0xF012;

/// Whether the mouse's main button is physically held (the right one, for a
/// left-handed mouse setup).
fn button_held() -> bool {
    let button = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 { VK_RBUTTON } else { VK_LBUTTON };
    unsafe { GetAsyncKeyState(button.0 as i32) < 0 }
}

fn cursor_pos() -> Option<POINT> {
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt) }.ok()?;
    Some(pt)
}

impl Torn {
    /// Keep the grabbed spot under the mouse even after a layout or DPI change.
    fn origin(self, l: &Layout, border: POINT, pointer: POINT) -> Option<POINT> {
        let tab = l.tabs.first().filter(|r| !r.is_empty())?;
        let x = tab.l + self.grab_x.clamp(0.0, tab.w());
        let y = tab.t + self.grab_y.clamp(0.0, tab.h());
        Some(POINT {
            x: pointer.x - border.x - (x * l.scale).round() as i32,
            y: pointer.y - border.y - (y * l.scale).round() as i32,
        })
    }
}

fn window_origin(w: &BrowserWindow, pointer: POINT) -> Option<POINT> {
    let mut client = POINT::default();
    let mut rect = RECT::default();
    unsafe {
        if !ClientToScreen(w.hwnd, &mut client).as_bool() {
            return None;
        }
        GetWindowRect(w.hwnd, &mut rect).ok()?;
    }
    let border = POINT { x: client.x - rect.left, y: client.y - rect.top };
    w.torn?.origin(&w.layout, border, pointer)
}

/// Allow a little overshoot into the toolbar, but keep a gap between
/// docking and the 30/40 DIP tear-off thresholds.
fn strip_position(l: &Layout, client: POINT) -> Option<f32> {
    let s = l.scale.max(1.0);
    let (x, y) = (client.x as f32 / s, client.y as f32 / s);
    if l.vertical {
        (x >= 0.0 && x <= l.side.r + 16.0 && y >= l.side.t && y < l.side.b).then_some(y)
    } else {
        (y >= -10.0 && y <= l.tab_row + 16.0).then_some(x)
    }
}

impl App {
    /// Whether a tab being dragged (pointer at `x`, `y`, client DIPs) has been pulled
    /// far enough out of the tab strip to become its own window.
    pub fn pulled_out(&self, wi: usize, x: f32, y: f32) -> bool {
        let w = &self.windows[wi];
        let l = &w.layout;
        if w.fullscreen.is_some() || !l.chrome {
            return false;
        }
        // A lone tab has nothing to reorder. Move it as soon as the usual
        // click/drag threshold is crossed, in any direction.
        if w.tabs.len() == 1 {
            return true;
        }
        if l.vertical {
            x > l.side.r + 40.0 || x < -40.0
        } else {
            y > l.tab_row + 30.0 || y < -30.0 || x < -40.0 || x > l.w + 40.0
        }
    }

    /// Moves tab `id` of window `wi` into a new window under the pointer (`x`, `y`,
    /// client DIPs of `wi`) and lets the mouse carry that window. A window's only
    /// tab carries the window itself instead.
    pub fn tear_off(&mut self, wi: usize, id: u64, x: f32, y: f32) {
        let w = &mut self.windows[wi];
        let src = w.hwnd;
        let Some(drag) = w.drag.take() else { return };
        w.pressed = Hit::None;
        w.hover = Hit::None;
        w.invalidate();
        let scale = w.layout.scale.max(1.0);
        let mut pointer = POINT { x: (x * scale).round() as i32, y: (y * scale).round() as i32 };
        unsafe {
            let _ = ClientToScreen(src, &mut pointer);
            let _ = ReleaseCapture();
        }
        let Some(ti) = w.tabs.iter().position(|t| t.id == id) else { return };
        // Check the physical mouse before creating a window. A fast drag can
        // cover a lot of ground while WebView2 changes parents.
        let live = button_held() && cursor_pos().is_some_and(|p| (p.x - pointer.x).abs() <= 80 && (p.y - pointer.y).abs() <= 80);
        let grab = Torn { grab_x: drag.grab_x, grab_y: drag.grab_y };
        if w.tabs.len() == 1 {
            if w.maximized() {
                unsafe {
                    let _ = ShowWindow(src, SW_RESTORE);
                }
                self.layout(wi);
            }
            self.carry_window(wi, grab, pointer, live);
            return;
        }
        let private = w.private;
        let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        unsafe {
            let _ = GetWindowPlacement(src, &mut wp);
        }
        let n = wp.rcNormalPosition;
        let (width, height) = ((n.right - n.left).max(500), (n.bottom - n.top).max(400));

        let tab = self.take_tab(wi, ti);
        let before = self.windows.len();
        // Placed roughly first; lined up exactly below once its layout is known.
        let rect = [pointer.x - (grab.grab_x * scale) as i32 - 16, pointer.y - (grab.grab_y * scale) as i32 - 8, width, height];
        self.open_window_ex(vec![tab], 0, Some((rect, false)), private);
        if self.windows.len() == before {
            return; // couldn't make the window (logged); the tab is lost with it
        }
        let nwi = self.windows.len() - 1;
        let nh = self.windows[nwi].hwnd;
        if let Some(v) = &self.windows[nwi].tabs[0].view {
            unsafe {
                let _ = v.controller.SetParentWindow(nh);
            }
        }
        // Shows the page, and fills in the title, address box and focus.
        self.activate_tab(nwi, 0);
        let nw = &mut self.windows[nwi];
        if let Some(v) = &nw.tabs[0].view {
            unsafe {
                let _ = v.controller.NotifyParentWindowPositionChanged();
            }
        }
        self.carry_window(nwi, grab, pointer, live);
    }

    fn carry_window(&mut self, wi: usize, grab: Torn, event: POINT, live: bool) {
        let w = &mut self.windows[wi];
        w.torn = Some(grab);
        let hwnd = w.hwnd;
        let pointer = if live { cursor_pos().unwrap_or(event) } else { event };
        if let Some(at) = window_origin(w, pointer) {
            unsafe {
                let _ = SetWindowPos(hwnd, None, at.x, at.y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
        if !live {
            // Posted events must never take control of the real pointer.
            self.torn_dropped(wi, Some(event));
            return;
        }

        // Enter the native move loop with the App borrow released. Wait until
        // Windows is done snapping and sizing before closing a merged window.
        after(move || {
            let start = cursor_pos().unwrap_or(pointer);
            if button_held() {
                let pos = (start.x as u16 as isize) | ((start.y as u16 as isize) << 16);
                unsafe {
                    SendMessageW(hwnd, WM_SYSCOMMAND, Some(WPARAM(SC_DRAG_MOVE)), Some(LPARAM(pos)));
                }
            }
            let cancelled = button_held() || unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0 };
            let end = if cancelled { None } else { cursor_pos() };
            dispatch(move |app| {
                if let Some(wi) = app.window_index(hwnd) {
                    app.torn_dropped(wi, end);
                }
            });
        });
    }

    /// Target window, insertion slot and marker in DIPs for a screen point.
    fn drop_target(&self, wi: usize, pt: POINT) -> Option<(usize, usize, f32)> {
        let w = &self.windows[wi];
        if w.tabs.len() != 1 {
            return None;
        }
        let pinned = w.tabs[0].pinned;
        // The topmost other Flint window under that point.
        let mut h = unsafe { GetWindow(w.hwnd, GW_HWNDFIRST) }.ok()?;
        let ti = loop {
            if h.is_invalid() {
                return None;
            }
            if let Some(i) = self.window_index(h).filter(|&i| i != wi) {
                let mut r = RECT::default();
                let shown = unsafe { IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() && GetWindowRect(h, &mut r).is_ok() };
                if shown && pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom {
                    break i;
                }
            }
            h = unsafe { GetWindow(h, GW_HWNDNEXT) }.ok()?;
        };
        let t = &self.windows[ti];
        let l = &t.layout;
        if t.private != w.private || t.fullscreen.is_some() || !l.chrome || l.tabs.len() != t.tabs.len() {
            return None;
        }
        let mut c = pt;
        if !unsafe { ScreenToClient(t.hwnd, &mut c) }.as_bool() {
            return None;
        }
        // Before the first shown tab whose middle is past the point.
        let pos = strip_position(l, c)?;
        let mid = |i: usize| {
            let r = l.tabs[i];
            if l.vertical { (r.t + r.b) / 2.0 } else { (r.l + r.r) / 2.0 }
        };
        let shown: Vec<usize> = (0..t.tabs.len()).filter(|&i| !l.tabs[i].is_empty()).collect();
        let mut at = match shown.iter().find(|&&i| mid(i) > pos) {
            Some(&i) => i,
            None => shown.last().map_or(t.tabs.len(), |&i| i + 1),
        };
        // Pinned tabs stay together at the front.
        let pinned_count = t.tabs.iter().take_while(|t| t.pinned).count();
        at = if pinned { at.min(pinned_count) } else { at.max(pinned_count) };
        let mark = match (at.checked_sub(1), at < t.tabs.len()) {
            (_, true) if !l.tabs[at].is_empty() => {
                if l.vertical { l.tabs[at].t } else { l.tabs[at].l }
            }
            (Some(p), _) if !l.tabs[p].is_empty() => {
                if l.vertical { l.tabs[p].b } else { l.tabs[p].r }
            }
            _ => pos,
        };
        Some((ti, at, mark))
    }

    /// Correct the native move's offset and show where the tab will land.
    pub fn torn_moving(&mut self, wi: usize, to: &mut RECT) -> Option<()> {
        let w = &self.windows[wi];
        w.torn?;
        let pointer = cursor_pos()?;
        let origin = window_origin(w, pointer)?;
        to.right += origin.x - to.left;
        to.bottom += origin.y - to.top;
        to.left = origin.x;
        to.top = origin.y;
        let target = self.drop_target(wi, pointer);
        for (i, w) in self.windows.iter_mut().enumerate() {
            let mark = match target {
                Some((ti, _, m)) if ti == i => Some(m),
                _ => None,
            };
            if w.drop_mark != mark {
                w.drop_mark = mark;
                w.invalidate();
            }
        }
        Some(())
    }

    /// A strip under the pointer takes priority over a simultaneous snap.
    /// Anywhere else, leave Windows' final placement alone.
    fn torn_dropped(&mut self, wi: usize, pointer: Option<POINT>) {
        if self.windows[wi].torn.take().is_none() {
            return;
        }
        for w in self.windows.iter_mut() {
            if w.drop_mark.take().is_some() {
                w.invalidate();
            }
        }
        if let Some((to, at, _)) = pointer.and_then(|pt| self.drop_target(wi, pt)) {
            self.join_window(wi, to, at);
        }
    }

    /// Moves the only tab of window `from` into window `to` at `at`, and closes `from`.
    fn join_window(&mut self, from: usize, to: usize, at: usize) {
        if from == to || self.windows[from].tabs.len() != 1 {
            return;
        }
        let to_hwnd = self.windows[to].hwnd;
        let mut tab = self.windows[from].tabs.remove(0);
        tab.set_visible(false);
        if let Some(v) = &tab.view {
            unsafe {
                let _ = v.controller.SetParentWindow(to_hwnd);
            }
        }
        // `from` has no tabs left: close it (nothing to keep for reopening).
        self.on_window_closed(from);
        let Some(to) = self.window_index(to_hwnd) else { return };
        let w = &mut self.windows[to];
        let at = at.min(w.tabs.len());
        if w.active >= at && w.active < w.tabs.len() {
            w.active += 1;
        }
        w.tabs.insert(at, tab);
        self.last_active_window = to_hwnd;
        self.activate_tab(to, at);
        if let Some(v) = &self.windows[to].tabs[at].view {
            unsafe {
                let _ = v.controller.NotifyParentWindowPositionChanged();
            }
        }
        unsafe {
            let _ = SetForegroundWindow(to_hwnd);
        }
        self.mark_session_dirty();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::RectF;

    #[test]
    fn regrab_keeps_the_original_spot_under_the_pointer_in_both_directions() {
        let l = Layout { scale: 1.5, tabs: vec![RectF::new(8.0, 7.0, 248.0, 40.0)], ..Default::default() };
        let grab = Torn { grab_x: 90.0, grab_y: 13.0 };
        let border = POINT { x: 12, y: 0 };
        for y in [420, 360, 100, 0, 85] {
            let origin = grab.origin(&l, border, POINT { x: -800, y }).unwrap();
            assert_eq!((origin.x, origin.y), (-959, y - 30));
        }
    }

    #[test]
    fn drop_on_maximized_strip_or_just_below_it_but_not_at_tear_off() {
        let l = Layout { scale: 1.5, tab_row: 34.0, ..Default::default() };
        for y in [0, 28, 51, 72] {
            assert_eq!(strip_position(&l, POINT { x: 600, y }), Some(400.0));
        }
        assert_eq!(strip_position(&l, POINT { x: 600, y: 96 }), None);
    }

    #[test]
    fn vertical_drop_uses_sidebar_instead_of_toolbar_or_page() {
        let l = Layout { scale: 2.0, vertical: true, side: RectF::new(0.0, 44.0, 200.0, 600.0), ..Default::default() };
        assert_eq!(strip_position(&l, POINT { x: 424, y: 300 }), Some(150.0));
        assert_eq!(strip_position(&l, POINT { x: 100, y: 50 }), None);
        assert_eq!(strip_position(&l, POINT { x: 480, y: 300 }), None);
    }
}
