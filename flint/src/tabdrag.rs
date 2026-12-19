//! Dragging a tab out of its window into a new one, and dropping a dragged-out tab
//! onto another window's tabs to join it. The page moves with its tab (it isn't
//! reloaded): only its parent window changes.
//!
//! How a drag-out goes: the tab leaves the strip (window.rs `pulled_out`), Flint
//! opens a window holding just that tab with the tab under the pointer, and hands
//! the move to Windows (so dragging to a screen edge snaps it, as with any window).
//! While it moves, another Flint window's strip under the tab shows where it would
//! land; letting go there moves the tab in and closes the dragged window.

use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
    Graphics::Gdi::{ClientToScreen, ScreenToClient},
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, ReleaseCapture, VK_LBUTTON, VK_RBUTTON},
        WindowsAndMessaging::{
            GW_HWNDFIRST, GW_HWNDNEXT, GetCursorPos, GetSystemMetrics, GetWindow, GetWindowPlacement, GetWindowRect, IsIconic, IsWindowVisible, PostMessageW,
            SM_SWAPBUTTON, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos, WINDOWPLACEMENT, WM_SYSCOMMAND,
        },
    },
};

use crate::{
    app::App,
    window::{Hit, Torn},
};

/// SC_MOVE with HTCAPTION: Windows' "move this window with the mouse" (the same
/// as pressing on a title bar).
const SC_DRAG_MOVE: usize = 0xF012;

/// Whether the mouse's main button is physically held (the right one, for a
/// left-handed mouse setup).
pub fn button_held() -> bool {
    let button = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 { VK_RBUTTON } else { VK_LBUTTON };
    unsafe { GetAsyncKeyState(button.0 as i32) < 0 }
}

