//! Browser windows: custom title bar with tabs, toolbar, layout, mouse input,
//! menus and fullscreen.

use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            Dwm::{
                DWMSBT_MAINWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmDefWindowProc, DwmExtendFrameIntoClientArea,
                DwmSetWindowAttribute,
            },
            Gdi::*,
        },
        UI::{
            Controls::{MARGINS, WM_MOUSELEAVE},
            HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
            Input::KeyboardAndMouse::{
                GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent,
                VK_CONTROL, VK_MENU, VK_SHIFT,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, w},
};

use crate::{
    app::{App, after, dispatch, with_app},
    omnibox::{self, Omnibox},
    render::{RectF, Target},
    shortcuts::{self, Cmd},
    single_instance,
    tab::Tab,
    theme::Theme,
    util::is_web_url,
};

pub const MAIN_CLASS: &str = "Flint.Window";

// Layout sizes, in DIPs.
pub struct Metrics {
    pub tab_row: f32,
    pub tab_row_max: f32,
    pub toolbar: f32,
    pub bar: f32,
    pub infobar: f32,
    pub button_w: f32,
    pub button_h: f32,
    /// Height of a tab in the vertical tab list.
    pub side_row: f32,
}

pub const COMFORTABLE: Metrics = Metrics {
    tab_row: 40.0,
    tab_row_max: 34.0,
    toolbar: 44.0,
    bar: 32.0,
    infobar: 40.0,
    button_w: 36.0,
    button_h: 32.0,
    side_row: 36.0,
};

pub const COMPACT: Metrics = Metrics {
    tab_row: 34.0,
    tab_row_max: 30.0,
    toolbar: 38.0,
    bar: 28.0,
    infobar: 36.0,
    button_w: 32.0,
    button_h: 28.0,
    side_row: 30.0,
};

const CAPTION_W: f32 = 46.0;
const TAB_MAX_W: f32 = 240.0;
const TAB_MIN_W: f32 = 44.0;
/// Width of top tabs once they no longer fit and the strip scrolls: wide enough for a title.
const TAB_SCROLL_W: f32 = 120.0;
const PINNED_W: f32 = 44.0;
pub const SIDEBAR_W: f32 = 248.0;
pub const SIDEBAR_COLLAPSED_W: f32 = 52.0;
/// The address bar doesn't grow past this in the vertical-tabs layout, leaving the rest
/// of the top row free for dragging the window.
const OMNIBOX_MAX_W: f32 = 1000.0;

