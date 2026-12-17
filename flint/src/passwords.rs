//! The password vault: saved logins, encrypted on disk with Windows' data protection
//! (DPAPI, tied to your Windows account), plus CSV import and a strong-password
//! generator.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use windows::{
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::Cryptography::{
            BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN,
            CryptProtectData, CryptUnprotectData,
        },
    },
    core::w,
};

use crate::util::now_secs;

const ENTROPY: &[u8] = b"Flint password vault v1";

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Login {
    pub id: u64,
    /// "https://example.com" (scheme, host and port).
    pub origin: String,
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub created: i64,
    #[serde(default)]
    pub last_used: i64,
    #[serde(default)]
    pub times_used: u32,
}

#[derive(Serialize, Deserialize, Default)]
struct VaultFile {
    version: u32,
    next_id: u64,
    logins: Vec<Login>,
    /// Sites where the user chose "Never" save.
    never: Vec<String>,
}

pub struct Vault {
    pub logins: Vec<Login>,
    pub never: Vec<String>,
    next_id: u64,
    path: PathBuf,
    /// The file exists but couldn't be decrypted (e.g. copied from another PC): never overwrite it.
    pub unreadable: bool,
}

#[derive(Debug, PartialEq)]
pub enum Saved {
    New,
    Updated,
    Unchanged,
}

/// "https://www.Example.com:443/path" -> "https://www.example.com"
pub fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let host_port = rest.split(['/', '?', '#']).next()?;
    let host_port = host_port.rsplit_once('@').map(|(_, h)| h).unwrap_or(host_port).to_ascii_lowercase();
    let host_port = match (scheme.as_str(), host_port.strip_suffix(":443"), host_port.strip_suffix(":80")) {
        ("https", Some(h), _) | ("http", _, Some(h)) => h.to_string(),
        _ => host_port,
    };
    (!host_port.is_empty()).then(|| format!("{scheme}://{host_port}"))
}

/// Two origins count as the same site if they differ only by a leading "www.".
fn same_site(a: &str, b: &str) -> bool {
    let norm = |o: &str| o.replacen("://www.", "://", 1);
    norm(a) == norm(b)
}

impl Vault {
    pub fn load(data_dir: &Path) -> Vault {
        let path = data_dir.join("passwords.dat");
        let mut vault =
            Vault { logins: Vec::new(), never: Vec::new(), next_id: 1, path: path.clone(), unreadable: false };
        let bytes = match crate::util::read_saved(&path) {
            Ok(Some(b)) => b,
            Ok(None) => return vault,
            Err(e) => {
                crate::log!("passwords: vault could not be read ({e}); leaving it untouched");
                crate::bar::note_save_failed("passwords", true);
                vault.unreadable = true;
                return vault;
            }
        };
        match unprotect(&bytes).and_then(|plain| serde_json::from_slice::<VaultFile>(&plain).ok()) {
            Some(f) => {
                vault.logins = f.logins;
                vault.never = f.never;
                vault.next_id = f.next_id.max(1);
            }
            None => {
                crate::log!("passwords: vault could not be decrypted; leaving it untouched");
                crate::bar::note_save_failed("passwords", true);
                vault.unreadable = true;
            }
        }
        vault
    }

    fn save(&self) {
        if self.unreadable {
            return;
        }
        let file = VaultFile { version: 1, next_id: self.next_id, logins: self.logins.clone(), never: self.never.clone() };
        let Ok(plain) = serde_json::to_vec(&file) else { return };
        match protect(&plain) {
            Some(bytes) => {
                if !crate::util::write_atomic(&self.path, &bytes) {
                    crate::log!("passwords: save failed");
                    crate::bar::note_save_failed("passwords", false);
                }
            }
            None => crate::log!("passwords: encryption failed; not saved"),
        }
    }

    /// Saved logins for a site, most recently used first.
    pub fn for_origin(&self, origin: &str) -> Vec<&Login> {
        let mut v: Vec<&Login> = self.logins.iter().filter(|l| same_site(&l.origin, origin)).collect();
        v.sort_by(|a, b| b.last_used.max(b.created).cmp(&a.last_used.max(a.created)));
        v
    }

