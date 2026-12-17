//! The bookmarks bar, the star button, bookmark menus and importing from other
//! browsers (the importing itself runs on a worker thread, see import.rs).

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        UI::WindowsAndMessaging::*,
    },
    core::{HSTRING, w},
};

use crate::{
    app::{App, WM_APP_IMPORT_DONE, after, dispatch},
    bookmarks::Node,
    import::{self, Outcome, Source},
    render::RectF,
    util::is_web_url,
    window::{BarItem, BarSlot, MenuItem, client_to_screen, popup_menu},
};

const ITEM_MAX_TEXT: f32 = 150.0;
const OVERFLOW_W: f32 = 28.0;

impl App {
    /// Places the bookmarks bar buttons (needs text measuring, so it lives here
    /// rather than in `compute_layout`).
    pub fn layout_bookmarks_bar(&mut self, wi: usize) {
        let (gfx, bm) = (&self.gfx, &self.bookmarks);
        let l = &mut self.windows[wi].layout;
        l.bar_items.clear();
        if l.bar.is_empty() {
            return;
        }
        let font = &gfx.fonts.tab;
        let (top, bottom) = (l.bar.t + 3.0, l.bar.b - 3.0);
        let width_of = |label: &str| {
            if label.is_empty() { 30.0 } else { 8.0 + 16.0 + 6.0 + gfx.text_width(label, font).min(ITEM_MAX_TEXT).ceil() + 10.0 }
        };
        let mut x = 6.0;
        let mut right = l.w - 6.0;
        if !bm.other.is_empty() {
            let label = "Other bookmarks".to_string();
            let wd = width_of(&label);
            l.bar_items.push(BarItem {
                r: RectF::new(right - wd, top, right, bottom),
                slot: BarSlot::Other,
                label,
                url: None,
            });
            right -= wd + 4.0;
        }
        if bm.bar.is_empty() {
            let label = "Import bookmarks from another browser".to_string();
            let wd = gfx.text_width(&label, font).ceil() + 16.0;
            l.bar_items.push(BarItem { r: RectF::new(x, top, (x + wd).min(right), bottom), slot: BarSlot::Hint, label, url: None });
            return;
        }
        let widths: Vec<f32> = bm.bar.iter().map(|n| width_of(&n.label())).collect();
        let total: f32 = widths.iter().map(|w| w + 2.0).sum();
        let limit = if x + total <= right { right } else { right - OVERFLOW_W - 2.0 };
        for (i, (node, wd)) in bm.bar.iter().zip(&widths).enumerate() {
            if x + wd > limit {
                l.bar_items.push(BarItem {
                    r: RectF::new(right - OVERFLOW_W, top, right, bottom),
                    slot: BarSlot::Overflow(i),
                    label: "»".into(),
                    url: None,
                });
                break;
            }
            l.bar_items.push(BarItem {
                r: RectF::new(x, top, x + wd, bottom),
                slot: BarSlot::Node(node.id),
                label: node.label(),
                url: node.url.clone(),
            });
            x += wd + 2.0;
        }
    }

    /// Re-lays out every window (after bookmarks or settings changed) and refreshes open
    /// Bookmarks pages.
    pub fn relayout_all(&mut self) {
        for wi in 0..self.windows.len() {
            self.layout(wi);
            self.windows[wi].invalidate();
        }
        self.notify_pages("bookmarks");
    }

    pub fn active_bookmarked(&self, wi: usize) -> bool {
        let w = &self.windows[wi];
        w.tabs.get(w.active).is_some_and(|t| self.bookmarks.contains_url(&t.url))
    }

    /// Star button / Ctrl+D: bookmark the page on the bar, or remove its bookmark.
    pub fn toggle_bookmark(&mut self, wi: usize) {
        let w = &self.windows[wi];
        let Some(tab) = w.tabs.get(w.active) else { return };
        if !is_web_url(&tab.url) {
            return;
        }
        let (url, title) = (tab.url.clone(), tab.display_title());
        let removed = self.bookmarks.remove_url(&url);
        if removed.is_empty() {
            self.bookmarks.add(&title, &url);
        } else {
            self.offer_bookmark_undo(wi, removed);
        }
        self.relayout_all();
    }

    /// "Bookmark removed [Undo]" in window `wi`.
    pub fn offer_bookmark_undo(&mut self, wi: usize, removed: Vec<crate::bookmarks::Removed>) {
        let text = if removed.len() == 1 { "Bookmark removed".to_string() } else { format!("{} bookmarks removed", removed.len()) };
        let bar = crate::bar::Bar::message(crate::render::glyph::STAR, text).with_button("Undo", move |app, _| {
            app.bookmarks.put_back(removed);
            app.relayout_all();
            app.notify_pages("bookmarks");
        });
        self.show_bar(wi, bar);
        self.notify_pages("bookmarks");
    }