fn window_size(hwnd: HWND) -> (i32, i32) {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut r);
    }
    (r.right - r.left, r.bottom - r.top)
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
        // Hand the mouse back: Windows' window move takes it next.
        unsafe {
            let _ = ReleaseCapture();
        }
        let Some(ti) = w.tabs.iter().position(|t| t.id == id) else { return };
        let grab = (drag.grab_x, drag.grab_y);
        if w.tabs.len() == 1 {
            // Nothing to split off: move the whole window, which can then be dropped
            // onto another window's tabs. (A maximized window stays put, as with
            // any window: there's nowhere to move it.)
            if !w.maximized() {
                let s = w.layout.scale.max(1.0);
                let mut at = POINT { x: (x * s).round() as i32, y: (y * s).round() as i32 };
                unsafe {
                    let _ = ClientToScreen(src, &mut at);
                }
                w.torn = Some(Torn { size: window_size(src), grab_x: grab.0, grab_y: grab.1 });
                self.carry_window(wi, at);
            }
            return;
        }
        let private = w.private;
        let scale = w.layout.scale.max(1.0);
        // The new window gets the source window's normal (not maximized) size.
        let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        let mut pointer = POINT { x: (x * scale).round() as i32, y: (y * scale).round() as i32 };
        unsafe {
            let _ = GetWindowPlacement(src, &mut wp);
            let _ = ClientToScreen(src, &mut pointer);
        }
        let n = wp.rcNormalPosition;
        let (width, height) = ((n.right - n.left).max(500), (n.bottom - n.top).max(400));

        let tab = self.take_tab(wi, ti);
        let before = self.windows.len();
        // Placed roughly first; lined up exactly below once its layout is known.
        let rect = [pointer.x - (grab.0 * scale) as i32 - 60, pointer.y - (grab.1 * scale) as i32 - 8, width, height];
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
        // Put the grabbed spot of the new window's tab right under the pointer.
        let l = &nw.layout;
        let s = l.scale.max(1.0);
        if let Some(r0) = l.tabs.first() {
            let gx = grab.0.min(r0.w() - 4.0).max(4.0);
            let gy = grab.1.min(r0.h() - 4.0).max(4.0);
            let mut at = POINT { x: ((r0.l + gx) * s).round() as i32, y: ((r0.t + gy) * s).round() as i32 };
            let mut wr = RECT::default();
            unsafe {
                let _ = ClientToScreen(nh, &mut at);
                let _ = GetWindowRect(nh, &mut wr);
                let _ = SetWindowPos(
                    nh,
                    None,
                    wr.left + pointer.x - at.x,
                    wr.top + pointer.y - at.y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            nw.torn = Some(Torn { size: window_size(nh), grab_x: gx, grab_y: gy });
        }
        self.carry_window(nwi, pointer);
    }

    /// Lets the mouse carry window `wi` (a dragged-out tab) until the button is let
    /// go. If it already was, the drag ends where the window is. (Asking Windows to
    /// move a window with no button down would stick it to the pointer.) `at` is
    /// where the drag is, on screen: the pointer must really be there, so a drag that
    /// didn't come from this mouse (a test, a remote tool) never takes it over.
    fn carry_window(&mut self, wi: usize, at: POINT) {
        let hwnd = self.windows[wi].hwnd;
        let mut cursor = POINT::default();
        let near = unsafe { GetCursorPos(&mut cursor) }.is_ok() && (cursor.x - at.x).abs() <= 80 && (cursor.y - at.y).abs() <= 80;
        if near && button_held() {
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_SYSCOMMAND, WPARAM(SC_DRAG_MOVE), LPARAM(0));
            }
        } else {
            self.torn_dropped(wi);
        }
    }

    /// For a dragged-out tab's window: the Flint window whose tab strip is under the
    /// dragged tab, and where in it the tab would go (window index, tab index, and
    /// the marker's position in DIPs along that strip).
    /// `dx`, `dy`: how far the window is about to move (WM_MOVING comes before the move).
    fn drop_target(&self, wi: usize, dx: i32, dy: i32) -> Option<(usize, usize, f32)> {
        let w = &self.windows[wi];
        let torn = w.torn?;
        if w.tabs.len() != 1 {
            return None;
        }
        let pinned = w.tabs[0].pinned;
        let s = w.layout.scale.max(1.0);
        let r0 = *w.layout.tabs.first()?;
        let mut pt = POINT { x: ((r0.l + torn.grab_x) * s).round() as i32, y: ((r0.t + torn.grab_y) * s).round() as i32 };
        unsafe {
            let _ = ClientToScreen(w.hwnd, &mut pt);
        }
        pt.x += dx;
        pt.y += dy;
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
        unsafe {
            let _ = ScreenToClient(t.hwnd, &mut c);
        }
        let ts = l.scale.max(1.0);
        let (x, y) = (c.x as f32 / ts, c.y as f32 / ts);
        let on_strip = if l.vertical {
            x >= 0.0 && x <= l.side.r + 10.0
        } else {
            y >= -10.0 && y <= l.tab_row + 10.0
        };
        if !on_strip {
            return None;
        }
        // Before the first shown tab whose middle is past the point.
        let pos = if l.vertical { y } else { x };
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

    /// A window moved: if it's a dragged-out tab, show where it would land.
    pub fn torn_moving(&mut self, wi: usize, dx: i32, dy: i32) {
        if self.windows[wi].torn.is_none() {
            return;
        }
        let target = self.drop_target(wi, dx, dy);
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
    }

    /// The mouse let go of a moving window: a dragged-out tab over another window's
    /// tabs joins that window.
    pub fn torn_dropped(&mut self, wi: usize) {
        let target = self.drop_target(wi, 0, 0);
        let Some(torn) = self.windows[wi].torn.take() else { return };
        for w in self.windows.iter_mut() {
            if w.drop_mark.take().is_some() {
                w.invalidate();
            }
        }
        // Windows snapped it to a screen edge (its size changed): keep it apart.
        if window_size(self.windows[wi].hwnd) != torn.size {
            return;
        }
        if let Some((to, at, _)) = target {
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
