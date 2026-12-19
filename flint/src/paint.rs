//! Drawing the tab strip, caption buttons and toolbar.

use windows::Win32::Foundation::D2DERR_RECREATE_TARGET;

use crate::{
    app::App,
    render::{RectF, Target, glyph},
    theme::Color,
    util::{icon_key, is_blank, is_web_url},
    window::{BarSlot, Hit},
};

impl App {
    pub fn paint(&mut self, wi: usize) {
        let w = &mut self.windows[wi];
        if w.target.is_none() {
            w.target = match Target::new(&self.gfx, w.hwnd, w.dpi, Some(w.chrome_px())) {
                Ok(t) => Some(t),
                Err(e) => {
                    crate::log!("render target failed: {e}");
                    None
                }
            };
        }
        let Some(target) = &w.target else { return };
        let generation = target.generation;
        // Upload favicons created since the last paint (bitmaps belong to a target).
        for tab in &mut w.tabs {
            let stale = tab.favicon_bmp.as_ref().is_none_or(|(g, _)| *g != generation);
            if stale {
                tab.favicon_bmp = None;
                if let Some(src) = &tab.favicon {
                    if let Some(bmp) = target.painter(&self.gfx).make_bitmap(src) {
                        tab.favicon_bmp = Some((generation, bmp));
                    }
                }
            }
        }
        // Saved site icons for bookmarks and for tabs that haven't loaded yet.
        let mut wanted: Vec<String> = w.layout.bar_items.iter().filter_map(|b| b.url.clone()).collect();
        wanted.extend(w.tabs.iter().filter(|t| t.favicon.is_none() && is_web_url(&t.url)).map(|t| t.url.clone()));
        for url in wanted {
            let Some(host) = icon_key(&url) else { continue };
            if w.site_icons.get(&host).is_some_and(|(g, _)| *g == generation) {
                continue;
            }
            let bmp = self.favicons.get(&self.gfx, &url).and_then(|src| target.painter(&self.gfx).make_bitmap(&src));
            w.site_icons.insert(host, (generation, bmp));
        }
        // Pinned extensions' icons.
        let pins: Vec<String> = w.layout.ext_pins.iter().map(|(_, id)| id.clone()).collect();
        for id in pins {
            if w.ext_icons.get(&id).is_some_and(|(g, _)| *g == generation) {
                continue;
            }
            let path = self.extensions.get(&id).and_then(|e| e.icon.as_deref().and_then(|i| self.extensions.file(e, i)));
            let bmp = path
                .and_then(|p| self.gfx.decode_file(&p).ok())
                .and_then(|src| target.painter(&self.gfx).make_bitmap(&src));
            w.ext_icons.insert(id, (generation, bmp));
        }
        let w = &self.windows[wi];
        let Some(target) = &w.target else { return };
        let Some(frame) = target.begin() else { return };
        let site_icon = |url: &str| icon_key(url).and_then(|h| w.site_icons.get(&h)).and_then(|(_, b)| b.as_ref());
        let p = target.painter(&self.gfx);
        let t = &self.theme;
        let l = &w.layout;

        if !l.chrome {
            p.clear(Color::rgb(0x000000));
        } else {
            // Background: transparent over Mica behind the tab strip, or a solid color.
            if w.glass_px > 0 && !l.vertical {
                p.clear(Color { r: 0.0, g: 0.0, b: 0.0, a: 0.0 });
                p.fill(RectF::new(0.0, l.tab_row, l.w, l.h), t.toolbar);
            } else if l.vertical {
                p.clear(t.toolbar);
            } else {
                p.clear(if w.is_active { t.frame } else { t.frame_inactive });
            }
            let text = if w.is_active { t.text } else { t.text_dim };

            // A tab's site icon (or loading spinner).
            let tab_icon = |tab: &crate::tab::Tab, icon: RectF| {
                if tab.loading {
                    p.spinner((icon.l + icon.r) / 2.0, (icon.t + icon.b) / 2.0, self.spinner_angle, t.accent);
                } else if let Some((_, bmp)) = &tab.favicon_bmp {
                    p.bitmap(bmp, icon);
                } else if let Some(bmp) = tab.favicon.is_none().then(|| site_icon(&tab.url)).flatten() {
                    p.bitmap(bmp, icon);
                } else {
                    p.icon(if is_blank(&tab.url) { glyph::ADD } else { glyph::GLOBE }, icon.inset(-2.0, -2.0), t.text_dim, true);
                }
            };

            if !l.vertical {
                // Tabs along the top.
                let row_bottom = l.tab_row;
                // A tab being dragged is drawn last (on top), following the pointer.
                let (dragged, shift) = drag_shift(w);
                let order = (0..w.tabs.len()).filter(|&i| Some(i) != dragged).chain(dragged);
                for i in order {
                    let tab = &w.tabs[i];
                    let off = if Some(i) == dragged { shift } else { 0.0 };
                    let r = l.tabs[i];
                    if r.is_empty() {
                        continue; // scrolled out of view
                    }
                    let r = RectF::new(r.l + off, r.t, r.r + off, r.b);
                    let active = i == w.active;
                    let hovered = matches!(w.hover, Hit::Tab(h) | Hit::TabClose(h) if h == i);
                    if active {
                        p.round(RectF::new(r.l, r.t, r.r, row_bottom + 10.0), 8.0, t.toolbar);
                    } else if hovered {
                        p.round(RectF::new(r.l + 2.0, r.t + 2.0, r.r - 2.0, row_bottom - 4.0), 6.0, t.hover);
                    }
                    // Separator before inactive, unhovered neighbours.
                    let next_plain = i + 1 < w.tabs.len()
                        && i + 1 != w.active
                        && !matches!(w.hover, Hit::Tab(h) | Hit::TabClose(h) if h == i + 1);
                    if !active && !hovered && next_plain {
                        p.line(r.r, r.t + 9.0, r.r, row_bottom - 7.0, t.divider, 1.0);
                    }

                    let cy = (r.t + row_bottom) / 2.0;
                    let icon_l = if tab.pinned { (r.l + r.r) / 2.0 - 8.0 } else { r.l + 12.0 };
                    let icon = RectF::new(icon_l, cy - 8.0, icon_l + 16.0, cy + 8.0);
                    tab_icon(tab, icon);
                    if tab.pinned {
                        continue;
                    }
                    let mut text_r = r.r - 10.0;
                    if l.shows_close(i, &w.tabs, w.active, w.hover) {
                        let c = l.tab_close(i);
                        let c = RectF::new(c.l + off, c.t, c.r + off, c.b);
                        if w.hover == Hit::TabClose(i) {
                            p.round(c, 4.0, t.hover);
                        }
                        p.icon(glyph::CLOSE, c, text, true);
                        text_r = c.l - 2.0;
                    }
                    if tab.audible || tab.muted {
                        let a = RectF::new(text_r - 20.0, cy - 9.0, text_r - 2.0, cy + 9.0);
                        p.icon(if tab.muted { glyph::MUTE } else { glyph::VOLUME }, a, t.text_dim, true);
                        text_r = a.l - 2.0;
                    }
                    if r.w() >= 60.0 {
                        p.text(
                            &tab.display_title(),
                            RectF::new(icon.r + 8.0, r.t, text_r, row_bottom),
                            &self.gfx.fonts.tab,
                            if active { text } else { t.text_dim },
                        );
                    }
                }

                // Where a tab dragged out of another window would land.
                if let Some(m) = w.drop_mark {
                    p.round(RectF::new(m - 1.5, 6.0, m + 1.5, row_bottom - 4.0), 1.5, t.accent);
                }

                // New tab button.
                if w.hover == Hit::NewTab {
                    p.round(l.new_tab, 6.0, t.hover);
                }
                p.icon(glyph::ADD, l.new_tab, text, true);
                if !l.all_tabs.is_empty() {
                    if w.hover == Hit::AllTabs {
                        p.round(l.all_tabs, 6.0, t.hover);
                    }
                    p.icon(glyph::CHEVRON_DOWN, l.all_tabs.inset(4.0, 4.0), text, true);
                }
            } else {
                // Tabs in a sidebar down the left.
                let st = l.side_toggle;
                if w.hover == Hit::SideToggle || w.pressed == Hit::SideToggle {
                    p.round(st, 6.0, if w.pressed == Hit::SideToggle { t.pressed } else { t.hover });
                }
                p.icon(if l.collapsed { glyph::EXPAND } else { glyph::COLLAPSE }, st, t.text_dim, false);
                if !l.collapsed {
                    let n = w.tabs.len();
                    let label = if n == 1 { "1 tab".to_string() } else { format!("{n} tabs") };
                    p.text(&label, RectF::new(st.r + 8.0, st.t, l.side.r - 12.0, st.b), &self.gfx.fonts.ui_small, t.text_dim);
                }
                p.push_clip(l.side_list);
                let (dragged, shift) = drag_shift(w);
                let order = (0..w.tabs.len()).filter(|&i| Some(i) != dragged).chain(dragged);
                for i in order {
                    let tab = &w.tabs[i];
                    let off = if Some(i) == dragged { shift } else { 0.0 };
                    let r = l.tabs[i];
                    let r = RectF::new(r.l, r.t + off, r.r, r.b + off);
                    if r.b < l.side_list.t || r.t > l.side_list.b {
                        continue;
                    }
                    let active = i == w.active;
                    let hovered = matches!(w.hover, Hit::Tab(h) | Hit::TabClose(h) if h == i);
                    if Some(i) == dragged {
                        p.round(r, 6.0, t.toolbar); // solid, over the tabs it passes
                    }
                    if active {
                        p.round(r, 6.0, t.selected);
                        if !tab.pinned {
                            let cy = (r.t + r.b) / 2.0;
                            p.round(RectF::new(r.l, cy - 8.0, r.l + 3.0, cy + 8.0), 1.5, t.accent);
                        }
                    } else if hovered {
                        p.round(r, 6.0, t.hover);
                    }
                    let cy = (r.t + r.b) / 2.0;
                    let icon_only = tab.pinned || l.collapsed;
                    let icon_l = if icon_only { (r.l + r.r) / 2.0 - 8.0 } else { r.l + 12.0 };
                    let icon = RectF::new(icon_l, cy - 8.0, icon_l + 16.0, cy + 8.0);
                    tab_icon(tab, icon);
                    if icon_only {
                        if tab.audible || tab.muted {
                            // Small speaker badge at the icon's corner.
                            let a = RectF::new(icon.r - 3.0, icon.t - 6.0, icon.r + 9.0, icon.t + 6.0);
                            p.icon(if tab.muted { glyph::MUTE } else { glyph::VOLUME }, a, t.text_dim, true);
                        }
                        continue;
                    }
                    let mut text_r = r.r - 10.0;
                    if l.shows_close(i, &w.tabs, w.active, w.hover) {
                        let c = l.tab_close(i);
                        let c = RectF::new(c.l, c.t + off, c.r, c.b + off);
                        if w.hover == Hit::TabClose(i) {
                            p.round(c, 4.0, t.hover);
                        }
                        p.icon(glyph::CLOSE, c, text, true);
                        text_r = c.l - 2.0;
                    }
                    if tab.audible || tab.muted {
                        let a = RectF::new(text_r - 20.0, cy - 9.0, text_r - 2.0, cy + 9.0);
                        p.icon(if tab.muted { glyph::MUTE } else { glyph::VOLUME }, a, t.text_dim, true);
                        text_r = a.l - 2.0;
                    }
                    p.text(
                        &tab.display_title(),
                        RectF::new(icon.r + 10.0, r.t, text_r, r.b),
                        &self.gfx.fonts.tab,
                        if active { text } else { t.text_dim },
                    );
                }
                if let Some(m) = w.drop_mark {
                    p.round(RectF::new(l.side.l + 8.0, m - 1.5, l.side.r - 8.0, m + 1.5), 1.5, t.accent);
                }
                // Divider under the pinned tiles.
                if let Some(last_pinned) = w.tabs.iter().rposition(|t| t.pinned) {
                    if last_pinned + 1 < w.tabs.len() {
                        let y = l.tabs[last_pinned].b + 5.0;
                        p.line(l.side.l + 12.0, y, l.side.r - 12.0, y, t.divider, 1.0);
                    }
                }
                // New tab row.
                let nt = l.new_tab;
                if w.hover == Hit::NewTab {
                    p.round(nt, 6.0, t.hover);
                }
                let ncy = (nt.t + nt.b) / 2.0;
                let nx = if l.collapsed { (nt.l + nt.r) / 2.0 - 8.0 } else { nt.l + 12.0 };
                p.icon(glyph::ADD, RectF::new(nx - 2.0, ncy - 10.0, nx + 18.0, ncy + 10.0), t.text_dim, true);
                if !l.collapsed {
                    p.text("New tab", RectF::new(nx + 26.0, nt.t, nt.r - 8.0, nt.b), &self.gfx.fonts.tab, t.text_dim);
                }
                p.pop_clip();
                p.line(l.side.r - 0.5, l.side.t, l.side.r - 0.5, l.side.b, t.divider, 1.0);
            }

            // Window buttons (minimize, maximize / restore, close), drawn like Windows 11's.
            let max_glyph = if w.maximized() { glyph::CHROME_RESTORE } else { glyph::CHROME_MAXIMIZE };
            for (r, hit, g) in [
                (l.min, Hit::Min, glyph::CHROME_MINIMIZE),
                (l.max, Hit::Max, max_glyph),
                (l.close, Hit::Close, glyph::CHROME_CLOSE),
            ] {
                let (hovered, pressed) = (w.hover == hit, w.pressed == hit);
                if hovered || pressed {
                    let bg = match (hit, pressed) {
                        (Hit::Close, false) => Color::rgb(0xC42B1C),
                        (Hit::Close, true) => Color { a: 0.8, ..Color::rgb(0xC42B1C) },
                        (_, false) => t.hover,
                        (_, true) => t.pressed,
                    };
                    p.fill(r, bg);
                }
                let fg = if hit == Hit::Close && (hovered || pressed) { Color::rgb(0xFFFFFF) } else { text };
                // Centre on a whole device pixel so the thin lines stay sharp.
                let s = l.scale;
                let cx = (((r.l + r.r) / 2.0) * s).round() / s;
                let cy = (((r.t + r.b) / 2.0) * s).round() / s;
                p.icon(g, RectF::new(cx - 10.0, cy - 8.0, cx + 10.0, cy + 8.0), fg, true);
            }

            // Toolbar.
            if !l.vertical {
                p.fill(l.toolbar, t.toolbar);
                p.line(0.0, l.content.t - 0.5, l.w, l.content.t - 0.5, t.divider, 1.0);
            } else {
                let y = l.side.t - 0.5;
                p.line(0.0, y, l.w, y, t.divider, 1.0);
            }
            let tab = w.tabs.get(w.active);
            let loading = tab.is_some_and(|t| t.loading);
            let buttons = [
                (l.back, Hit::Back, glyph::BACK, tab.is_some_and(|t| t.can_back)),
                (l.forward, Hit::Forward, glyph::FORWARD, tab.is_some_and(|t| t.can_forward)),
                (l.reload, Hit::Reload, if loading { glyph::STOP } else { glyph::REFRESH }, true),
                (l.shield, Hit::Shield, self.shield_glyph(wi), true),
                (l.downloads, Hit::Downloads, glyph::DOWNLOAD, true),
                (l.menu, Hit::Menu, glyph::MORE, true),
            ];
            for (r, hit, g, enabled) in buttons {
                if r.is_empty() {
                    continue;
                }
                if enabled && (w.hover == hit || w.pressed == hit) {
                    p.round(r, 6.0, if w.pressed == hit { t.pressed } else { t.hover });
                }
                let fg = if enabled { t.text } else { Color { a: 0.35, ..t.text } };
                if hit == Hit::Shield && self.shield_off(wi) {
                    // Dimmed shield with a slash: "not blocking on this site".
                    p.icon(g, r, t.text_dim, false);
                    let (cx, cy) = ((r.l + r.r) / 2.0, (r.t + r.b) / 2.0);
                    p.line(cx - 8.0, cy - 8.0, cx + 8.0, cy + 8.0, t.toolbar, 3.5);
                    p.line(cx - 8.0, cy - 8.0, cx + 8.0, cy + 8.0, t.text_dim, 1.3);
                } else {
                    p.icon(g, r, fg, false);
                }
            }

            // Profile button: the profile's initial in its colour.
            if !l.profile.is_empty() {
                let r = l.profile;
                if w.hover == Hit::Profile || w.pressed == Hit::Profile {
                    p.round(r, 6.0, if w.pressed == Hit::Profile { t.pressed } else { t.hover });
                }
                let (me, _) = crate::profiles::current();
                let (cx, cy) = ((r.l + r.r) / 2.0, (r.t + r.b) / 2.0);
                let dot = RectF::new(cx - 11.0, cy - 11.0, cx + 11.0, cy + 11.0);
                p.round(dot, 11.0, Color::rgb(crate::profiles::rgb(&me.color)));
                let initial: String = me.name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_default();
                p.text_centered(&initial, RectF::new(dot.l, dot.t + 1.0, dot.r, dot.b), &self.gfx.fonts.ui_small, Color::rgb(0xFFFFFF));
            }

            // Extensions: puzzle button and pinned extensions.
            if !l.ext_menu.is_empty() {
                let r = l.ext_menu;
                if w.hover == Hit::Extensions || w.pressed == Hit::Extensions {
                    p.round(r, 6.0, if w.pressed == Hit::Extensions { t.pressed } else { t.hover });
                }
                p.icon(glyph::EXTENSIONS, r, t.text, false);
            }
            for (i, (r, id)) in l.ext_pins.iter().enumerate() {
                let hit = Hit::ExtPin(i);
                let open = [&self.ext_popup, &self.ext_panel]
                    .iter()
                    .any(|x| x.as_ref().is_some_and(|pp| pp.id == *id && pp.owner == w.hwnd && !pp.hidden));
                if w.hover == hit || w.pressed == hit || open {
                    p.round(*r, 6.0, if w.pressed == hit || open { t.pressed } else { t.hover });
                }
                let (cx, cy) = ((r.l + r.r) / 2.0, (r.t + r.b) / 2.0);
                match w.ext_icons.get(id).and_then(|(_, b)| b.as_ref()) {
                    Some(bmp) => p.bitmap(bmp, RectF::new(cx - 8.0, cy - 8.0, cx + 8.0, cy + 8.0)),
                    None => p.icon(glyph::EXTENSIONS, *r, t.text_dim, true),
                }
            }

            // Address bar pill.
            let focused = w.omnibox.focused;
            p.round(l.omnibox, l.omnibox.h() / 2.0, t.omnibox);
            if focused {
                p.round_outline(l.omnibox.inset(0.75, 0.75), l.omnibox.h() / 2.0, t.accent, 1.5);
            } else if w.hover == Hit::Omnibox {
                p.round_outline(l.omnibox.inset(0.5, 0.5), l.omnibox.h() / 2.0, t.omnibox_border, 1.0);
            }
            let url = tab.map(|t| t.url.as_str()).unwrap_or("");
            let site_icon_glyph = if focused || is_blank(url) {
                glyph::SEARCH
            } else if url.starts_with("https://") || url.starts_with("flint://") {
                glyph::LOCK
            } else {
                glyph::INFO
            };
            let ir = RectF::new(l.omnibox.l + 8.0, l.omnibox.t, l.omnibox.l + 32.0, l.omnibox.b);
            p.icon(site_icon_glyph, ir, t.text_dim, true);

            // Star: bookmark this page.
            if is_web_url(url) && !l.star.is_empty() {
                let star = l.star.inset(2.0, 3.0);
                if w.hover == Hit::Star {
                    p.round(star, star.h() / 2.0, t.hover);
                }
                if self.bookmarks.contains_url(url) {
                    p.icon(glyph::STAR_FILL, star, t.accent, false);
                } else {
                    p.icon(glyph::STAR, star, t.text_dim, false);
                }
            }

            // Key: saved passwords for this site.
            if !l.key.is_empty() {
                let key = l.key.inset(1.0, 3.0);
                if w.hover == Hit::Key || w.pressed == Hit::Key {
                    p.round(key, key.h() / 2.0, if w.pressed == Hit::Key { t.pressed } else { t.hover });
                }
                p.icon(glyph::KEY, key, t.text_dim, false);
            }

            // Bookmarks bar.
            if !l.bar.is_empty() {
                p.fill(l.bar, t.toolbar);
                for (i, item) in l.bar_items.iter().enumerate() {
                    let r = item.r;
                    let hovered = w.hover == Hit::Bar(i);
                    if item.slot == BarSlot::Hint {
                        let fg = if hovered { t.accent } else { Color { a: 0.85, ..t.accent } };
                        p.text(&item.label, RectF::new(r.l + 8.0, r.t, r.r, r.b), &self.gfx.fonts.tab, fg);
                        continue;
                    }
                    if hovered || w.pressed == Hit::Bar(i) {
                        p.round(r, 6.0, if w.pressed == Hit::Bar(i) { t.pressed } else { t.hover });
                    }
                    if let BarSlot::Overflow(_) = item.slot {
                        p.text("»", RectF::new(r.l + 9.0, r.t, r.r, r.b - 1.0), &self.gfx.fonts.ui, t.text);
                        continue;
                    }
                    let cy = (r.t + r.b) / 2.0;
                    let icon = RectF::new(r.l + 8.0, cy - 8.0, r.l + 24.0, cy + 8.0);
                    match &item.url {
                        None => p.icon(glyph::FOLDER, icon.inset(-2.0, -2.0), t.text_dim, false),
                        Some(u) => match site_icon(u) {
                            Some(bmp) => p.bitmap(bmp, icon),
                            None => p.icon(glyph::GLOBE, icon.inset(-2.0, -2.0), t.text_dim, true),
                        },
                    }
                    if !item.label.is_empty() {
                        p.text(&item.label, RectF::new(icon.r + 6.0, r.t, r.r - 8.0, r.b), &self.gfx.fonts.tab, t.text);
                    }
                }
            }
        }

        // "Save password?" bar.
        let l = &w.layout;
        if l.chrome && !l.info.is_empty() {
            if let Some(prompt) = w.tabs.get(w.active).and_then(|t| t.pw_prompt.as_ref()) {
                let t = &self.theme;
                p.fill(l.info, t.toolbar);
                p.fill(RectF::new(l.info.l, l.info.t, l.info.r, l.info.t + 1.0), t.divider);
                let cy = (l.info.t + l.info.b) / 2.0;
                let x0 = l.info.l;
                p.icon(glyph::KEY, RectF::new(x0 + 14.0, cy - 12.0, x0 + 38.0, cy + 12.0), t.accent, false);
                let question = format!(
                    "{} password for {}?",
                    if prompt.update { "Update" } else { "Save" },
                    prompt.site()
                );
                let user = if prompt.username.is_empty() { String::new() } else { format!("  {}", prompt.username) };
                let text_r = l.info_save.l - 12.0;
                let tx = x0 + 46.0;
                let qw = self.gfx.text_width(&question, &self.gfx.fonts.ui).min(text_r - tx);
                p.text(&question, RectF::new(tx, l.info.t, tx + qw + 2.0, l.info.b), &self.gfx.fonts.ui, t.text);
                if !user.is_empty() && tx + qw + 20.0 < text_r {
                    p.text(&user, RectF::new(tx + qw, l.info.t, text_r, l.info.b), &self.gfx.fonts.ui_small, t.text_dim);
                }
                use crate::passwords_ui::InfoAction;
                let save_hot = matches!(w.hover, Hit::Info(InfoAction::Save));
                p.round(l.info_save, 5.0, if save_hot { Color { a: 0.85, ..t.accent } } else { t.accent });
                p.text_centered(if prompt.update { "Update" } else { "Save" }, l.info_save, &self.gfx.fonts.ui, t.on_accent);
                if matches!(w.hover, Hit::Info(InfoAction::Never)) {
                    p.round(l.info_never, 5.0, t.hover);
                }
                p.round_outline(l.info_never.inset(0.5, 0.5), 5.0, t.omnibox_border, 1.0);
                p.text_centered("Never", l.info_never, &self.gfx.fonts.ui, t.text);
                if matches!(w.hover, Hit::Info(InfoAction::Dismiss)) {
                    p.round(l.info_close, 5.0, t.hover);
                }
                p.icon(glyph::CLOSE, l.info_close, t.text_dim, true);
            } else if w.notice.is_some() {
                let t = &self.theme;
                p.fill(l.info, t.toolbar);
                p.fill(RectF::new(l.info.l, l.info.t, l.info.r, l.info.t + 1.0), t.divider);
                let cy = (l.info.t + l.info.b) / 2.0;
                let x0 = l.info.l;
                p.icon(glyph::INFO, RectF::new(x0 + 14.0, cy - 12.0, x0 + 38.0, cy + 12.0), t.accent, false);
                let message = "Flint closed unexpectedly last time. Sharing the crash report helps get it fixed.";
                p.text(message, RectF::new(x0 + 46.0, l.info.t, l.info_save.l - 12.0, l.info.b), &self.gfx.fonts.ui, t.text);
                use crate::passwords_ui::InfoAction;
                let hot = matches!(w.hover, Hit::Info(InfoAction::Save));
                p.round(l.info_save, 5.0, if hot { Color { a: 0.85, ..t.accent } } else { t.accent });
                p.text_centered("Share report", l.info_save, &self.gfx.fonts.ui, t.on_accent);
                if matches!(w.hover, Hit::Info(InfoAction::Dismiss)) {
                    p.round(l.info_close, 5.0, t.hover);
                }
                p.icon(glyph::CLOSE, l.info_close, t.text_dim, true);
            } else if let Some(bar) = w.bar.as_ref().filter(|b| b.tab.is_none() || b.tab == w.tabs.get(w.active).map(|t| t.id)) {
                let t = &self.theme;
                p.fill(l.info, t.toolbar);
                p.fill(RectF::new(l.info.l, l.info.t, l.info.r, l.info.t + 1.0), t.divider);
                let cy = (l.info.t + l.info.b) / 2.0;
                let x0 = l.info.l;
                p.icon(bar.icon, RectF::new(x0 + 14.0, cy - 12.0, x0 + 38.0, cy + 12.0), t.accent, false);
                let text_r = if l.info_save.is_empty() { l.info_close.l } else { l.info_save.l } - 12.0;
                p.text(&bar.text, RectF::new(x0 + 46.0, l.info.t, text_r, l.info.b), &self.gfx.fonts.ui, t.text);
                use crate::passwords_ui::InfoAction;
                if let (Some((label, _)), false) = (&bar.button, l.info_save.is_empty()) {
                    let hot = matches!(w.hover, Hit::Info(InfoAction::Save));
                    p.round(l.info_save, 5.0, if hot { Color { a: 0.85, ..t.accent } } else { t.accent });
                    p.text_centered(label, l.info_save, &self.gfx.fonts.ui, t.on_accent);
                }
                if matches!(w.hover, Hit::Info(InfoAction::Dismiss)) {
                    p.round(l.info_close, 5.0, t.hover);
                }
                p.icon(glyph::CLOSE, l.info_close, t.text_dim, true);
            } else if let Some(offer) = w.tabs.get(w.active).and_then(|t| t.store_offer.as_ref()).filter(|o| o.visible()) {
                use crate::ext_ui::OfferState;
                let t = &self.theme;
                p.fill(l.info, t.toolbar);
                p.fill(RectF::new(l.info.l, l.info.t, l.info.r, l.info.t + 1.0), t.divider);
                let cy = (l.info.t + l.info.b) / 2.0;
                let x0 = l.info.l;
                p.icon(glyph::EXTENSIONS, RectF::new(x0 + 14.0, cy - 12.0, x0 + 38.0, cy + 12.0), t.accent, false);
                let name = crate::ext_ui::store_name(&w.tabs[w.active].display_title());
                let message = match &offer.state {
                    OfferState::Ask => format!("Add \u{201c}{name}\u{201d} to Flint?"),
                    OfferState::Installing => format!("Adding \u{201c}{name}\u{201d}\u{2026}"),
                    OfferState::Done => format!("\u{201c}{name}\u{201d} was added. Its button is on the toolbar."),
                    OfferState::Failed(e) => format!("Couldn\u{2019}t add \u{201c}{name}\u{201d}: {e}"),
                };
                let text_r = if l.info_save.is_empty() { l.info_close.l } else { l.info_save.l } - 12.0;
                p.text(&message, RectF::new(x0 + 46.0, l.info.t, text_r, l.info.b), &self.gfx.fonts.ui, t.text);
                if !l.info_save.is_empty() {
                    use crate::passwords_ui::InfoAction;
                    let hot = matches!(w.hover, Hit::Info(InfoAction::Save));
                    p.round(l.info_save, 5.0, if hot { Color { a: 0.85, ..t.accent } } else { t.accent });
                    let label = if matches!(offer.state, OfferState::Failed(_)) { "Try again" } else { "Add to Flint" };
                    p.text_centered(label, l.info_save, &self.gfx.fonts.ui, t.on_accent);
                }
                use crate::passwords_ui::InfoAction;
                if matches!(w.hover, Hit::Info(InfoAction::Dismiss)) {
                    p.round(l.info_close, 5.0, t.hover);
                }
                p.icon(glyph::CLOSE, l.info_close, t.text_dim, true);
            }
        }

        // The docked extension side panel's header (the panel's page is its own window).
        if l.chrome && !l.panel.is_empty() {
            let t = &self.theme;
            p.fill(l.panel, t.toolbar);
            p.fill(RectF::new(l.panel.l, l.panel.t, l.panel.l + 1.0, l.panel.b), t.divider);
            p.fill(RectF::new(l.panel_head.l, l.panel_head.b - 1.0, l.panel_head.r, l.panel_head.b), t.divider);
            let name = self
                .ext_panel
                .as_ref()
                .filter(|x| x.owner == w.hwnd)
                .and_then(|x| self.extensions.get(&x.id))
                .map(|e| e.name.clone())
                .unwrap_or_default();
            let head = l.panel_head;
            p.text(&name, RectF::new(head.l + 14.0, head.t, l.panel_close.l - 8.0, head.b - 1.0), &self.gfx.fonts.ui, t.text);
            if matches!(w.hover, Hit::PanelClose) {
                p.round(l.panel_close, 5.0, t.hover);
            }
            p.icon(glyph::CLOSE, l.panel_close, t.text_dim, true);
        }

        // Private window badge, in the tab row before the window buttons.
        if l.chrome && w.private && !l.badge.is_empty() {
            let badge = l.badge;
            p.round(badge, 11.0, Color { a: 0.9, ..Color::rgb(0x6B3FA0) });
            p.icon(glyph::PRIVATE, RectF::new(badge.l + 4.0, badge.t, badge.l + 24.0, badge.b), Color::rgb(0xFFFFFF), true);
            p.text("Private", RectF::new(badge.l + 24.0, badge.t, badge.r, badge.b - 1.0), &self.gfx.fonts.ui_small, Color::rgb(0xFFFFFF));
        }

        let result = target.end(frame);
        if let Err(e) = result {
            crate::log!("paint failed: {e}");
            if e.code() == D2DERR_RECREATE_TARGET {
                // Graphics device was reset: rebuild on the next paint.
                self.windows[wi].target = None;
                self.windows[wi].invalidate();
            }
        }
    }
}

