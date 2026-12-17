//! Chrome extensions. They are installed from the Chrome Web Store (Flint downloads the
//! package and unpacks it into <profile>/extensions/<id>), loaded into the engine, and
//! listed in the puzzle-piece menu; pinned ones get their own toolbar buttons, which
//! open the extension's popup (see ext_popup.rs).

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The Web Store's front page for extensions.
pub const STORE_URL: &str = "https://chromewebstore.google.com/category/extensions";

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Ext {
    /// The engine's ID for it (the same as the Web Store's).
    pub id: String,
    /// Its folder under <profile>/extensions.
    pub dir: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub enabled: bool,
    pub pinned: bool,
    /// Also runs in private windows.
    pub private: bool,
    /// Files inside the extension's folder (from its manifest).
    pub icon: Option<String>,
    pub popup: Option<String>,
    pub options: Option<String>,
    pub side_panel: Option<String>,
    /// Has a background script (which can react to its toolbar button).
    pub background: bool,
    /// Keyboard shortcuts from its manifest ("commands" with a suggested key).
    pub commands: Vec<ExtCommand>,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(default)]
pub struct ExtCommand {
    /// The command's name ("_execute_action" opens the popup).
    pub name: String,
    /// In the manifest's form, e.g. "Alt+Shift+D".
    pub key: String,
    pub description: String,
}

impl Default for Ext {
    fn default() -> Ext {
        Ext {
            id: String::new(),
            dir: String::new(),
            name: String::new(),
            description: String::new(),
            version: String::new(),
            enabled: true,
            pinned: true,
            private: false,
            icon: None,
            popup: None,
            options: None,
            side_panel: None,
            background: false,
            commands: Vec::new(),
        }
    }
}

pub struct Extensions {
    pub list: Vec<Ext>,
    /// <profile>/extensions
    pub root: PathBuf,
    /// Store IDs being downloaded and unpacked.
    pub installing: Vec<String>,
    /// Extensions already added to the current private profile.
    pub private_added: Vec<String>,
    /// The engine's list was checked against this one (once per run).
    pub synced: bool,
    /// Extensions whose files changed since the engine last loaded them (updated, or
    /// given a newer compatibility script): the engine is asked to load them again.
    pub reload: Vec<String>,
    /// extensions.json exists but couldn't be read: don't delete any extension's
    /// folder, and don't save over the file.
    pub frozen: bool,
}

impl Extensions {
    pub fn load(data_dir: &Path) -> Extensions {
        let root = data_dir.join("extensions");
        let file = root.join("extensions.json");
        let (list, frozen) = match crate::util::read_saved(&file) {
            Ok(None) => (Vec::new(), false),
            Ok(Some(b)) => match serde_json::from_slice(&b) {
                Ok(list) => (list, false),
                Err(e) => {
                    crate::log!("extensions: list damaged ({e}); kept as extensions.json.bad, nothing removed");
                    let _ = std::fs::copy(&file, root.join("extensions.json.bad"));
                    (Vec::new(), true)
                }
            },
            Err(e) => {
                crate::log!("extensions: list could not be read ({e}); nothing removed or saved this time");
                (Vec::new(), true)
            }
        };
        let mut ext =
            Extensions { list, root, installing: Vec::new(), private_added: Vec::new(), synced: false, reload: Vec::new(), frozen };
        ext.apply_updates();
        ext.refresh_shims();
        if !ext.frozen {
            ext.remove_leftovers();
        }
        ext.update_shortcuts();
        ext
    }

