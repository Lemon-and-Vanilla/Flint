//! The command palette (Ctrl+K): the address bar in a special mode that finds open
//! tabs, Flint commands, bookmarks and history in one list.

use crate::{
    app::App,
    omnibox::{Kind, Suggestion},
    shortcuts::Cmd,
    util::strip_scheme,
};

/// (name, shortcut shown, command, extra words that should find it)
const COMMANDS: &[(&str, &str, Cmd, &str)] = &[
    ("New tab", "Ctrl+T", Cmd::NewTab, "open"),
    ("New window", "Ctrl+N", Cmd::NewWindow, "open"),
    ("New private window", "Ctrl+Shift+N", Cmd::PrivateWindow, "incognito inprivate"),
    ("Reopen closed tab or window", "Ctrl+Shift+T", Cmd::ReopenClosedTab, "undo restore window"),
    ("History", "Ctrl+H", Cmd::History, "visited"),
    ("Bookmarks", "Ctrl+Shift+O", Cmd::BookmarkManager, "favorites manager organize"),
    ("Passwords", "", Cmd::Passwords, "logins keys"),
    ("Settings", "", Cmd::Settings, "options preferences search engine clear data cookies cache import theme dark light color accent appearance compact density toolbar buttons"),
    ("Extensions", "", Cmd::Extensions, "addons add-ons plugins manage"),
    ("Get extensions from the Chrome Web Store", "", Cmd::ExtensionStore, "addons add-ons plugins install store"),
    ("Turn vertical tabs on or off", "Ctrl+Shift+,", Cmd::ToggleVerticalTabs, "sidebar side layout"),
    ("Bookmark this page", "Ctrl+D", Cmd::Bookmark, "star favorite save"),
    ("Show or hide bookmarks bar", "Ctrl+Shift+B", Cmd::ToggleBookmarksBar, "favorites toolbar"),
    ("Downloads", "Ctrl+J", Cmd::Downloads, "files"),
    ("Full screen", "F11", Cmd::Fullscreen, "fullscreen"),
    ("Zoom in", "Ctrl+Plus", Cmd::ZoomIn, "bigger larger"),
    ("Zoom out", "Ctrl+Minus", Cmd::ZoomOut, "smaller"),
    ("Reset zoom", "Ctrl+0", Cmd::ZoomReset, "actual size 100"),
    ("Print", "Ctrl+P", Cmd::Print, "pdf"),
    ("Developer tools", "F12", Cmd::DevTools, "devtools inspect console"),
    ("Close tab", "Ctrl+W", Cmd::CloseTab, ""),
    ("Close window", "Ctrl+Shift+W", Cmd::CloseWindow, ""),
    ("Exit Flint", "Ctrl+Shift+Q", Cmd::Exit, "quit"),
];

const TAB_PREFIX: &str = "flint-tab:";
const CMD_PREFIX: &str = "flint-cmd:";

/// Every word of the query appears somewhere in the haystack.
fn matches(query: &[String], hay: &str) -> bool {
    let hay = hay.to_lowercase();
    query.iter().all(|w| hay.contains(w.as_str()))
}

impl App {
    pub fn open_palette(&mut self, wi: usize) {
        self.leave_fullscreen(wi);
        if !self.windows[wi].layout.chrome {
            return;
        }
        let w = &mut self.windows[wi];
        w.omnibox.palette = true;
        crate::omnibox::set_text(w.edit, "");
        w.omnibox.user_text.clear();
        w.omnibox.completion = None;
        crate::omnibox::set_cue_text(w.edit, "Search tabs, commands, bookmarks and history");
        self.focus_omnibox(wi, true);
        self.update_suggestions(wi);
    }

    pub fn close_palette(&mut self, wi: usize) {
        let w = &mut self.windows[wi];
        if !w.omnibox.palette {
            return;
        }
        w.omnibox.palette = false;
        crate::omnibox::set_cue(w.edit);
        self.sync_omnibox(wi);
    }

