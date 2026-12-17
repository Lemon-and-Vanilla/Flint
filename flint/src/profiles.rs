//! Profiles: separate sets of browsing data (history, bookmarks, passwords, cookies,
//! settings, extensions), for example one for school and one for everything else.
//!
//! Each profile is its own folder and runs as its own Flint process, so two can be
//! open side by side (single_instance keeps one process per folder). The first
//! profile is the original data folder; the others live in its "Profiles" folder.
//! The list (names and colours) is profiles.json in the first profile's folder.

use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use serde::{Deserialize, Serialize};

/// The id of the first profile (the original data folder).
pub const DEFAULT: &str = "default";

/// Colours given to profiles, in order.
pub const COLORS: &[&str] = &["#0067C0", "#C239B3", "#0F7B0F", "#CA5010", "#8764B8", "#038387", "#C50F1F", "#986F0B"];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub color: String,
}

#[derive(Serialize, Deserialize, Default)]
struct ListFile {
    profiles: Vec<Profile>,
}

struct Place {
    /// The first profile's folder.
    base: PathBuf,
    /// The folder was chosen with --data-dir or FLINT_DATA_DIR (test copies): profiles
    /// opened from here are told to use it too.
    explicit: bool,
    /// This process's profile.
    id: String,
}

static PLACE: OnceLock<Place> = OnceLock::new();
/// (this profile, whether there is more than one), for drawing and window titles.
static CURRENT: RwLock<Option<(Profile, bool)>> = RwLock::new(None);

/// A profile id is a folder name: lowercase letters, digits and dashes only.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The data folder of profile `id`, given the first profile's folder.
pub fn dir_in(base: &Path, id: &str) -> PathBuf {
    if id == DEFAULT { base.to_path_buf() } else { base.join("Profiles").join(id) }
}

/// Called once at start, before anything asks about profiles.
pub fn init(base: PathBuf, explicit: bool, id: String) {
    let _ = PLACE.set(Place { base, explicit, id });
    refresh();
}

fn place() -> Option<&'static Place> {
    PLACE.get()
}

pub fn current_id() -> String {
    place().map_or_else(|| DEFAULT.to_string(), |p| p.id.clone())
}

pub fn is_default() -> bool {
    current_id() == DEFAULT
}

pub fn dir_of(id: &str) -> Option<PathBuf> {
    place().map(|p| dir_in(&p.base, id))
}

fn list_path() -> Option<PathBuf> {
    place().map(|p| p.base.join("profiles.json"))
}

/// All profiles, the first one first. A missing or unreadable list means just the
/// first profile, called "Personal".
pub fn list() -> Vec<Profile> {
    read_list().unwrap_or_else(|_| tidy(Vec::new()))
}

/// The list for changing it: an error if the file is there but can't be read, so a
/// change never saves a list that has lost the other profiles.
fn read_list() -> Result<Vec<Profile>, String> {
    let Some(path) = list_path() else { return Ok(tidy(Vec::new())) };
    let bytes = match crate::util::read_saved(&path) {
        Ok(Some(b)) => b,
        Ok(None) => return Ok(tidy(Vec::new())),
        Err(e) => return Err(format!("Couldn't read the list of profiles ({e}). Try again in a moment.")),
    };
    match serde_json::from_slice::<ListFile>(&bytes) {
        Ok(f) => Ok(tidy(f.profiles)),
        Err(e) => {
            crate::log!("profiles: unreadable list kept as profiles.json.bad: {e}");
            let _ = std::fs::copy(&path, path.with_extension("json.bad"));
            Err("The list of profiles is damaged. A copy was kept as profiles.json.bad.".into())
        }
    }
}

fn tidy(mut list: Vec<Profile>) -> Vec<Profile> {
    list.retain(|p| valid_id(&p.id));
    // A profile whose folder was removed by hand is gone.
    list.retain(|p| p.id == DEFAULT || dir_of(&p.id).is_none_or(|d| d.is_dir()));
    let mut seen = std::collections::HashSet::new();
    list.retain(|p| seen.insert(p.id.clone()));
    if !list.iter().any(|p| p.id == DEFAULT) {
        list.insert(0, Profile { id: DEFAULT.into(), name: "Personal".into(), color: COLORS[0].into() });
    } else if let Some(i) = list.iter().position(|p| p.id == DEFAULT) {
        let first = list.remove(i);
        list.insert(0, first);
    }
    list
}