    /// Folders of removed extensions (deleted once the engine let go of them) and
    /// half-finished downloads.
    fn remove_leftovers(&self) {
        let Ok(entries) = std::fs::read_dir(&self.root) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let path = entry.path();
            if path.is_dir() {
                // A downloaded update that couldn't be put in place yet stays for next time.
                let waiting = name.strip_suffix(UPDATE_SUFFIX).is_some_and(|d| self.list.iter().any(|e| e.dir == d));
                if !waiting && !self.list.iter().any(|e| e.dir == name) {
                    let _ = std::fs::remove_dir_all(&path);
                }
            } else if name.ends_with(".crx") || name.ends_with(".zip") {
                let _ = std::fs::remove_file(&path);
            }
        }
    }

    /// Refreshes the table the key handlers use (after any change to extensions).
    pub fn update_shortcuts(&self) {
        let mut table = Vec::new();
        for e in self.list.iter().filter(|e| e.enabled) {
            for c in &e.commands {
                if let Some(k) = parse_key(&c.key) {
                    // The first one to claim a key keeps it, as in Chrome.
                    if !table.iter().any(|(t, _, _)| *t == k) {
                        table.push((k, e.id.clone(), c.name.clone()));
                    }
                }
            }
        }
        if let Ok(mut t) = SHORTCUTS.lock() {
            *t = table;
        }
    }

    pub fn save(&self) {
        self.update_shortcuts();
        if self.frozen {
            crate::bar::note_save_failed("extension list", true);
            return;
        }
        let _ = std::fs::create_dir_all(&self.root);
        if let Ok(text) = serde_json::to_string_pretty(&self.list) {
            if !crate::util::write_atomic(&self.root.join("extensions.json"), text.as_bytes()) {
                crate::log!("extensions: save failed");
                crate::bar::note_save_failed("extension list", false);
            }
        }
    }

    pub fn get(&self, id: &str) -> Option<&Ext> {
        self.list.iter().find(|e| e.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Ext> {
        self.list.iter_mut().find(|e| e.id == id)
    }

    pub fn folder(&self, e: &Ext) -> PathBuf {
        self.root.join(&e.dir)
    }

    /// A file of the extension, if the path stays inside its folder.
    pub fn file(&self, e: &Ext, rel: &str) -> Option<PathBuf> {
        inside(&self.folder(e), rel)
    }

    /// Whether this extension runs in a window (private windows only get allowed ones).
    pub fn active_in(e: &Ext, private: bool) -> bool {
        e.enabled && (!private || e.private)
    }

    /// IDs of the toolbar buttons for a window.
    pub fn pins(&self, private: bool) -> Vec<String> {
        self.list.iter().filter(|e| e.pinned && Self::active_in(e, private)).map(|e| e.id.clone()).collect()
    }

    pub fn installed_from_store(&self, store_id: &str) -> bool {
        self.list.iter().any(|e| e.id == store_id || e.dir == store_id)
    }
}

/// The Web Store ID in an extension's store page address.
pub fn store_id(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://chromewebstore.google.com/detail/")
        .or_else(|| url.strip_prefix("https://chrome.google.com/webstore/detail/"))?;
    let path = rest.split(['?', '#']).next()?;
    path.split('/').find(|s| s.len() == 32 && s.bytes().all(|b| (b'a'..=b'p').contains(&b))).map(str::to_string)
}

/// Reads what Flint needs from an unpacked extension's manifest.json.
pub fn read_manifest(dir: &Path) -> Option<Ext> {
    let text = std::fs::read_to_string(dir.join("manifest.json")).ok()?;
    let m: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let messages = locale_messages(dir, &m);
    let text_of = |v: Option<&Value>| localize(v.and_then(Value::as_str).unwrap_or(""), &messages);
    let path_of = |v: Option<&Value>| v.and_then(Value::as_str).filter(|s| !s.is_empty()).map(|s| s.trim_start_matches('/').to_string());
    let action = m.get("action").or_else(|| m.get("browser_action")).or_else(|| m.get("page_action"));
    let icon = action.and_then(|a| pick_icon(a.get("default_icon"))).or_else(|| pick_icon(m.get("icons")));
    let name = {
        let short = text_of(m.get("short_name"));
        let full = text_of(m.get("name"));
        if full.chars().count() > 40 && !short.is_empty() { short } else { full }
    };
    Some(Ext {
        name,
        description: text_of(m.get("description")),
        version: m.get("version").and_then(Value::as_str).unwrap_or("").to_string(),
        icon,
        popup: path_of(action.and_then(|a| a.get("default_popup"))),
        options: path_of(m.get("options_ui").and_then(|o| o.get("page"))).or_else(|| path_of(m.get("options_page"))),
        side_panel: path_of(m.get("side_panel").and_then(|s| s.get("default_path"))),
        background: m.get("background").is_some(),
        commands: manifest_commands(&m, &|v| text_of(v)),
        ..Default::default()
    })
}

/// The "commands" that come with a key (Windows' own suggestion first).
fn manifest_commands(m: &Value, text_of: &dyn Fn(Option<&Value>) -> String) -> Vec<ExtCommand> {
    let Some(commands) = m.get("commands").and_then(Value::as_object) else { return Vec::new() };
    let mut out: Vec<ExtCommand> = commands
        .iter()
        .filter_map(|(name, c)| {
            let keys = c.get("suggested_key")?;
            let key = keys.get("windows").or_else(|| keys.get("default")).and_then(Value::as_str)?.trim();
            parse_key(key)?;
            let description = text_of(c.get("description"));
            Some(ExtCommand { name: name.clone(), key: key.to_string(), description })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// A shortcut in the manifest's form ("Ctrl+Shift+Y") as (ctrl, shift, alt, virtual key).
pub fn parse_key(key: &str) -> Option<(bool, bool, bool, u16)> {
    let (mut ctrl, mut shift, mut alt, mut vk) = (false, false, false, None);
    for part in key.split('+').map(str::trim) {
        match part {
            "Ctrl" => ctrl = true,
            "Shift" => shift = true,
            "Alt" => alt = true,
            "Command" | "MacCtrl" | "Search" => return None, // other systems only
            k if vk.is_none() => vk = Some(key_code(k)?),
            _ => return None,
        }
    }
    // Chrome requires Ctrl or Alt (media keys stand alone).
    let vk = vk?;
    let media = (0xB0..=0xB3).contains(&vk);
    (media || ctrl || alt).then_some((ctrl, shift, alt, vk))
}

fn key_code(k: &str) -> Option<u16> {
    let b = k.as_bytes();
    if b.len() == 1 && (b[0].is_ascii_uppercase() || b[0].is_ascii_digit()) {
        return Some(b[0] as u16);
    }
    if let Some(n) = k.strip_prefix('F').and_then(|n| n.parse::<u16>().ok()).filter(|n| (1..=12).contains(n)) {
        return Some(0x6F + n); // VK_F1 = 0x70
    }
    Some(match k {
        "Comma" => 0xBC,
        "Period" => 0xBE,
        "Home" => 0x24,
        "End" => 0x23,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "Space" => 0x20,
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        "Up" => 0x26,
        "Down" => 0x28,
        "Left" => 0x25,
        "Right" => 0x27,
        "MediaNextTrack" => 0xB0,
        "MediaPrevTrack" => 0xB1,
        "MediaStop" => 0xB2,
        "MediaPlayPause" => 0xB3,
        _ => return None,
    })
}

/// Keyboard shortcuts of enabled extensions, for the key handlers (which run before the
/// app state is reachable): (ctrl, shift, alt, key) → (extension ID, command name).
static SHORTCUTS: Mutex<Vec<((bool, bool, bool, u16), String, String)>> = Mutex::new(Vec::new());

/// The extension command for a key press, if any.
pub fn shortcut_for(ctrl: bool, shift: bool, alt: bool, vk: u32) -> Option<(String, String)> {
    let table = SHORTCUTS.lock().ok()?;
    table.iter().find(|(k, _, _)| *k == (ctrl, shift, alt, vk as u16)).map(|(_, id, name)| (id.clone(), name.clone()))
}

/// The icon closest to 32 px (the toolbar draws 16 DIPs, often at 2x).
fn pick_icon(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.trim_start_matches('/').to_string()),
        Value::Object(map) => map
            .iter()
            .filter_map(|(k, v)| Some((k.parse::<i32>().ok()?, v.as_str()?)))
            .min_by_key(|(size, _)| ((*size < 32) as i32, (size - 32).abs()))
            .map(|(_, p)| p.trim_start_matches('/').to_string()),
        _ => None,
    }
}

fn locale_messages(dir: &Path, m: &Value) -> serde_json::Map<String, Value> {
    let default = m.get("default_locale").and_then(Value::as_str).unwrap_or("en");
    for loc in ["en", "en_US", "en_GB", default] {
        let path = dir.join("_locales").join(loc).join("messages.json");
        if let Some(Value::Object(map)) = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
        {
            return map.into_iter().map(|(k, v)| (k.to_lowercase(), v)).collect();
        }
    }
    Default::default()
}

/// Replaces a "__MSG_name__" placeholder with its English text.
fn localize(s: &str, messages: &serde_json::Map<String, Value>) -> String {
    if let Some(key) = s.strip_prefix("__MSG_").and_then(|r| r.strip_suffix("__")) {
        if let Some(text) = messages.get(&key.to_lowercase()).and_then(|v| v.get("message")).and_then(Value::as_str) {
            return text.to_string();
        }
    }
    s.to_string()
}

// ---- Downloading and unpacking (on a worker thread) ----

pub struct Unpacked {
    pub store_id: String,
    pub result: Result<PathBuf, String>,
}

static FINISHED: Mutex<Vec<Unpacked>> = Mutex::new(Vec::new());

/// Results waiting for the UI thread (which gets WM_APP_EXT_DONE for each).
pub fn take_finished() -> Vec<Unpacked> {
    FINISHED.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default()
}

/// Downloads the extension's package from the Web Store and unpacks it, off the UI thread.
pub fn start_install(store_id: String, root: PathBuf, browser_version: String, notify: isize) {
    std::thread::spawn(move || {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let result = download_and_unpack(&store_id, &root, &browser_version);
        if let Err(e) = &result {
            crate::log!("extensions: {store_id} failed: {e}");
        }
        if let Ok(mut v) = FINISHED.lock() {
            v.push(Unpacked { store_id, result });
        }
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                Some(windows::Win32::Foundation::HWND(notify as *mut _)),
                crate::app::WM_APP_EXT_DONE,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            );
        }
    });
}