thread_local! {
    /// Each window's address bar colours: (background brush, text, background), by
    /// window handle. Kept outside the app state so painting never has to wait for it.
    static EDIT_COLORS: std::cell::RefCell<std::collections::HashMap<isize, (HBRUSH, u32, u32)>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Which optional toolbar buttons are shown.
#[derive(Clone, Copy)]
pub struct Buttons {
    pub forward: bool,
    pub reload: bool,
    pub shield: bool,
    pub downloads: bool,
    pub star: bool,
    pub key: bool,
    pub extensions: bool,
    pub profile: bool,
}

impl Default for Buttons {
    fn default() -> Buttons {
        Buttons { forward: true, reload: true, shield: true, downloads: true, star: true, key: true, extensions: true, profile: true }
    }
}

/// Everything besides the window size and tabs that decides the layout.
#[derive(Clone, Default)]
pub struct LayoutOpts {
    pub maximized: bool,
    pub fullscreen: bool,
    pub bookmarks_bar: bool,
    /// The current site has saved passwords (the key button may show).
    pub key: bool,
    /// The bar above the page: none, "Save password?" (Save / Never / close), or
    /// "Add to Flint" (one wide button / close) or a plain message (close only).
    pub infobar: Infobar,
    pub vertical: bool,
    pub collapsed: bool,
    pub compact: bool,
    pub private: bool,
    pub buttons: Buttons,
    /// How far the vertical tab list is scrolled.
    pub side_scroll: f32,
    /// Top tabs: the first unpinned tab shown when they don't all fit.
    pub strip_first: usize,
    /// Pinned extensions (IDs) to show as toolbar buttons.
    pub pins: Vec<String>,
    /// Width of the docked extension side panel (0: none).
    pub panel: f32,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Infobar {
    #[default]
    None,
    Password,
    WithButton,
    Message,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Hit {
    #[default]
    None,
    Caption,
    Tab(usize),
    TabClose(usize),
    NewTab,
    /// The "all tabs" list button, when the top tabs don't all fit.
    AllTabs,
    Min,
    Max,
    Close,
    Back,
    Forward,
    Reload,
    Omnibox,
    Shield,
    Downloads,
    Menu,
    /// The profile button.
    Profile,
    Toolbar,
    Star,
    /// The key button (saved passwords for this site).
    Key,
    /// A button on the "Save password?" bar.
    Info(crate::passwords_ui::InfoAction),
    /// An item on the bookmarks bar (index into `Layout::bar_items`).
    Bar(usize),
    BarEmpty,
    /// The collapse / expand button at the top of the vertical tab list.
    SideToggle,
    /// Empty space in the vertical tab list.
    SideEmpty,
    /// The puzzle-piece button (extensions menu).
    Extensions,
    /// A pinned extension's button (index into `Layout::ext_pins`).
    ExtPin(usize),
    /// The close button on the side panel's header.
    PanelClose,
    /// The rest of the side panel's header.
    PanelHead,
}

/// What a bookmarks-bar slot does when clicked.
#[derive(Clone, Debug, PartialEq)]
pub enum BarSlot {
    /// A bookmark or folder on the bar.
    Node(u64),
    /// "»": the bar items that didn't fit, starting at this index of the bar.
    Overflow(usize),
    /// The "Other bookmarks" folder at the right end.
    Other,
    /// "Import bookmarks…" link shown while the bar is empty.
    Hint,
}

#[derive(Clone, Debug)]
pub struct BarItem {
    pub r: RectF,
    pub slot: BarSlot,
    pub label: String,
    pub url: Option<String>,
}

#[derive(Default, Clone)]
pub struct Layout {
    pub scale: f32,
    pub w: f32,
    #[allow(dead_code)]
    pub h: f32,
    pub chrome: bool,
    pub tab_row: f32,
    pub tabs: Vec<RectF>,
    pub new_tab: RectF,
    pub min: RectF,
    pub max: RectF,
    pub close: RectF,
    pub toolbar: RectF,
    pub back: RectF,
    pub forward: RectF,
    pub reload: RectF,
    pub omnibox: RectF,
    pub edit: RectF,
    pub shield: RectF,
    pub downloads: RectF,
    pub menu: RectF,
    /// The profile button (a circle with the profile's initial).
    pub profile: RectF,
    pub star: RectF,
    pub key: RectF,
    /// The "Save password?" bar above the page, and its buttons.
    pub info: RectF,
    pub info_save: RectF,
    pub info_never: RectF,
    pub info_close: RectF,
    pub bar: RectF,
    pub bar_items: Vec<BarItem>,
    pub content: RectF,
    pub compact: bool,
    /// Tabs are in a sidebar (vertical tabs) rather than along the top.
    pub vertical: bool,
    pub collapsed: bool,
    /// The whole sidebar, its collapse button, and the scrolling list of tabs in it.
    pub side: RectF,
    pub side_toggle: RectF,
    pub side_list: RectF,
    pub side_scroll: f32,
    /// Top tabs that don't all fit: the first unpinned one shown, how many are shown,
    /// and the "all tabs" button (empty when everything fits).
    pub strip_first: usize,
    pub strip_shown: usize,
    pub all_tabs: RectF,
    /// The "Private" badge in private windows.
    pub badge: RectF,
    /// The puzzle-piece button and pinned extension buttons (with their IDs).
    pub ext_menu: RectF,
    pub ext_pins: Vec<(RectF, String)>,
    /// The docked extension side panel: all of it, its header with a close button, and
    /// where the extension's page goes.
    pub panel: RectF,
    pub panel_head: RectF,
    pub panel_close: RectF,
    pub panel_view: RectF,
}

impl Layout {
    pub fn metrics(&self) -> &'static Metrics {
        if self.compact { &COMPACT } else { &COMFORTABLE }
    }

    pub fn tab_close(&self, i: usize) -> RectF {
        let t = self.tabs[i];
        if self.vertical {
            let cy = (t.t + t.b) / 2.0;
            return RectF::new(t.r - 30.0, cy - 11.0, t.r - 8.0, cy + 11.0);
        }
        let cy = (t.t + self.tab_row) / 2.0;
        RectF::new(t.r - 30.0, cy - 11.0, t.r - 8.0, cy + 11.0)
    }

    /// Whether tab `i` shows its close button.
    pub fn shows_close(&self, i: usize, tabs: &[Tab], active: usize, hover: Hit) -> bool {
        let r = self.tabs[i];
        !tabs[i].pinned
            && (i == active || matches!(hover, Hit::Tab(h) | Hit::TabClose(h) if h == i))
            && if self.vertical { !self.collapsed } else { r.w() >= 60.0 }
    }

    pub fn hit(&self, x: f32, y: f32, tabs: &[Tab], active: usize, hover: Hit) -> Hit {
        if !self.chrome {
            return Hit::None;
        }
        if self.close.contains(x, y) {
            return Hit::Close;
        }
        if self.max.contains(x, y) {
            return Hit::Max;
        }
        if self.min.contains(x, y) {
            return Hit::Min;
        }
        let tab_at = |x: f32, y: f32| {
            for (i, r) in self.tabs.iter().enumerate() {
                if r.contains(x, y) {
                    if self.shows_close(i, tabs, active, hover) && self.tab_close(i).contains(x, y) {
                        return Some(Hit::TabClose(i));
                    }
                    return Some(Hit::Tab(i));
                }
            }
            None
        };
        if self.vertical && self.side.contains(x, y) {
            if self.side_toggle.contains(x, y) {
                return Hit::SideToggle;
            }
            if self.side_list.contains(x, y) {
                if let Some(h) = tab_at(x, y) {
                    return h;
                }
                if self.new_tab.contains(x, y) {
                    return Hit::NewTab;
                }
            }
            return Hit::SideEmpty;
        }
        if !self.vertical && y < self.tab_row {
            if let Some(h) = tab_at(x, y) {
                return h;
            }
            if self.new_tab.contains(x, y) {
                return Hit::NewTab;
            }
            if self.all_tabs.contains(x, y) {
                return Hit::AllTabs;
            }
            return Hit::Caption;
        }
        if self.toolbar.contains(x, y) {
            for (r, h) in [
                (self.star, Hit::Star),
                (self.key, Hit::Key),
                (self.back, Hit::Back),
                (self.forward, Hit::Forward),
                (self.reload, Hit::Reload),
                (self.shield, Hit::Shield),
                (self.downloads, Hit::Downloads),
                (self.menu, Hit::Menu),
                (self.profile, Hit::Profile),
                (self.ext_menu, Hit::Extensions),
                (self.omnibox, Hit::Omnibox),
            ] {
                if r.contains(x, y) {
                    return h;
                }
            }
            if let Some(i) = self.ext_pins.iter().position(|(r, _)| r.contains(x, y)) {
                return Hit::ExtPin(i);
            }
            // With vertical tabs the toolbar is the title bar: empty parts drag the window.
            return if self.vertical { Hit::Caption } else { Hit::Toolbar };
        }
        if self.bar.contains(x, y) {
            return self.bar_items.iter().position(|b| b.r.contains(x, y)).map_or(Hit::BarEmpty, Hit::Bar);
        }
        if self.panel_head.contains(x, y) {
            return if self.panel_close.contains(x, y) { Hit::PanelClose } else { Hit::PanelHead };
        }
        if self.info.contains(x, y) {
            use crate::passwords_ui::InfoAction;
            for (r, a) in [(self.info_save, InfoAction::Save), (self.info_never, InfoAction::Never), (self.info_close, InfoAction::Dismiss)] {
                if r.contains(x, y) {
                    return Hit::Info(a);
                }
            }
            return Hit::Toolbar;
        }
        Hit::None
    }
}

pub fn compute_layout(w_px: i32, h_px: i32, dpi: u32, tabs: &[Tab], o: &LayoutOpts) -> Layout {
    let scale = dpi as f32 / 96.0;
    let (w, h) = (w_px as f32 / scale, h_px as f32 / scale);
    let mut l = Layout {
        scale,
        w,
        h,
        chrome: !o.fullscreen,
        compact: o.compact,
        vertical: o.vertical,
        collapsed: o.collapsed,
        ..Default::default()
    };
    if o.fullscreen {
        l.content = RectF::new(0.0, 0.0, w, h);
        return l;
    }
    let m = l.metrics();
    let (bw, bh) = (m.button_w, m.button_h);

    // The row along the top: tabs, or (vertical tabs) the toolbar itself.
    let (ty, caption_h) = if o.vertical {
        (0.0, m.toolbar)
    } else {
        let tab_row = if o.maximized { m.tab_row_max } else { m.tab_row };
        l.tab_row = tab_row;
        (tab_row, tab_row.min(32.0))
    };
    l.close = RectF::new(w - CAPTION_W, 0.0, w, caption_h);
    l.max = RectF::new(w - 2.0 * CAPTION_W, 0.0, w - CAPTION_W, caption_h);
    l.min = RectF::new(w - 3.0 * CAPTION_W, 0.0, w - 2.0 * CAPTION_W, caption_h);
    if o.private {
        let cy = if o.vertical { m.toolbar / 2.0 } else { caption_h / 2.0 + if o.maximized { 0.0 } else { 2.0 } };
        l.badge = RectF::new(l.min.l - 82.0, cy - 11.0, l.min.l - 10.0, cy + 11.0);
    }

    if !o.vertical {
        let tab_row = l.tab_row;
        let tab_top = if o.maximized { 2.0 } else if o.compact { 5.0 } else { 7.0 };
        let strip_l = 8.0;
        let strip_r = w - 3.0 * CAPTION_W - 36.0 - 40.0; // leave a grab area before the caption buttons
        // Private windows: "+" and the all-tabs button must end before the badge.
        let strip_r = if l.badge.is_empty() { strip_r } else { strip_r.min(l.badge.l - 68.0) };
        let pinned = tabs.iter().filter(|t| t.pinned).count();
        let unpinned = tabs.len() - pinned;
        let avail = (strip_r - strip_l - pinned as f32 * PINNED_W).max(0.0);
        // When they don't all fit at the narrowest width, show a run of them (scrolled
        // with the mouse wheel) and an "all tabs" button; "+" always stays in view.
        let overflow = unpinned as f32 * TAB_MIN_W > avail;
        let (avail, shown) = if overflow {
            let avail = (avail - 36.0).max(TAB_MIN_W);
            (avail, ((avail / TAB_SCROLL_W) as usize).max(1))
        } else {
            (avail, unpinned)
        };
        let first = if overflow { o.strip_first.min(unpinned - shown) } else { 0 };
        l.strip_first = first;
        l.strip_shown = shown;
        let tab_w = if shown > 0 { (avail / shown as f32).min(TAB_MAX_W) } else { 0.0 };
        let mut x = strip_l;
        let mut u = 0;
        for t in tabs {
            if t.pinned {
                l.tabs.push(RectF::new(x, tab_top, x + PINNED_W, tab_row));
                x += PINNED_W;
                continue;
            }
            if u >= first && u < first + shown {
                l.tabs.push(RectF::new(x, tab_top, x + tab_w, tab_row));
                x += tab_w;
            } else {
                l.tabs.push(RectF::default()); // scrolled out of view
            }
            u += 1;
        }
        let ncy = (tab_top + tab_row) / 2.0;
        l.new_tab = RectF::new(x + 4.0, ncy - 14.0, x + 32.0, ncy + 14.0);
        if overflow {
            l.all_tabs = RectF::new(l.new_tab.r + 2.0, ncy - 14.0, l.new_tab.r + 30.0, ncy + 14.0);
        }
    }

    // Toolbar: back, forward, reload | address bar | shield, downloads, menu.
    l.toolbar = RectF::new(0.0, ty, w, ty + m.toolbar);
    let by = ty + (m.toolbar - bh) / 2.0;
    let button = |x: f32| RectF::new(x, by, x + bw, by + bh);
    let mut x = 6.0;
    let mut place_left = |shown: bool| {
        if !shown {
            return RectF::default();
        }
        let r = button(x);
        x = r.r + 2.0;
        r
    };
    l.back = place_left(true);
    l.forward = place_left(o.buttons.forward);
    l.reload = place_left(o.buttons.reload);
    let left_end = x - 2.0;
    let mut right = if o.vertical {
        (if l.badge.is_empty() { l.min.l } else { l.badge.l }) - 10.0
    } else {
        w - 6.0
    };
    let mut place_right = |shown: bool| {
        if !shown {
            return RectF::default();
        }
        let r = button(right - bw);
        right = r.l - 2.0;
        r
    };
    l.menu = place_right(true);
    l.profile = place_right(o.buttons.profile);
    l.downloads = place_right(o.buttons.downloads);
    l.shield = place_right(o.buttons.shield);
    l.ext_menu = place_right(o.buttons.extensions);
    // Pinned extensions, while the address bar keeps a usable width.
    for id in &o.pins {
        if right - bw < left_end + 8.0 + 260.0 {
            break;
        }
        let r = button(right - bw);
        right = r.l - 2.0;
        l.ext_pins.push((r, id.clone()));
    }
    let om_l = left_end + 8.0;
    let mut om_r = (right + 2.0 - 8.0).max(om_l + 50.0);
    if o.vertical {
        om_r = om_r.min(om_l + OMNIBOX_MAX_W);
    }
    l.omnibox = RectF::new(om_l, by, om_r, by + bh);
    let mut edit_r = om_r - 4.0;
    if o.buttons.star {
        l.star = RectF::new(om_r - 36.0, by, om_r - 4.0, by + bh);
        edit_r = l.star.l - 4.0;
    }
    if o.key && o.buttons.key {
        let r = edit_r + 4.0;
        l.key = RectF::new(r - 30.0, by, r, by + bh);
        edit_r = l.key.l - 2.0;
    }
    let inset = (bh - 20.0) / 2.0;
    l.edit = RectF::new(om_l + 36.0, by + inset, edit_r.max(om_l + 40.0), by + bh - inset);

    let mut top = ty + m.toolbar;
    if o.bookmarks_bar {
        l.bar = RectF::new(0.0, top, w, top + m.bar);
        top += m.bar;
    }

    // Vertical tabs: a sidebar down the left, under the toolbar.
    let mut content_l = 0.0;
    if o.vertical {
        let sw = if o.collapsed { SIDEBAR_COLLAPSED_W } else { SIDEBAR_W }.min(w / 2.0);
        content_l = sw;
        l.side = RectF::new(0.0, top, sw, h.max(top));
        let hy = top + 6.0;
        l.side_toggle = RectF::new(8.0, hy, 8.0 + bw, hy + bh);
        let list_t = l.side_toggle.b + 6.0;
        l.side_list = RectF::new(0.0, list_t, sw, h.max(list_t));
        let (row_l, row_r) = (6.0, sw - 6.0);
        let row_h = m.side_row;
        // Pinned tabs first, as a grid of icon tiles (one per row when collapsed).
        let mut y = list_t;
        let mut px = row_l;
        let tile_w = if o.collapsed { row_r - row_l } else { 46.0 };
        let mut pinned_any = false;
        for t in tabs.iter().filter(|t| t.pinned) {
            let _ = t;
            if px + tile_w > row_r + 0.5 {
                px = row_l;
                y += row_h + 4.0;
            }
            l.tabs.push(RectF::new(px, y, px + tile_w, y + row_h));
            px += tile_w + 4.0;
            pinned_any = true;
        }
        if pinned_any {
            y += row_h + 10.0;
        }
        for t in tabs.iter().filter(|t| !t.pinned) {
            let _ = t;
            l.tabs.push(RectF::new(row_l, y, row_r, y + row_h));
            y += row_h + 2.0;
        }
        l.new_tab = RectF::new(row_l, y, row_r, y + row_h);
        let total = l.new_tab.b + 6.0 - list_t;
        let max_scroll = (total - l.side_list.h()).max(0.0);
        let scroll = o.side_scroll.clamp(0.0, max_scroll);
        l.side_scroll = scroll;
        if scroll > 0.0 {
            for r in l.tabs.iter_mut().chain(std::iter::once(&mut l.new_tab)) {
                r.t -= scroll;
                r.b -= scroll;
            }
        }
    }

    // The side panel takes the right edge, under the toolbar (and bookmarks bar); the page
    // keeps at least half the width.
    let mut right = w;
    if o.panel > 0.0 {
        let pw = o.panel.min((w - content_l) * 0.5).floor();
        right = w - pw;
        l.panel = RectF::new(right, top, w, h.max(top));
        let head_h = m.infobar.min(36.0);
        l.panel_head = RectF::new(right + 1.0, top, w, top + head_h);
        let cy = top + head_h / 2.0;
        l.panel_close = RectF::new(w - 36.0, cy - 13.0, w - 8.0, cy + 13.0);
        l.panel_view = RectF::new(right + 1.0, top + head_h, w, h.max(top + head_h));
    }
    let w = right;
    if o.infobar != Infobar::None {
        l.info = RectF::new(content_l, top, w, top + m.infobar);
        let (bt, bb) = (top + 6.0, top + m.infobar - 6.0);
        l.info_close = RectF::new(w - 40.0, bt, w - 10.0, bb);
        match o.infobar {
            Infobar::Password => {
                l.info_never = RectF::new(l.info_close.l - 8.0 - 84.0, bt, l.info_close.l - 8.0, bb);
                l.info_save = RectF::new(l.info_never.l - 8.0 - 84.0, bt, l.info_never.l - 8.0, bb);
            }
            Infobar::WithButton => {
                l.info_save = RectF::new(l.info_close.l - 8.0 - 120.0, bt, l.info_close.l - 8.0, bb);
            }
            _ => {}
        }
        top += m.infobar;
    }
    l.content = RectF::new(content_l, top, w, h.max(top));
    l
}

pub struct Fullscreen {
    pub style: isize,
    pub placement: WINDOWPLACEMENT,
}

pub struct Drag {
    pub id: u64,
    pub start_x: f32,
    pub start_y: f32,
    pub dragging: bool,
    /// Where in the tab it was grabbed, from its top-left corner (DIPs).
    pub grab_x: f32,
    pub grab_y: f32,
    /// Where the pointer is now (DIPs), so the dragged tab can follow it.
    pub x: f32,
    pub y: f32,
}

/// A window that is a tab being dragged out (moving with the mouse): it can be
/// dropped on another window's tabs to join it.
#[derive(Clone, Copy)]
pub struct Torn {
    /// The window's size when the drag began: a different size at the end means
    /// Windows snapped it to a screen edge, so it stays its own window.
    pub size: (i32, i32),
    /// Where the tab was grabbed, from its top-left corner (DIPs).
    pub grab_x: f32,
    pub grab_y: f32,
}

pub struct BrowserWindow {
    pub hwnd: HWND,
    pub edit: HWND,
    pub popup: HWND,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub target: Option<Target>,
    pub dpi: u32,
    pub layout: Layout,
    pub hover: Hit,
    pub pressed: Hit,
    pub tracking: bool,
    pub tracking_nc: bool,
    pub drag: Option<Drag>,
    pub fullscreen: Option<Fullscreen>,
    pub omnibox: Omnibox,
    pub edit_brush: HBRUSH,
    pub edit_font: HFONT,
    pub mica: bool,
    /// Height (px) of the Mica glass area currently applied; only the tab strip is glass,
    /// so classic GDI controls (the address box) below it render opaque.
    pub glass_px: i32,
    pub is_active: bool,
    /// Whether the address bar had focus when the window was last deactivated.
    pub omnibox_had_focus: bool,
    /// Saved site icons drawn in this window, by host: (render target generation, bitmap).
    pub site_icons: std::collections::HashMap<String, (u64, Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap>)>,
    /// A private (InPrivate) window.
    pub private: bool,
    /// "Flint closed unexpectedly" bar, after a crash.
    pub notice: Option<crate::crash::Notice>,
    /// A short message bar ("Pop-up blocked", "Bookmark removed").
    pub bar: Option<crate::bar::Bar>,
    /// Set while this window is a dragged-out tab moving with the mouse.
    pub torn: Option<Torn>,
    /// Where a tab dragged over this window would land (a DIP position along the
    /// tab strip), drawn as a marker.
    pub drop_mark: Option<f32>,
    /// How far the vertical tab list is scrolled, in DIPs.
    pub side_scroll: f32,
    /// Top tabs: the first unpinned tab shown when they don't all fit.
    pub strip_first: usize,
    /// Wheel movement over the top tabs not yet a full notch.
    pub strip_wheel: i32,
    /// Width of the docked extension side panel, in DIPs (0: none).
    pub panel_w: f32,
    /// Pinned extensions' icons, by extension ID: (render target generation, bitmap).
    pub ext_icons: std::collections::HashMap<String, (u64, Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap>)>,
}

pub fn register_classes(instance: HINSTANCE) -> windows::core::Result<()> {
    unsafe {
        let cursor = LoadCursorW(None, IDC_ARROW)?;
        let icon = LoadIconW(Some(instance), PCWSTR_ICON).unwrap_or_else(|_| LoadIconW(None, IDI_APPLICATION).unwrap_or_default());
        let main = HSTRING::from(MAIN_CLASS);
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hIcon: icon,
            hIconSm: icon,
            hCursor: cursor,
            lpszClassName: windows::core::PCWSTR(main.as_ptr()),
            ..Default::default()
        });
        let popup = HSTRING::from(omnibox::POPUP_CLASS);
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(omnibox::popup_wndproc),
            hInstance: instance,
            hCursor: cursor,
            lpszClassName: windows::core::PCWSTR(popup.as_ptr()),
            ..Default::default()
        });
        let ext = HSTRING::from(crate::ext_popup::CLASS);
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(crate::ext_popup::popup_wndproc),
            hInstance: instance,
            hCursor: cursor,
            lpszClassName: windows::core::PCWSTR(ext.as_ptr()),
            ..Default::default()
        });
        let msg = HSTRING::from(single_instance::MESSAGE_CLASS);
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(crate::app::msg_wndproc),
            hInstance: instance,
            lpszClassName: windows::core::PCWSTR(msg.as_ptr()),
            ..Default::default()
        });
    }
    Ok(())
}

