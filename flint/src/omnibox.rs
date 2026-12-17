//! The address bar: a native edit box (fast, full IME/clipboard support) inside a
//! drawn pill, Chrome-style inline completion, and a suggestions popup.

use std::cell::Cell;

use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute},
            Gdi::{BeginPaint, ClientToScreen, EndPaint, InvalidateRect, PAINTSTRUCT},
        },
        UI::{
            Controls::{EM_GETSEL, EM_SETSEL},
            Input::KeyboardAndMouse::*,
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, w},
};

use crate::{
    app::{App, dispatch, with_app},
    render::{RectF, Target, glyph},
    shortcuts,
    util::{input_to_url, is_blank, looks_like_url, strip_scheme},
};

pub const POPUP_CLASS: &str = "Flint.Suggestions";
const ROW_H: f32 = 36.0;
const MAX_ROWS: usize = 7;

thread_local! {
    /// Set while Flint itself changes the text, so EN_CHANGE is ignored.
    static SUPPRESS: Cell<bool> = const { Cell::new(false) };
    /// Set while the user deletes text, so inline completion doesn't re-add it.
    static DELETING: Cell<bool> = const { Cell::new(false) };
    static SELECT_ALL_ON_UP: Cell<bool> = const { Cell::new(false) };
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Search,
    Url,
    History,
    Bookmark,
    /// An open tab (command palette).
    Tab,
    /// A Flint command (command palette).
    Command,
}

#[derive(Clone, Debug)]
pub struct Suggestion {
    pub kind: Kind,
    pub title: String,
    pub detail: String,
    pub url: String,
    /// Text shown in the edit box when this row is selected with the arrow keys.
    pub fill: String,
}

#[derive(Default)]
pub struct Omnibox {
    pub focused: bool,
    pub user_text: String,
    pub suggestions: Vec<Suggestion>,
    pub selected: Option<usize>,
    pub hover: Option<usize>,
    pub popup_visible: bool,
    pub popup_target: Option<Target>,
    /// URL that the inline completion currently stands for.
    pub completion: Option<(String, String)>,
    /// Command palette mode (Ctrl+K).
    pub palette: bool,
}

pub fn create_edit(parent: HWND, instance: HINSTANCE) -> windows::core::Result<HWND> {
    unsafe {
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE((ES_AUTOHSCROLL | ES_LEFT) as u32),
            0,
            0,
            10,
            10,
            Some(parent),
            None,
            Some(instance),
            None,
        )?;
        let _ = SetWindowSubclass(edit, Some(edit_subclass), 1, parent.0 as usize);
        // Cue text (needs common controls 6, enabled by the app manifest).
        set_cue(edit);
        Ok(edit)
    }
}

/// The grey hint text in the empty address bar ("Search Google or type a URL").
pub fn set_cue(edit: HWND) {
    set_cue_text(edit, &format!("Search {} or type a URL", crate::util::search_engine_name()));
}

pub fn set_cue_text(edit: HWND, text: &str) {
    let cue = HSTRING::from(text);
    unsafe {
        SendMessageW(edit, 0x1501 /* EM_SETCUEBANNER */, Some(WPARAM(1)), Some(LPARAM(cue.as_ptr() as isize)));
    }
}

pub fn create_popup(owner: HWND, instance: HINSTANCE) -> windows::core::Result<HWND> {
    unsafe {
        let popup = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            &HSTRING::from(POPUP_CLASS),
            w!(""),
            WS_POPUP,
            0,
            0,
            10,
            10,
            Some(owner),
            None,
            Some(instance),
            None,
        )?;
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            popup,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as *const _,
            std::mem::size_of_val(&pref) as u32,
        );
        Ok(popup)
    }
}

pub fn set_text(edit: HWND, text: &str) {
    SUPPRESS.with(|s| s.set(true));
    unsafe {
        let _ = SetWindowTextW(edit, &HSTRING::from(text));
    }
    SUPPRESS.with(|s| s.set(false));
}