/// The tab being dragged along the strip, and how far (DIPs) from its slot to draw
/// it so it stays under the pointer (kept within the tabs of its kind).
fn drag_shift(w: &crate::window::BrowserWindow) -> (Option<usize>, f32) {
    let l = &w.layout;
    let Some(d) = w.drag.as_ref().filter(|d| d.dragging) else { return (None, 0.0) };
    let Some(i) = w.tabs.iter().position(|t| t.id == d.id) else { return (None, 0.0) };
    let Some(&r) = l.tabs.get(i) else { return (None, 0.0) };
    let pinned = w.tabs[i].pinned;
    if r.is_empty() || (l.vertical && pinned && !l.collapsed) {
        return (None, 0.0); // pinned tiles in a grid don't follow
    }
    let same: Vec<RectF> = (0..w.tabs.len().min(l.tabs.len()))
        .filter(|&j| w.tabs[j].pinned == pinned && !l.tabs[j].is_empty())
        .map(|j| l.tabs[j])
        .collect();
    if l.vertical {
        let lo = same.iter().map(|r| r.t).fold(f32::MAX, f32::min);
        let hi = same.iter().map(|r| r.b).fold(f32::MIN, f32::max);
        let top = (d.y - d.grab_y).clamp(lo, (hi - r.h()).max(lo));
        (Some(i), top - r.t)
    } else {
        let lo = same.iter().map(|r| r.l).fold(f32::MAX, f32::min);
        let hi = same.iter().map(|r| r.r).fold(f32::MIN, f32::max);
        let left = (d.x - d.grab_x).clamp(lo, (hi - r.w()).max(lo));
        (Some(i), left - r.l)
    }
}