    pub fn get(&self, id: u64) -> Option<&Login> {
        self.logins.iter().find(|l| l.id == id)
    }

    pub fn is_never(&self, origin: &str) -> bool {
        self.never.iter().any(|n| same_site(n, origin))
    }

    /// What saving this login would do, without saving it.
    pub fn check(&self, origin: &str, username: &str, password: &str) -> Saved {
        match self.logins.iter().find(|l| same_site(&l.origin, origin) && l.username == username) {
            Some(l) if l.password == password => Saved::Unchanged,
            Some(_) => Saved::Updated,
            None => Saved::New,
        }
    }

    pub fn save_login(&mut self, origin: &str, username: &str, password: &str) -> Saved {
        let now = now_secs();
        if let Some(l) = self.logins.iter_mut().find(|l| same_site(&l.origin, origin) && l.username == username) {
            if l.password == password {
                l.last_used = now;
                self.save();
                return Saved::Unchanged;
            }
            l.password = password.to_string();
            l.last_used = now;
            self.save();
            return Saved::Updated;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.logins.push(Login {
            id,
            origin: origin.to_string(),
            username: username.to_string(),
            password: password.to_string(),
            created: now,
            last_used: now,
            times_used: 0,
        });
        self.save();
        Saved::New
    }

    pub fn mark_used(&mut self, id: u64) {
        if let Some(l) = self.logins.iter_mut().find(|l| l.id == id) {
            l.last_used = now_secs();
            l.times_used += 1;
            self.save();
        }
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.logins.len();
        self.logins.retain(|l| l.id != id);
        let removed = self.logins.len() != before;
        if removed {
            self.save();
        }
        removed
    }

    pub fn update(&mut self, id: u64, username: &str, password: &str) -> bool {
        let Some(l) = self.logins.iter_mut().find(|l| l.id == id) else { return false };
        l.username = username.to_string();
        if !password.is_empty() {
            l.password = password.to_string();
        }
        self.save();
        true
    }

    pub fn add_never(&mut self, origin: &str) {
        if !self.is_never(origin) {
            self.never.push(origin.to_string());
            self.save();
        }
    }

    pub fn remove_never(&mut self, origin: &str) {
        self.never.retain(|n| n != origin);
        self.save();
    }

    /// Imports a passwords CSV exported from Chrome, Edge, Opera, Brave, Firefox or
    /// Bitwarden (columns: url, username, password; names vary). Returns (added, updated, skipped).
    /// Imports logins from a browser's CSV export. A login already saved keeps its
    /// password (the owner's choice: the saved one always wins, since an old export
    /// may hold a password changed since). Returns (added, kept, skipped).
    pub fn import_csv(&mut self, text: &str) -> Result<(usize, usize, usize), String> {
        if self.unreadable {
            return Err("your saved passwords file can't be read, so nothing can be added to it".into());
        }
        let rows = parse_csv(text);
        let header: Vec<String> = rows.first().ok_or("the file is empty")?.iter().map(|h| h.trim().to_lowercase()).collect();
        let col = |names: &[&str]| header.iter().position(|h| names.contains(&h.as_str()));
        let url_c = col(&["url", "origin", "login_uri", "website", "web site", "origin_url"]).ok_or("no URL column found")?;
        let user_c = col(&["username", "login_username", "user", "login", "email"]).ok_or("no username column found")?;
        let pass_c = col(&["password", "login_password"]).ok_or("no password column found")?;
        let (mut added, mut kept, mut skipped) = (0, 0, 0);
        let unreadable = self.unreadable;
        self.unreadable = true; // batch: save once at the end
        for row in rows.iter().skip(1) {
            let get = |i: usize| row.get(i).map(|s| s.as_str()).unwrap_or("");
            let (url, user, pass) = (get(url_c), get(user_c), get(pass_c));
            let Some(origin) = origin_of(url.trim()) else {
                skipped += 1;
                continue;
            };
            if pass.is_empty() {
                skipped += 1;
                continue;
            }
            match self.check(&origin, user, pass) {
                Saved::New => {
                    self.save_login(&origin, user, pass);
                    added += 1;
                }
                Saved::Updated => kept += 1,
                Saved::Unchanged => skipped += 1,
            }
        }
        self.unreadable = unreadable;
        self.save();
        Ok((added, kept, skipped))
    }
}

/// Minimal RFC 4180 CSV reader (quoted fields, doubled quotes, newlines in quotes).
fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    field.push('"');
                    chars.next();
                }
                '"' => quoted = false,
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                if !(row.len() == 1 && row[0].is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            _ => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// A random 16-character password with upper and lower case letters, digits and
/// symbols (at least one of each), avoiding look-alike characters.
pub fn generate_password() -> String {
    const LOWER: &[u8] = b"abcdefghijkmnopqrstuvwxyz";
    const UPPER: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ";
    const DIGIT: &[u8] = b"23456789";
    const SYMBOL: &[u8] = b"-_.!@#$%*+=?";
    let all: Vec<u8> = [LOWER, UPPER, DIGIT, SYMBOL].concat();
    loop {
        let mut rnd = [0u8; 64];
        unsafe {
            let _ = BCryptGenRandom(None, &mut rnd, BCRYPT_USE_SYSTEM_PREFERRED_RNG);
        }
        // Rejection sampling keeps every character equally likely.
        let limit = 256 - (256 % all.len());
        let pw: Vec<u8> =
            rnd.iter().filter(|&&b| (b as usize) < limit).map(|&b| all[b as usize % all.len()]).take(16).collect();
        if pw.len() == 16 && [LOWER, UPPER, DIGIT, SYMBOL].iter().all(|set| pw.iter().any(|c| set.contains(c))) {
            return String::from_utf8(pw).unwrap_or_default();
        }
    }
}

fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 }
}

