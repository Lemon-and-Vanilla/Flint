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
    #[serde(skip)]
    path: PathBuf,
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
            autofill_passwords: true,
            hello_before_fill: false,
            tab_layout: "top".into(),
            sidebar_collapsed: false,
            theme_mode: "system".into(),
            theme_preset: "default".into(),
            accent: String::new(),
            density: "comfortable".into(),
            hidden_buttons: Vec::new(),
            path: PathBuf::new(),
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
        let mut s: Settings =
            std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        s.path = path;
        s.apply();
        s
    }

    pub fn save(&self) {
        self.apply();
        let Ok(text) = serde_json::to_string_pretty(self) else { return };
        crate::util::write_atomic(&self.path, text.as_bytes());
    }

    /// Pushes settings other modules read directly (the search engine).
    fn apply(&self) {
        let (_, name, template) =
            SEARCH_ENGINES.iter().find(|(id, _, _)| *id == self.search_engine).unwrap_or(&SEARCH_ENGINES[0]);
        crate::util::set_search_engine(name, template);
    }
}