    pub fn toggle_bookmarks_bar(&mut self) {
        self.settings.show_bookmarks_bar = !self.settings.show_bookmarks_bar;
        self.settings.save();
        self.relayout_all();
    }

    pub fn bar_item_clicked(&mut self, wi: usize, i: usize, new_tab: bool) {
        let Some(item) = self.windows[wi].layout.bar_items.get(i).cloned() else { return };
        let nodes: Vec<Node> = match &item.slot {
            BarSlot::Node(id) => match self.bookmarks.find(*id) {
                Some(n) if !n.is_folder() => {
                    let url = n.url.clone().unwrap_or_default();
                    return self.open_bookmark(wi, url, new_tab);
                }
                Some(n) => n.children.clone(),
                None => return,
            },
            BarSlot::Overflow(from) => self.bookmarks.bar.get(*from..).unwrap_or_default().to_vec(),
            BarSlot::Other => self.bookmarks.other.clone(),
            BarSlot::Hint => {
                let w = &self.windows[wi];
                let at = client_to_screen(w.hwnd, item.r.l, item.r.b + 2.0, w.layout.scale);
                return self.show_import_menu(wi, at);
            }
        };
        let w = &self.windows[wi];
        let hwnd = w.hwnd;
        let (sx, sy) = client_to_screen(hwnd, item.r.l, item.r.b + 2.0, w.layout.scale);
        after(move || {
            if let Some(url) = bookmark_menu(hwnd, &nodes, sx, sy) {
                dispatch(move |app| {
                    if let Some(wi) = app.window_index(hwnd) {
                        app.open_bookmark(wi, url, false);
                    }
                });
            }
        });
    }

    /// Opens a bookmark here, or in a background tab (Ctrl-click or middle-click).
    fn open_bookmark(&mut self, wi: usize, url: String, new_tab: bool) {
        if new_tab {
            let at = self.windows[wi].active + 1;
            self.add_tab(wi, &url, Some(at), false);
        } else {
            self.navigate(wi, url, false, false);
        }
    }

    pub fn bar_context_menu(&mut self, wi: usize, i: Option<usize>, x: f32, y: f32) {
        let w = &self.windows[wi];
        let hwnd = w.hwnd;
        let (sx, sy) = client_to_screen(hwnd, x, y, w.layout.scale);
        let node = i
            .and_then(|i| w.layout.bar_items.get(i))
            .and_then(|b| if let BarSlot::Node(id) = b.slot { self.bookmarks.find(id).cloned() } else { None });
        let mut items = Vec::new();
        if let Some(n) = &node {
            if n.is_folder() {
                let links = n.children.iter().filter(|c| !c.is_folder()).count();
                items.push(MenuItem { enabled: links > 0, ..MenuItem::new(1, &format!("Open all ({links}) in new tabs")) });
                items.push(MenuItem::new(3, "Delete folder"));
            } else {
                items.push(MenuItem::new(1, "Open in new tab"));
                items.push(MenuItem::new(2, "Open in new window"));
                items.push(MenuItem::separator());
                items.push(MenuItem::new(3, "Delete"));
            }
            items.push(MenuItem::separator());
        }
        items.push(MenuItem { checked: self.settings.show_bookmarks_bar, ..MenuItem::new(4, "Show bookmarks bar\tCtrl+Shift+B") });
        items.push(MenuItem { enabled: !self.importing, ..MenuItem::new(5, "Import bookmarks and history...") });
        after(move || {
            let choice = popup_menu(hwnd, &items, sx, sy);
            dispatch(move |app| {
                let Some(wi) = app.window_index(hwnd) else { return };
                match (choice, &node) {
                    (1, Some(n)) if n.is_folder() => {
                        let mut at = app.windows[wi].active + 1;
                        for c in n.children.iter().filter_map(|c| c.url.clone()) {
                            app.add_tab(wi, &c, Some(at), false);
                            at += 1;
                        }
                    }
                    (1, Some(n)) => app.open_bookmark(wi, n.url.clone().unwrap_or_default(), true),
                    (2, Some(n)) => app.open_new_window(vec![n.url.clone().unwrap_or_default()]),
                    (3, Some(n)) => {
                        if let Some(r) = app.bookmarks.remove(n.id) {
                            app.offer_bookmark_undo(wi, vec![r]);
                            app.relayout_all();
                        }
                    }
                    (4, _) => app.toggle_bookmarks_bar(),
                    (5, _) => app.show_import_menu(wi, (sx, sy)),
                    _ => {}
                }
            });
        });
    }

