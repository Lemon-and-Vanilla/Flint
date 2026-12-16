//! Keyboard shortcuts and the commands they (and menus) run.
//! Page shortcuts the engine already handles (Ctrl+F, Ctrl+P, F5, Ctrl+R, Alt+Left,
//! zoom, F12) are left to it when a page has focus.

use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::app::App;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    NewTab,
    NewWindow,
    CloseTab,
    CloseWindow,
    ReopenClosedTab,
    NextTab,
    PrevTab,
    SelectTab(usize),
    LastTab,
    FocusAddressBar,
    Fullscreen,
    Downloads,
    Reload,
    Back,
    Forward,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Print,
    DevTools,
    Exit,
    Bookmark,
    ToggleBookmarksBar,
    PrivateWindow,
    History,
    BookmarkManager,
    Passwords,
    Settings,
    CommandPalette,
    ToggleVerticalTabs,
    Extensions,
    ExtensionStore,
    /// An extension's keyboard shortcut: the key and Ctrl/Shift/Alt (bits 0/1/2).
    ExtShortcut(u16, u8),
}

/// Flint's own shortcuts that extensions can't take over (as in Chrome).
fn reserved(cmd: Cmd) -> bool {
    matches!(
        cmd,
        Cmd::NewTab
            | Cmd::NewWindow
            | Cmd::CloseTab
            | Cmd::CloseWindow
            | Cmd::ReopenClosedTab
            | Cmd::NextTab
            | Cmd::PrevTab
            | Cmd::SelectTab(_)
            | Cmd::LastTab
            | Cmd::PrivateWindow
            | Cmd::Exit
    )
}

/// `in_ui`: focus is in Flint's own interface (address bar), not a page, so page
/// shortcuts the engine would normally handle must be handled here too. Extensions'
/// shortcuts come before Flint's, except the reserved ones.
pub fn match_key(vk: u32, ctrl: bool, shift: bool, alt: bool, in_ui: bool) -> Option<Cmd> {
    let own = match_own_key(vk, ctrl, shift, alt, in_ui);
    if !own.is_some_and(reserved) && crate::extensions::shortcut_for(ctrl, shift, alt, vk).is_some() {
        let mods = ctrl as u8 | (shift as u8) << 1 | (alt as u8) << 2;
        return Some(Cmd::ExtShortcut(vk as u16, mods));
    }
    own
}

fn match_own_key(vk: u32, ctrl: bool, shift: bool, alt: bool, in_ui: bool) -> Option<Cmd> {
    let vk = VIRTUAL_KEY(vk as u16);
    let digit = (vk.0 >= b'1' as u16 && vk.0 <= b'9' as u16).then(|| (vk.0 - b'0' as u16) as usize);
    let cmd = match (ctrl, shift, alt, vk) {
        (true, false, false, k) if k.0 == b'T' as u16 => Cmd::NewTab,
        (true, true, false, k) if k.0 == b'T' as u16 => Cmd::ReopenClosedTab,
        (true, false, false, k) if k.0 == b'N' as u16 => Cmd::NewWindow,
        (true, false, false, k) if k.0 == b'W' as u16 => Cmd::CloseTab,
        (true, false, false, VK_F4) => Cmd::CloseTab,
        (true, true, false, k) if k.0 == b'W' as u16 => Cmd::CloseWindow,
        (true, false, false, VK_TAB) | (true, false, false, VK_NEXT) => Cmd::NextTab,
        (true, true, false, VK_TAB) | (true, false, false, VK_PRIOR) => Cmd::PrevTab,
        (true, false, false, _) if digit == Some(9) => Cmd::LastTab,
        (true, false, false, _) if digit.is_some() => Cmd::SelectTab(digit.unwrap() - 1),
        (true, false, false, k) if k.0 == b'L' as u16 => Cmd::FocusAddressBar,
        (false, false, true, k) if k.0 == b'D' as u16 => Cmd::FocusAddressBar,
        (false, false, false, VK_F6) => Cmd::FocusAddressBar,
        (false, false, false, VK_F11) => Cmd::Fullscreen,
        (true, false, false, k) if k.0 == b'J' as u16 => Cmd::Downloads,
        (true, true, false, k) if k.0 == b'Q' as u16 => Cmd::Exit,
        (true, false, false, k) if k.0 == b'D' as u16 => Cmd::Bookmark,
        (true, true, false, k) if k.0 == b'B' as u16 => Cmd::ToggleBookmarksBar,
        (true, true, false, k) if k.0 == b'N' as u16 => Cmd::PrivateWindow,
        (true, false, false, k) if k.0 == b'H' as u16 => Cmd::History,
        (true, true, false, k) if k.0 == b'O' as u16 => Cmd::BookmarkManager,
        (true, false, false, k) if k.0 == b'K' as u16 => Cmd::CommandPalette,
        (true, true, false, VK_OEM_COMMA) => Cmd::ToggleVerticalTabs,
        // The rest only when the address bar has focus (pages handle these themselves).
        (true, false, false, k) if in_ui && k.0 == b'R' as u16 => Cmd::Reload,
        (false, false, false, VK_F5) if in_ui => Cmd::Reload,
        (false, false, true, VK_LEFT) if in_ui => Cmd::Back,
        (false, false, true, VK_RIGHT) if in_ui => Cmd::Forward,
        (true, false, false, VK_OEM_PLUS) | (true, false, false, VK_ADD) if in_ui => Cmd::ZoomIn,
        (true, false, false, VK_OEM_MINUS) | (true, false, false, VK_SUBTRACT) if in_ui => Cmd::ZoomOut,
        (true, false, false, k) if in_ui && k.0 == b'0' as u16 => Cmd::ZoomReset,
        (true, false, false, k) if in_ui && k.0 == b'P' as u16 => Cmd::Print,
        (false, false, false, VK_F12) if in_ui => Cmd::DevTools,
        _ => return None,
    };
    Some(cmd)
}

