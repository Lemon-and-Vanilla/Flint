//! Site icons saved per site (favicons/<host>.png in the profile folder), so bookmarks
//! and tabs restored from the last session show the right icon before they load.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use windows::Win32::{
    Graphics::Imaging::IWICBitmapSource,
    System::Com::{IStream, STREAM_SEEK_SET},
};

use crate::{render::Gfx, util::icon_key};

pub struct Favicons {
    dir: PathBuf,
    /// Decoded icons by host; `None` = no icon saved for that site (don't look again).
    cache: HashMap<String, Option<IWICBitmapSource>>,
}

/// File name for a site's icon: the host (and port), with characters Windows can't use
/// replaced ("homeserver:2283" is saved as homeserver_2283.png).
pub fn file_for(dir: &Path, host: &str) -> PathBuf {
    let safe: String = host.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    dir.join(format!("{safe}.png"))
}

impl Favicons {
    pub fn new(data_dir: &Path) -> Favicons {
        Favicons { dir: data_dir.join("favicons"), cache: HashMap::new() }
    }

    /// The icon for the site of `url`, if one was saved.
    pub fn get(&mut self, gfx: &Gfx, url: &str) -> Option<IWICBitmapSource> {
        let host = icon_key(url)?;
        if let Some(v) = self.cache.get(&host) {
            return v.clone();
        }
        let path = file_for(&self.dir, &host);
        let icon = path.exists().then(|| gfx.decode_file(&path).ok()).flatten();
        self.cache.insert(host, icon.clone());
        icon
    }

    /// Saves the PNG icon the engine reported for a page, and returns it decoded.
    pub fn store(&mut self, gfx: &Gfx, url: &str, stream: &IStream) -> Option<IWICBitmapSource> {
        let bytes = read_stream(stream);
        unsafe {
            let _ = stream.Seek(0, STREAM_SEEK_SET, None);
        }
        let image = gfx.decode_image(stream).ok();
        if let (Some(host), Some(bytes), Some(img)) = (icon_key(url), bytes, &image) {
            let path = file_for(&self.dir, &host);
            let same = std::fs::read(&path).is_ok_and(|old| old == bytes);
            if !same {
                let _ = std::fs::create_dir_all(&self.dir);
                crate::util::write_atomic(&path, &bytes);
            }
            self.cache.insert(host, Some(img.clone()));
        }
        image
    }

    /// Forget cached lookups (after an import added new icon files).
    pub fn clear_missing(&mut self) {
        self.cache.retain(|_, v| v.is_some());
    }
}

fn read_stream(stream: &IStream) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    unsafe {
        stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
        loop {
            let mut read = 0u32;
            let hr = stream.Read(buf.as_mut_ptr() as *mut _, buf.len() as u32, Some(&mut read));
            if hr.is_err() {
                return None;
            }
            if read == 0 {
                break;
            }
            out.extend_from_slice(&buf[..read as usize]);
            if out.len() > 1 << 20 {
                return None; // not a sensible favicon
            }
        }
    }
    (!out.is_empty()).then_some(out)
}