fn download_and_unpack(id: &str, root: &Path, browser_version: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(root).map_err(|e| format!("can't create the extensions folder ({e})"))?;
    let version = if browser_version.is_empty() { "140.0.0.0" } else { browser_version };
    let url = format!(
        "https://clients2.google.com/service/update2/crx?response=redirect&prodversion={version}\
         &acceptformat=crx2,crx3&x=id%3D{id}%26installsource%3Dondemand%26uc"
    );
    let bytes = fetch(&url, &root.join(format!("{id}.crx")))?;
    let dest = root.join(id);
    unpack(&bytes, id, &dest, false)?;
    Ok(dest)
}

/// Downloads `url` (through Windows, so proxies work) via the file `tmp`.
fn fetch(url: &str, tmp: &Path) -> Result<Vec<u8>, String> {
    unsafe {
        windows::Win32::System::Com::Urlmon::URLDownloadToFileW(
            None,
            &windows::core::HSTRING::from(url),
            &windows::core::HSTRING::from(tmp.as_os_str()),
            0,
            None,
        )
    }
    .map_err(|e| format!("couldn't download it ({})", e.message()))?;
    let bytes = std::fs::read(tmp).map_err(|e| format!("download missing ({e})"));
    let _ = std::fs::remove_file(tmp);
    bytes
}

