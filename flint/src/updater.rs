//! Automatic updates: quietly fetch a newer Flint Setup, install it after Flint closes.
//!
//! The installed copy checks an update feed (a small JSON file) at most twice a day,
//! starting a little after launch so it never slows startup:
//!
//! ```json
//! { "version": "0.1.1", "url": "https://…/Flint.Setup.0.1.1.exe", "sha256": "…", "sig": "…" }
//! ```
//!
//! scripts\build-setup.ps1 writes that file next to each new setup and signs it with the
//! owner's private key (scripts\make-update-key.ps1). Flint ignores a feed whose signature
//! doesn't match `UPDATE_PUBLIC_KEY`, so control of the download place alone can't push
//! an update. A newer version is downloaded into `<data>/updates`, its SHA-256 checked,
//! and when Flint exits normally the setup runs silently (it waits for Flint to finish
//! closing), so the next start is the new version. Test copies never update.
//!
//! The feed is the newest GitHub release's `flint-update.json` (`FEED_URL`).
//! `FLINT_UPDATE_URL` overrides it, for testing.

use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::{log, winshell::VERSION};

/// Where new versions are announced. Empty: updates are off.
const FEED_URL: &str = "https://github.com/Lemon-and-Vanilla/Flint/releases/latest/download/flint-update.json";
/// The public half of the key that signs feeds (an ECDSA P-256 BCRYPT_ECCPUBLIC_BLOB),
/// printed by scripts\make-update-key.ps1.
const UPDATE_PUBLIC_KEY: &str = "454353312000000081fdc27d6e35a70cda45bf44650e2292f9d83348640c10dab327af3c5a8150245b6a198829865eadfc868305daef665e2596b7fc2a04f1704073e16a836dbf2a";
/// How long after launch the first check waits.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(20);
/// Checks are at least this far apart.
const CHECK_EVERY_SECS: u64 = 12 * 3600;

#[derive(Serialize, Deserialize, Default, Clone)]
struct State {
    /// When the feed was last read successfully (seconds since 1970).
    last_check: u64,
    /// A downloaded, verified update waiting to be installed.
    pending: Option<Pending>,
    /// What went wrong on the last try, if anything.
    error: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Pending {
    version: String,
    file: String,
    sha256: String,
}

#[derive(Deserialize)]
struct Feed {
    version: String,
    url: String,
    sha256: String,
    /// ECDSA P-256 signature (hex) over "flint-update\n<version>\n<sha256>".
    sig: String,
}

static STATE: Mutex<Option<(PathBuf, State)>> = Mutex::new(None);
static CHECKING: Mutex<bool> = Mutex::new(false);

fn feed_url() -> Option<String> {
    let url = std::env::var("FLINT_UPDATE_URL").ok().unwrap_or_else(|| FEED_URL.to_string());
    (!url.trim().is_empty()).then(|| url.trim().to_string())
}

/// Whether updates are possible for this copy.
pub fn enabled() -> bool {
    crate::winshell::is_installed_copy() && feed_url().is_some()
}

fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("updates")
}