/// Resource id of the app icon (see build.rs / flint.rc).
const PCWSTR_ICON: windows::core::PCWSTR = windows::core::PCWSTR(1 as *const u16);

impl BrowserWindow {
    pub fn create(
        app: &mut App,
        tabs: Vec<Tab>,
        active: usize,
        placement: Option<([i32; 4], bool)>,
    ) -> windows::core::Result<BrowserWindow> {
        unsafe {
            let instance: HINSTANCE = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?.into();
            let (x, y, cw, ch) = match placement {
                Some((r, _)) => (r[0], r[1], r[2], r[3]),
                None => (CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT),
            };
            let hwnd = CreateWindowExW(
                WS_EX_APPWINDOW,
                &HSTRING::from(MAIN_CLASS),
                w!("Flint"),
                // No WS_SYSMENU: that hides Windows' own minimize / maximize / close buttons,
                // whose highlight doesn't work reliably over Flint's tab strip. Flint draws
                // them itself (and still reports them to Windows, for Snap Layouts).
                WINDOW_STYLE(WS_OVERLAPPEDWINDOW.0 & !WS_SYSMENU.0) | WS_CLIPCHILDREN,
                x,
                y,
                cw,
                ch,
                None,
                None,
                Some(instance),
                None,
            )?;
            if placement.is_none() {
                center_default(hwnd);
            }
            let dpi = GetDpiForWindow(hwnd).max(96);
            let mica = apply_frame(hwnd, &app.theme);
            let edit = omnibox::create_edit(hwnd, instance)?;
            let popup = omnibox::create_popup(hwnd, instance)?;
            let mut w = BrowserWindow {
                hwnd,
                edit,
                popup,
                tabs,
                active,
                target: None,
                dpi,
                layout: Layout::default(),
                hover: Hit::None,
                pressed: Hit::None,
                tracking: false,
                tracking_nc: false,
                drag: None,
                fullscreen: None,
                omnibox: Omnibox::default(),
                edit_brush: HBRUSH::default(),
                edit_font: HFONT::default(),
                mica,
                glass_px: -1,
                is_active: true,
                omnibox_had_focus: false,
                site_icons: Default::default(),
                private: false,
                notice: None,
                bar: None,
                torn: None,
                drop_mark: None,
                side_scroll: 0.0,
                strip_first: 0,
                strip_wheel: 0,
                panel_w: 0.0,
                ext_icons: Default::default(),
            };
            w.apply_theme(&app.theme);
            w.update_font();
            // Recalculate the frame now that WM_NCCALCSIZE is ours.
            let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            for (i, t) in w.tabs.iter_mut().enumerate() {
                if i != active {
                    t.hidden_since = Some(std::time::Instant::now());
                } else {
                    t.hidden_since = None;
                }
            }
            Ok(w)
        }
    }