pub fn get_text(edit: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(edit).max(0) as usize;
        let mut buf = vec![0u16; len + 1];
        let n = GetWindowTextW(edit, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..n])
    }
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn get_selection(edit: HWND) -> (usize, usize) {
    let (mut start, mut end) = (0u32, 0u32);
    unsafe {
        SendMessageW(
            edit,
            EM_GETSEL,
            Some(WPARAM(&mut start as *mut u32 as usize)),
            Some(LPARAM(&mut end as *mut u32 as isize)),
        );
    }
    (start as usize, end as usize)
}

fn set_selection(edit: HWND, start: isize, end: isize) {
    unsafe {
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(start as usize)), Some(LPARAM(end)));
    }
}

/// EN_* notifications arrive at the main window as WM_COMMAND.
pub fn on_edit_notification(main: HWND, _edit: HWND, code: u32) {
    match code {
        EN_CHANGE => {
            if SUPPRESS.with(|s| s.get()) {
                return;
            }
            let deleting = DELETING.with(|d| d.get());
            dispatch(move |app| {
                if let Some(wi) = app.window_index(main) {
                    app.omnibox_changed(wi, deleting);
                }
            });
        }
        EN_SETFOCUS | EN_KILLFOCUS => {
            let focused = code == EN_SETFOCUS;
            dispatch(move |app| {
                if let Some(wi) = app.window_index(main) {
                    app.omnibox_focus_changed(wi, focused);
                }
            });
        }
        _ => {}
    }
}

extern "system" fn edit_subclass(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, main: usize) -> LRESULT {
    let main = HWND(main as *mut _);
    unsafe {
        match msg {
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = wp.0 as u32;
                let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                let alt = GetKeyState(VK_MENU.0 as i32) < 0;
                if let Some(cmd) = shortcuts::match_key(vk, ctrl, shift, alt, true) {
                    dispatch(move |app| {
                        if let Some(wi) = app.window_index(main) {
                            app.exec(wi, cmd);
                        }
                    });
                    return LRESULT(0);
                }
                let key = VIRTUAL_KEY(vk as u16);
                if matches!(key, VK_RETURN | VK_ESCAPE | VK_UP | VK_DOWN) {
                    let modifier = alt || ctrl;
                    dispatch(move |app| {
                        if let Some(wi) = app.window_index(main) {
                            app.omnibox_key(wi, key, modifier);
                        }
                    });
                    return LRESULT(0);
                }
                if matches!(key, VK_BACK | VK_DELETE) {
                    DELETING.with(|d| d.set(true));
                    let r = DefSubclassProc(hwnd, msg, wp, lp);
                    DELETING.with(|d| d.set(false));
                    return r;
                }
                DefSubclassProc(hwnd, msg, wp, lp)
            }
            WM_CHAR => match wp.0 {
                // Swallow Enter/Escape/Ctrl+Enter (handled on key-down) to avoid the beep.
                0x0D | 0x0A | 0x1B => LRESULT(0),
                // Backspace deletes here (not on key-down, as Delete does): say so, or
                // the suggestion it removed is filled straight back in.
                0x08 => {
                    DELETING.with(|d| d.set(true));
                    let r = DefSubclassProc(hwnd, msg, wp, lp);
                    DELETING.with(|d| d.set(false));
                    r
                }
                // Ctrl+Backspace: delete the previous word (plain edit boxes insert a box).
                0x7F => {
                    let text: Vec<u16> = get_text(hwnd).encode_utf16().collect();
                    let (start, end) = get_selection(hwnd);
                    let (start, end) = (start.min(text.len()), end.min(text.len()));
                    let mut cut = start;
                    if start == end {
                        while cut > 0 && text[cut - 1] == b' ' as u16 {
                            cut -= 1;
                        }
                        while cut > 0 && !matches!(text[cut - 1], 0x20 | 0x2F | 0x2E | 0x3F | 0x26 | 0x3D | 0x2D) {
                            cut -= 1;
                        }
                    }
                    let mut new_text = text[..cut].to_vec();
                    new_text.extend_from_slice(&text[end..]);
                    DELETING.with(|d| d.set(true));
                    let _ = SetWindowTextW(hwnd, &HSTRING::from_wide(&new_text));
                    DELETING.with(|d| d.set(false));
                    set_selection(hwnd, cut as isize, cut as isize);
                    LRESULT(0)
                }
                _ => DefSubclassProc(hwnd, msg, wp, lp),
            },
            WM_LBUTTONDOWN => {
                if GetFocus() != hwnd {
                    SELECT_ALL_ON_UP.with(|s| s.set(true));
                }
                DefSubclassProc(hwnd, msg, wp, lp)
            }
            WM_LBUTTONUP => {
                let r = DefSubclassProc(hwnd, msg, wp, lp);
                if SELECT_ALL_ON_UP.with(|s| s.replace(false)) {
                    let (a, b) = get_selection(hwnd);
                    if a == b {
                        set_selection(hwnd, 0, -1);
                    }
                }
                r
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(hwnd, Some(edit_subclass), 1);
                DefSubclassProc(hwnd, msg, wp, lp)
            }
            _ => DefSubclassProc(hwnd, msg, wp, lp),
        }
    }
}