fn take_blob(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
    unsafe {
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
    }
    v
}

fn protect(plain: &[u8]) -> Option<Vec<u8>> {
    let input = blob(plain);
    let entropy = blob(ENTROPY);
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(&input, w!("Flint passwords"), Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            .ok()?;
    }
    Some(take_blob(out))
}

fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
    let input = blob(data);
    let entropy = blob(ENTROPY);
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(&input, None, Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
    }
    Some(take_blob(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins() {
        assert_eq!(origin_of("https://Example.com/login?x=1").as_deref(), Some("https://example.com"));
        assert_eq!(origin_of("https://a.b:443/").as_deref(), Some("https://a.b"));
        assert_eq!(origin_of("http://localhost:3000/x").as_deref(), Some("http://localhost:3000"));
        assert_eq!(origin_of("chrome://settings"), None);
        assert!(same_site("https://www.github.com", "https://github.com"));
        assert!(!same_site("https://github.com", "http://github.com"));
    }

    #[test]
    fn vault_roundtrip_and_csv() {
        let dir = std::env::temp_dir().join(format!("flint-test-pw-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut v = Vault::load(&dir);
        assert_eq!(v.save_login("https://example.com", "me", "pw1"), Saved::New);
        assert_eq!(v.check("https://www.example.com", "me", "pw2"), Saved::Updated);
        let csv = "name,url,username,password,note\r\nGitHub,https://github.com/login,octo,\"p,w\"\"x\",\r\nbad,chrome://x,a,b,\r\n";
        assert_eq!(v.import_csv(csv).unwrap(), (1, 0, 1));
        // A file with a different password for a saved login: the saved one wins.
        let old = "url,username,password\r\nhttps://example.com,me,old\r\n";
        assert_eq!(v.import_csv(old).unwrap(), (0, 1, 0));
        assert_eq!(v.for_origin("https://example.com")[0].password, "pw1");
        // The file on disk is encrypted, and reloads.
        let raw = std::fs::read(dir.join("passwords.dat")).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("octo"));
        let v2 = Vault::load(&dir);
        assert_eq!(v2.for_origin("https://github.com")[0].password, "p,w\"x");
        assert_eq!(v2.logins.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn generated_passwords() {
        let a = generate_password();
        let b = generate_password();
        assert_eq!(a.len(), 16);
        assert_ne!(a, b);
    }
}