impl App {
    pub fn exec(&mut self, wi: usize, cmd: Cmd) {
        if wi >= self.windows.len() {
            return;
        }
        let n = self.windows[wi].tabs.len();
        let active = self.windows[wi].active;
        match cmd {
            Cmd::NewTab => self.new_tab(wi),
            Cmd::NewWindow => self.open_new_window(Vec::new()),
            Cmd::CloseTab => self.close_tab(wi, active),
            Cmd::CloseWindow => self.close_window(wi),
            Cmd::ReopenClosedTab => self.reopen_closed_tab(wi),
            Cmd::NextTab => self.activate_tab(wi, (active + 1) % n),
            Cmd::PrevTab => self.activate_tab(wi, (active + n - 1) % n),
            Cmd::SelectTab(i) => {
                if i < n {
                    self.activate_tab(wi, i)
                }
            }
            Cmd::LastTab => self.activate_tab(wi, n - 1),
            Cmd::FocusAddressBar => self.focus_omnibox(wi, true),
            Cmd::Fullscreen => {
                let on = self.windows[wi].fullscreen.is_none();
                self.set_fullscreen(wi, on);
            }
            Cmd::Downloads => self.toggle_downloads(wi),
            Cmd::Reload => self.reload_or_stop(wi),
            Cmd::Back => self.go_back(wi),
            Cmd::Forward => self.go_forward(wi),
            Cmd::ZoomIn => self.zoom(wi, 0.1),
            Cmd::ZoomOut => self.zoom(wi, -0.1),
            Cmd::ZoomReset => self.zoom(wi, 0.0),
            Cmd::Print => self.print(wi),
            Cmd::DevTools => self.dev_tools(wi),
            Cmd::Exit => self.quit(),
            Cmd::Bookmark => self.toggle_bookmark(wi),
            Cmd::ToggleBookmarksBar => self.toggle_bookmarks_bar(),
            Cmd::PrivateWindow => self.open_private_window(),
            Cmd::History => self.open_internal(wi, "flint://history"),
            Cmd::BookmarkManager => self.open_internal(wi, "flint://bookmarks"),
            Cmd::Passwords => self.open_internal(wi, "flint://passwords"),
            Cmd::Settings => self.open_internal(wi, "flint://settings"),
            Cmd::CommandPalette => self.open_palette(wi),
            Cmd::Extensions => self.open_internal(wi, "flint://extensions"),
            Cmd::ExtensionStore => self.navigate(wi, crate::extensions::STORE_URL.to_string(), false, true),
            Cmd::ExtShortcut(vk, mods) => {
                let (ctrl, shift, alt) = (mods & 1 != 0, mods & 2 != 0, mods & 4 != 0);
                if let Some((id, name)) = crate::extensions::shortcut_for(ctrl, shift, alt, vk as u32) {
                    self.run_extension_command(wi, &id, &name);
                }
            }
            Cmd::ToggleVerticalTabs => {
                let v = if self.settings.vertical_tabs() { "top" } else { "vertical" };
                self.set_setting("tab_layout", &serde_json::Value::from(v));
            }
        }
    }
}