pub extern "system" fn popup_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let owner = GetWindow(hwnd, GW_OWNER).unwrap_or_default();
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                with_app(|app| {
                    if let Some(wi) = app.window_index(owner) {
                        app.paint_popup(wi);
                    }
                });
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_MOUSEMOVE | WM_LBUTTONDOWN => {
                let y = ((lp.0 >> 16) & 0xffff) as i16 as f32;
                let click = msg == WM_LBUTTONDOWN;
                dispatch(move |app| {
                    if let Some(wi) = app.window_index(owner) {
                        let s = app.windows[wi].layout.scale.max(1.0);
                        let row = ((y / s - 4.0) / ROW_H).floor();
                        let row = (row >= 0.0).then_some(row as usize);
                        if click {
                            if let Some(r) = row {
                                app.choose_suggestion(wi, r, false);
                            }
                        } else if app.windows[wi].omnibox.hover != row {
                            app.windows[wi].omnibox.hover = row;
                            let _ = InvalidateRect(Some(app.windows[wi].popup), None, false);
                        }
                    }
                });
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

impl App {
    pub fn focus_omnibox(&mut self, wi: usize, select_all: bool) {
        // In full screen the address bar is hidden: typing would go nowhere.
        self.leave_fullscreen(wi);
        let w = &mut self.windows[wi];
        w.omnibox.focused = true;
        unsafe {
            let _ = SetFocus(Some(w.edit));
        }
        if select_all {
            set_selection(w.edit, 0, -1);
        }
        w.invalidate();
    }

    /// Puts `text` in the address bar as if it was typed there (a key pressed on the
    /// new tab page), with suggestions.
    pub fn type_into_omnibox(&mut self, wi: usize, text: &str) {
        self.focus_omnibox(wi, false);
        let edit = self.windows[wi].edit;
        set_text(edit, text);
        let end = utf16_len(text) as isize;
        set_selection(edit, end, end);
        self.omnibox_changed(wi, false);
    }

    fn omnibox_focus_changed(&mut self, wi: usize, focused: bool) {
        let w = &mut self.windows[wi];
        w.omnibox.focused = focused;
        if !focused {
            self.hide_suggestions(wi);
            self.close_palette(wi);
        }
        self.windows[wi].invalidate();
    }

    /// Shows the active tab's address (or its unsent draft) in the address bar.
    pub fn sync_omnibox(&mut self, wi: usize) {
        let w = &mut self.windows[wi];
        let Some(tab) = w.tabs.get(w.active) else { return };
        let text = match &tab.draft {
            Some(d) => d.clone(),
            None if is_blank(&tab.url) => String::new(),
            None => crate::util::without_login(&tab.url),
        };
        if get_text(w.edit) != text {
            set_text(w.edit, &text);
        }
        w.omnibox.user_text = text;
        w.omnibox.completion = None;
    }

    fn omnibox_changed(&mut self, wi: usize, deleting: bool) {
        let edit = self.windows[wi].edit;
        let text = get_text(edit);
        let (sel_start, sel_end) = get_selection(edit);
        let caret_at_end = sel_start == sel_end && sel_end == utf16_len(&text);
        if self.windows[wi].omnibox.palette {
            self.windows[wi].omnibox.user_text = text;
            self.update_suggestions(wi);
            return;
        }
        {
            let w = &mut self.windows[wi];
            w.omnibox.user_text = text.clone();
            w.omnibox.completion = None;
            let active = w.active;
            w.tabs[active].draft = Some(text.clone());
        }
        // Inline completion: "git" -> "git[hub.com]" with the added part selected.
        if !deleting && caret_at_end && !text.is_empty() {
            let best = self.history().and_then(|h| h.inline_completion(&text));
            if let Some(m) = best {
                let stripped = strip_scheme(&m.url).trim_end_matches('/').to_string();
                if stripped.len() > text.len() && stripped.to_lowercase().starts_with(&text.to_lowercase()) {
                    let full = format!("{}{}", text, &stripped[text.len()..]);
                    set_text(edit, &full);
                    set_selection(edit, utf16_len(&text) as isize, utf16_len(&full) as isize);
                    self.windows[wi].omnibox.completion = Some((full, m.url.clone()));
                }
            }
        }
        self.update_suggestions(wi);
    }

    pub fn update_suggestions(&mut self, wi: usize) {
        let text = self.windows[wi].omnibox.user_text.trim().to_string();
        if self.windows[wi].omnibox.palette {
            let out = self.palette_suggestions(wi, &text, MAX_ROWS);
            let w = &mut self.windows[wi];
            w.omnibox.suggestions = out;
            w.omnibox.selected = Some(0);
            w.omnibox.hover = None;
            self.show_suggestions(wi);
            return;
        }
        if text.is_empty() {
            self.windows[wi].omnibox.suggestions.clear();
            self.hide_suggestions(wi);
            return;
        }
        let completion = self.windows[wi].omnibox.completion.clone();
        let mut out: Vec<Suggestion> = Vec::new();
        if let Some((full, url)) = &completion {
            out.push(Suggestion {
                kind: Kind::Url,
                title: full.clone(),
                detail: String::new(),
                url: url.clone(),
                fill: full.clone(),
            });
        }
        let search = Suggestion {
            kind: Kind::Search,
            title: text.clone(),
            detail: format!("{} Search", crate::util::search_engine_name()),
            url: crate::util::search_url(&text),
            fill: text.clone(),
        };
        if looks_like_url(&text) {
            if completion.is_none() {
                out.push(Suggestion {
                    kind: Kind::Url,
                    title: text.clone(),
                    detail: String::new(),
                    url: input_to_url(&text),
                    fill: text.clone(),
                });
            }
            out.push(search);
        } else {
            out.insert(0, search);
        }
        for m in self.bookmarks.search(&text, 3) {
            if out.len() >= MAX_ROWS - 1 {
                break;
            }
            if out.iter().any(|s| s.url == m.url) {
                continue;
            }
            let stripped = strip_scheme(&m.url).to_string();
            out.push(Suggestion { kind: Kind::Bookmark, title: m.title, detail: stripped, url: m.url.clone(), fill: m.url });
        }
        let history = self.history().map(|h| h.suggest(&text, 10)).unwrap_or_default();
        for m in history {
            if out.len() >= MAX_ROWS {
                break;
            }
            if out.iter().any(|s| s.url == m.url) {
                continue;
            }
            // Many pages of one site often share a title: show that site once.
            let host = crate::util::host_of(&m.url);
            if !m.title.is_empty()
                && out.iter().any(|s| s.kind != Kind::Search && s.title == m.title && crate::util::host_of(&s.url) == host)
            {
                continue;
            }
            let stripped = strip_scheme(&m.url).to_string();
            out.push(Suggestion {
                kind: Kind::History,
                title: if m.title.is_empty() { stripped.clone() } else { m.title.clone() },
                detail: stripped.clone(),
                url: m.url.clone(),
                fill: m.url.clone(),
            });
        }
        let w = &mut self.windows[wi];
        w.omnibox.suggestions = out;
        w.omnibox.selected = Some(0);
        w.omnibox.hover = None;
        self.show_suggestions(wi);
    }

    fn omnibox_key(&mut self, wi: usize, key: VIRTUAL_KEY, modifier: bool) {
        let edit = self.windows[wi].edit;
        match key {
            VK_RETURN => {
                let text = get_text(edit);
                if self.windows[wi].omnibox.palette {
                    let w = &self.windows[wi];
                    let chosen = w.omnibox.selected.and_then(|i| w.omnibox.suggestions.get(i)).map(|s| s.url.clone());
                    let Some(url) = chosen.or_else(|| (!text.trim().is_empty()).then(|| input_to_url(&text))) else { return };
                    self.hide_suggestions(wi);
                    if !self.palette_run(wi, &url) {
                        self.close_palette(wi);
                        self.navigate(wi, url, true, modifier);
                    }
                    return;
                }
                let w = &self.windows[wi];
                let chosen = w.omnibox.selected.filter(|_| w.omnibox.popup_visible).and_then(|i| w.omnibox.suggestions.get(i));
                let url = match chosen {
                    Some(s) if s.kind != Kind::Search || s.fill == text => s.url.clone(),
                    _ => match &w.omnibox.completion {
                        Some((full, url)) if *full == text => url.clone(),
                        _ => input_to_url(&text),
                    },
                };
                if text.trim().is_empty() {
                    return;
                }
                self.hide_suggestions(wi);
                self.navigate(wi, url, true, modifier);
            }
            VK_ESCAPE => {
                if self.windows[wi].omnibox.palette {
                    self.hide_suggestions(wi);
                    self.close_palette(wi);
                    let ti = self.windows[wi].active;
                    if !is_blank(&self.windows[wi].tabs[ti].url) {
                        self.focus_page(wi);
                    }
                    return;
                }
                if self.windows[wi].omnibox.popup_visible {
                    self.hide_suggestions(wi);
                    let user = self.windows[wi].omnibox.user_text.clone();
                    set_text(edit, &user);
                    set_selection(edit, utf16_len(&user) as isize, utf16_len(&user) as isize);
                } else {
                    let ti = self.windows[wi].active;
                    let had_draft = self.windows[wi].tabs[ti].draft.take().is_some();
                    self.sync_omnibox(wi);
                    if had_draft {
                        set_selection(edit, 0, -1);
                    } else if !is_blank(&self.windows[wi].tabs[ti].url) {
                        self.focus_page(wi);
                    }
                }
            }
            VK_UP | VK_DOWN => {
                let w = &mut self.windows[wi];
                let n = w.omnibox.suggestions.len();
                if !w.omnibox.popup_visible || n == 0 {
                    return;
                }
                let cur = w.omnibox.selected.unwrap_or(0);
                let next = if key == VK_DOWN { (cur + 1) % n } else { (cur + n - 1) % n };
                w.omnibox.selected = Some(next);
                if w.omnibox.palette {
                    unsafe {
                        let _ = InvalidateRect(Some(w.popup), None, false);
                    }
                    return;
                }
                let fill = w.omnibox.suggestions[next].fill.clone();
                set_text(edit, &fill);
                let len = utf16_len(&fill) as isize;
                set_selection(edit, len, len);
                unsafe {
                    let _ = InvalidateRect(Some(w.popup), None, false);
                }
            }
            _ => {}
        }
    }

    fn choose_suggestion(&mut self, wi: usize, row: usize, new_tab: bool) {
        let Some(s) = self.windows[wi].omnibox.suggestions.get(row).cloned() else { return };
        self.hide_suggestions(wi);
        if self.windows[wi].omnibox.palette {
            if self.palette_run(wi, &s.url) {
                return;
            }
            self.close_palette(wi);
        }
        self.navigate(wi, s.url, true, new_tab);
    }

    pub fn hide_suggestions(&mut self, wi: usize) {
        let w = &mut self.windows[wi];
        if w.omnibox.popup_visible {
            w.omnibox.popup_visible = false;
            unsafe {
                let _ = ShowWindow(w.popup, SW_HIDE);
            }
        }
    }

    fn show_suggestions(&mut self, wi: usize) {
        if self.windows[wi].omnibox.suggestions.is_empty() || !self.windows[wi].omnibox.focused {
            self.hide_suggestions(wi);
            return;
        }
        self.windows[wi].omnibox.popup_visible = true;
        self.position_popup(wi);
        let w = &self.windows[wi];
        unsafe {
            let _ = ShowWindow(w.popup, SW_SHOWNA);
            let _ = InvalidateRect(Some(w.popup), None, false);
        }
    }

    pub fn position_popup(&mut self, wi: usize) {
        let w = &mut self.windows[wi];
        let s = w.layout.scale;
        let pill = w.layout.omnibox;
        let rows = w.omnibox.suggestions.len().min(MAX_ROWS) as f32;
        let mut pt = POINT { x: (pill.l * s) as i32, y: ((pill.b + 4.0) * s) as i32 };
        unsafe {
            let _ = ClientToScreen(w.hwnd, &mut pt);
            let _ = SetWindowPos(
                w.popup,
                None,
                pt.x,
                pt.y,
                (pill.w() * s) as i32,
                ((rows * ROW_H + 8.0) * s) as i32,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
        if let Some(t) = &w.omnibox.popup_target {
            t.resize(w.popup, None);
        }
    }

    fn paint_popup(&mut self, wi: usize) {
        let w = &mut self.windows[wi];
        if w.omnibox.popup_target.is_none() {
            w.omnibox.popup_target = Target::new(&self.gfx, w.popup, w.dpi, None).ok();
        }
        let w = &self.windows[wi];
        let Some(target) = &w.omnibox.popup_target else { return };
        target.set_dpi(w.dpi);
        let Some(frame) = target.begin() else { return };
        let p = target.painter(&self.gfx);
        let t = &self.theme;
        let width = w.layout.omnibox.w();
        p.clear(t.popup);
        for (i, s) in w.omnibox.suggestions.iter().take(MAX_ROWS).enumerate() {
            let top = 4.0 + i as f32 * ROW_H;
            let row = RectF::new(4.0, top, width - 4.0, top + ROW_H);
            if w.omnibox.selected == Some(i) {
                p.round(row, 6.0, t.popup_selected);
            } else if w.omnibox.hover == Some(i) {
                p.round(row, 6.0, t.hover);
            }
            let g = match s.kind {
                Kind::Search => glyph::SEARCH,
                Kind::Url => glyph::GLOBE,
                Kind::History => glyph::HISTORY,
                Kind::Bookmark => glyph::STAR,
                Kind::Tab => glyph::TAB,
                Kind::Command => glyph::COMMAND,
            };
            p.icon(g, RectF::new(12.0, top, 40.0, top + ROW_H), t.text_dim, true);
            let split = if s.detail.is_empty() { width - 16.0 } else { 48.0 + (width - 64.0) * 0.55 };
            p.text(&s.title, RectF::new(48.0, top, split - 8.0, top + ROW_H), &self.gfx.fonts.ui, t.text);
            if !s.detail.is_empty() {
                p.text(&s.detail, RectF::new(split, top, width - 16.0, top + ROW_H), &self.gfx.fonts.ui_small, t.text_dim);
            }
        }
        let _ = target.end(frame);
    }
}
