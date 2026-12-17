//! Small shared helpers: command line, data paths, logging, URL handling.

use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{SystemTime, UNIX_EPOCH},
};

pub struct Cli {
    /// This profile's data folder.
    pub data_dir: PathBuf,
    /// The first profile's folder (other profiles live in its "Profiles" folder).
    pub base_dir: PathBuf,
    /// base_dir came from --data-dir or FLINT_DATA_DIR rather than the default place.
    pub base_explicit: bool,
    /// The profile this process runs (profiles::DEFAULT for the first one).
    pub profile: String,
    pub urls: Vec<String>,
    /// Write startup timings to the log and quit after the first page loads.
    pub bench: bool,
    pub task: Task,
}

/// What this launch of flint.exe is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Task {
    Browse,
    /// --register: set up Flint's place in Windows (run by the setup program).
    Register,
    /// --uninstall: remove Flint (run from Windows' Installed apps).
    Uninstall,
}

impl Cli {
    pub fn parse() -> Cli {
        let mut data_dir = std::env::var_os("FLINT_DATA_DIR").map(PathBuf::from);
        let mut urls = Vec::new();
        let mut bench = false;
        let mut task = Task::Browse;
        let mut profile = crate::profiles::DEFAULT.to_string();
        let mut args = std::env::args().skip(1);
        while let Some(a) = args.next() {
            match a.as_str() {
                "--data-dir" => data_dir = args.next().map(PathBuf::from),
                "--bench" => bench = true,
                "--profile" => {
                    if let Some(p) = args.next().filter(|p| crate::profiles::valid_id(p)) {
                        profile = p;
                    }
                }
                "--register" => task = Task::Register,
                "--uninstall" => task = Task::Uninstall,
                s if s.starts_with("--") => {} // ignore unknown flags (e.g. from shell integrations)
                s => urls.push(s.to_string()),
            }
        }
        let base_explicit = data_dir.is_some();
        let base_dir = data_dir.unwrap_or_else(|| {
            let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
            base.join("Flint").join("User Data")
        });
        let data_dir = crate::profiles::dir_in(&base_dir, &profile);
        // A profile deleted while a shortcut to it remains: open the first one instead.
        let (data_dir, profile) = if data_dir.exists() || profile == crate::profiles::DEFAULT {
            (data_dir, profile)
        } else {
            (base_dir.clone(), crate::profiles::DEFAULT.to_string())
        };
        let _ = std::fs::create_dir_all(&data_dir);
        Cli { data_dir, base_dir, base_explicit, profile, urls, bench, task }
    }
}

static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();

pub fn init_log(data_dir: &Path) {
    let path = data_dir.join("flint.log");
    // Keep the log small: start fresh when it grows past 1 MB.
    if std::fs::metadata(&path).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let _ = std::fs::remove_file(&path);
    }
    let _ = LOG_PATH.set(path);
}

pub fn log(msg: impl AsRef<str>) {
    let Some(path) = LOG_PATH.get() else { return };
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        let _ = writeln!(f, "[{secs:.3}] {}", msg.as_ref());
    }
}

#[macro_export]
macro_rules! log {
    ($($t:tt)*) => { $crate::util::log(format!($($t)*)) };
}

pub fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

static SEARCH_ENGINE: std::sync::RwLock<(String, String)> = std::sync::RwLock::new((String::new(), String::new()));

/// Sets the engine used for searches typed in the address bar: its name and a URL
/// with `{q}` where the search terms go.
pub fn set_search_engine(name: &str, template: &str) {
    if let Ok(mut e) = SEARCH_ENGINE.write() {
        *e = (name.to_string(), template.to_string());
    }
}

