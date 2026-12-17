//! User preferences, saved as settings.json in the profile folder.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Search engines offered in Settings: (id, name, URL with {q} for the search terms).
pub const SEARCH_ENGINES: &[(&str, &str, &str)] = &[
    ("google", "Google", "https://www.google.com/search?q={q}"),
    ("bing", "Bing", "https://www.bing.com/search?q={q}"),
    ("duckduckgo", "DuckDuckGo", "https://duckduckgo.com/?q={q}"),
    ("brave", "Brave Search", "https://search.brave.com/search?q={q}"),
    ("startpage", "Startpage", "https://www.startpage.com/do/search?q={q}"),
    ("ecosia", "Ecosia", "https://www.ecosia.org/search?q={q}"),
];

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub show_bookmarks_bar: bool,
    pub search_engine: String,
    /// Reopen the tabs from last time when Flint starts.
    pub restore_session: bool,
    /// Background tabs are frozen after this many minutes (0 = never)…
    pub suspend_minutes: u32,
    /// …and unloaded after this many (0 = never).
    pub discard_minutes: u32,
    pub offer_save_passwords: bool,
    /// Sites may open a new window or tab only right after a click or key press;
    /// other pop-ups are blocked (with a bar to open them anyway).
    pub popups_need_click: bool,
    pub autofill_passwords: bool,
    /// Ask for Windows Hello before filling a saved password into a page.
    pub hello_before_fill: bool,
    /// Tabs on top ("top") or in a sidebar ("vertical").
    pub tab_layout: String,
    /// The vertical tab sidebar shows icons only.
    pub sidebar_collapsed: bool,
    /// "system", "light" or "dark".
    pub theme_mode: String,
    /// A preset id from theme::PRESETS.
    pub theme_preset: String,
    /// "#rrggbb", or empty for the Windows accent color.
    pub accent: String,
    /// "comfortable" or "compact".
    pub density: String,
    /// Toolbar buttons turned off in Settings (see TOOLBAR_BUTTONS).
    pub hidden_buttons: Vec<String>,
    /// New tabs show Flint's page (clock, most visited sites) rather than a blank one.
    pub new_tab_page: bool,
    /// Sites removed from the new tab page's most visited list.
    pub new_tab_hidden: Vec<String>,
    #[serde(skip)]
    path: PathBuf,
    /// The file exists but couldn't be read (locked by antivirus or a sync app):
    /// don't save over it this time.
    #[serde(skip)]
    frozen: bool,
    /// No settings file existed at start: Flint's very first run on this profile.
    #[serde(skip)]
    pub first_run: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            show_bookmarks_bar: true,
            search_engine: "google".into(),
            restore_session: true,
            suspend_minutes: 5,
            discard_minutes: 30,
            offer_save_passwords: true,
            popups_need_click: true,
            autofill_passwords: true,
            hello_before_fill: false,
            tab_layout: "top".into(),
            sidebar_collapsed: false,
            theme_mode: "system".into(),
            theme_preset: "default".into(),
            accent: String::new(),
            density: "comfortable".into(),
            hidden_buttons: Vec::new(),
            new_tab_page: true,
            new_tab_hidden: Vec::new(),
            path: PathBuf::new(),
            frozen: false,
            first_run: false,
        }
    }
}

/// Toolbar buttons that can be turned off: (id, name).
pub const TOOLBAR_BUTTONS: &[(&str, &str)] = &[
    ("forward", "Forward"),
    ("reload", "Reload"),
    ("star", "Bookmark this page (star)"),
    ("key", "Saved passwords (key)"),
    ("shield", "Ad blocker"),
    ("downloads", "Downloads"),
    ("extensions", "Extensions (puzzle piece)"),
    ("profile", "Profiles (your initial)"),
];

impl Settings {
    pub fn vertical_tabs(&self) -> bool {
        self.tab_layout == "vertical"
    }

    pub fn compact(&self) -> bool {
        self.density == "compact"
    }

    pub fn shows(&self, button: &str) -> bool {
        !self.hidden_buttons.iter().any(|b| b == button)
    }

    pub fn theme(&self) -> crate::theme::Theme {
        crate::theme::Theme::build(&self.theme_mode, &self.theme_preset, &self.accent)
    }

    pub fn load(data_dir: &Path) -> Settings {
        let path = data_dir.join("settings.json");
        let read = crate::util::read_saved(&path);
        if let Err(e) = &read {
            crate::log!("settings: file could not be read ({e}); changes won't be saved this time");
        }
        let mut s: Settings = match &read {
            Ok(Some(t)) => serde_json::from_slice(t).unwrap_or_else(|e| {
                crate::log!("settings: unreadable file kept as settings.json.bad: {e}");
                let _ = std::fs::copy(&path, data_dir.join("settings.json.bad"));
                Settings::default()
            }),
            _ => Settings::default(),
        };
        s.frozen = read.is_err();
        s.first_run = matches!(read, Ok(None));
        s.path = path;
        s.apply();
        s
    }

    pub fn save(&self) {
        self.apply();
        if self.frozen {
            crate::bar::note_save_failed("settings", true);
            return;
        }
        let Ok(text) = serde_json::to_string_pretty(self) else { return };
        if !crate::util::write_atomic(&self.path, text.as_bytes()) {
            crate::log!("settings: save failed");
            crate::bar::note_save_failed("settings", false);
        }
    }

    /// Pushes settings other modules read directly (the search engine).
    fn apply(&self) {
        let (_, name, template) =
            SEARCH_ENGINES.iter().find(|(id, _, _)| *id == self.search_engine).unwrap_or(&SEARCH_ENGINES[0]);
        crate::util::set_search_engine(name, template);
    }
}

#[cfg(test)]
mod tests {
    use super::Settings;

    #[test]
    fn a_broken_settings_file_is_kept_aside() {
        let dir = std::env::temp_dir().join(format!("flint-settings-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), "{ not json").unwrap();
        let s = Settings::load(&dir);
        assert!(!s.frozen, "a corrupt file is replaced, after keeping a copy");
        assert_eq!(std::fs::read_to_string(dir.join("settings.json.bad")).unwrap(), "{ not json");
        let _ = std::fs::remove_dir_all(dir);
    }
}