    pub fn destroy(&mut self) {
        EDIT_COLORS.with(|m| m.borrow_mut().remove(&(self.hwnd.0 as isize)));
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            if !self.edit_brush.is_invalid() {
                let _ = DeleteObject(self.edit_brush.into());
            }
            if !self.edit_font.is_invalid() {
                let _ = DeleteObject(self.edit_font.into());
            }
        }
    }

    pub fn apply_theme(&mut self, theme: &Theme) {
        unsafe {
            let dark = windows::core::BOOL::from(theme.dark);
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark as *const _ as *const _,
                std::mem::size_of::<windows::core::BOOL>() as u32,
            );
            if !self.edit_brush.is_invalid() {
                let _ = DeleteObject(self.edit_brush.into());
            }
            self.edit_brush = CreateSolidBrush(COLORREF(theme.omnibox.colorref()));
            EDIT_COLORS.with(|m| {
                m.borrow_mut()
                    .insert(self.hwnd.0 as isize, (self.edit_brush, theme.text.colorref(), theme.omnibox.colorref()))
            });
            let _ = InvalidateRect(Some(self.edit), None, true);
        }
    }

    pub fn update_font(&mut self) {
        unsafe {
            if !self.edit_font.is_invalid() {
                let _ = DeleteObject(self.edit_font.into());
            }
            let height = -((14.0 * self.dpi as f32 / 96.0).round() as i32);
            self.edit_font = CreateFontW(
                height,
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                w!("Segoe UI Variable Text"),
            );
            SendMessageW(self.edit, WM_SETFONT, Some(WPARAM(self.edit_font.0 as usize)), Some(LPARAM(1)));
        }
    }

    pub fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// Redraws the tabs (for the loading spinner).
    pub fn invalidate_tab_row(&self) {
        let l = &self.layout;
        let r = if l.vertical { l.side_list } else { RectF::new(0.0, 0.0, l.w, l.tab_row) };
        let r = r.to_px(l.scale);
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), Some(&r), false);
        }
    }

    pub fn update_title(&self) {
        let title = self.tabs.get(self.active).map(|t| t.display_title()).unwrap_or_default();
        unsafe {
            let (me, many) = crate::profiles::current();
            let suffix = match (many, self.private) {
                (true, true) => format!("Flint ({}, Private)", me.name),
                (true, false) => format!("Flint ({})", me.name),
                (false, true) => "Flint (Private)".to_string(),
                (false, false) => "Flint".to_string(),
            };
            let _ = SetWindowTextW(self.hwnd, &HSTRING::from(format!("{title} - {suffix}")));
        }
    }

    /// Height in pixels of the area Flint draws (tab strip + toolbar, or the whole
    /// window when the tabs are in a sidebar).
    pub fn chrome_px(&self) -> u32 {
        let l = &self.layout;
        let bottom = if l.vertical { l.h } else { l.content.t };
        (bottom * l.scale).ceil().max(1.0) as u32
    }

    pub fn maximized(&self) -> bool {
        unsafe { IsZoomed(self.hwnd).as_bool() }
    }
}

/// Dark title bar, Mica backdrop and glass behind the whole client area.
fn apply_frame(hwnd: HWND, theme: &Theme) -> bool {
    unsafe {
        let dark = windows::core::BOOL::from(theme.dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const _,
            std::mem::size_of::<windows::core::BOOL>() as u32,
        );
        let backdrop = DWMSBT_MAINWINDOW;
        let mica = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const _ as *const _,
            std::mem::size_of_val(&backdrop) as u32,
        )
        .is_ok()
            && is_windows_11_22h2();
        mica
    }
}

fn is_windows_11_22h2() -> bool {
    // Mica via DWMWA_SYSTEMBACKDROP_TYPE needs build 22621+.
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let mut buf = [0u16; 32];
    let mut size = (buf.len() * 2) as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    };
    if ok.is_err() {
        return false;
    }
    let s = String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]);
    s.trim().parse::<u32>().map(|b| b >= 22621).unwrap_or(false)
}