/// Name of the current search engine ("Google").
pub fn search_engine_name() -> String {
    SEARCH_ENGINE.read().ok().map(|e| e.0.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Google".into())
}

/// The search results URL for `query` with the current search engine.
pub fn search_url(query: &str) -> String {
    let template = SEARCH_ENGINE
        .read()
        .ok()
        .map(|e| e.1.clone())
        .filter(|t| t.contains("{q}"))
        .unwrap_or_else(|| "https://www.google.com/search?q={q}".into());
    template.replace("{q}", &url_encode(query))
}

/// Turns what the user typed into a URL: either the address itself or a web search.
pub fn input_to_url(input: &str) -> String {
    let s = input.trim().trim_matches('"');
    if let Some(url) = path_to_file_url(s) {
        return url;
    }
    if looks_like_url(s) {
        if s.contains("://") || s.starts_with("about:") || s.starts_with("edge:") || s.starts_with("file:") {
            s.to_string()
        } else if s.starts_with("localhost") || s.starts_with("127.0.0.1") || is_home_network(s) {
            // Routers and home servers usually answer only on plain http.
            format!("http://{s}")
        } else {
            format!("https://{s}")
        }
    } else {
        search_url(s)
    }
}

/// A Windows file path (C:\Users\me\page.html, \\server\share\a.pdf) as a
/// file:/// URL, so files opened from Explorer or typed in the address bar open as
/// files instead of being searched for.
pub fn path_to_file_url(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/');
    let unc = s.starts_with("\\\\") && s.len() > 2;
    if !drive && !unc {
        return None;
    }
    let path = s.replace('\\', "/");
    let mut out = String::from(if unc { "file:" } else { "file:///" });
    for c in path.chars() {
        match c {
            ' ' => out.push_str("%20"),
            '#' => out.push_str("%23"),
            '%' => out.push_str("%25"),
            '?' => out.push_str("%3F"),
            c => out.push(c),
        }
    }
    Some(out)
}

/// The address without a user name or password in it, as the address bar shows it:
/// "https://google.com@evil.example/" would otherwise look like Google.
pub fn without_login(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_string() };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    match rest[..end].rfind('@') {
        Some(at) => format!("{scheme}://{}", &rest[at + 1..]),
        None => url.to_string(),
    }
}

pub fn looks_like_url(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() || s.contains(' ') {
        return false;
    }
    if s.contains("://") || s.starts_with("about:") || s.starts_with("localhost") || s.starts_with("file:") {
        return true;
    }
    // "word.tld" or "word.tld/path"; avoid treating "3.5" or "e.g." as URLs.
    let host_port = s.split(['/', '?', '#']).next().unwrap_or("");
    let (host, port) = host_port.split_once(':').unwrap_or((host_port, ""));
    // "myserver:2283" or "10.0.0.5:8080": a machine name or IP address with a port.
    // Not "10:30", "16:9" or "python:3": those are searches.
    let ip4 = |h: &str| h.split('.').count() == 4 && h.split('.').all(|p| p.parse::<u8>().is_ok());
    if !port.is_empty()
        && port.len() <= 5
        && port.bytes().all(|b| b.is_ascii_digit())
        && !host.is_empty()
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        && (ip4(host) || (host.bytes().any(|b| b.is_ascii_alphabetic()) && (port.len() >= 3 || host.contains('.'))))
    {
        return true;
    }
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() < 2 || parts.iter().any(|p| p.is_empty()) {
        return false;
    }
    let tld = parts[parts.len() - 1];
    let is_ip = parts.len() == 4 && parts.iter().all(|p| p.parse::<u8>().is_ok());
    is_ip || (tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()))
}

/// An address on the home network: a bare machine name ("myserver"), a ".local"
/// or ".lan" name, or a private IPv4 address (192.168.x.x, 10.x.x.x, 172.16-31.x.x).
fn is_home_network(s: &str) -> bool {
    let host = s.split(['/', '?', '#', ':']).next().unwrap_or("").to_ascii_lowercase();
    if !host.contains('.') || host.ends_with(".local") || host.ends_with(".lan") || host.ends_with(".home.arpa") {
        return true;
    }
    let p: Vec<u8> = host.split('.').filter_map(|x| x.parse().ok()).collect();
    if p.len() != 4 || host.split('.').count() != 4 {
        return false;
    }
    p[0] == 10 || (p[0] == 192 && p[1] == 168) || (p[0] == 172 && (16..=31).contains(&p[1]))
}

/// Decodes %XX escapes.
pub fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// "https://www.example.com/a" -> "example.com/a"
pub fn strip_scheme(url: &str) -> &str {
    let s = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    s.strip_prefix("www.").unwrap_or(s)
}

/// Which saved site icon a page uses: its host, plus the port when the address names
/// one, since different ports on one machine are usually different apps
/// ("myserver:2283" and "myserver:8080").
pub fn icon_key(url: &str) -> Option<String> {
    let host = host_of(url)?;
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
    let port = authority.rsplit_once(':').map(|(_, p)| p).filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    let https = url.starts_with("https:");
    Some(match port {
        Some(p) if !((p == "80" && !https) || (p == "443" && https)) => format!("{host}:{p}"),
        _ => host,
    })
}

/// Host of an http(s) URL, without "www.".
pub fn host_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit_once('@').map(|(_, h)| h).unwrap_or(host);
    let host = host.split(':').next()?;
    if host.is_empty() {
        return None;
    }
    Some(host.trim_start_matches("www.").to_ascii_lowercase())
}