fn save(list: &[Profile]) -> std::io::Result<()> {
    let Some(path) = list_path() else { return Ok(()) };
    let text = serde_json::to_vec_pretty(&ListFile { profiles: list.to_vec() }).unwrap_or_default();
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path)
}

/// Reads the list again (another Flint may have renamed or added one). Returns
/// whether what this process shows changed.
pub fn refresh() -> bool {
    let list = list();
    let id = current_id();
    let me = list.iter().find(|p| p.id == id).cloned().unwrap_or(Profile {
        id: id.clone(),
        name: id.clone(),
        color: COLORS[0].into(),
    });
    let new = Some((me, list.len() > 1));
    let Ok(mut cur) = CURRENT.write() else { return false };
    if *cur == new {
        return false;
    }
    *cur = new;
    true
}

/// This profile, and whether there are others.
pub fn current() -> (Profile, bool) {
    CURRENT.read().ok().and_then(|c| c.clone()).unwrap_or_else(|| {
        (Profile { id: DEFAULT.into(), name: "Personal".into(), color: COLORS[0].into() }, false)
    })
}

/// "#rrggbb" -> 0xrrggbb (the first colour if it isn't one).
pub fn rgb(color: &str) -> u32 {
    color
        .strip_prefix('#')
        .filter(|h| h.len() == 6)
        .and_then(|h| u32::from_str_radix(h, 16).ok())
        .unwrap_or(0x0067C0)
}

fn clean_name(name: &str) -> Option<String> {
    let name: String = name.trim().chars().filter(|c| !c.is_control()).take(30).collect();
    (!name.is_empty()).then_some(name)
}

/// Adds a profile and makes its folder. Saved passwords are copied in from `from`
/// (the profile it was made from); nothing else is.
pub fn create(name: &str, from: &Path) -> Result<Profile, String> {
    let name = clean_name(name).ok_or("Give the profile a name.")?;
    let base = place().ok_or("Profiles aren't ready")?.base.clone();
    let mut list = read_list()?;
    if list.iter().any(|p| p.name.eq_ignore_ascii_case(&name)) {
        return Err(format!("There's already a profile called {name}."));
    }
    let mut slug: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    slug.truncate(24);
    // Names Windows keeps for devices can't be folders.
    const RESERVED: &[&str] = &["con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9",
        "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9"];
    if slug.is_empty() || slug == DEFAULT || RESERVED.contains(&slug.as_str()) {
        slug = "profile".into();
    }
    let mut id = slug.clone();
    let mut n = 2;
    while list.iter().any(|p| p.id == id) || dir_in(&base, &id).exists() {
        id = format!("{slug}-{n}");
        n += 1;
    }
    let dir = dir_in(&base, &id);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't make the profile's folder: {e}"))?;
    let pw = from.join("passwords.dat");
    if pw.exists() {
        if let Err(e) = std::fs::copy(&pw, dir.join("passwords.dat")) {
            crate::log!("profiles: passwords not copied: {e}");
        }
    }
    let color = COLORS.iter().find(|c| !list.iter().any(|p| p.color.eq_ignore_ascii_case(c))).unwrap_or(&COLORS[list.len() % COLORS.len()]);
    let profile = Profile { id, name, color: color.to_string() };
    list.push(profile.clone());
    save(&list).map_err(|e| format!("Couldn't save the list of profiles: {e}"))?;
    refresh();
    Ok(profile)
}

pub fn rename(id: &str, name: &str) -> Result<(), String> {
    let name = clean_name(name).ok_or("Give the profile a name.")?;
    let mut list = read_list()?;
    if list.iter().any(|p| p.id != id && p.name.eq_ignore_ascii_case(&name)) {
        return Err(format!("There's already a profile called {name}."));
    }
    let p = list.iter_mut().find(|p| p.id == id).ok_or("That profile is gone.")?;
    p.name = name;
    save(&list).map_err(|e| e.to_string())?;
    refresh();
    Ok(())
}

