//! Direct2D / DirectWrite drawing for Flint's own interface (tabs, toolbar, popups).
//! Everything is drawn in device-independent pixels (DIPs); the render target's DPI
//! converts to physical pixels.

use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::{GetDC, HDC, ReleaseDC},
            Imaging::*,
        },
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::WindowsAndMessaging::GetClientRect,
    },
    core::{HSTRING, Interface, Result, w},
};
use windows_numerics::{Matrix3x2, Vector2};

use crate::theme::Color;

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct RectF {
    pub l: f32,
    pub t: f32,
    pub r: f32,
    pub b: f32,
}

impl RectF {
    pub const fn new(l: f32, t: f32, r: f32, b: f32) -> RectF {
        RectF { l, t, r, b }
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.l && x < self.r && y >= self.t && y < self.b
    }
    pub fn w(&self) -> f32 {
        self.r - self.l
    }
    pub fn h(&self) -> f32 {
        self.b - self.t
    }
    pub fn inset(&self, dx: f32, dy: f32) -> RectF {
        RectF::new(self.l + dx, self.t + dy, self.r - dx, self.b - dy)
    }
    pub fn is_empty(&self) -> bool {
        self.r <= self.l || self.b <= self.t
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.l, top: self.t, right: self.r, bottom: self.b }
    }
    /// Physical-pixel RECT for this DIP rectangle at the given scale.
    pub fn to_px(&self, scale: f32) -> RECT {
        RECT {
            left: (self.l * scale).round() as i32,
            top: (self.t * scale).round() as i32,
            right: (self.r * scale).round() as i32,
            bottom: (self.b * scale).round() as i32,
        }
    }
}

pub struct Fonts {
    pub tab: IDWriteTextFormat,
    pub ui: IDWriteTextFormat,
    pub ui_small: IDWriteTextFormat,
    pub icon: IDWriteTextFormat,
    pub icon_small: IDWriteTextFormat,
}

/// Process-wide graphics objects.
pub struct Gfx {
    pub d2d: ID2D1Factory,
    pub dwrite: IDWriteFactory,
    pub wic: IWICImagingFactory,
    pub fonts: Fonts,
    pub spinner: ID2D1PathGeometry,
}

impl Gfx {
    pub fn new() -> Result<Gfx> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let ui_family = if font_exists(&dwrite, "Segoe UI Variable Text") { "Segoe UI Variable Text" } else { "Segoe UI" };
            let icon_family = if font_exists(&dwrite, "Segoe Fluent Icons") { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" };
            let fonts = Fonts {
                tab: text_format(&dwrite, ui_family, 12.0, DWRITE_TEXT_ALIGNMENT_LEADING, true)?,
                ui: text_format(&dwrite, ui_family, 14.0, DWRITE_TEXT_ALIGNMENT_LEADING, true)?,
                ui_small: text_format(&dwrite, ui_family, 12.0, DWRITE_TEXT_ALIGNMENT_LEADING, true)?,
                icon: text_format(&dwrite, icon_family, 16.0, DWRITE_TEXT_ALIGNMENT_CENTER, false)?,
                icon_small: text_format(&dwrite, icon_family, 10.0, DWRITE_TEXT_ALIGNMENT_CENTER, false)?,
            };
            let spinner = spinner_geometry(&d2d)?;
            Ok(Gfx { d2d, dwrite, wic, fonts, spinner })
        }
    }

    /// Decodes an image file into a premultiplied bitmap source.
    pub fn decode_file(&self, path: &std::path::Path) -> Result<IWICBitmapSource> {
        unsafe {
            let decoder = self.wic.CreateDecoderFromFilename(
                &HSTRING::from(path.as_os_str()),
                None,
                windows::Win32::Foundation::GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )?;
            let frame = decoder.GetFrame(0)?;
            let converter = self.wic.CreateFormatConverter()?;
            converter.Initialize(
                &frame,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeMedianCut,
            )?;
            // Decode now, so the file isn't kept open.
            let bitmap = self.wic.CreateBitmapFromSource(&converter, WICBitmapCacheOnLoad)?;
            windows::core::Interface::cast(&bitmap)
        }
    }

    /// Width in DIPs of `text` set in `format` (ignoring wrapping).
    pub fn text_width(&self, text: &str, format: &IDWriteTextFormat) -> f32 {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let Ok(layout) = self.dwrite.CreateTextLayout(&wide, format, 100_000.0, 100.0) else { return 0.0 };
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_ok() { m.widthIncludingTrailingWhitespace } else { 0.0 }
        }
    }

    /// Decodes PNG/ICO bytes from a stream into a premultiplied bitmap source.
    pub fn decode_image(&self, stream: &windows::Win32::System::Com::IStream) -> Result<IWICBitmapSource> {
        unsafe {
            let decoder = self.wic.CreateDecoderFromStream(stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
            let frame = decoder.GetFrame(0)?;
            let converter = self.wic.CreateFormatConverter()?;
            converter.Initialize(
                &frame,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeMedianCut,
            )?;
            windows::core::Interface::cast(&converter)
        }
    }
}

