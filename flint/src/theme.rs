//! Flint's colors: light or dark (following Windows unless chosen in Settings), an
//! optional preset theme that tints the frame, and the accent color (Windows' own
//! unless a custom one is chosen).

use windows::{
    Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
    core::w,
};

#[derive(Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn rgb(hex: u32) -> Color {
        Color {
            r: ((hex >> 16) & 0xff) as f32 / 255.0,
            g: ((hex >> 8) & 0xff) as f32 / 255.0,
            b: (hex & 0xff) as f32 / 255.0,
            a: 1.0,
        }
    }
    pub const fn rgba(hex: u32, a: f32) -> Color {
        let c = Color::rgb(hex);
        Color { a, ..c }
    }
    pub fn to_u8(self) -> (u8, u8, u8) {
        // Round, so a colour read back from a hex value comes out the same (#808080, not #7f7f7f).
        let c = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
        (c(self.r), c(self.g), c(self.b))
    }
    /// "#rrggbb".
    pub fn hex(self) -> String {
        let (r, g, b) = self.to_u8();
        format!("#{r:02x}{g:02x}{b:02x}")
    }
    /// GDI COLORREF (0x00BBGGRR).
    pub fn colorref(self) -> u32 {
        let (r, g, b) = self.to_u8();
        (b as u32) << 16 | (g as u32) << 8 | r as u32
    }
}

#[derive(Clone)]
pub struct Theme {
    pub dark: bool,
    pub accent: Color,
    /// Background behind the tabs when Mica isn't available.
    pub frame: Color,
    pub frame_inactive: Color,
    pub toolbar: Color,
    pub text: Color,
    pub text_dim: Color,
    pub hover: Color,
    pub pressed: Color,
    pub omnibox: Color,
    pub omnibox_border: Color,
    pub divider: Color,
    pub popup: Color,
    pub popup_selected: Color,
    /// The selected tab in the vertical tab list.
    pub selected: Color,
    /// Text drawn on an accent-colored background.
    pub on_accent: Color,
    /// Whether the Windows Mica glass shows behind the tabs (only the default theme).
    pub glass: bool,
    /// Light or dark as chosen in Settings: 0 = follow Windows, 1 = light, 2 = dark
    /// (the values of COREWEBVIEW2_PREFERRED_COLOR_SCHEME, which pages follow too).
    pub scheme: i32,
}

/// Preset themes: (id, name, tint). "default" is plain Windows 11 greys over Mica;
/// "midnight" is pure black (always dark).
pub const PRESETS: &[(&str, &str, u32)] = &[
    ("default", "Default", 0),
    ("midnight", "Midnight", 0x000000),
    ("slate", "Slate", 0x4A6A9A),
    ("forest", "Forest", 0x3A8A5C),
    ("plum", "Plum", 0x8A4FB0),
    ("ember", "Ember", 0xD0662A),
    ("rose", "Rose", 0xC0507A),
];

/// Parses "#rrggbb".
pub fn parse_hex(s: &str) -> Option<Color> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    u32::from_str_radix(h, 16).ok().map(Color::rgb)
}

fn mix(base: u32, tint: u32, amount: f32) -> Color {
    let (a, b) = (Color::rgb(base), Color::rgb(tint));
    Color {
        r: a.r + (b.r - a.r) * amount,
        g: a.g + (b.g - a.g) * amount,
        b: a.b + (b.b - a.b) * amount,
        a: 1.0,
    }
}