/// Unpacks a .crx package for extension `id` into `dest` (replacing what's there), with
/// Flint's compatibility script added. `need_key`: refuse a package not signed with the
/// key that gives `id` (updates must come from the same publisher).
fn unpack(crx: &[u8], id: &str, dest: &Path, need_key: bool) -> Result<(), String> {
    let (zip, key) = parse_crx(crx, id)?;
    if need_key && key.is_none() {
        return Err("the package isn't signed for this extension".into());
    }
    let root = dest.parent().ok_or("bad folder")?;
    if dest.exists() {
        let _ = std::fs::remove_dir_all(dest);
    }
    std::fs::create_dir_all(dest).map_err(|e| format!("can't create its folder ({e})"))?;
    let zip_path = root.join(format!("{id}.zip"));
    std::fs::write(&zip_path, zip).map_err(|e| format!("can't save it ({e})"))?;
    let unpacked = unzip(&zip_path, dest);
    let _ = std::fs::remove_file(&zip_path);
    unpacked?;
    if !dest.join("manifest.json").exists() {
        return Err("the package has no manifest".into());
    }
    if let Some(key) = key {
        add_key_to_manifest(dest, &key);
    }
    install_shim(dest)
}

// ---- Updates ----
//
// Once a day, a little after launch, Flint asks the Web Store which extensions have
// newer versions, and unpacks those into "<folder>.update". The next time Flint starts
// (before the engine loads anything) each update replaces its folder. The engine then
// loads the new files under the same ID, so the extension keeps its settings.

/// Checks are at least this far apart.
const UPDATE_EVERY_SECS: u64 = 24 * 3600;
const UPDATE_SUFFIX: &str = ".update";

#[derive(Serialize, Deserialize, Default)]
struct UpdateState {
    last_check: u64,
}

