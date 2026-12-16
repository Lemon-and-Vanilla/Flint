//! Saving and restoring open windows and tabs.

use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct SessionFile {
    pub version: u32,
    pub windows: Vec<SessionWindow>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct SessionWindow {
    /// Normal (restored) position in screen pixels: x, y, width, height.
    pub rect: [i32; 4],
    pub maximized: bool,
    pub active: usize,
    pub tabs: Vec<SessionTab>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct SessionTab {
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub pinned: bool,
}

pub fn load(data_dir: &Path) -> Option<SessionFile> {
    let text = std::fs::read_to_string(data_dir.join("session.json")).ok()?;
    let s: SessionFile = serde_json::from_str(&text).ok()?;
    (!s.windows.is_empty()).then_some(s)
}

pub fn save(data_dir: &Path, session: &SessionFile) {
    let Ok(text) = serde_json::to_string(session) else { return };
    let tmp = data_dir.join("session.json.tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, data_dir.join("session.json"));
    }
}