/// Whether Windows apps are set to light mode.
pub fn system_light() -> bool {
    read_dword(w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"), w!("AppsUseLightTheme"))
        .map(|v| v != 0)
        .unwrap_or(true)
}

impl Theme {
    /// `mode`: "system", "light" or "dark"; `preset`: an id from PRESETS; `accent`:
    /// "#rrggbb", or anything else for the Windows accent color.
    pub fn build(mode: &str, preset: &str, accent: &str) -> Theme {
        let midnight = preset == "midnight";
        let dark = midnight
            || match mode {
                "light" => false,
                "dark" => true,
                _ => !system_light(),
            };
        let custom = parse_hex(accent);
        // AccentColor is stored as 0xAABBGGRR.
        let accent = custom.unwrap_or_else(|| {
            read_dword(w!(r"Software\Microsoft\Windows\DWM"), w!("AccentColor"))
                .map(|v| Color::rgb(((v & 0xff) << 16) | (v & 0xff00) | ((v >> 16) & 0xff)))
                .unwrap_or(Color::rgb(0x0067C0))
        });
        let mut t = if dark { Theme::dark(accent) } else { Theme::light(accent) };
        t.scheme = if midnight { 2 } else { match mode { "light" => 1, "dark" => 2, _ => 0 } };

        let tint = PRESETS.iter().find(|(id, _, _)| *id == preset).map_or(0, |p| p.2);
        if midnight {
            t.frame = Color::rgb(0x000000);
            t.frame_inactive = Color::rgb(0x0A0A0A);
            t.toolbar = Color::rgb(0x0C0C0C);
            t.omnibox = Color::rgb(0x1A1A1A);
            t.omnibox_border = Color::rgb(0x2E2E2E);
            t.popup = Color::rgb(0x161616);
            t.divider = Color::rgba(0xFFFFFF, 0.08);
        } else if tint != 0 && dark {
            t.frame = mix(0x1B1B1B, tint, 0.16);
            t.frame_inactive = mix(0x242424, tint, 0.10);
            t.toolbar = mix(0x272727, tint, 0.14);
            t.omnibox = mix(0x1A1A1A, tint, 0.08);
            t.omnibox_border = mix(0x3A3A3A, tint, 0.25);
            t.popup = t.toolbar;
        } else if tint != 0 {
            t.frame = mix(0xE4E4E4, tint, 0.22);
            t.frame_inactive = mix(0xF0F0F0, tint, 0.10);
            t.toolbar = mix(0xF7F7F7, tint, 0.09);
            t.omnibox_border = mix(0xD6D6D6, tint, 0.25);
        }
        t.glass = preset == "default" || !PRESETS.iter().any(|(id, _, _)| *id == preset);
        // Black or white text on the accent, whichever reads better.
        let lum = 0.2126 * accent.r + 0.7152 * accent.g + 0.0722 * accent.b;
        t.on_accent = if lum > 0.6 { Color::rgb(0x000000) } else { Color::rgb(0xFFFFFF) };
        t
    }

    fn dark(accent: Color) -> Theme {
        Theme {
            dark: true,
            accent,
            frame: Color::rgb(0x202020),
            frame_inactive: Color::rgb(0x282828),
            toolbar: Color::rgb(0x2C2C2C),
            text: Color::rgb(0xFFFFFF),
            text_dim: Color::rgb(0xB8B8B8),
            hover: Color::rgba(0xFFFFFF, 0.08),
            pressed: Color::rgba(0xFFFFFF, 0.05),
            omnibox: Color::rgb(0x1E1E1E),
            omnibox_border: Color::rgb(0x3A3A3A),
            divider: Color::rgba(0xFFFFFF, 0.10),
            popup: Color::rgb(0x2C2C2C),
            popup_selected: Color::rgba(0xFFFFFF, 0.09),
            selected: Color::rgba(0xFFFFFF, 0.11),
            on_accent: Color::rgb(0x000000),
            glass: true,
            scheme: 0,
        }
    }

    fn light(accent: Color) -> Theme {
        Theme {
            dark: false,
            accent,
            frame: Color::rgb(0xE9EEF3),
            frame_inactive: Color::rgb(0xF3F3F3),
            toolbar: Color::rgb(0xF9F9F9),
            text: Color::rgb(0x1A1A1A),
            text_dim: Color::rgb(0x5C5C5C),
            hover: Color::rgba(0x000000, 0.06),
            pressed: Color::rgba(0x000000, 0.04),
            omnibox: Color::rgb(0xFFFFFF),
            omnibox_border: Color::rgb(0xDCDCDC),
            divider: Color::rgba(0x000000, 0.09),
            popup: Color::rgb(0xFFFFFF),
            popup_selected: Color::rgba(0x000000, 0.06),
            selected: Color::rgba(0x000000, 0.08),
            on_accent: Color::rgb(0xFFFFFF),
            glass: true,
            scheme: 0,
        }
    }
}

fn read_dword(key: windows::core::PCWSTR, value: windows::core::PCWSTR) -> Option<u32> {
    let mut data = 0u32;
    let mut size = 4u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    status.is_ok().then_some(data)
}

#[cfg(test)]
mod tests {
    use super::Color;

    #[test]
    fn colours_survive_a_round_trip() {
        for hex in [0x000000, 0x808080, 0x0078d4, 0xffffff, 0x123456] {
            assert_eq!(Color::rgb(hex).hex(), format!("#{hex:06x}"));
        }
    }
}