    pub fn palette_suggestions(&mut self, wi: usize, text: &str, max: usize) -> Vec<Suggestion> {
        let query: Vec<String> = text.to_lowercase().split_whitespace().map(str::to_string).collect();
        let mut out = Vec::new();
        // Open tabs (in every window; the current tab last since you're already there).
        let current = self.windows[wi].tabs.get(self.windows[wi].active).map(|t| t.id);
        let mut tabs = Vec::new();
        for (i, w) in self.windows.iter().enumerate() {
            if w.private != self.windows[wi].private {
                continue;
            }
            for t in &w.tabs {
                let title = t.display_title();
                if Some(t.id) == current || !matches(&query, &format!("{title} {}", t.url)) {
                    continue;
                }
                let detail = if i == wi { "Switch to tab".to_string() } else { "Switch to tab in another window".into() };
                tabs.push(Suggestion { kind: Kind::Tab, title, detail, url: format!("{TAB_PREFIX}{}", t.id), fill: text.into() });
            }
        }
        let tab_cap = if query.is_empty() { 5 } else { 4 };
        out.extend(tabs.into_iter().take(tab_cap));
        // Commands.
        let cmd_cap = if query.is_empty() { max.saturating_sub(out.len()) } else { 4 };
        out.extend(
            COMMANDS
                .iter()
                .enumerate()
                .filter(|(_, (name, _, _, words))| !query.is_empty() && matches(&query, &format!("{name} {words}")) || query.is_empty())
                .take(cmd_cap)
                .map(|(i, (name, keys, _, _))| Suggestion {
                    kind: Kind::Command,
                    title: (*name).into(),
                    detail: (*keys).into(),
                    url: format!("{CMD_PREFIX}{i}"),
                    fill: text.into(),
                }),
        );
        if query.is_empty() {
            out.truncate(max);
            return out;
        }
        // Bookmarks, then history.
        for m in self.bookmarks.search(text, 3) {
            if out.len() >= max || out.iter().any(|s| s.url == m.url) {
                continue;
            }
            out.push(Suggestion { kind: Kind::Bookmark, title: m.title, detail: strip_scheme(&m.url).into(), url: m.url.clone(), fill: m.url });
        }
        if !self.windows[wi].private {
            for m in self.history().map(|h| h.suggest(text, 8)).unwrap_or_default() {
                if out.len() >= max.saturating_sub(1) {
                    break;
                }
                if out.iter().any(|s| s.url == m.url) {
                    continue;
                }
                // Many pages of one site often share a title: show that site once.
                let host = crate::util::host_of(&m.url);
                if !m.title.is_empty()
                    && out.iter().any(|s| s.kind == Kind::History && s.title == m.title && crate::util::host_of(&s.url) == host)
                {
                    continue;
                }
                let stripped = strip_scheme(&m.url).to_string();
                out.push(Suggestion {
                    kind: Kind::History,
                    title: if m.title.is_empty() { stripped.clone() } else { m.title.clone() },
                    detail: stripped,
                    url: m.url.clone(),
                    fill: m.url,
                });
            }
        }
        // Finally, searching the web for it.
        out.push(Suggestion {
            kind: Kind::Search,
            title: text.into(),
            detail: format!("{} Search", crate::util::search_engine_name()),
            url: crate::util::search_url(text),
            fill: text.into(),
        });
        out.truncate(max);
        out
    }

    /// Runs a palette row. Returns false if it is an ordinary address to open.
    pub fn palette_run(&mut self, wi: usize, url: &str) -> bool {
        if let Some(id) = url.strip_prefix(TAB_PREFIX).and_then(|s| s.parse::<u64>().ok()) {
            self.close_palette(wi);
            if let Some((twi, ti)) = self.find_tab(id) {
                self.activate_tab(twi, ti);
                if twi != wi {
                    crate::window::bring_to_front(self.windows[twi].hwnd);
                }
                self.focus_page(twi);
            }
            return true;
        }
        if let Some(i) = url.strip_prefix(CMD_PREFIX).and_then(|s| s.parse::<usize>().ok()) {
            self.close_palette(wi);
            if let Some((_, _, cmd, _)) = COMMANDS.get(i) {
                if !matches!(cmd, Cmd::CommandPalette) {
                    self.focus_page(wi);
                }
                self.exec(wi, *cmd);
            }
            return true;
        }
        false
    }
}