fn font_exists(dwrite: &IDWriteFactory, family: &str) -> bool {
    unsafe {
        let mut collection = None;
        if dwrite.GetSystemFontCollection(&mut collection, false).is_err() {
            return false;
        }
        let Some(collection) = collection else { return false };
        let mut index = 0u32;
        let mut exists = windows::core::BOOL(0);
        collection.FindFamilyName(&HSTRING::from(family), &mut index, &mut exists).is_ok() && exists.as_bool()
    }
}

unsafe fn text_format(
    dwrite: &IDWriteFactory,
    family: &str,
    size: f32,
    align: DWRITE_TEXT_ALIGNMENT,
    ellipsis: bool,
) -> Result<IDWriteTextFormat> {
    unsafe {
        let format = dwrite.CreateTextFormat(
            &HSTRING::from(family),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("en-us"),
        )?;
        format.SetTextAlignment(align)?;
        format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        if ellipsis {
            let sign = dwrite.CreateEllipsisTrimmingSign(&format)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            format.SetTrimming(&trimming, &sign)?;
        }
        Ok(format)
    }
}

/// A 270-degree arc centred on (0,0), radius 6: the loading spinner.
fn spinner_geometry(d2d: &ID2D1Factory) -> Result<ID2D1PathGeometry> {
    unsafe {
        let geometry = d2d.CreatePathGeometry()?;
        let sink = geometry.Open()?;
        sink.BeginFigure(Vector2 { X: 0.0, Y: -6.0 }, D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: Vector2 { X: -6.0, Y: 0.0 },
            size: D2D_SIZE_F { width: 6.0, height: 6.0 },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_LARGE,
        });
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        Ok(geometry)
    }
}

/// A window's drawing surface. Flint draws on the CPU into its own buffer and copies
/// it onto the window: creating a GPU device would cost ~170 ms at startup, while the
/// CPU draws this small strip in well under a millisecond.
pub struct Target {
    dc_rt: ID2D1DCRenderTarget,
    pub rt: ID2D1RenderTarget,
    hwnd: HWND,
    max_height: std::cell::Cell<Option<u32>>,
    brush: ID2D1SolidColorBrush,
    pub generation: u64,
}

static NEXT_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// An in-progress frame: the window DC is released when it ends.
pub struct Frame {
    hdc: HDC,
}

impl Target {
    /// Size of the drawing surface: the client area, cut to `max_height` pixels when given.
    /// (Flint only draws the tab strip and toolbar; pages cover the rest.)
    fn surface_rect(&self) -> RECT {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        if let Some(m) = self.max_height.get() {
            rc.bottom = rc.bottom.min(m as i32);
        }
        rc.right = rc.right.max(1);
        rc.bottom = rc.bottom.max(1);
        rc
    }

    pub fn new(gfx: &Gfx, hwnd: HWND, dpi: u32, max_height: Option<u32>) -> Result<Target> {
        unsafe {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi as f32,
                dpiY: dpi as f32,
                usage: D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let dc_rt = gfx.d2d.CreateDCRenderTarget(&props)?;
            let rt: ID2D1RenderTarget = dc_rt.cast()?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = rt.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, None)?;
            let generation = NEXT_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(Target { dc_rt, rt, hwnd, max_height: std::cell::Cell::new(max_height), brush, generation })
        }
    }

    pub fn resize(&self, _hwnd: HWND, max_height: Option<u32>) {
        self.max_height.set(max_height);
    }

    pub fn set_dpi(&self, dpi: u32) {
        unsafe { self.rt.SetDpi(dpi as f32, dpi as f32) };
    }

    /// Starts drawing a frame onto the window.
    pub fn begin(&self) -> Option<Frame> {
        unsafe {
            let hdc = GetDC(Some(self.hwnd));
            if hdc.is_invalid() {
                return None;
            }
            let rc = self.surface_rect();
            if self.dc_rt.BindDC(hdc, &rc).is_err() {
                ReleaseDC(Some(self.hwnd), hdc);
                return None;
            }
            self.rt.BeginDraw();
            Some(Frame { hdc })
        }
    }

    /// Finishes the frame and copies it to the window.
    pub fn end(&self, frame: Frame) -> Result<()> {
        unsafe {
            let r = self.rt.EndDraw(None, None);
            ReleaseDC(Some(self.hwnd), frame.hdc);
            r
        }
    }

    pub fn painter<'a>(&'a self, gfx: &'a Gfx) -> Painter<'a> {
        Painter { rt: &self.rt, brush: &self.brush, gfx }
    }
}

pub struct Painter<'a> {
    pub rt: &'a ID2D1RenderTarget,
    brush: &'a ID2D1SolidColorBrush,
    pub gfx: &'a Gfx,
}