/// One installed extension, as the update check needs it.
pub struct UpdateItem {
    pub id: String,
    pub dir: String,
    pub version: String,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Extensions {
    /// Whether a daily check is due.
    pub fn update_check_due(&self) -> bool {
        let state: UpdateState = std::fs::read(self.root.join("update-check.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        !self.list.is_empty() && now_secs().saturating_sub(state.last_check) >= UPDATE_EVERY_SECS
    }

    /// Puts downloaded updates in place (at startup, before the engine uses the folders).
    fn apply_updates(&mut self) {
        let mut changed = false;
        for e in &mut self.list {
            let next = self.root.join(format!("{}{UPDATE_SUFFIX}", e.dir));
            if !next.join("manifest.json").exists() {
                continue;
            }
            let Some(fresh) = read_manifest(&next) else { continue };
            let current = self.root.join(&e.dir);
            let old = self.root.join(format!("{}.old", e.dir));
            let _ = std::fs::remove_dir_all(&old);
            // Renames fail if the engine from a moment ago still has files open: then
            // it waits for the next start.
            if current.exists() && std::fs::rename(&current, &old).is_err() {
                continue;
            }
            if std::fs::rename(&next, &current).is_err() {
                let _ = std::fs::rename(&old, &current);
                continue;
            }
            let _ = std::fs::remove_dir_all(&old);
            crate::log!("extensions: updated {} {} -> {}", e.name, e.version, fresh.version);
            self.reload.push(e.id.clone());
            // The new manifest's details; the person's choices stay.
            e.name = fresh.name;
            e.description = fresh.description;
            e.version = fresh.version;
            e.icon = fresh.icon;
            e.popup = fresh.popup;
            e.options = fresh.options;
            e.side_panel = fresh.side_panel;
            e.background = fresh.background;
            e.commands = fresh.commands;
            changed = true;
        }
        if changed {
            self.save();
        }
    }

    /// Extensions unpacked by an older Flint get the current compatibility script (and
    /// their shortcuts read), before the engine loads them.
    fn refresh_shims(&mut self) {
        let mut changed = false;
        for e in &mut self.list {
            let dir = self.root.join(&e.dir);
            let current = std::fs::read(dir.join("flint-shim.js")).is_ok_and(|b| b == SHIM_JS.as_bytes());
            if current || !dir.join("manifest.json").exists() {
                continue;
            }
            if let Err(err) = install_shim(&dir) {
                crate::log!("extensions: couldn't refresh {}: {err}", e.name);
                continue;
            }
            if let Some(fresh) = read_manifest(&dir) {
                e.commands = fresh.commands;
            }
            self.reload.push(e.id.clone());
            changed = true;
        }
        if changed {
            self.save();
        }
    }

    pub fn update_items(&self) -> Vec<UpdateItem> {
        self.list.iter().map(|e| UpdateItem { id: e.id.clone(), dir: e.dir.clone(), version: e.version.clone() }).collect()
    }
}

/// Asks the Web Store about every extension at once and downloads the newer ones, on a
/// worker thread at low priority. Nothing changes until the next start.
pub fn start_update_check(root: PathBuf, items: Vec<UpdateItem>, browser_version: String) {
    let _ = std::thread::Builder::new().name("ext-updates".into()).spawn(move || {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            let _ = windows::Win32::System::Threading::SetThreadPriority(
                windows::Win32::System::Threading::GetCurrentThread(),
                windows::Win32::System::Threading::THREAD_PRIORITY_BELOW_NORMAL,
            );
        }
        let state = UpdateState { last_check: now_secs() };
        if let Ok(b) = serde_json::to_vec(&state) {
            let _ = std::fs::write(root.join("update-check.json"), b);
        }
        let version = if browser_version.is_empty() { "140.0.0.0".to_string() } else { browser_version };
        let mut url = format!("https://clients2.google.com/service/update2/crx?response=updatecheck&prodversion={version}&acceptformat=crx3");
        // Extensions from the Web Store have 32 letters a–p as their ID; others are skipped.
        let store: Vec<&UpdateItem> =
            items.iter().filter(|i| i.id.len() == 32 && i.id.bytes().all(|b| (b'a'..=b'p').contains(&b))).collect();
        if store.is_empty() {
            return;
        }
        for i in &store {
            url.push_str(&format!("&x=id%3D{}%26v%3D{}%26uc", i.id, url_encode(&i.version)));
        }
        let reply = match fetch(&url, &root.join("update-check.xml")) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) => {
                crate::log!("extensions: update check failed: {e}");
                return;
            }
        };
        for (id, new_version, codebase) in parse_update_reply(&reply) {
            let Some(item) = store.iter().find(|i| i.id == id) else { continue };
            if !newer_version(&new_version, &item.version) {
                continue;
            }
            if !codebase.starts_with("https://") {
                crate::log!("extensions: skipping {id} update from {codebase}");
                continue;
            }
            crate::log!("extensions: downloading {id} {new_version} (have {})", item.version);
            let dest = root.join(format!("{}{UPDATE_SUFFIX}", item.dir));
            let result = fetch(&codebase, &root.join(format!("{id}.crx"))).and_then(|crx| unpack(&crx, &id, &dest, true));
            match result {
                Ok(()) => crate::log!("extensions: {id} {new_version} ready for the next start"),
                Err(e) => {
                    let _ = std::fs::remove_dir_all(&dest);
                    crate::log!("extensions: {id} update failed: {e}");
                }
            }
        }
    });
}

fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%25{b:02X}") })
        .collect()
}

/// "1.2.10" is newer than "1.2.9".
fn newer_version(a: &str, b: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> { v.split('.').map(|p| p.trim().parse().unwrap_or(0)).collect() };
    let (mut x, mut y) = (parse(a), parse(b));
    let n = x.len().max(y.len());
    x.resize(n, 0);
    y.resize(n, 0);
    x > y
}

/// The Web Store's answer: `<app appid="…"><updatecheck status="ok" codebase="…"
/// version="…"/></app>` for each extension with an update.
fn parse_update_reply(xml: &str) -> Vec<(String, String, String)> {
    let attr = |tag: &str, name: &str| -> Option<String> {
        let start = tag.find(&format!(" {name}=\""))? + name.len() + 3;
        let end = tag[start..].find('"')? + start;
        Some(tag[start..end].replace("&amp;", "&"))
    };
    let mut out = Vec::new();
    for app in xml.split("<app ").skip(1) {
        let Some(id) = attr(&format!(" {app}"), "appid") else { continue };
        let Some(at) = app.find("<updatecheck") else { continue };
        let tag = &app[at..app[at..].find('>').map(|e| at + e).unwrap_or(app.len())];
        if attr(tag, "status").as_deref() != Some("ok") {
            continue;
        }
        if let (Some(version), Some(codebase)) = (attr(tag, "version"), attr(tag, "codebase")) {
            out.push((id, version, codebase));
        }
    }
    out
}

/// Flint's compatibility script (see ext_shim.js), run before the extension's own code.
pub const SHIM_JS: &str = include_str!("ext_shim.js");
/// The hidden page Flint opens to "click" the toolbar button of an extension without a popup.
pub const ACTION_PAGE: &str = "flint-action.html";

