//! Importing bookmarks, history and site icons from other Chromium-based browsers
//! installed on this PC (Opera GX, Chrome, Edge). Their files are only read: the
//! history and icon databases are copied first, since the browser may be running.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use crate::{
    bookmarks::{Node, count_links},
    favicons,
    history::History,
    util::{host_of, now_secs},
};

#[derive(Clone, Debug)]
pub struct Source {
    /// Shown in menus and messages: "Edge", or "Chrome (Work)" when there are several profiles.
    pub label: String,
    pub profile: PathBuf,
}

pub struct Outcome {
    pub source: String,
    pub bar: Vec<Node>,
    pub other: Vec<Node>,
    pub history: usize,
    pub icons: usize,
    pub errors: Vec<String>,
}

/// Browsers whose data Flint can import, with where they keep it.
fn browsers() -> Vec<(&'static str, PathBuf)> {
    let roaming = std::env::var_os("APPDATA").map(PathBuf::from);
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let mut out = Vec::new();
    if let Some(r) = &roaming {
        out.push(("Opera GX", r.join(r"Opera Software\Opera GX Stable")));
    }
    if let Some(l) = &local {
        out.push(("Chrome", l.join(r"Google\Chrome\User Data")));
        out.push(("Edge", l.join(r"Microsoft\Edge\User Data")));
    }
    out
}

/// The browsers (and profiles) on this PC that have bookmarks or history to import.
pub fn detect() -> Vec<Source> {
    let mut sources = Vec::new();
    for (name, root) in browsers() {
        if !root.is_dir() {
            continue;
        }
        // Profile folders and their names, from the browser's "Local State" file.
        let mut profiles: Vec<(String, String)> = std::fs::read_to_string(root.join("Local State"))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| {
                let cache = v.get("profile")?.get("info_cache")?.as_object()?.clone();
                Some(
                    cache
                        .iter()
                        .map(|(dir, info)| (dir.clone(), info.get("name").and_then(Value::as_str).unwrap_or("").to_string()))
                        .collect(),
                )
            })
            .unwrap_or_default();
        if profiles.is_empty() {
            profiles.push(("Default".into(), String::new()));
        }
        // "Default" first, then "Profile 1", "Profile 2", …
        profiles.sort_by_key(|(dir, _)| (dir != "Default", dir.len(), dir.clone()));
        let mut found: Vec<(PathBuf, String)> = Vec::new();
        for (dir, pname) in profiles {
            let path = root.join(&dir);
            if has_data(&path) {
                found.push((path, pname));
            }
        }
        // Older Opera versions keep the profile in the top folder itself.
        if found.is_empty() && has_data(&root) {
            found.push((root.clone(), String::new()));
        }
        let several = found.len() > 1;
        for (i, (profile, pname)) in found.into_iter().enumerate() {
            let label = if !several {
                name.to_string()
            } else if pname.trim().is_empty() {
                format!("{name} (profile {})", i + 1)
            } else {
                format!("{name} ({})", pname.trim())
            };
            sources.push(Source { label, profile });
        }
    }
    sources
}

fn has_data(profile: &Path) -> bool {
    profile.join("Bookmarks").is_file() || profile.join("History").is_file()
}

/// Imports everything from `source`. History goes straight into Flint's history
/// database and icons into its icon folder; bookmarks are returned for the UI thread
/// to merge. Runs on a worker thread.
pub fn run(source: &Source, data_dir: &Path) -> Outcome {
    let mut out = Outcome {
        source: source.label.clone(),
        bar: Vec::new(),
        other: Vec::new(),
        history: 0,
        icons: 0,
        errors: Vec::new(),
    };
    match read_bookmarks(&source.profile.join("Bookmarks")) {
        Ok(Some((bar, other))) => {
            out.bar = bar;
            out.other = other;
        }
        Ok(None) => {}
        Err(e) => out.errors.push(format!("bookmarks: {e}")),
    }
    match import_history(&source.profile, data_dir) {
        Ok(n) => out.history = n,
        Err(e) => out.errors.push(format!("history: {e}")),
    }
    let mut urls = Vec::new();
    collect_urls(&out.bar, &mut urls);
    collect_urls(&out.other, &mut urls);
    match import_icons(&source.profile, data_dir, &urls) {
        Ok(n) => out.icons = n,
        Err(e) => out.errors.push(format!("icons: {e}")),
    }
    crate::log!(
        "import from {}: {} bookmarks, {} history entries, {} icons, errors: {:?}",
        out.source,
        count_links(&out.bar) + count_links(&out.other),
        out.history,
        out.icons,
        out.errors
    );
    out
}

fn collect_urls(nodes: &[Node], out: &mut Vec<String>) {
    for n in nodes {
        if let Some(u) = &n.url {
            out.push(u.clone());
        }
        collect_urls(&n.children, out);
    }
}

/// Chromium stores times as microseconds since 1601; Flint uses seconds since 1970.
fn chrome_time(t: i64) -> i64 {
    if t <= 0 { 0 } else { t / 1_000_000 - 11_644_473_600 }
}

fn convert(v: &Value) -> Option<Node> {
    let name = v.get("name").and_then(Value::as_str).unwrap_or("");
    let added = v.get("date_added").and_then(Value::as_str).and_then(|s| s.parse::<i64>().ok()).map(chrome_time);
    let mut node = match v.get("type").and_then(Value::as_str)? {
        "url" => {
            let url = v.get("url").and_then(Value::as_str)?;
            let usable = ["http://", "https://", "file:", "ftp://"].iter().any(|p| url.starts_with(p));
            if !usable {
                return None; // javascript: bookmarklets, chrome:// pages, …
            }
            Node::link(name, url)
        }
        "folder" => Node::folder(name, children(v)),
        _ => return None,
    };
    if let Some(a) = added.filter(|a| *a > 0) {
        node.added = a;
    }
    Some(node)
}

