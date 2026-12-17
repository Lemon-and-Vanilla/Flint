//! A one-line message bar under the toolbar, for short news with an optional button:
//! "Pop-up blocked [Open it]", "Bookmark removed [Undo]", "Couldn't save settings".
//! One per window; a newer message replaces an older one.

use crate::app::App;
use crate::passwords_ui::InfoAction;

pub type BarFn = Box<dyn FnOnce(&mut App, usize)>;

pub struct Bar {
    pub icon: char,
    pub text: String,
    /// The button's label and what it does (given the window index).
    pub button: Option<(String, BarFn)>,
    /// Shown only while this tab is the active one (None: whatever tab is active).
    pub tab: Option<u64>,
}

impl Bar {
    pub fn message(icon: char, text: impl Into<String>) -> Bar {
        Bar { icon, text: text.into(), button: None, tab: None }
    }

    pub fn with_button(mut self, label: &str, f: impl FnOnce(&mut App, usize) + 'static) -> Bar {
        self.button = Some((label.to_string(), Box::new(f)));
        self
    }

    pub fn for_tab(mut self, id: u64) -> Bar {
        self.tab = Some(id);
        self
    }
}

impl App {
    /// Shows a message bar in window `wi`.
    pub fn show_bar(&mut self, wi: usize, bar: Bar) {
        let Some(w) = self.windows.get_mut(wi) else { return };
        w.bar = Some(bar);
        self.layout(wi);
        self.windows[wi].invalidate();
    }

    /// Shows a message bar in every normal window (news that isn't about one page).
    pub fn show_bar_everywhere(&mut self, make: impl Fn() -> Bar) {
        for wi in 0..self.windows.len() {
            if !self.windows[wi].private {
                self.show_bar(wi, make());
            }
        }
    }

    /// The bar window `wi` shows right now, if any.
    pub fn visible_bar(&self, wi: usize) -> Option<&Bar> {
        let w = self.windows.get(wi)?;
        let active = w.tabs.get(w.active).map(|t| t.id);
        w.bar.as_ref().filter(|b| b.tab.is_none() || b.tab == active)
    }

    pub fn bar_action(&mut self, wi: usize, action: InfoAction) {
        let Some(bar) = self.windows[wi].bar.take() else { return };
        self.layout(wi);
        self.windows[wi].invalidate();
        if let (InfoAction::Save, Some((_, f))) = (action, bar.button) {
            f(self, wi);
        }
    }
}