/// Adds the compatibility script to an unpacked extension: in front of its background
/// script, plus the page Flint uses for toolbar clicks.
/// A file named in an extension's manifest, only if it's inside the extension's folder
/// (no "..", no drive letters or other absolute paths).
fn inside(dir: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.trim_start_matches(['/', '\\']);
    let bad = rel.is_empty() || rel.contains(':') || rel.starts_with(['/', '\\']) || rel.split(['/', '\\']).any(|p| p == "..");
    (!bad).then(|| dir.join(rel))
}

fn install_shim(dir: &Path) -> Result<(), String> {
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).map_err(|e| format!("can't save it ({e})"));
    write("flint-shim.js", SHIM_JS)?;
    write(ACTION_PAGE, "<!doctype html><meta charset=\"utf-8\"><script src=\"/flint-shim.js\"></script><script src=\"/flint-action.js\"></script>")?;
    write(
        "flint-action.js",
        "const command = new URLSearchParams(location.search).get('command');\n\
         chrome.runtime.sendMessage(command ? { __flint: 'command', name: command } : { __flint: 'action' }, (r) => {\n\
           void chrome.runtime.lastError;\n\
           if (r && r.panel) location.replace(chrome.runtime.getURL(r.panel)); else window.close();\n\
         });\n",
    )?;
    let path = dir.join("manifest.json");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("can't read its manifest ({e})"))?;
    let mut m: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| "its manifest is damaged".to_string())?;
    // Popup and side panel pages load it first.
    let action = m.get("action").or_else(|| m.get("browser_action")).or_else(|| m.get("page_action"));
    let mut pages: Vec<String> = [action.and_then(|a| a.get("default_popup")), m.get("side_panel").and_then(|s| s.get("default_path"))]
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|p| p.split(['?', '#']).next().unwrap_or("").trim_start_matches('/').to_string())
        .collect();
    // Pages chosen at run time ("sidepanel.html", "popup.html") usually say so in their name.
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".html") && (lower.contains("panel") || lower.contains("popup")) {
                pages.push(name);
            }
        }
    }
    for page in pages {
        if let Some(file) = inside(dir, &page) {
            add_script_to_page(&file, "<script src=\"/flint-shim.js\"></script>");
        }
    }
    // Private windows need their own copy of the extension ("split"); the default
    // "spanning" mode never runs there in this engine.
    if let Some(obj) = m.as_object_mut() {
        if obj.get("incognito").and_then(Value::as_str) != Some("not_allowed") {
            obj.insert("incognito".into(), Value::String("split".into()));
        }
    }
    if let Some(bg) = m.get_mut("background").and_then(Value::as_object_mut) {
        if let Some(sw) = bg.get("service_worker").and_then(Value::as_str).map(|s| s.trim_start_matches('/').to_string()) {
            if !sw.contains("flint-background") && inside(dir, &sw).is_some() {
                // The wrapper sits next to the original so relative imports inside it still work.
                let (folder, file) =
                    sw.rsplit_once('/').map(|(a, b)| (format!("{a}/"), b.to_string())).unwrap_or((String::new(), sw.clone()));
                let module = bg.get("type").and_then(Value::as_str) == Some("module");
                let wrapper = if module {
                    format!("import '/flint-shim.js';\nimport './{file}';\n")
                } else {
                    format!("importScripts('/flint-shim.js', '/{folder}{file}');\n")
                };
                std::fs::write(dir.join(format!("{folder}flint-background.js")), wrapper).map_err(|e| format!("can't save it ({e})"))?;
                bg.insert("service_worker".into(), Value::String(format!("{folder}flint-background.js")));
            }
        } else if let Some(scripts) = bg.get_mut("scripts").and_then(Value::as_array_mut) {
            if !scripts.iter().any(|s| s.as_str() == Some("flint-shim.js")) {
                scripts.insert(0, Value::String("flint-shim.js".into()));
            }
        } else if let Some(page) = bg.get("page").and_then(Value::as_str).map(|s| s.trim_start_matches('/').to_string()) {
            if let Some(Ok(html)) = inside(dir, &page).map(std::fs::read_to_string) {
                if !html.contains("flint-shim.js") {
                    // Its own file: extension pages may not run inline scripts.
                    write("flint-background-flag.js", "globalThis.__flintBackground = true;\n")?;
                    add_script_to_page(
                        &dir.join(&page),
                        "<script src=\"/flint-background-flag.js\"></script><script src=\"/flint-shim.js\"></script>",
                    );
                }
            }
        }
    }
    let out = serde_json::to_string_pretty(&m).map_err(|_| "can't update its manifest".to_string())?;
    std::fs::write(&path, out).map_err(|e| format!("can't update its manifest ({e})"))
}

/// Unpacks with Windows' own tar (which refuses paths that would leave the folder).
fn unzip(zip: &Path, dest: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let tar = system.join("System32").join("tar.exe");
    let status = std::process::Command::new(tar)
        .arg("-xf")
        .arg(zip)
        .arg("-C")
        .arg(dest)
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .status()
        .map_err(|e| format!("couldn't unpack it ({e})"))?;
    if status.success() { Ok(()) } else { Err("couldn't unpack it".into()) }
}