pub fn set_color(id: &str, color: &str) -> Result<(), String> {
    if !COLORS.iter().any(|c| c.eq_ignore_ascii_case(color)) {
        return Err("Unknown colour".into());
    }
    let mut list = read_list()?;
    let p = list.iter_mut().find(|p| p.id == id).ok_or("That profile is gone.")?;
    p.color = color.to_string();
    save(&list).map_err(|e| e.to_string())?;
    refresh();
    Ok(())
}

/// Whether profile `id` is open in a Flint right now.
pub fn is_open(id: &str) -> bool {
    id == current_id() || dir_of(id).is_some_and(|d| crate::single_instance::is_running(&d))
}

/// Removes a profile from the list and moves its folder to the Recycle Bin. Not the
/// first profile, and not one that is open.
pub fn delete(id: &str) -> Result<(), String> {
    if id == DEFAULT {
        return Err("The first profile can't be deleted.".into());
    }
    if is_open(id) {
        return Err("Close that profile's windows first.".into());
    }
    let mut list = read_list()?;
    let before = list.len();
    list.retain(|p| p.id != id);
    if list.len() == before {
        return Err("That profile is gone.".into());
    }
    // Move the folder aside first: that fails cleanly while the engine still has files
    // open (it can take a few seconds after the window closes), before anything changed.
    let mut aside = None;
    if let Some(dir) = dir_of(id).filter(|d| d.exists()) {
        let name = list.iter().find(|p| p.id == id).map_or(id.to_string(), |p| p.id.clone());
        let to = dir.with_file_name(format!("{name} (deleted profile {})", crate::util::now_secs()));
        let mut tries = 0;
        loop {
            match std::fs::rename(&dir, &to) {
                Ok(()) => break,
                Err(_) if tries < 10 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }
                Err(e) => {
                    crate::log!("profiles: can't move {} aside: {e}", dir.display());
                    return Err("That profile is still closing. Try again in a few seconds.".into());
                }
            }
        }
        aside = Some(to);
    }
    save(&list).map_err(|e| e.to_string())?;
    refresh();
    if let Some(dir) = aside {
        recycle(&dir)?;
    }
    Ok(())
}

fn recycle(dir: &Path) -> Result<(), String> {
    use windows::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW,
        SHFileOperationW,
    };
    // Double-NUL-terminated list of paths.
    let mut from: Vec<u16> = dir.as_os_str().encode_wide_vec();
    from.extend([0, 0]);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: windows::core::PCWSTR(from.as_ptr()),
        // Windows asks before deleting for good (a folder too big for the Recycle Bin).
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        ..Default::default()
    };
    let r = unsafe { SHFileOperationW(&mut op) };
    if r != 0 || op.fAnyOperationsAborted.as_bool() {
        crate::log!("profiles: recycle of {} failed ({r})", dir.display());
        return Err(format!("The profile was removed, but its folder couldn't be put in the Recycle Bin. It's still at {}.", dir.display()));
    }
    Ok(())
}

trait WideVec {
    fn encode_wide_vec(&self) -> Vec<u16>;
}

impl WideVec for std::ffi::OsStr {
    fn encode_wide_vec(&self) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        self.encode_wide().collect()
    }
}

/// Opens profile `id`: a new window in its Flint, started if it isn't running.
pub fn open(id: &str) {
    let Some(p) = place() else { return };
    if !dir_in(&p.base, id).is_dir() {
        crate::log!("profiles: {id} has no folder; not opened");
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let mut cmd = std::process::Command::new(exe);
    if p.explicit {
        cmd.arg("--data-dir").arg(&p.base);
    }
    cmd.arg("--profile").arg(id);
    // The other Flint brings its window forward itself.
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(
            windows::Win32::UI::WindowsAndMessaging::ASFW_ANY,
        );
    }
    if let Err(e) = cmd.spawn() {
        crate::log!("profiles: couldn't open {id}: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_and_ids() {
        let base = Path::new("C:/x/User Data");
        assert_eq!(dir_in(base, DEFAULT), base);
        assert_eq!(dir_in(base, "school"), base.join("Profiles").join("school"));
        assert!(valid_id("school-2"));
        assert!(!valid_id("../evil"));
        assert!(!valid_id("School"));
        assert!(!valid_id(""));
        assert_eq!(rgb("#C239B3"), 0xC239B3);
        assert_eq!(rgb("nope"), 0x0067C0);
    }
}