fn load(data_dir: &Path) -> State {
    std::fs::read(dir(data_dir).join("state.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save(data_dir: &Path, state: &State) {
    let d = dir(data_dir);
    let _ = std::fs::create_dir_all(&d);
    if let Ok(b) = serde_json::to_vec_pretty(state) {
        let tmp = d.join("state.json.tmp");
        if std::fs::write(&tmp, b).is_ok() {
            let _ = std::fs::rename(&tmp, d.join("state.json"));
        }
    }
    if let Ok(mut g) = STATE.lock() {
        *g = Some((data_dir.to_path_buf(), state.clone()));
    }
}

/// "1.2.10" → [1, 2, 10], for comparing versions.
fn parse_version(v: &str) -> Vec<u32> {
    v.trim().trim_start_matches('v').split('.').map(|p| p.trim().parse().unwrap_or(0)).collect()
}

fn newer(candidate: &str, than: &str) -> bool {
    let (mut a, mut b) = (parse_version(candidate), parse_version(than));
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    a > b
}

/// Only HTTPS, except a server on this computer (for testing).
fn allowed_url(url: &str) -> bool {
    url.to_ascii_lowercase().starts_with("https://") || is_local(url)
}

fn is_local(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    ["http://127.0.0.1:", "http://127.0.0.1/", "http://localhost:", "http://localhost/"].iter().any(|p| lower.starts_with(p))
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn sha256_hex(path: &Path) -> Option<String> {
    let data = std::fs::read(path).ok()?;
    let mut hash = [0u8; 32];
    let status = unsafe {
        windows::Win32::Security::Cryptography::BCryptHash(
            windows::Win32::Security::Cryptography::BCRYPT_SHA256_ALG_HANDLE,
            None,
            &data,
            &mut hash,
        )
    };
    status.is_ok().then(|| hash.iter().map(|b| format!("{b:02x}")).collect())
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// Whether `sig_hex` is the owner's signature of this version and setup checksum.
fn signed_ok(version: &str, sha256: &str, sig_hex: &str) -> bool {
    use windows::Win32::Security::Cryptography::*;
    let (Some(public), Some(sig)) = (from_hex(UPDATE_PUBLIC_KEY), from_hex(sig_hex)) else { return false };
    let mut hash = [0u8; 32];
    let message = format!("flint-update\n{version}\n{sha256}");
    unsafe {
        if BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, message.as_bytes(), &mut hash).is_err() {
            return false;
        }
        let mut key = BCRYPT_KEY_HANDLE::default();
        if BCryptImportKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, None, BCRYPT_ECCPUBLIC_BLOB, &mut key, &public, 0).is_err() {
            return false;
        }
        let ok = BCryptVerifySignature(key, None, &hash, &sig, BCRYPT_FLAGS(0)).is_ok();
        let _ = BCryptDestroyKey(key);
        ok
    }
}

/// Downloads `url` to `out` with Windows' own curl (no window, follows redirects).
fn download(url: &str, out: &Path, max_secs: u32) -> Result<(), String> {
    if !allowed_url(url) {
        return Err(format!("refusing non-HTTPS address {url}"));
    }
    let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let status = std::process::Command::new(system.join(r"System32\curl.exe"))
        // Redirects may only go to HTTPS (or stay on this computer when testing).
        .args(["-fsSL", "--proto", if is_local(url) { "=https,http" } else { "=https" }, "--max-redirs", "5"])
        .args(["--connect-timeout", "15", "--max-time"])
        .arg(max_secs.to_string())
        .arg("-o")
        .arg(out)
        .arg(url)
        .creation_flags(0x0800_0000 | 0x0000_4000) // CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS
        .status()
        .map_err(|e| format!("couldn't run curl: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("download failed (curl exit {:?})", status.code())) }
}

/// One check: read the feed, download a newer setup if there is one.
fn check_now(data_dir: &Path) {
    let Some(url) = feed_url() else { return };
    let mut state = load(data_dir);
    let d = dir(data_dir);
    let _ = std::fs::create_dir_all(&d);
    let feed_file = d.join("feed.json");
    let result = (|| -> Result<(), String> {
        download(&url, &feed_file, 30)?;
        let bytes = std::fs::read(&feed_file).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(&feed_file);
        let feed: Feed = serde_json::from_slice(&bytes).map_err(|e| format!("bad update feed: {e}"))?;
        state.last_check = now_secs();
        if !newer(&feed.version, VERSION) {
            log!("update: up to date ({VERSION}, feed has {})", feed.version);
            return Ok(());
        }
        let want = feed.sha256.trim().to_ascii_lowercase();
        if want.len() != 64 || !want.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("the update feed has no valid SHA-256".into());
        }
        if !signed_ok(&feed.version, &want, &feed.sig) {
            return Err("the update feed isn't signed by Flint's key; ignored".into());
        }
        if let Some(p) = &state.pending
            && p.version == feed.version
            && p.sha256 == want
            && d.join(&p.file).exists()
        {
            return Ok(()); // already downloaded
        }
        let file = format!("Flint Setup {}.exe", feed.version.replace(['/', '\\', ':'], "_"));
        let part = d.join(format!("{file}.part"));
        log!("update: downloading {} from {}", feed.version, feed.url);
        download(&feed.url, &part, 600)?;
        let got = sha256_hex(&part).unwrap_or_default();
        if got != want {
            let _ = std::fs::remove_file(&part);
            return Err(format!("the downloaded update didn't match its checksum (got {got})"));
        }
        std::fs::rename(&part, d.join(&file)).map_err(|e| e.to_string())?;
        if let Some(old) = state.pending.take()
            && old.file != file
        {
            let _ = std::fs::remove_file(d.join(old.file));
        }
        log!("update: {} ready, installs when Flint closes", feed.version);
        state.pending = Some(Pending { version: feed.version, file, sha256: want });
        Ok(())
    })();
    state.error = result.err();
    if let Some(e) = &state.error {
        log!("update: {e}");
    }
    save(data_dir, &state);
}

fn run_check(data_dir: PathBuf, force: bool) {
    {
        let Ok(mut busy) = CHECKING.lock() else { return };
        if *busy {
            return;
        }
        *busy = true;
    }
    let due = force || now_secs().saturating_sub(load(&data_dir).last_check) >= CHECK_EVERY_SECS;
    if due {
        check_now(&data_dir);
    }
    if let Ok(mut busy) = CHECKING.lock() {
        *busy = false;
    }
}

/// At startup: tidies up after an installed update, then checks a little later.
pub fn start(data_dir: &Path) {
    let mut state = load(data_dir);
    if let Some(p) = &state.pending
        && !newer(&p.version, VERSION)
    {
        // Installed (or superseded): remove the setup.
        log!("update: now on {VERSION}, removing {}", p.file);
        let _ = std::fs::remove_file(dir(data_dir).join(&p.file));
        state.pending = None;
        save(data_dir, &state);
    } else if let Ok(mut g) = STATE.lock() {
        *g = Some((data_dir.to_path_buf(), state));
    }
    if !enabled() {
        return;
    }
    let data_dir = data_dir.to_path_buf();
    let _ = std::thread::Builder::new().name("updater".into()).spawn(move || {
        std::thread::sleep(FIRST_CHECK_DELAY);
        run_check(data_dir.clone(), false);
        // Long sessions: keep checking twice a day.
        loop {
            std::thread::sleep(Duration::from_secs(CHECK_EVERY_SECS));
            run_check(data_dir.clone(), false);
        }
    });
}

/// "Check now" on the Settings page.
pub fn check_in_background(data_dir: &Path) {
    if !enabled() {
        return;
    }
    let data_dir = data_dir.to_path_buf();
    let _ = std::thread::Builder::new().name("updater".into()).spawn(move || run_check(data_dir, true));
}

/// What the Settings page shows.
pub fn status() -> serde_json::Value {
    let checking = CHECKING.lock().map(|b| *b).unwrap_or(false);
    let state = STATE.lock().ok().and_then(|g| g.as_ref().map(|(_, s)| s.clone())).unwrap_or_default();
    serde_json::json!({
        "enabled": enabled(),
        "installed": crate::winshell::is_installed_copy(),
        "checking": checking,
        "last_check": state.last_check,
        "pending": state.pending.as_ref().map(|p| p.version.clone()),
        "error": state.error,
    })
}

/// When Flint exits normally: start the waiting setup, which installs once Flint has
/// finished closing. Returns whether one was started.
pub fn install_on_exit(data_dir: &Path) -> bool {
    // Not while Windows is shutting down: setup could be cut off halfway.
    let shutting_down = unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_SHUTTINGDOWN) != 0
    };
    if !crate::winshell::is_installed_copy() || shutting_down {
        return false;
    }
    let state = load(data_dir);
    let Some(p) = state.pending else { return false };
    if !newer(&p.version, VERSION) {
        return false;
    }
    let exe = dir(data_dir).join(&p.file);
    // Checked again: the file could have been changed since it was downloaded.
    if sha256_hex(&exe).as_deref() != Some(p.sha256.as_str()) {
        log!("update: {} no longer matches its checksum; dropped", p.file);
        let _ = std::fs::remove_file(&exe);
        let mut state = load(data_dir);
        state.pending = None;
        save(data_dir, &state);
        return false;
    }
    log!("update: installing {} as Flint exits", p.version);
    std::process::Command::new(&exe)
        .args(["--silent", "--wait"])
        .current_dir(dir(data_dir))
        .creation_flags(0x0000_0008 | 0x0000_0200) // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
        .spawn()
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(newer("0.1.1", "0.1.0"));
        assert!(newer("0.2", "0.1.9"));
        assert!(newer("1.0.0", "0.99.99"));
        assert!(newer("0.1.10", "0.1.9"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1", "0.1.0"));
        assert!(!newer("0.0.9", "0.1.0"));
        assert!(newer("v0.1.1", "0.1.0"));
    }

    #[test]
    fn urls() {
        assert!(allowed_url("https://example.com/x.exe"));
        assert!(allowed_url("http://127.0.0.1:8800/feed.json"));
        assert!(!allowed_url("http://example.com/x.exe"));
        assert!(!allowed_url("file:///C:/x.exe"));
        assert!(!allowed_url("http://localhost.example.com/x.exe"));
        assert!(!allowed_url("http://127.0.0.1.example.com/x.exe"));
    }

    // Signed with the real key by scripts\build-setup.ps1's method; SETUP is the "setup".
    const SETUP: &[u8] = b"flint test setup";
    const SETUP_SHA: &str = "000a5921802aca997ddfd4848472c10127a3f2adf855d622d4015c17afa72452";
    const SETUP_SIG: &str = "02e448f3155968562df2159435b8bb934e31355c3979ae0c1d29a4e1ae87c5bf4e4e963d29c8f307e7598af28bc34746591e8808b4c9fd06a9c07ddeb932bc25";

    #[test]
    fn signatures() {
        assert!(signed_ok("999.0.0", SETUP_SHA, SETUP_SIG));
        assert!(!signed_ok("999.0.1", SETUP_SHA, SETUP_SIG));
        assert!(!signed_ok("999.0.0", &SETUP_SHA.replace('0', "1"), SETUP_SIG));
        assert!(!signed_ok("999.0.0", SETUP_SHA, &SETUP_SIG.replace('2', "3")));
        assert!(!signed_ok("999.0.0", SETUP_SHA, ""));
        assert!(!signed_ok("999.0.0", SETUP_SHA, "zz"));
    }

    /// A local server hands out a feed and a setup: only a signed feed gets downloaded.
    #[test]
    fn check_downloads_only_signed_updates() {
        use std::io::{Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", server.local_addr().unwrap().port());
        let feed = |sig: &str| format!(r#"{{"version":"999.0.0","url":"{base}/setup.exe","sha256":"{SETUP_SHA}","sig":"{sig}"}}"#);
        let (good, bad) = (feed(SETUP_SIG), feed(&SETUP_SIG.replace('2', "3")));
        std::thread::spawn(move || {
            for mut s in server.incoming().flatten() {
                let mut req = [0u8; 2048];
                let n = s.read(&mut req).unwrap_or(0);
                let req = String::from_utf8_lossy(&req[..n]);
                let body: &[u8] = if req.starts_with("GET /good") {
                    good.as_bytes()
                } else if req.starts_with("GET /bad") {
                    bad.as_bytes()
                } else {
                    SETUP
                };
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(body);
            }
        });
        let data = std::env::temp_dir().join(format!("flint-update-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);

        unsafe { std::env::set_var("FLINT_UPDATE_URL", format!("{base}/bad")) };
        check_now(&data);
        let state = load(&data);
        assert!(state.pending.is_none());
        assert!(state.error.unwrap_or_default().contains("signed"));
        assert!(!dir(&data).join("Flint Setup 999.0.0.exe").exists());

        unsafe { std::env::set_var("FLINT_UPDATE_URL", format!("{base}/good")) };
        check_now(&data);
        let state = load(&data);
        assert_eq!(state.error, None);
        assert_eq!(state.pending.map(|p| p.version).as_deref(), Some("999.0.0"));
        assert_eq!(std::fs::read(dir(&data).join("Flint Setup 999.0.0.exe")).unwrap(), SETUP);

        unsafe { std::env::remove_var("FLINT_UPDATE_URL") };
        let _ = std::fs::remove_dir_all(&data);
    }
}