    /// Lists the browsers Flint can import from; picking one starts the import.
    pub fn show_import_menu(&mut self, wi: usize, at: (i32, i32)) {
        let hwnd = self.windows[wi].hwnd;
        if self.importing {
            return;
        }
        let sources = import::detect();
        if sources.is_empty() {
            after(move || unsafe {
                MessageBoxW(
                    Some(hwnd),
                    w!("Flint didn't find Opera GX, Chrome or Edge on this PC, so there's nothing to import."),
                    w!("Import bookmarks and history"),
                    MB_OK | MB_ICONINFORMATION,
                );
            });
            return;
        }
        let mut items = vec![MenuItem { enabled: false, ..MenuItem::new(1000, "Import bookmarks and history from:") }];
        items.extend(sources.iter().enumerate().map(|(i, s)| MenuItem::new(i as u32 + 1, &s.label)));
        after(move || {
            let choice = popup_menu(hwnd, &items, at.0, at.1) as usize;
            if choice == 0 || choice > sources.len() {
                return;
            }
            let source = sources[choice - 1].clone();
            dispatch(move |app| app.start_import(hwnd, source));
        });
    }

    fn start_import(&mut self, hwnd: HWND, source: Source) {
        if self.importing {
            return;
        }
        self.importing = true;
        let data_dir = self.data_dir.clone();
        let msg_hwnd = self.msg_hwnd.0 as isize;
        let reply_to = hwnd.0 as isize;
        crate::log!("import from {} ({}) started", source.label, source.profile.display());
        std::thread::spawn(move || {
            let outcome = import::run(&source, &data_dir);
            let boxed = Box::new((reply_to, outcome));
            let ptr = Box::into_raw(boxed) as isize;
            unsafe {
                let msg_hwnd = HWND(msg_hwnd as *mut _);
                if PostMessageW(Some(msg_hwnd), WM_APP_IMPORT_DONE, WPARAM(0), LPARAM(ptr)).is_err() {
                    drop(Box::from_raw(ptr as *mut (isize, Outcome)));
                }
            }
        });
    }

    /// The worker finished: merge the bookmarks and report what came over.
    pub fn on_import_done(&mut self, reply_to: isize, outcome: Outcome) {
        self.importing = false;
        let (bookmarks, already) = self.bookmarks.import(&outcome.source, outcome.bar, outcome.other);
        self.favicons.clear_missing();
        self.relayout_all();
        let mut lines = vec![format!("Imported from {}:", outcome.source), String::new()];
        lines.push(format!("•  {} bookmark{}", thousands(bookmarks), if bookmarks == 1 { "" } else { "s" }));
        if already > 0 {
            lines.push(format!("    ({} you already had were skipped)", thousands(already)));
        }
        lines.push(format!("•  {} history entr{}", thousands(outcome.history), if outcome.history == 1 { "y" } else { "ies" }));
        if !outcome.errors.is_empty() {
            lines.push(String::new());
            lines.push("Some things couldn't be imported:".into());
            lines.extend(outcome.errors.iter().map(|e| format!("•  {e}")));
        }
        let icon = if outcome.errors.is_empty() { MB_ICONINFORMATION } else { MB_ICONWARNING };
        let text = HSTRING::from(lines.join("\n"));
        let owner = self.windows.iter().map(|w| w.hwnd).find(|h| h.0 as isize == reply_to).or(self.windows.first().map(|w| w.hwnd));
        after(move || unsafe {
            MessageBoxW(owner, &text, w!("Import bookmarks and history"), MB_OK | icon);
        });
    }
}

fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Shows a (nested) menu of bookmarks and returns the chosen link. Pumps messages:
/// call only via `after`.
fn bookmark_menu(hwnd: HWND, nodes: &[Node], x: i32, y: i32) -> Option<String> {
    unsafe fn build(nodes: &[Node], urls: &mut Vec<String>) -> Option<HMENU> {
        let menu = unsafe { CreatePopupMenu() }.ok()?;
        if nodes.is_empty() {
            let _ = unsafe { AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, w!("(empty)")) };
        }
        for n in nodes {
            let mut label: String = n.label().chars().take(60).collect();
            if label.chars().count() < n.label().chars().count() {
                label.push('…');
            }
            let label = HSTRING::from(label.replace('&', "&&"));
            if n.is_folder() {
                if let Some(sub) = unsafe { build(&n.children, urls) } {
                    let _ = unsafe { AppendMenuW(menu, MF_POPUP, sub.0 as usize, &label) };
                }
            } else if let Some(url) = &n.url {
                urls.push(url.clone());
                let _ = unsafe { AppendMenuW(menu, MF_STRING, urls.len(), &label) };
            }
        }
        Some(menu)
    }
    let mut urls = Vec::new();
    unsafe {
        let menu = build(nodes, &mut urls)?;
        let r = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_TOPALIGN, x, y, None, hwnd, None);
        let _ = DestroyMenu(menu);
        let id = r.0 as usize;
        (id > 0).then(|| urls.get(id - 1).cloned()).flatten()
    }
}