pub fn is_web_url(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

/// The address of Flint's new tab page.
pub const NEW_TAB: &str = "flint://newtab/";

/// An empty tab: a blank page, or Flint's new tab page (which counts as empty
/// everywhere: no address shown, not kept as a closed tab, focus in the address bar).
pub fn is_blank(url: &str) -> bool {
    url.is_empty() || url == "about:blank" || url == NEW_TAB || url == "flint://newtab"
}

pub fn hash_str(s: &str) -> u64 {
    // FNV-1a
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.to_ascii_lowercase().bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Reads a file Flint saved earlier: Ok(None) if there is none yet. A file that exists
/// but can't be read right now (locked by antivirus or a sync app, say) is tried again
/// for a second, then reported as an error, so callers never mistake it for "empty"
/// and save over the real one.
pub fn read_saved(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let mut tries = 0;
    loop {
        match std::fs::read(path) {
            Ok(b) => return Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) if tries >= 10 => return Err(e),
            Err(_) => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }
}

/// Writes a file via a temporary file and a rename, so a crash never leaves it half written.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> bool {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    if std::fs::write(&tmp, bytes).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    // Antivirus or a sync app can hold the file for a moment: try the swap a few times.
    for attempt in 0..3 {
        if std::fs::rename(&tmp, path).is_ok() {
            return true;
        }
        if attempt < 2 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    let _ = std::fs::remove_file(&tmp);
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_keys() {
        assert_eq!(icon_key("http://myserver/").as_deref(), Some("myserver"));
        assert_eq!(icon_key("http://myserver:2283/auth/login").as_deref(), Some("myserver:2283"));
        assert_eq!(icon_key("http://myserver:8080/").as_deref(), Some("myserver:8080"));
        assert_eq!(icon_key("https://www.github.com/x").as_deref(), Some("github.com"));
        assert_eq!(icon_key("https://example.com:443/").as_deref(), Some("example.com"));
        assert_eq!(icon_key("http://user:pw@nas:5000/").as_deref(), Some("nas:5000"));
        assert_eq!(icon_key("flint://settings"), None);
    }

    #[test]
    fn urls_and_searches() {
        assert_eq!(input_to_url("example.com"), "https://example.com");
        assert_eq!(input_to_url("github.com/rust-lang"), "https://github.com/rust-lang");
        assert_eq!(input_to_url("localhost:3000"), "http://localhost:3000");
        assert_eq!(input_to_url("https://a.b/c"), "https://a.b/c");
        assert_eq!(input_to_url("rust lang"), "https://www.google.com/search?q=rust+lang");
        assert_eq!(input_to_url("3.5"), "https://www.google.com/search?q=3.5");
        assert_eq!(input_to_url("e.g."), "https://www.google.com/search?q=e.g.");
        assert_eq!(input_to_url("192.168.1.1"), "http://192.168.1.1");
        assert_eq!(input_to_url("10.0.0.5:8080/admin"), "http://10.0.0.5:8080/admin");
        assert_eq!(input_to_url("8.8.8.8"), "https://8.8.8.8");
        assert_eq!(input_to_url("myserver:2283"), "http://myserver:2283");
        assert_eq!(input_to_url("nas.local"), "http://nas.local");
        assert_eq!(input_to_url("ratio 16:9"), "https://www.google.com/search?q=ratio+16%3A9");
        for search in ["10:30", "16:9", "python:3", "note:5"] {
            assert!(!looks_like_url(search), "{search} should be a search");
        }
        assert!(looks_like_url("nas.local:5000"));
        assert!(looks_like_url("router:8080"));
        assert_eq!(input_to_url(r"C:\Users\me\My Page#1.html"), "file:///C:/Users/me/My%20Page%231.html");
        assert_eq!(input_to_url(r"\\nas\share\a.pdf"), "file://nas/share/a.pdf");
        assert_eq!(input_to_url("\"D:/x.svg\""), "file:///D:/x.svg");
        assert_eq!(without_login("https://accounts.google.com@evil.example/a@b"), "https://evil.example/a@b");
        assert_eq!(without_login("https://a.b/x?u=c@d"), "https://a.b/x?u=c@d");
        assert_eq!(host_of("https://www.Example.com:8080/x"), Some("example.com".into()));
        assert_eq!(strip_scheme("https://www.example.com/a"), "example.com/a");
    }

    #[test]
    fn saving_waits_out_a_brief_lock() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("flint-save-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("data.json");
        std::fs::write(&path, "old").unwrap();
        let lock = || std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        // Locked briefly (like an antivirus scan): the save still lands.
        let held = lock();
        let t = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(20));
            drop(held);
        });
        assert!(write_atomic(&path, b"new"));
        t.join().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        // Locked the whole time: reported as failed, old file intact, no leftover.
        let held = lock();
        assert!(!write_atomic(&path, b"newer"));
        drop(held);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        assert!(!dir.join("data.json.tmp").exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