fn children(v: &Value) -> Vec<Node> {
    v.get("children").and_then(Value::as_array).map(|c| c.iter().filter_map(convert).collect()).unwrap_or_default()
}

/// The other browser's bookmarks bar and everything else. `None` if it has no file.
fn read_bookmarks(path: &Path) -> Result<Option<(Vec<Node>, Vec<Node>)>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let roots = v.get("roots").ok_or("no roots")?;
    let bar = roots.get("bookmark_bar").map(children).unwrap_or_default();
    let mut other = roots.get("other").map(children).unwrap_or_default();
    // Opera: "Other bookmarks", unsorted bookmarks and Speed Dials live in custom_root.
    if let Some(custom) = roots.get("custom_root") {
        if let Some(user) = custom.get("userRoot") {
            other.extend(children(user));
        }
        for (key, title) in [("unsorted", "Unsorted bookmarks"), ("speedDial", "Speed Dials")] {
            let items = custom.get(key).map(children).unwrap_or_default();
            if count_links(&items) > 0 {
                other.push(Node::folder(title, items));
            }
        }
    }
    let synced = roots.get("synced").map(children).unwrap_or_default();
    if count_links(&synced) > 0 {
        other.push(Node::folder("Mobile bookmarks", synced));
    }
    Ok(Some((bar, other)))
}

/// Copies one of the browser's databases so it can be read while the browser runs.
fn copy_db(profile: &Path, name: &str, data_dir: &Path) -> Result<Option<TempDb>, String> {
    let src = profile.join(name);
    if !src.is_file() {
        return Ok(None);
    }
    let tmp = data_dir.join(format!("import-{}-{}.tmp", name.replace(' ', "_"), std::process::id()));
    std::fs::copy(&src, &tmp).map_err(|e| format!("couldn't read {name} ({e}); try closing that browser first"))?;
    Ok(Some(TempDb(tmp)))
}

struct TempDb(PathBuf);

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn open_copy(db: &TempDb) -> Result<Connection, String> {
    Connection::open_with_flags(&db.0, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(|e| e.to_string())
}

fn import_history(profile: &Path, data_dir: &Path) -> Result<usize, String> {
    let Some(copy) = copy_db(profile, "History", data_dir)? else { return Ok(0) };
    let src = open_copy(&copy)?;
    let mut stmt = src
        .prepare(
            "SELECT url, title, visit_count, typed_count, last_visit_time FROM urls
             WHERE hidden = 0 AND (url LIKE 'http://%' OR url LIKE 'https://%')",
        )
        .map_err(|e| e.to_string())?;
    let rows: Vec<(String, String, i64, i64, i64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default(), r.get(2)?, r.get(3)?, r.get(4)?)))
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|(u, t, v, ty, last)| (u, t, v, ty, chrome_time(last).min(now_secs())))
        .collect();
    let history = History::open(&data_dir.join("history.db")).map_err(|e| e.to_string())?;
    history.import(&rows).map_err(|e| e.to_string())
}

/// Copies the site icons of the imported bookmarks (sites Flint has no icon for yet).
fn import_icons(profile: &Path, data_dir: &Path, urls: &[String]) -> Result<usize, String> {
    if urls.is_empty() {
        return Ok(0);
    }
    let Some(copy) = copy_db(profile, "Favicons", data_dir)? else { return Ok(0) };
    let src = open_copy(&copy)?;
    let dir = data_dir.join("favicons");
    let _ = std::fs::create_dir_all(&dir);
    // The 16 px icon if there is one, otherwise the closest larger one.
    let mut stmt = src
        .prepare(
            "SELECT b.image_data FROM icon_mapping m JOIN favicon_bitmaps b ON b.icon_id = m.icon_id
             WHERE m.page_url = ?1 AND length(b.image_data) > 0
             ORDER BY (b.width < 16), abs(b.width - 16) LIMIT 1",
        )
        .map_err(|e| e.to_string())?;
    // Otherwise any icon seen on that site.
    let mut by_site = src
        .prepare(
            "SELECT b.image_data FROM icon_mapping m JOIN favicon_bitmaps b ON b.icon_id = m.icon_id
             WHERE (m.page_url LIKE 'https://' || ?1 || '/%' OR m.page_url LIKE 'https://www.' || ?1 || '/%')
               AND length(b.image_data) > 0
             ORDER BY (b.width < 16), abs(b.width - 16) LIMIT 1",
        )
        .map_err(|e| e.to_string())?;
    let mut done = std::collections::HashSet::new();
    let mut saved = 0;
    for url in urls {
        let (Some(host), Some(key)) = (host_of(url), crate::util::icon_key(url)) else { continue };
        if !done.insert(key.clone()) {
            continue;
        }
        let path = favicons::file_for(&dir, &key);
        if path.exists() {
            continue;
        }
        let image: Option<Vec<u8>> =
            stmt.query_row([url], |r| r.get(0)).ok().or_else(|| by_site.query_row([&host], |r| r.get(0)).ok());
        if let Some(bytes) = image.filter(|b| b.starts_with(b"\x89PNG")) {
            if crate::util::write_atomic(&path, &bytes) {
                saved += 1;
            }
        }
    }
    Ok(saved)
}