impl Painter<'_> {
    fn color(&self, c: Color) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&D2D1_COLOR_F { r: c.r, g: c.g, b: c.b, a: c.a }) };
        self.brush
    }

    pub fn clear(&self, c: Color) {
        unsafe { self.rt.Clear(Some(&D2D1_COLOR_F { r: c.r, g: c.g, b: c.b, a: c.a })) };
    }

    pub fn fill(&self, r: RectF, c: Color) {
        unsafe { self.rt.FillRectangle(&r.d2d(), self.color(c)) };
    }

    pub fn round(&self, r: RectF, radius: f32, c: Color) {
        let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        unsafe { self.rt.FillRoundedRectangle(&rr, self.color(c)) };
    }

    pub fn round_outline(&self, r: RectF, radius: f32, c: Color, width: f32) {
        let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        unsafe { self.rt.DrawRoundedRectangle(&rr, self.color(c), width, None) };
    }

    pub fn line(&self, x0: f32, y0: f32, x1: f32, y1: f32, c: Color, width: f32) {
        unsafe {
            self.rt.DrawLine(Vector2 { X: x0, Y: y0 }, Vector2 { X: x1, Y: y1 }, self.color(c), width, None)
        };
    }

    pub fn text(&self, s: &str, r: RectF, format: &IDWriteTextFormat, c: Color) {
        if r.is_empty() {
            return;
        }
        let wide: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            self.rt.DrawText(
                &wide,
                format,
                &r.d2d(),
                self.color(c),
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            )
        };
    }

    /// Text centred horizontally in `r`.
    pub fn text_centered(&self, s: &str, r: RectF, format: &IDWriteTextFormat, c: Color) {
        let w = self.gfx.text_width(s, format);
        let l = (r.l + (r.w() - w) / 2.0).max(r.l);
        self.text(s, RectF::new(l, r.t, r.r, r.b), format, c);
    }

    pub fn icon(&self, glyph: char, r: RectF, c: Color, small: bool) {
        let f = if small { &self.gfx.fonts.icon_small } else { &self.gfx.fonts.icon };
        let mut buf = [0u16; 2];
        let s = glyph.encode_utf16(&mut buf);
        unsafe {
            self.rt.DrawText(s, f, &r.d2d(), self.color(c), D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL)
        };
    }

    pub fn spinner(&self, cx: f32, cy: f32, angle: f32, c: Color) {
        unsafe {
            let m = Matrix3x2::rotation(angle) * Matrix3x2::translation(cx, cy);
            self.rt.SetTransform(&m);
            self.rt.DrawGeometry(&self.gfx.spinner, self.color(c), 1.6, None);
            self.rt.SetTransform(&Matrix3x2::identity());
        }
    }

    pub fn bitmap(&self, bmp: &ID2D1Bitmap, r: RectF) {
        unsafe {
            self.rt.DrawBitmap(bmp, Some(&r.d2d()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None)
        };
    }

    #[allow(dead_code)]
    pub fn push_clip(&self, r: RectF) {
        unsafe { self.rt.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_ALIASED) };
    }

    #[allow(dead_code)]
    pub fn pop_clip(&self) {
        unsafe { self.rt.PopAxisAlignedClip() };
    }

    pub fn make_bitmap(&self, source: &IWICBitmapSource) -> Option<ID2D1Bitmap> {
        unsafe { self.rt.CreateBitmapFromWicBitmap(source, None).ok() }
    }
}

/// Segoe Fluent Icons code points used by the UI.
pub mod glyph {
    pub const BACK: char = '\u{E72B}';
    pub const FORWARD: char = '\u{E72A}';
    pub const REFRESH: char = '\u{E72C}';
    pub const STOP: char = '\u{E711}';
    pub const CLOSE: char = '\u{E8BB}';
    pub const ADD: char = '\u{E710}';
    pub const MORE: char = '\u{E712}';
    pub const DOWNLOAD: char = '\u{E896}';
    pub const SHIELD: char = '\u{EA18}';
    pub const GLOBE: char = '\u{E774}';
    pub const SEARCH: char = '\u{E721}';
    pub const HISTORY: char = '\u{E81C}';
    pub const LOCK: char = '\u{E72E}';
    pub const INFO: char = '\u{E946}';
    pub const VOLUME: char = '\u{E767}';
    pub const MUTE: char = '\u{E74F}';
    pub const STAR: char = '\u{E734}';
    pub const CHEVRON_DOWN: char = '\u{E70D}';
    pub const STAR_FILL: char = '\u{E735}';
    pub const FOLDER: char = '\u{E8B7}';
    pub const CHROME_MINIMIZE: char = '\u{E921}';
    pub const CHROME_MAXIMIZE: char = '\u{E922}';
    pub const CHROME_RESTORE: char = '\u{E923}';
    pub const CHROME_CLOSE: char = '\u{E8BB}';
    /// Collapse / expand the vertical tab list (ClosePane / OpenPane).
    pub const COLLAPSE: char = '\u{E89F}';
    pub const EXPAND: char = '\u{E8A0}';
    /// Puzzle piece: extensions.
    pub const EXTENSIONS: char = '\u{EA86}';
    pub const TAB: char = '\u{E7C4}';
    pub const COMMAND: char = '\u{E945}';
    pub const KEY: char = '\u{E8D7}';
    pub const PRIVATE: char = '\u{ED1A}';
}