/// Default size: 75% of the work area of the window's monitor (or the main one), centred.
fn center_default(hwnd: HWND) {
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(monitor, &mut mi).as_bool() {
            let wa = mi.rcWork;
            let (ww, wh) = (wa.right - wa.left, wa.bottom - wa.top);
            let (nw, nh) = (ww * 3 / 4, wh * 4 / 5);
            let _ = SetWindowPos(
                hwnd,
                None,
                wa.left + (ww - nw) / 2,
                wa.top + (wh - nh) / 2,
                nw,
                nh,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

pub fn show(hwnd: HWND, placement: Option<([i32; 4], bool)>) {
    unsafe {
        match placement {
            Some((r, maximized)) => {
                let rect = RECT { left: r[0], top: r[1], right: r[0] + r[2], bottom: r[1] + r[3] };
                let on_screen = !MonitorFromRect(&rect, MONITOR_DEFAULTTONULL).is_invalid();
                let wp = WINDOWPLACEMENT {
                    length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                    flags: WINDOWPLACEMENT_FLAGS(0),
                    showCmd: if maximized { SW_SHOWMAXIMIZED.0 as u32 } else { SW_SHOWNORMAL.0 as u32 },
                    rcNormalPosition: rect,
                    ..Default::default()
                };
                if on_screen {
                    let _ = SetWindowPlacement(hwnd, &wp);
                } else {
                    // Saved on a screen that's gone (a monitor unplugged): bring it back
                    // onto the main screen instead of opening where it can't be seen.
                    center_default(hwnd);
                    let _ = ShowWindow(hwnd, if maximized { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL });
                }
            }
            None => {
                let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            }
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn bring_to_front(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Normal-position rectangle (x, y, w, h) and maximized flag, for saving the session.
pub fn placement(hwnd: HWND, saved: Option<WINDOWPLACEMENT>) -> ([i32; 4], bool) {
    let wp = saved.unwrap_or_else(|| {
        let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        unsafe {
            let _ = GetWindowPlacement(hwnd, &mut wp);
        }
        wp
    });
    let r = wp.rcNormalPosition;
    let maximized = wp.showCmd == SW_SHOWMAXIMIZED.0 as u32
        || (wp.showCmd == SW_SHOWMINIMIZED.0 as u32 && wp.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0);
    ([r.left, r.top, r.right - r.left, r.bottom - r.top], maximized)
}

#[derive(Clone)]
pub struct MenuItem {
    pub id: u32,
    pub text: String,
    pub checked: bool,
    pub enabled: bool,
    /// A submenu (the item itself then can't be chosen).
    pub children: Vec<MenuItem>,
}

impl MenuItem {
    pub fn new(id: u32, text: &str) -> MenuItem {
        MenuItem { id, text: text.into(), checked: false, enabled: true, children: Vec::new() }
    }
    pub fn separator() -> MenuItem {
        MenuItem { id: 0, text: String::new(), checked: false, enabled: true, children: Vec::new() }
    }
}

fn build_menu(items: &[MenuItem]) -> Option<HMENU> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for item in items {
            if !item.children.is_empty() {
                if let Some(sub) = build_menu(&item.children) {
                    let _ = AppendMenuW(menu, MF_POPUP | MF_STRING, sub.0 as usize, &HSTRING::from(item.text.as_str()));
                }
            } else if item.id == 0 {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            } else {
                let mut flags = MF_STRING;
                if item.checked {
                    flags |= MF_CHECKED;
                }
                if !item.enabled {
                    flags |= MF_GRAYED;
                }
                let _ = AppendMenuW(menu, flags, item.id as usize, &HSTRING::from(item.text.as_str()));
            }
        }
        Some(menu)
    }
}

/// Like `popup_menu`, with the menu's right edge at `x`.
pub fn popup_menu_right(hwnd: HWND, items: &[MenuItem], x: i32, y: i32) -> u32 {
    show_menu(hwnd, items, x, y, TPM_RIGHTALIGN)
}

fn show_menu(hwnd: HWND, items: &[MenuItem], x: i32, y: i32, align: TRACK_POPUP_MENU_FLAGS) -> u32 {
    unsafe {
        let Some(menu) = build_menu(items) else { return 0 };
        let r = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | align | TPM_TOPALIGN, x, y, None, hwnd, None);
        // Destroys the submenus too.
        let _ = DestroyMenu(menu);
        r.0 as u32
    }
}

/// Shows a popup menu and returns the chosen id (0 = none). Pumps messages:
/// call only via `after`, never while the app state is borrowed.
pub fn popup_menu(hwnd: HWND, items: &[MenuItem], x: i32, y: i32) -> u32 {
    show_menu(hwnd, items, x, y, TPM_LEFTALIGN)
}

pub fn client_to_screen(hwnd: HWND, x: f32, y: f32, scale: f32) -> (i32, i32) {
    let mut pt = POINT { x: (x * scale) as i32, y: (y * scale) as i32 };
    unsafe {
        let _ = ClientToScreen(hwnd, &mut pt);
    }
    (pt.x, pt.y)
}

impl App {
    pub fn layout(&mut self, wi: usize) {
        let Some(w) = self.windows.get_mut(wi) else { return };
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(w.hwnd, &mut rc);
        }
        let bar = self.visible_bar(wi).map(|b| b.button.is_some());
        let Some(w) = self.windows.get_mut(wi) else { return };
        let s = &self.settings;
        let mut opts = LayoutOpts {
            maximized: w.maximized(),
            fullscreen: w.fullscreen.is_some(),
            bookmarks_bar: s.show_bookmarks_bar,
            key: false,
            infobar: match w.tabs.get(w.active) {
                Some(t) if t.pw_prompt.is_some() => Infobar::Password,
                Some(_) if w.notice.is_some() => Infobar::WithButton,
                Some(_) if bar.is_some() => {
                    if bar == Some(true) { Infobar::WithButton } else { Infobar::Message }
                }
                Some(t) => match &t.store_offer {
                    Some(o) if o.visible() && o.has_button() => Infobar::WithButton,
                    Some(o) if o.visible() => Infobar::Message,
                    _ => Infobar::None,
                },
                None => Infobar::None,
            },
            vertical: s.vertical_tabs(),
            collapsed: s.sidebar_collapsed,
            compact: s.compact(),
            private: w.private,
            buttons: Buttons {
                forward: s.shows("forward"),
                reload: s.shows("reload"),
                shield: s.shows("shield"),
                downloads: s.shows("downloads"),
                star: s.shows("star"),
                key: s.shows("key"),
                extensions: s.shows("extensions"),
                profile: s.shows("profile"),
            },
            side_scroll: w.side_scroll,
            strip_first: w.strip_first,
            pins: self.extensions.pins(w.private),
            panel: w.panel_w,
        };
        opts.key = opts.buttons.key && self.key_visible(wi);
        let w = &mut self.windows[wi];
        w.layout = compute_layout(rc.right, rc.bottom, w.dpi, &w.tabs, &opts);
        w.side_scroll = w.layout.side_scroll;
        w.strip_first = w.layout.strip_first;
        self.layout_bookmarks_bar(wi);
        let glass_theme = self.theme.glass;
        let w = &mut self.windows[wi];
        let scale = w.layout.scale;
        if w.mica {
            // Only the tab strip is glass (never with vertical tabs: the address box is
            // in the top row there, and it can't draw on glass).
            let glass_h = if glass_theme && !w.layout.vertical { w.layout.tab_row } else { 0.0 };
            let glass = (glass_h * scale).round() as i32;
            if glass != w.glass_px {
                w.glass_px = glass;
                let margins = MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: glass, cyBottomHeight: 0 };
                unsafe {
                    let _ = DwmExtendFrameIntoClientArea(w.hwnd, &margins);
                }
            }
        }
        unsafe {
            if w.layout.chrome {
                let e = w.layout.edit.to_px(scale);
                // Centre the edit box vertically on its font's line height.
                let line = (20.0 * scale).round() as i32;
                let top = e.top + ((e.bottom - e.top) - line) / 2;
                let _ = MoveWindow(w.edit, e.left, top, e.right - e.left, line, true);
                let _ = ShowWindow(w.edit, SW_SHOWNA);
            } else {
                let _ = ShowWindow(w.edit, SW_HIDE);
            }
        }
        let content = w.layout.content.to_px(scale);
        for t in &w.tabs {
            if let Some(v) = &t.view {
                unsafe {
                    let _ = v.controller.SetBounds(content);
                }
            }
        }
        if let Some(t) = &w.target {
            t.resize(w.hwnd, Some(w.chrome_px()));
        }
        if w.omnibox.popup_visible {
            self.position_popup(wi);
        }
        self.place_side_panel(wi);
        self.windows[wi].invalidate();
    }

    pub fn close_window(&mut self, wi: usize) {
        if wi < self.windows.len() {
            self.on_window_closed(wi);
        }
    }

    /// Leaves full screen (F11, or a page's video), so the toolbar is there to use.
    pub fn leave_fullscreen(&mut self, wi: usize) {
        if self.windows[wi].fullscreen.is_none() {
            return;
        }
        let w = &self.windows[wi];
        if let Some(view) = w.tabs.get(w.active).and_then(|t| t.view.as_ref()) {
            unsafe {
                let _ = view.webview.ExecuteScript(w!("document.fullscreenElement && document.exitFullscreen()"), None);
            }
        }
        self.set_fullscreen(wi, false);
    }

    pub fn set_fullscreen(&mut self, wi: usize, on: bool) {
        let w = &mut self.windows[wi];
        if on == w.fullscreen.is_some() {
            return;
        }
        unsafe {
            if on {
                let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                let _ = GetWindowPlacement(w.hwnd, &mut wp);
                let style = GetWindowLongPtrW(w.hwnd, GWL_STYLE);
                w.fullscreen = Some(Fullscreen { style, placement: wp });
                let monitor = MonitorFromWindow(w.hwnd, MONITOR_DEFAULTTONEAREST);
                let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(monitor, &mut mi);
                let m = mi.rcMonitor;
                SetWindowLongPtrW(w.hwnd, GWL_STYLE, (style & !(WS_OVERLAPPEDWINDOW.0 as isize)) | WS_POPUP.0 as isize);
                let _ = SetWindowPos(
                    w.hwnd,
                    Some(HWND_TOP),
                    m.left,
                    m.top,
                    m.right - m.left,
                    m.bottom - m.top,
                    SWP_FRAMECHANGED | SWP_NOOWNERZORDER,
                );
            } else if let Some(fs) = w.fullscreen.take() {
                SetWindowLongPtrW(w.hwnd, GWL_STYLE, fs.style);
                let _ = SetWindowPlacement(w.hwnd, &fs.placement);
                let _ = SetWindowPos(
                    w.hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER,
                );
            }
        }
        self.layout(wi);
    }

    fn hit(&self, wi: usize, x: f32, y: f32) -> Hit {
        let w = &self.windows[wi];
        w.layout.hit(x, y, &w.tabs, w.active, w.hover)
    }

    fn set_hover(&mut self, wi: usize, hit: Hit) {
        let w = &mut self.windows[wi];
        if w.hover != hit {
            w.hover = hit;
            w.invalidate();
        }
    }

    fn on_mouse_move(&mut self, wi: usize, x: f32, y: f32) {
        let w = &mut self.windows[wi];
        if !w.tracking {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: w.hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = TrackMouseEvent(&mut tme);
            }
            w.tracking = true;
            w.tracking_nc = false;
        }
        if let Some(drag) = &mut w.drag {
            if !drag.dragging && ((x - drag.start_x).abs() > 5.0 || (y - drag.start_y).abs() > 5.0) {
                drag.dragging = true;
            }
            if drag.dragging {
                drag.x = x;
                drag.y = y;
                let id = drag.id;
                if self.pulled_out(wi, x, y) {
                    self.tear_off(wi, id, x, y);
                    return;
                }
                self.drag_tab_to(wi, id, x, y);
                self.windows[wi].invalidate();
                return;
            }
        }
        let hit = self.hit(wi, x, y);
        self.set_hover(wi, hit);
    }

    fn drag_tab_to(&mut self, wi: usize, id: u64, x: f32, y: f32) {
        let w = &mut self.windows[wi];
        let Some(from) = w.tabs.iter().position(|t| t.id == id) else { return };
        let pinned = w.tabs[from].pinned;
        let l = &w.layout;
        // Pinned tabs in the sidebar form a grid: order is left to right, then down.
        let grid = l.vertical && pinned && !l.collapsed;
        // Target = the slot whose centre the cursor passed.
        let before = |r: &RectF| {
            let (cx, cy) = ((r.l + r.r) / 2.0, (r.t + r.b) / 2.0);
            if grid {
                y < r.t || (y < r.b && x < cx)
            } else if l.vertical {
                y < cy
            } else {
                x < cx
            }
        };
        let after = |r: &RectF| {
            let (cx, cy) = ((r.l + r.r) / 2.0, (r.t + r.b) / 2.0);
            if grid {
                y > r.b || (y > r.t && x > cx)
            } else if l.vertical {
                y > cy
            } else {
                x > cx
            }
        };
        let mut to = from;
        for (i, r) in l.tabs.iter().enumerate() {
            if w.tabs[i].pinned != pinned || r.is_empty() {
                continue;
            }
            if i < from && before(r) {
                to = to.min(i);
            } else if i > from && after(r) {
                to = i;
            }
        }
        if to != from {
            let active_id = w.tabs[w.active].id;
            let tab = w.tabs.remove(from);
            w.tabs.insert(to, tab);
            w.active = w.tabs.iter().position(|t| t.id == active_id).unwrap_or(0);
            self.layout(wi);
            self.mark_session_dirty();
        }
    }

    fn on_lbutton_down(&mut self, wi: usize, x: f32, y: f32) {
        let hit = self.hit(wi, x, y);
        let w = &mut self.windows[wi];
        w.pressed = hit;
        unsafe {
            SetCapture(w.hwnd);
        }
        match hit {
            Hit::Tab(i) => {
                let id = w.tabs[i].id;
                let r = w.layout.tabs[i];
                w.drag = Some(Drag {
                    id,
                    start_x: x,
                    start_y: y,
                    dragging: false,
                    grab_x: x - r.l,
                    grab_y: y - r.t,
                    x,
                    y,
                });
                if i != w.active {
                    self.activate_tab(wi, i);
                }
            }
            Hit::Omnibox => self.focus_omnibox(wi, true),
            _ => {}
        }
        self.windows[wi].invalidate();
    }

    fn on_lbutton_up(&mut self, wi: usize, x: f32, y: f32) {
        unsafe {
            let _ = ReleaseCapture();
        }
        let hit = self.hit(wi, x, y);
        let w = &mut self.windows[wi];
        let pressed = std::mem::take(&mut w.pressed);
        w.drag = None;
        w.invalidate();
        if pressed != hit {
            return;
        }
        match hit {
            Hit::TabClose(i) => self.close_tab(wi, i),
            Hit::NewTab => self.new_tab(wi),
            Hit::AllTabs => self.all_tabs_menu(wi),
            Hit::Back => self.go_back(wi),
            Hit::Forward => self.go_forward(wi),
            Hit::Reload => self.reload_or_stop(wi),
            Hit::Downloads => self.toggle_downloads(wi),
            Hit::Shield => self.shield_clicked(wi),
            Hit::Menu => self.show_main_menu(wi),
            Hit::Profile => self.profile_menu(wi),
            Hit::Star => self.toggle_bookmark(wi),
            Hit::Key => self.key_menu(wi),
            Hit::Info(a) => self.info_action(wi, a),
            Hit::PanelClose => self.close_ext_panel(),
            Hit::Extensions => self.extensions_menu(wi),
            Hit::ExtPin(i) => {
                if let Some((r, id)) = self.windows[wi].layout.ext_pins.get(i).cloned() {
                    self.open_extension(wi, &id, r);
                }
            }
            Hit::SideToggle => {
                let v = !self.settings.sidebar_collapsed;
                self.set_setting("sidebar_collapsed", &serde_json::Value::from(v));
            }
            Hit::Bar(i) => {
                let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
                self.bar_item_clicked(wi, i, ctrl);
            }
            _ => {}
        }
    }

    fn on_mbutton_up(&mut self, wi: usize, x: f32, y: f32) {
        match self.hit(wi, x, y) {
            Hit::Tab(i) | Hit::TabClose(i) => self.close_tab(wi, i),
            Hit::Bar(i) => self.bar_item_clicked(wi, i, true),
            _ => {}
        }
    }

    fn on_double_click(&mut self, wi: usize, x: f32, y: f32) {
        // Double-click on the empty strip area is HTCAPTION (handled by Windows);
        // here: double-click on the new-tab button area beyond the last tab.
        if matches!(self.hit(wi, x, y), Hit::NewTab | Hit::SideEmpty) {
            self.new_tab(wi);
        }
    }

    fn on_rbutton_up(&mut self, wi: usize, x: f32, y: f32) {
        match self.hit(wi, x, y) {
            Hit::Bar(i) => return self.bar_context_menu(wi, Some(i), x, y),
            Hit::BarEmpty => return self.bar_context_menu(wi, None, x, y),
            Hit::ExtPin(i) => return self.ext_pin_menu(wi, i, x, y),
            Hit::SideEmpty | Hit::SideToggle | Hit::NewTab if self.windows[wi].layout.vertical => {
                return self.sidebar_menu(wi, x, y);
            }
            _ => {}
        }
        let (Hit::Tab(i) | Hit::TabClose(i)) = self.hit(wi, x, y) else { return };
        let w = &self.windows[wi];
        let tab = &w.tabs[i];
        let tab_id = tab.id;
        let items = vec![
            MenuItem::new(1, "New tab to the right"),
            MenuItem::separator(),
            MenuItem::new(2, "Reload"),
            MenuItem::new(10, "Restart tab"),
            MenuItem::new(3, "Duplicate"),
            MenuItem::new(4, if tab.pinned { "Unpin" } else { "Pin" }),
            MenuItem::new(5, if tab.muted { "Unmute site" } else { "Mute site" }),
            MenuItem::separator(),
            MenuItem::new(6, "Close tab\tCtrl+W"),
            MenuItem::new(7, "Close other tabs"),
            MenuItem { enabled: self.can_reopen(), ..MenuItem::new(8, "Reopen closed tab\tCtrl+Shift+T") },
            MenuItem::separator(),
            MenuItem::new(9, if self.settings.vertical_tabs() { "Move tabs to the top\tCtrl+Shift+," } else { "Move tabs to the side\tCtrl+Shift+," }),
        ];
        let hwnd = w.hwnd;
        let (sx, sy) = client_to_screen(hwnd, x, y, w.layout.scale);
        after(move || {
            let choice = popup_menu(hwnd, &items, sx, sy);
            if choice == 0 {
                return;
            }
            dispatch(move |app| {
                let Some((wi, ti)) = app.find_tab(tab_id) else { return };
                match choice {
                    1 => {
                        app.add_tab(wi, "about:blank", Some(ti + 1), true);
                        app.focus_omnibox(wi, true);
                    }
                    2 => {
                        if let Some(v) = &app.windows[wi].tabs[ti].view {
                            unsafe {
                                let _ = v.webview.Reload();
                            }
                        } else {
                            app.activate_tab(wi, ti);
                        }
                    }
                    3 => app.duplicate_tab(wi, ti),
                    4 => app.toggle_pin(wi, ti),
                    5 => app.toggle_mute(wi, ti),
                    6 => app.close_tab(wi, ti),
                    7 => app.close_other_tabs(wi, ti),
                    8 => app.reopen_closed_tab(wi),
                    9 => app.exec(wi, Cmd::ToggleVerticalTabs),
                    10 => app.restart_tab(wi, ti),
                    _ => {}
                }
            });
        });
    }

    /// Right-click on the vertical tab list outside a tab.
    fn sidebar_menu(&mut self, wi: usize, x: f32, y: f32) {
        let w = &self.windows[wi];
        let hwnd = w.hwnd;
        let (sx, sy) = client_to_screen(hwnd, x, y, w.layout.scale);
        let items = vec![
            MenuItem::new(1, "New tab\tCtrl+T"),
            MenuItem { enabled: self.can_reopen(), ..MenuItem::new(2, "Reopen closed tab\tCtrl+Shift+T") },
            MenuItem::separator(),
            MenuItem::new(3, if self.settings.sidebar_collapsed { "Expand the tab list" } else { "Collapse the tab list" }),
            MenuItem::new(4, "Move tabs to the top\tCtrl+Shift+,"),
        ];
        after(move || {
            let choice = popup_menu(hwnd, &items, sx, sy);
            dispatch(move |app| {
                let Some(wi) = app.window_index(hwnd) else { return };
                match choice {
                    1 => app.new_tab(wi),
                    2 => app.reopen_closed_tab(wi),
                    3 => {
                        let v = !app.settings.sidebar_collapsed;
                        app.set_setting("sidebar_collapsed", &serde_json::Value::from(v));
                    }
                    4 => app.exec(wi, Cmd::ToggleVerticalTabs),
                    _ => {}
                }
            });
        });
    }

    /// Mouse wheel over the vertical tab list scrolls it.
    fn on_wheel(&mut self, wi: usize, sx: i32, sy: i32, delta: i16) {
        let w = &mut self.windows[wi];
        let mut pt = POINT { x: sx, y: sy };
        unsafe {
            let _ = ScreenToClient(w.hwnd, &mut pt);
        }
        let s = w.layout.scale;
        if !w.layout.vertical {
            // Top tabs that don't all fit: the wheel moves along them, a tab at a time.
            if w.layout.all_tabs.is_empty() || pt.y as f32 / s >= w.layout.tab_row {
                return;
            }
            // Touchpads send many small steps: move a tab per full notch.
            w.strip_wheel += delta as i32;
            let notches = w.strip_wheel / 120;
            if notches == 0 {
                return;
            }
            w.strip_wheel -= notches * 120;
            let first = w.layout.strip_first;
            let next = if notches > 0 { first.saturating_sub(notches as usize) } else { first + (-notches) as usize };
            if next != first {
                w.strip_first = next;
                self.layout(wi);
                self.windows[wi].invalidate();
            }
            return;
        }
        if !w.layout.side_list.contains(pt.x as f32 / s, pt.y as f32 / s) {
            return;
        }
        let step = 3.0 * (w.layout.metrics().side_row + 2.0);
        let next = (w.side_scroll - delta as f32 / 120.0 * step).max(0.0);
        if next != w.side_scroll {
            w.side_scroll = next;
            self.layout(wi);
        }
    }

    /// Scrolls the tab list (side or top) so the active tab is in view.
    pub fn reveal_active_tab(&mut self, wi: usize) {
        let w = &mut self.windows[wi];
        let l = &w.layout;
        if !l.vertical {
            let pinned = w.tabs.iter().filter(|t| t.pinned).count();
            if l.all_tabs.is_empty() || w.active < pinned {
                return;
            }
            let a = w.active - pinned;
            let (first, shown) = (l.strip_first, l.strip_shown.max(1));
            let next = if a < first { a } else if a >= first + shown { a + 1 - shown } else { return };
            w.strip_first = next;
            self.layout(wi);
            return;
        }
        let Some(r) = l.tabs.get(w.active) else { return };
        let list = l.side_list;
        let mut scroll = w.side_scroll;
        if r.t < list.t {
            scroll -= list.t - r.t + 4.0;
        } else if r.b > list.b {
            scroll += r.b - list.b + 4.0;
        } else {
            return;
        }
        w.side_scroll = scroll.max(0.0);
        self.layout(wi);
    }

    /// The "all tabs" button: every tab in this window, to jump to one.
    fn all_tabs_menu(&mut self, wi: usize) {
        let w = &self.windows[wi];
        let hwnd = w.hwnd;
        let r = w.layout.all_tabs;
        let (sx, sy) = client_to_screen(hwnd, r.l, r.b + 2.0, w.layout.scale);
        let items: Vec<MenuItem> = w
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let mut title: String = t.display_title().chars().take(60).collect();
                if title.is_empty() {
                    title = "New tab".into();
                }
                MenuItem { checked: i == w.active, ..MenuItem::new(i as u32 + 1, &title.replace('&', "&&")) }
            })
            .collect();
        let ids: Vec<u64> = w.tabs.iter().map(|t| t.id).collect();
        after(move || {
            let choice = popup_menu(hwnd, &items, sx, sy) as usize;
            let Some(&id) = choice.checked_sub(1).and_then(|i| ids.get(i)) else { return };
            dispatch(move |app| {
                if let Some((wi, ti)) = app.find_tab(id) {
                    app.activate_tab(wi, ti);
                }
            });
        });
    }

    /// The profile button's menu: open another profile, add one, or manage them.
    fn profile_menu(&mut self, wi: usize) {
        crate::profiles::refresh();
        let w = &self.windows[wi];
        let hwnd = w.hwnd;
        let r = w.layout.profile;
        let (sx, sy) = client_to_screen(hwnd, r.r, r.b + 2.0, w.layout.scale);
        let list = crate::profiles::list();
        let me = crate::profiles::current_id();
        let mut items: Vec<MenuItem> = list
            .iter()
            .enumerate()
            .map(|(i, p)| MenuItem { checked: p.id == me, ..MenuItem::new(1000 + i as u32, &p.name.replace('&', "&&")) })
            .collect();
        items.push(MenuItem::separator());
        items.push(MenuItem::new(1, "Add profile..."));
        items.push(MenuItem::new(2, "Manage profiles"));
        after(move || {
            let choice = popup_menu_right(hwnd, &items, sx, sy);
            dispatch(move |app| {
                let Some(wi) = app.window_index(hwnd) else { return };
                match choice {
                    1 => app.open_internal(wi, "flint://settings/#add-profile"),
                    2 => app.open_internal(wi, "flint://settings/#profiles"),
                    n if n >= 1000 => {
                        if let Some(p) = list.get((n - 1000) as usize) {
                            if p.id == me {
                                // This profile: just another window.
                                app.exec(wi, crate::shortcuts::Cmd::NewWindow);
                            } else {
                                crate::profiles::open(&p.id);
                            }
                        }
                    }
                    _ => {}
                }
            });
        });
    }

    fn show_main_menu(&mut self, wi: usize) {
        let w = &self.windows[wi];
        let hwnd = w.hwnd;
        let r = w.layout.menu;
        let (sx, sy) = client_to_screen(hwnd, r.l, r.b + 2.0, w.layout.scale);
        let items = vec![
            MenuItem::new(101, "New tab\tCtrl+T"),
            MenuItem::new(102, "New window\tCtrl+N"),
            MenuItem::new(117, "New private window\tCtrl+Shift+N"),
            MenuItem { enabled: self.can_reopen(), ..MenuItem::new(103, "Reopen closed tab\tCtrl+Shift+T") },
            MenuItem::separator(),
            MenuItem {
                enabled: self.windows[wi].tabs.get(self.windows[wi].active).is_some_and(|t| is_web_url(&t.url)),
                ..MenuItem::new(114, if self.active_bookmarked(wi) { "Remove bookmark\tCtrl+D" } else { "Bookmark this page\tCtrl+D" })
            },
            MenuItem { checked: self.settings.show_bookmarks_bar, ..MenuItem::new(115, "Show bookmarks bar\tCtrl+Shift+B") },
            MenuItem::new(118, "History\tCtrl+H"),
            MenuItem::new(119, "Bookmarks\tCtrl+Shift+O"),
            MenuItem::new(120, "Passwords"),
            MenuItem::new(123, "Extensions"),
            MenuItem::separator(),
            MenuItem::new(104, "Zoom in\tCtrl+Plus"),
            MenuItem::new(105, "Zoom out\tCtrl+Minus"),
            MenuItem::new(106, "Reset zoom\tCtrl+0"),
            MenuItem::new(107, "Full screen\tF11"),
            MenuItem::separator(),
            MenuItem::new(108, "Print...\tCtrl+P"),
            MenuItem::new(109, "Downloads\tCtrl+J"),
            MenuItem::new(110, "Developer tools\tF12"),
            MenuItem::new(111, "Ad blocker settings"),
            MenuItem::new(122, "Command palette\tCtrl+K"),
            MenuItem::separator(),
            MenuItem::new(121, "Settings"),
            MenuItem::new(112, "About Flint"),
            MenuItem::new(113, "Exit\tCtrl+Shift+Q"),
        ];
        after(move || {
            let choice = popup_menu(hwnd, &items, sx, sy);
            dispatch(move |app| {
                let Some(wi) = app.window_index(hwnd) else { return };
                let cmd = match choice {
                    101 => Some(Cmd::NewTab),
                    102 => Some(Cmd::NewWindow),
                    103 => Some(Cmd::ReopenClosedTab),
                    104 => Some(Cmd::ZoomIn),
                    105 => Some(Cmd::ZoomOut),
                    106 => Some(Cmd::ZoomReset),
                    107 => Some(Cmd::Fullscreen),
                    108 => Some(Cmd::Print),
                    109 => Some(Cmd::Downloads),
                    110 => Some(Cmd::DevTools),
                    113 => Some(Cmd::Exit),
                    114 => Some(Cmd::Bookmark),
                    115 => Some(Cmd::ToggleBookmarksBar),
                    117 => Some(Cmd::PrivateWindow),
                    118 => Some(Cmd::History),
                    119 => Some(Cmd::BookmarkManager),
                    120 => Some(Cmd::Passwords),
                    121 => Some(Cmd::Settings),
                    122 => Some(Cmd::CommandPalette),
                    123 => Some(Cmd::Extensions),
                    _ => None,
                };
                match (cmd, choice) {
                    (Some(c), _) => app.exec(wi, c),
                    (None, 111) => app.open_blocker_settings(wi),
                    (None, 112) => app.show_about(wi),
                    _ => {}
                }
            });
        });
    }

    fn show_about(&mut self, wi: usize) {
        let hwnd = self.windows[wi].hwnd;
        let blocker = self.blocker.version.clone();
        let text = HSTRING::from(format!(
            "Flint {}\nA fast, lightweight browser.\n\nEngine: Microsoft Edge WebView2\nAd blocker: uBlock Origin Lite {} (GPL-3.0)",
            env!("CARGO_PKG_VERSION"),
            blocker
        ));
        after(move || unsafe {
            MessageBoxW(Some(hwnd), &text, w!("About Flint"), MB_OK | MB_ICONINFORMATION);
        });
    }

    fn on_nc_mouse(&mut self, wi: usize, msg: u32, hit_code: u32) -> bool {
        let hit = match hit_code {
            HTMINBUTTON => Hit::Min,
            HTMAXBUTTON => Hit::Max,
            HTCLOSE => Hit::Close,
            _ => Hit::None,
        };
        let hwnd = self.windows[wi].hwnd;
        match msg {
            WM_NCMOUSEMOVE => {
                let w = &mut self.windows[wi];
                if !w.tracking_nc {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE | TME_NONCLIENT,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        let _ = TrackMouseEvent(&mut tme);
                    }
                    // A window tracks one area at a time: this replaces client tracking.
                    w.tracking_nc = true;
                    w.tracking = false;
                }
                self.set_hover(wi, hit);
                false
            }
            WM_NCLBUTTONDOWN if hit != Hit::None => {
                self.windows[wi].pressed = hit;
                self.windows[wi].invalidate();
                true
            }
            WM_NCLBUTTONUP if hit != Hit::None => {
                let pressed = std::mem::take(&mut self.windows[wi].pressed);
                self.windows[wi].invalidate();
                if pressed == hit {
                    unsafe {
                        match hit {
                            Hit::Min => {
                                let _ = PostMessageW(Some(hwnd), WM_SYSCOMMAND, WPARAM(SC_MINIMIZE as usize), LPARAM(0));
                            }
                            Hit::Max => {
                                let cmd = if IsZoomed(hwnd).as_bool() { SC_RESTORE } else { SC_MAXIMIZE };
                                let _ = PostMessageW(Some(hwnd), WM_SYSCOMMAND, WPARAM(cmd as usize), LPARAM(0));
                            }
                            Hit::Close => {
                                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                            }
                            _ => {}
                        }
                    }
                }
                true
            }
            _ => false,
        }
    }

    /// WM_NCHITTEST for the client area (borders were handled by DefWindowProc).
    fn nc_hit_test(&self, wi: usize, sx: i32, sy: i32) -> u32 {
        let w = &self.windows[wi];
        if w.fullscreen.is_some() {
            return HTCLIENT;
        }
        let mut pt = POINT { x: sx, y: sy };
        unsafe {
            let _ = ScreenToClient(w.hwnd, &mut pt);
        }
        if !w.maximized() {
            let frame = unsafe { GetSystemMetricsForDpi(SM_CYFRAME, w.dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, w.dpi) };
            if pt.y < frame {
                return HTTOP;
            }
        }
        let (x, y) = (pt.x as f32 / w.layout.scale, pt.y as f32 / w.layout.scale);
        match w.layout.hit(x, y, &w.tabs, w.active, w.hover) {
            Hit::Caption => HTCAPTION,
            Hit::Min => HTMINBUTTON,
            Hit::Max => HTMAXBUTTON,
            Hit::Close => HTCLOSE,
            _ => HTCLIENT,
        }
    }
}