fn u32_at(b: &[u8], at: usize) -> Option<usize> {
    b.get(at..at + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize)
}

/// Splits a .crx package into its zip data and the public key that gives `id`.
fn parse_crx<'a>(b: &'a [u8], id: &str) -> Result<(&'a [u8], Option<Vec<u8>>), String> {
    let bad = || "it isn't an extension package".to_string();
    if b.get(0..4) != Some(b"Cr24") {
        return Err(bad());
    }
    match u32_at(b, 4).ok_or_else(bad)? {
        3 => {
            let len = u32_at(b, 8).ok_or_else(bad)?;
            let header = b.get(12..12 + len).ok_or_else(bad)?;
            let zip = b.get(12 + len..).ok_or_else(bad)?;
            Ok((zip, crx3_key(header, id)))
        }
        2 => {
            let (klen, slen) = (u32_at(b, 8).ok_or_else(bad)?, u32_at(b, 12).ok_or_else(bad)?);
            let key = b.get(16..16 + klen).ok_or_else(bad)?;
            let zip = b.get(16 + klen + slen..).ok_or_else(bad)?;
            Ok((zip, Some(key.to_vec()).filter(|k| extension_id(k) == id)))
        }
        _ => Err(bad()),
    }
}

/// Fields of a protobuf message: (field number, bytes) for length-delimited fields.
fn proto_fields(mut b: &[u8]) -> Vec<(u64, &[u8])> {
    fn varint(b: &mut &[u8]) -> Option<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = b.split_first()?;
            *b = rest;
            v |= ((byte & 0x7f) as u64) << shift;
            if byte & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }
    let mut out = Vec::new();
    while !b.is_empty() {
        let Some(tag) = varint(&mut b) else { break };
        match tag & 7 {
            0 => {
                if varint(&mut b).is_none() {
                    break;
                }
            }
            2 => {
                let Some(len) = varint(&mut b).map(|l| l as usize) else { break };
                if len > b.len() {
                    break;
                }
                out.push((tag >> 3, &b[..len]));
                b = &b[len..];
            }
            _ => break,
        }
    }
    out
}

/// CRX3 header: the signing key whose ID matches (the Web Store's key).
fn crx3_key(header: &[u8], id: &str) -> Option<Vec<u8>> {
    proto_fields(header)
        .into_iter()
        .filter(|(f, _)| *f == 2 || *f == 3) // sha256_with_rsa, sha256_with_ecdsa
        .flat_map(|(_, proof)| proto_fields(proof).into_iter().filter(|(f, _)| *f == 1).map(|(_, k)| k.to_vec()))
        .find(|k| extension_id(k) == id)
}

/// Chrome's extension ID: the first 16 bytes of SHA-256(public key), as letters a–p.
pub fn extension_id(key: &[u8]) -> String {
    let mut hash = [0u8; 32];
    unsafe {
        let _ = windows::Win32::Security::Cryptography::BCryptHash(
            windows::Win32::Security::Cryptography::BCRYPT_SHA256_ALG_HANDLE,
            None,
            key,
            &mut hash,
        );
    }
    hash[..16].iter().flat_map(|b| [b >> 4, b & 15]).map(|n| (b'a' + n) as char).collect()
}

/// Puts the Web Store key in the manifest, so the engine gives the extension its
/// usual ID (some extensions and their websites rely on it).
fn add_key_to_manifest(dir: &Path, key: &[u8]) {
    let path = dir.join("manifest.json");
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let Ok(mut m) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else { return };
    let Some(obj) = m.as_object_mut() else { return };
    if obj.contains_key("key") {
        return;
    }
    obj.insert("key".into(), Value::String(base64(key)));
    if let Ok(out) = serde_json::to_string_pretty(&m) {
        let _ = std::fs::write(&path, out);
    }
}

/// Puts `tag` first in an HTML page's head, before its own scripts.
fn add_script_to_page(file: &Path, tag: &str) {
    let Ok(html) = std::fs::read_to_string(file) else { return };
    if html.contains("/flint-shim.js") {
        return;
    }
    let lower = html.to_ascii_lowercase();
    let at = lower
        .find("<head")
        .and_then(|i| lower[i..].find('>').map(|j| i + j + 1))
        .or_else(|| lower.find("<html").and_then(|i| lower[i..].find('>').map(|j| i + j + 1)))
        .or_else(|| lower.find("<!doctype").and_then(|i| lower[i..].find('>').map(|j| i + j + 1)))
        .unwrap_or(0);
    let _ = std::fs::write(file, format!("{}{tag}{}", &html[..at], &html[at..]));
}

pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts() {
        assert_eq!(parse_key("Alt+Shift+D"), Some((false, true, true, b'D' as u16)));
        assert_eq!(parse_key("Ctrl+E"), Some((true, false, false, b'E' as u16)));
        assert_eq!(parse_key("Ctrl+Shift+Comma"), Some((true, true, false, 0xBC)));
        assert_eq!(parse_key("Alt+F5"), Some((false, false, true, 0x74)));
        assert_eq!(parse_key("MediaPlayPause"), Some((false, false, false, 0xB3)));
        assert_eq!(parse_key("Shift+A"), None);
        assert_eq!(parse_key("Command+E"), None);
        assert_eq!(parse_key("Ctrl+Nope"), None);
        let m: Value = serde_json::from_str(r#"{"commands": {
            "toggle": {"description": "Toggle", "suggested_key": {"default": "Alt+Shift+D"}},
            "plain": {"description": "No key"},
            "_execute_action": {"suggested_key": {"default": "Ctrl+Shift+Y", "windows": "Ctrl+Shift+U"}}
        }}"#).unwrap();
        let c = manifest_commands(&m, &|v| v.and_then(Value::as_str).unwrap_or("").to_string());
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].name.as_str(), c[0].key.as_str()), ("_execute_action", "Ctrl+Shift+U"));
        assert_eq!((c[1].name.as_str(), c[1].key.as_str()), ("toggle", "Alt+Shift+D"));
    }

    #[test]
    fn update_reply() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?><gupdate xmlns="http://www.google.com/update2/response" protocol="2.0" server="prod">
<daystart elapsed_days="7000" elapsed_seconds="100"/>
<app appid="aaaabbbbccccddddeeeeffffgggghhhh" cohort="1::" status="ok"><updatecheck codebase="https://clients2.googleusercontent.com/crx/blobs/x/A_1_2_3.crx?a=1&amp;b=2" fp="1.x" hash_sha256="00" protected="0" size="10" status="ok" version="1.2.3"/></app>
<app appid="ppppoooonnnnmmmmllllkkkkjjjjiiii" status="ok"><updatecheck status="noupdate"/></app>
</gupdate>"#;
        let r = parse_update_reply(xml);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].0, "aaaabbbbccccddddeeeeffffgggghhhh");
        assert_eq!(r[0].1, "1.2.3");
        assert_eq!(r[0].2, "https://clients2.googleusercontent.com/crx/blobs/x/A_1_2_3.crx?a=1&b=2");
        assert!(newer_version("4.9.136", "4.9.135"));
        assert!(newer_version("1.0.112.1", "1.0.112"));
        assert!(!newer_version("6.1.6", "6.1.6"));
        assert_eq!(url_encode("1.0 b"), "1.0%2520b");
    }

    #[test]
    fn store_ids() {
        assert_eq!(
            store_id("https://chromewebstore.google.com/detail/dark-reader/eimadpbcbfnmbkopoojfekhnkhdbieeh?hl=en").as_deref(),
            Some("eimadpbcbfnmbkopoojfekhnkhdbieeh")
        );
        assert_eq!(
            store_id("https://chrome.google.com/webstore/detail/eimadpbcbfnmbkopoojfekhnkhdbieeh").as_deref(),
            Some("eimadpbcbfnmbkopoojfekhnkhdbieeh")
        );
        assert_eq!(store_id("https://chromewebstore.google.com/category/extensions"), None);
        assert_eq!(store_id("https://example.com/detail/eimadpbcbfnmbkopoojfekhnkhdbieeh"), None);
    }

    #[test]
    fn helpers() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
        let id = extension_id(b"key");
        assert_eq!(id.len(), 32);
        assert!(id.bytes().all(|b| (b'a'..=b'p').contains(&b)));
        assert!(parse_crx(b"PK\x03\x04", "x").is_err());
        let mut v = Vec::new();
        v.extend_from_slice(b"Cr24");
        v.extend_from_slice(&3u32.to_le_bytes());
        v.extend_from_slice(&0u32.to_le_bytes());
        v.extend_from_slice(b"PK");
        let (zip, key) = parse_crx(&v, "x").unwrap();
        assert_eq!(zip, b"PK");
        assert!(key.is_none());
    }

    #[test]
    fn manifest() {
        let dir = std::env::temp_dir().join(format!("flint-ext-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("_locales/en")).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            r#"{"name":"__MSG_appName__","version":"1.2","default_locale":"en",
               "action":{"default_popup":"/ui/popup.html","default_icon":{"16":"i16.png","32":"i32.png","128":"i128.png"}},
               "options_ui":{"page":"opts.html"}}"#,
        )
        .unwrap();
        std::fs::write(dir.join("_locales/en/messages.json"), r#"{"appname":{"message":"Test Ext"}}"#).unwrap();
        let e = read_manifest(&dir).unwrap();
        assert_eq!(e.name, "Test Ext");
        assert_eq!(e.version, "1.2");
        assert_eq!(e.popup.as_deref(), Some("ui/popup.html"));
        assert_eq!(e.icon.as_deref(), Some("i32.png"));
        assert_eq!(e.options.as_deref(), Some("opts.html"));
        add_key_to_manifest(&dir, b"abc");
        let m: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(m["key"], "YWJj");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