fn mouse_pos(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xffff) as i16 as i32, ((lp.0 >> 16) & 0xffff) as i16 as i32)
}

/// Runs `f(app, window_index, x_dip, y_dip)` for a client mouse message.
fn mouse(hwnd: HWND, lp: LPARAM, f: fn(&mut App, usize, f32, f32)) {
    let (px, py) = mouse_pos(lp);
    dispatch(move |app| {
        if let Some(wi) = app.window_index(hwnd) {
            let s = app.windows[wi].layout.scale.max(1.0);
            f(app, wi, px as f32 / s, py as f32 / s);
        }
    });
}

pub extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        // Flint draws the minimise / maximise / close buttons itself and follows the
        // pointer over them (for their highlight), so it sees these messages before DWM,
        // which may keep them. DWM still gets first look at the rest (the window has no
        // system buttons of its own, so this is mostly a no-op).
        if msg == WM_NCMOUSEMOVE || msg == WM_NCMOUSELEAVE {
            let code = wp.0 as u32;
            dispatch(move |app| {
                if let Some(wi) = app.window_index(hwnd) {
                    if msg == WM_NCMOUSEMOVE {
                        app.on_nc_mouse(wi, msg, code);
                    } else {
                        app.windows[wi].tracking_nc = false;
                        if matches!(app.windows[wi].hover, Hit::Min | Hit::Max | Hit::Close) {
                            app.set_hover(wi, Hit::None);
                        }
                    }
                }
            });
        }
        let mut dwm_result = LRESULT(0);
        if msg != WM_MOUSELEAVE && DwmDefWindowProc(hwnd, msg, wp, lp, &mut dwm_result).as_bool() {
            return dwm_result;
        }

        match msg {
            WM_NCCALCSIZE if wp.0 != 0 => {
                let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
                if style & WS_CAPTION.0 as isize == 0 {
                    // Fullscreen (WS_POPUP): the client is the whole window.
                    return LRESULT(0);
                }
                let params = &mut *(lp.0 as *mut NCCALCSIZE_PARAMS);
                let r = &mut params.rgrc[0];
                let dpi = GetDpiForWindow(hwnd);
                let fx = GetSystemMetricsForDpi(SM_CXFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                let fy = GetSystemMetricsForDpi(SM_CYFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                if IsZoomed(hwnd).as_bool() {
                    r.top += fy;
                }
                r.left += fx;
                r.right -= fx;
                r.bottom -= fy;
                LRESULT(0)
            }
            WM_NCHITTEST => {
                let def = DefWindowProcW(hwnd, msg, wp, lp);
                if def.0 != HTCLIENT as isize {
                    return def;
                }
                let (sx, sy) = mouse_pos(lp);
                let hit = with_app(|app| app.window_index(hwnd).map(|wi| app.nc_hit_test(wi, sx, sy))).flatten();
                LRESULT(hit.unwrap_or(HTCLIENT) as isize)
            }
            WM_NCMOUSEMOVE => DefWindowProcW(hwnd, msg, wp, lp),
            WM_NCLBUTTONDOWN | WM_NCLBUTTONUP => {
                let code = wp.0 as u32;
                if matches!(code, HTMINBUTTON | HTMAXBUTTON | HTCLOSE) {
                    let handled = with_app(|app| app.window_index(hwnd).map(|wi| app.on_nc_mouse(wi, msg, code)))
                        .flatten()
                        .unwrap_or(false);
                    if handled {
                        return LRESULT(0);
                    }
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_NCMOUSELEAVE => LRESULT(0),
            WM_MOUSELEAVE => {
                // The pointer left the client area (perhaps onto a window button, whose
                // highlight the non-client handler owns).
                dispatch(move |app| {
                    if let Some(wi) = app.window_index(hwnd) {
                        app.windows[wi].tracking = false;
                        let on_button = matches!(app.windows[wi].hover, Hit::Min | Hit::Max | Hit::Close);
                        if app.windows[wi].drag.is_none() && !on_button {
                            app.set_hover(wi, Hit::None);
                        }
                    }
                });
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                let painted = with_app(|app| {
                    if let Some(wi) = app.window_index(hwnd) {
                        app.paint(wi);
                    }
                });
                let _ = EndPaint(hwnd, &ps);
                if painted.is_none() {
                    dispatch(move |app| {
                        if let Some(wi) = app.window_index(hwnd) {
                            app.windows[wi].invalidate();
                        }
                    });
                }
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_SIZE => {
                dispatch(move |app| {
                    if let Some(wi) = app.window_index(hwnd) {
                        app.layout(wi);
                        app.reveal_active_tab(wi);
                        app.follow_ext_popup(wi);
                    }
                });
                LRESULT(0)
            }
            WM_MOVING => {
                // Where the window is going (it hasn't moved yet).
                let to = &*(lp.0 as *const RECT);
                let mut now = RECT::default();
                let _ = GetWindowRect(hwnd, &mut now);
                let (dx, dy) = (to.left - now.left, to.top - now.top);
                dispatch(move |app| {
                    if let Some(wi) = app.window_index(hwnd) {
                        app.torn_moving(wi, dx, dy);
                    }
                });
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_SYSCOMMAND if wp.0 & 0xFFF0 == SC_MOVE as usize && wp.0 & 0xF == 2 && !crate::tabdrag::button_held() => {
                // A mouse move asked for after the button was already let go (a very
                // quick drag-out): Windows would stick the window to the pointer.
                dispatch(move |app| {
                    if let Some(wi) = app.window_index(hwnd) {
                        app.torn_dropped(wi);
                    }
                });
                LRESULT(0)
            }
            WM_EXITSIZEMOVE => {
                dispatch(move |app| {
                    if let Some(wi) = app.window_index(hwnd) {
                        app.torn_dropped(wi);
                    }
                });
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_MOVE => {
                dispatch(move |app| {
                    if let Some(wi) = app.window_index(hwnd) {
                        for t in &app.windows[wi].tabs {
                            if let Some(v) = &t.view {
                                let _ = v.controller.NotifyParentWindowPositionChanged();
                            }
                        }
                        app.hide_suggestions(wi);
                        app.follow_ext_popup(wi);
                    }
                });
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                let dpi = (wp.0 & 0xffff) as u32;
                let size = (r.right - r.left, r.bottom - r.top);
                dispatch(move |app| {
                    if let Some(wi) = app.window_index(hwnd) {
                        let w = &mut app.windows[wi];
                        // A dragged-out tab carried onto a screen with other scaling:
                        // the new size isn't a snap.
                        if let Some(t) = &mut w.torn {
                            t.size = size;
                        }
                        w.dpi = dpi;
                        if let Some(t) = &w.target {
                            t.set_dpi(dpi);
                        }
                        w.update_font();
                        app.layout(wi);
                    }
                });
                LRESULT(0)
            }
            WM_GETMINMAXINFO => {
                let mmi = &mut *(lp.0 as *mut MINMAXINFO);
                let s = GetDpiForWindow(hwnd).max(96) as i32;
                mmi.ptMinTrackSize = POINT { x: 520 * s / 96, y: 320 * s / 96 };
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                mouse(hwnd, lp, App::on_mouse_move);
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let (sx, sy) = mouse_pos(lp);
                let delta = ((wp.0 >> 16) & 0xffff) as i16;
                dispatch(move |app| {
                    if let Some(wi) = app.window_index(hwnd) {
                        app.on_wheel(wi, sx, sy, delta);
                    }
                });
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                mouse(hwnd, lp, App::on_lbutton_down);
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                mouse(hwnd, lp, App::on_lbutton_up);
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                // Something else took the mouse mid-press (Alt+Tab, a menu, a dialog), so
                // the button-up will never come: end any tab drag or button press.
                dispatch(move |app| {
                    if let Some(wi) = app.window_index(hwnd) {
                        let w = &mut app.windows[wi];
                        if w.drag.take().is_some() | (std::mem::take(&mut w.pressed) != Hit::None) {
                            w.invalidate();
                        }
                    }
                });
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                mouse(hwnd, lp, App::on_double_click);
                LRESULT(0)
            }
            WM_MBUTTONUP => {
                mouse(hwnd, lp, App::on_mbutton_up);
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                mouse(hwnd, lp, App::on_rbutton_up);
                LRESULT(0)
            }
            WM_COMMAND => {
                let code = ((wp.0 >> 16) & 0xffff) as u32;
                let control = HWND(lp.0 as *mut _);
                omnibox::on_edit_notification(hwnd, control, code);
                LRESULT(0)
            }
            WM_CTLCOLOREDIT => {
                // Asked in the middle of Flint's own work too (the address bar's text
                // changing while it fills in a suggestion), when the app state is busy:
                // read the colours from EDIT_COLORS, or the box flashes Windows' white.
                let hdc = HDC(wp.0 as *mut _);
                let brush = EDIT_COLORS.with(|m| m.borrow().get(&(hwnd.0 as isize)).copied()).map(|(brush, text, bk)| {
                    let _ = SetTextColor(hdc, COLORREF(text));
                    let _ = SetBkColor(hdc, COLORREF(bk));
                    brush
                });
                match brush {
                    Some(b) => LRESULT(b.0 as isize),
                    None => DefWindowProcW(hwnd, msg, wp, lp),
                }
            }
            WM_ACTIVATE => {
                let active = (wp.0 & 0xffff) != 0;
                // Still focused at this point; the edit loses focus right after.
                let focus = windows::Win32::UI::Input::KeyboardAndMouse::GetFocus();
                dispatch(move |app| {
                    if let Some(wi) = app.window_index(hwnd) {
                        app.windows[wi].is_active = active;
                        if !active {
                            app.windows[wi].omnibox_had_focus = focus == app.windows[wi].edit;
                        }
                        if active {
                            app.last_active_window = hwnd;
                            // Another profile's Flint may have renamed or added one.
                            if crate::profiles::refresh() {
                                app.profiles_changed();
                            }
                        } else {
                            app.hide_suggestions(wi);
                        }
                        app.windows[wi].invalidate();
                    }
                });
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_SETFOCUS => {
                dispatch(move |app| {
                    // Run late (Flint was busy) and the focus has moved on since: leave it.
                    if windows::Win32::UI::Input::KeyboardAndMouse::GetFocus() != hwnd {
                        return;
                    }
                    if let Some(wi) = app.window_index(hwnd) {
                        let w = &app.windows[wi];
                        let blank = w.tabs.get(w.active).is_none_or(|t| crate::util::is_blank(&t.url) || t.draft.is_some());
                        if w.omnibox.focused || w.omnibox_had_focus || blank {
                            let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(w.edit));
                        } else {
                            app.focus_page(wi);
                        }
                    }
                });
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                if lp.0 != 0 {
                    let s = windows::core::PCWSTR(lp.0 as *const u16).to_string().unwrap_or_default();
                    if s == "ImmersiveColorSet" {
                        dispatch(|app| app.on_theme_changed());
                    }
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_CLOSE => {
                dispatch(move |app| {
                    if let Some(wi) = app.window_index(hwnd) {
                        app.close_window(wi);
                    }
                });
                LRESULT(0)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                let alt = GetKeyState(VK_MENU.0 as i32) < 0;
                if let Some(cmd) = shortcuts::match_key(wp.0 as u32, ctrl, shift, alt, true) {
                    dispatch(move |app| {
                        if let Some(wi) = app.window_index(hwnd) {
                            app.exec(wi, cmd);
                        }
                    });
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
