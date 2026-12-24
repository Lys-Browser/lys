//! Thin Direct2D and DirectWrite layer used to paint the UI.
use crate::i18n::is_rtl;
use std::cell::{Cell, RefCell};
use windows::{
    Win32::{
        Foundation::{E_FAIL, HWND, RECT},
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN},
            Imaging::*,
        },
        System::Com::{
            CLSCTX_INPROC_SERVER, CoCreateInstance, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
            StructuredStorage::PROPVARIANT,
        },
        UI::{Shell::SHCreateMemStream, WindowsAndMessaging::GetClientRect},
    },
    core::{BOOL, Error, Interface, PCWSTR, Result, w},
};
use windows_numerics::{Matrix3x2, Vector2};

pub type R = D2D_RECT_F;
pub fn r(x: f32, y: f32, l: f32, h: f32) -> R {
    R { left: x, top: y, right: x + l, bottom: y + h }
}
pub fn contains(a: &R, x: f32, y: f32) -> bool {
    x >= a.left && x < a.right && y >= a.top && y < a.bottom
}

pub struct Painter {
    d2d: ID2D1Factory,
    pub dw: IDWriteFactory,
    lily: ID2D1PathGeometry,
    wic: IWICImagingFactory,
    pub text: IDWriteTextFormat,
    pub bold: IDWriteTextFormat,
    pub small: IDWriteTextFormat,
    pub center: IDWriteTextFormat,
    pub letter: IDWriteTextFormat,
    pub icon: IDWriteTextFormat,
    pub tiny: IDWriteTextFormat,
}

impl Painter {
    pub fn new() -> Result<Self> {
        unsafe {
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let mut cols = None;
            dw.GetSystemFontCollection(&mut cols, false)?;
            let installed = |n: PCWSTR| {
                let (mut i, mut ok) = (0, BOOL(0));
                cols.as_ref().is_some_and(|c| c.FindFamilyName(n, &mut i, &mut ok).is_ok()) && ok.as_bool()
            };
            // Windows 10 does not ship the Windows 11 fonts.
            let font =
                if installed(w!("Segoe UI Variable Text")) { w!("Segoe UI Variable Text") } else { w!("Segoe UI") };
            let glyph_family =
                if installed(w!("Segoe Fluent Icons")) { w!("Segoe Fluent Icons") } else { w!("Segoe MDL2 Assets") };
            let f = |family, size, weight, centered: bool| -> Result<IDWriteTextFormat> {
                let f = dw.CreateTextFormat(
                    family,
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!(""),
                )?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                f.SetTextAlignment(if centered {
                    DWRITE_TEXT_ALIGNMENT_CENTER
                } else {
                    DWRITE_TEXT_ALIGNMENT_LEADING
                })?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                let ellipsis = dw.CreateEllipsisTrimmingSign(&f)?;
                f.SetTrimming(&trimming, &ellipsis)?;
                Ok(f)
            };
            let (n, g) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD);
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            Ok(Painter {
                lily: lily(&d2d)?,
                d2d,
                wic: CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?,
                text: f(font, 14.0, n, false)?,
                bold: f(font, 14.0, g, false)?,
                small: f(font, 13.0, n, false)?,
                center: f(font, 13.0, n, true)?,
                letter: f(font, 12.0, g, true)?,
                icon: f(glyph_family, 15.0, n, true)?,
                tiny: f(glyph_family, 10.0, n, true)?,
                dw,
            })
        }
    }

    /// With `glass`, what is not painted lets the window frame through.
    pub fn canvas(&self, h: HWND, dpi: f32, glass: bool) -> Result<Canvas> {
        unsafe {
            let pixel_format = if glass {
                D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }
            } else {
                D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_UNKNOWN, alphaMode: D2D1_ALPHA_MODE_UNKNOWN }
            };
            let usage = if test_folder().is_some() {
                D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE
            } else {
                D2D1_RENDER_TARGET_USAGE_NONE
            };
            let p = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: pixel_format,
                dpiX: dpi,
                dpiY: dpi,
                usage,
                ..Default::default()
            };
            let q = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd: h,
                pixelSize: size(h),
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            let rt = self.d2d.CreateHwndRenderTarget(&p, &q)?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let b = rt.CreateSolidColorBrush(&D2D1_COLOR_F::default(), None)?;
            Ok(Canvas {
                rt,
                b,
                h,
                opacity: Cell::new(1.0),
                zoom: Cell::new((1.0, 0.0, 0.0)),
                glass,
                fixed: Cell::new(false),
                grain: None.into(),
            })
        }
    }

    /// Follows the language. The icons are not words.
    pub fn follow_direction(&self) {
        let direction = match is_rtl() {
            true => DWRITE_READING_DIRECTION_RIGHT_TO_LEFT,
            false => DWRITE_READING_DIRECTION_LEFT_TO_RIGHT,
        };
        for f in [&self.text, &self.bold, &self.small, &self.center, &self.letter] {
            let _ = unsafe { f.SetReadingDirection(direction) };
        }
    }
    pub fn measure(&self, s: &str, f: &IDWriteTextFormat) -> f32 {
        let u: Vec<u16> = s.encode_utf16().collect();
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let done = self.dw.CreateTextLayout(&u, f, 4000.0, 40.0).and_then(|l| l.GetMetrics(&mut m));
            if done.is_ok() { m.width } else { 0.0 }
        }
    }
    /// Paints the logo, `s` being its width and height.
    pub fn logo(&self, t: &Canvas, x: f32, y: f32, s: f32, c: D2D1_COLOR_F) {
        let (zoom, dx, dy) = t.zoom.get();
        let x = t.place(r(x, y, s, s)).left;
        unsafe {
            t.color(c);
            t.transform(s / 512.0 * zoom, x * zoom + dx, y * zoom + dy);
            t.rt.FillGeometry(&self.lily, &t.b, None);
            t.transform(zoom, dx, dy);
        }
    }

    pub fn image(&self, t: &Canvas, data: &[u8]) -> Result<ID2D1Bitmap> {
        unsafe {
            // Decoded from memory, because a decoder opened on a file would keep it locked.
            let stream = SHCreateMemStream(Some(data)).ok_or_else(|| Error::from(E_FAIL))?;
            let d = self.wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)?;
            let c = self.wic.CreateFormatConverter()?;
            c.Initialize(
                &d.GetFrame(0)?,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            t.rt.CreateBitmapFromWicBitmap(&c.cast::<IWICBitmapSource>()?, None)
        }
    }
}

/// Copy of a picture at this width, as a JPEG file. For threads that have no `Painter`.
pub fn shrink(data: &[u8], width: u32) -> Result<Vec<u8>> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let source = SHCreateMemStream(Some(data)).ok_or_else(|| Error::from(E_FAIL))?;
        let frame =
            wic.CreateDecoderFromStream(&source, std::ptr::null(), WICDecodeMetadataCacheOnLoad)?.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        let width = width.min(w);
        let small = wic.CreateBitmapScaler()?;
        small.Initialize(&frame, width, (h * width / w.max(1)).max(1), WICBitmapInterpolationModeFant)?;
        // Phones save their photos lying down, with a note about the side to turn them to.
        let turn = match orientation(&frame) {
            3 => WICBitmapTransformRotate180,
            6 => WICBitmapTransformRotate90,
            8 => WICBitmapTransformRotate270,
            _ => WICBitmapTransformRotate0,
        };
        let small = wic.CreateBitmapFromSource(&small, WICBitmapCacheOnLoad)?;
        let turned = wic.CreateBitmapFlipRotator()?;
        turned.Initialize(&small, turn)?;
        write(&wic, &turned.cast()?, &GUID_ContainerFormatJpeg)
    }
}
/// Copies of an icon in these sizes, as PNG files, and the size it had. For threads that have no `Painter`.
pub fn icons(data: &[u8], sides: &[u32]) -> Result<(u32, Vec<Vec<u8>>)> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let source = SHCreateMemStream(Some(data)).ok_or_else(|| Error::from(E_FAIL))?;
        let frame =
            wic.CreateDecoderFromStream(&source, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?.GetFrame(0)?;
        // Without this, a transparent edge gets darker as it shrinks.
        let picture = WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &frame)?;
        let (mut w, mut h) = (0, 0);
        picture.GetSize(&mut w, &mut h)?;
        let copy = |side: u32| {
            let small = wic.CreateBitmapScaler()?;
            small.Initialize(&picture, side, side, WICBitmapInterpolationModeFant)?;
            write(&wic, &WICConvertBitmapSource(&GUID_WICPixelFormat32bppBGRA, &small)?, &GUID_ContainerFormatPng)
        };
        Ok((w.min(h), sides.iter().map(|s| copy(*s)).collect::<Result<_>>()?))
    }
}
fn write(wic: &IWICImagingFactory, picture: &IWICBitmapSource, format: &windows::core::GUID) -> Result<Vec<u8>> {
    unsafe {
        let target = SHCreateMemStream(None).ok_or_else(|| Error::from(E_FAIL))?;
        let encoder = wic.CreateEncoder(format, std::ptr::null())?;
        encoder.Initialize(&target, WICBitmapEncoderNoCache)?;
        let (mut out, mut options) = (None, None);
        encoder.CreateNewFrame(&mut out, &mut options)?;
        let out = out.ok_or_else(|| Error::from(E_FAIL))?;
        out.Initialize(options.as_ref())?;
        out.WriteSource(picture, std::ptr::null())?;
        out.Commit()?;
        encoder.Commit()?;
        let mut size = STATSTG::default();
        target.Stat(&mut size, STATFLAG_NONAME)?;
        target.Seek(0, STREAM_SEEK_SET, None)?;
        let mut v = vec![0; size.cbSize as usize];
        target.Read(v.as_mut_ptr().cast(), v.len() as u32, None).ok()?;
        Ok(v)
    }
}

fn orientation(frame: &IWICBitmapFrameDecode) -> u16 {
    unsafe {
        let mut v = PROPVARIANT::default();
        let read =
            frame.GetMetadataQueryReader().and_then(|m| m.GetMetadataByName(w!("/app1/ifd/{ushort=274}"), &mut v));
        read.ok().and_then(|_| u16::try_from(&v).ok()).unwrap_or(1)
    }
}

/// Size of a picture, and its pixels in the order blue, green, red, opacity.
pub fn pixels(data: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let source = SHCreateMemStream(Some(data)).ok_or_else(|| Error::from(E_FAIL))?;
        let frame =
            wic.CreateDecoderFromStream(&source, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?.GetFrame(0)?;
        let picture = WICConvertBitmapSource(&GUID_WICPixelFormat32bppBGRA, &frame)?;
        let (mut w, mut h) = (0, 0);
        picture.GetSize(&mut w, &mut h)?;
        let mut v = vec![0; (w * h * 4) as usize];
        picture.CopyPixels(std::ptr::null(), w * 4, &mut v)?;
        Ok((w, h, v))
    }
}

/// Same shapes as `assets/lys.svg`, on a 512 px grid.
fn lily(d2d: &ID2D1Factory) -> Result<ID2D1PathGeometry> {
    const PETAL: [(f32, f32); 13] = [
        (270.0, 388.0),
        (292.0, 318.0),
        (326.0, 290.0),
        (336.0, 222.0),
        (346.0, 150.0),
        (408.0, 120.0),
        (484.0, 152.0),
        (434.0, 170.0),
        (424.0, 204.0),
        (414.0, 254.0),
        (398.0, 334.0),
        (340.0, 384.0),
        (270.0, 388.0),
    ];
    const CENTER: [(f32, f32); 7] =
        [(256.0, 40.0), (310.0, 120.0), (318.0, 232.0), (256.0, 344.0), (194.0, 232.0), (202.0, 120.0), (256.0, 40.0)];
    const STEM: [(f32, f32); 13] = [
        (244.0, 400.0),
        (244.0, 400.0),
        (268.0, 400.0),
        (268.0, 400.0),
        (268.0, 400.0),
        (268.0, 460.0),
        (268.0, 460.0),
        (268.0, 476.0),
        (244.0, 476.0),
        (244.0, 460.0),
        (244.0, 460.0),
        (244.0, 400.0),
        (244.0, 400.0),
    ];
    let mirrored = PETAL.map(|(x, y)| (512.0 - x, y));
    unsafe {
        let g = d2d.CreatePathGeometry()?;
        let sink = g.Open()?;
        sink.SetFillMode(D2D1_FILL_MODE_WINDING);
        for figure in [&CENTER[..], &PETAL, &mirrored, &STEM] {
            let p: Vec<_> = figure.iter().map(|&(x, y)| Vector2 { X: x, Y: y }).collect();
            sink.BeginFigure(p[0], D2D1_FIGURE_BEGIN_FILLED);
            for b in p[1..].chunks_exact(3) {
                sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: b[0], point2: b[1], point3: b[2] });
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        }
        sink.Close()?;
        Ok(g)
    }
}

fn size(h: HWND) -> D2D_SIZE_U {
    let mut c = RECT::default();
    unsafe {
        let _ = GetClientRect(h, &mut c);
    }
    D2D_SIZE_U { width: c.right.max(1) as u32, height: c.bottom.max(1) as u32 }
}

/// Icons that point to a side point to the other one.
fn turned_glyph(s: &str) -> &str {
    match s {
        _ if !is_rtl() => s,
        "\u{E72B}" => "\u{E72A}",
        "\u{E72A}" => "\u{E72B}",
        "\u{E76C}" => "\u{E76B}",
        "\u{E90C}" => "\u{E90D}",
        "\u{E90D}" => "\u{E90C}",
        _ => s,
    }
}

/// Addresses, shortcuts and names in Latin letters keep their own order inside of a mirrored interface.
fn ordered(s: &str) -> std::borrow::Cow<'_, str> {
    let right_to_left =
        |c: char| matches!(c, '\u{590}'..='\u{8FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFC}');
    if !is_rtl() || !s.contains(|c: char| c.is_ascii_alphanumeric()) || s.contains(right_to_left) {
        return s.into();
    }
    format!("\u{202A}{s}\u{202C}").into()
}

/// Where the tests want pictures of the windows, which nobody sees on the desktop they run on.
fn test_folder() -> Option<std::path::PathBuf> {
    std::env::var_os("LYS_TEST_DRAW").filter(|_| cfg!(debug_assertions)).map(Into::into)
}

pub struct Canvas {
    rt: ID2D1HwndRenderTarget,
    b: ID2D1SolidColorBrush,
    h: HWND,
    opacity: Cell<f32>,
    /// Scale, then offset.
    zoom: Cell<(f32, f32, f32)>,
    glass: bool,
    /// What is painted now never turns around, such as a code.
    fixed: Cell<bool>,
    /// Made the first time a theme asks for it.
    grain: RefCell<Option<ID2D1BitmapBrush>>,
}
impl Canvas {
    /// Writes what was just painted when the file `<window>.want` exists.
    #[cfg(debug_assertions)]
    fn copy_for_test(&self) {
        use windows::Win32::Graphics::Gdi::*;
        let Some(folder) = test_folder() else { return };
        let id = self.h.0 as usize;
        if std::fs::remove_file(folder.join(format!("{id}.want"))).is_err() {
            return;
        }
        unsafe {
            let Ok(gdi) = self.rt.cast::<ID2D1GdiInteropRenderTarget>() else { return };
            let Ok(from) = gdi.GetDC(D2D1_DC_INITIALIZE_MODE_COPY) else { return };
            let s = size(self.h);
            let header = BITMAPINFOHEADER {
                biSize: 40,
                biWidth: s.width as i32,
                biHeight: -(s.height as i32),
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            };
            let (dc, mut bits) = (CreateCompatibleDC(Some(from)), std::ptr::null_mut());
            let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
            if let Ok(b) = CreateDIBSection(Some(from), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                let old = SelectObject(dc, b.into());
                let _ = BitBlt(dc, 0, 0, s.width as i32, s.height as i32, Some(from), 0, 0, SRCCOPY);
                let _ = GdiFlush();
                let length = (s.width * s.height * 4) as usize;
                let mut file = b"BM".to_vec();
                file.extend((54 + length as u32).to_le_bytes());
                file.extend([0; 4]);
                file.extend(54u32.to_le_bytes());
                file.extend(std::slice::from_raw_parts(&header as *const _ as *const u8, 40));
                file.extend(std::slice::from_raw_parts(bits as *const u8, length));
                let _ = std::fs::write(folder.join(format!("{id}.bmp")), file);
                SelectObject(dc, old);
                let _ = DeleteObject(b.into());
            }
            let _ = DeleteDC(dc);
            let _ = gdi.ReleaseDC(None);
        }
    }
    /// Everything is written for languages that go from left to right. Here it changes side for the others.
    fn place(&self, a: R) -> R {
        if !is_rtl() || self.fixed.get() {
            return a;
        }
        let width = unsafe { self.rt.GetSize() }.width;
        R { left: width - a.right, right: width - a.left, ..a }
    }
    /// Paints a picture that has to stay as it is inside of `a`.
    pub fn unturned(&self, a: R, paint: impl FnOnce(R)) {
        let a = self.place(a);
        self.fixed.set(true);
        paint(a);
        self.fixed.set(false);
    }
    /// Applies to everything painted afterwards.
    pub fn opacity(&self, v: f32) {
        self.opacity.set(v);
    }
    /// Scales what is painted afterwards around the center of `a`.
    pub fn zoom(&self, a: R, k: f32) {
        let a = self.place(a);
        let (x, y) = ((a.left + a.right) / 2.0, (a.top + a.bottom) / 2.0);
        self.zoom.set((k, x - x * k, y - y * k));
        self.transform(k, x - x * k, y - y * k);
    }
    /// Text turned around the middle of `a`, by a part of a full turn.
    pub fn turned(&self, t: &str, a: R, f: &IDWriteTextFormat, c: D2D1_COLOR_F, part: f32) {
        let b = self.place(a);
        let (x, y) = ((b.left + b.right) / 2.0, (a.top + a.bottom) / 2.0);
        let (k, dx, dy) = self.zoom.get();
        let (sin, cos) = (part * std::f32::consts::TAU).sin_cos();
        let (px, py) = (x - x * cos + y * sin, y - x * sin - y * cos);
        unsafe {
            self.rt.SetTransform(&Matrix3x2 {
                M11: k * cos,
                M12: k * sin,
                M21: -k * sin,
                M22: k * cos,
                M31: k * px + dx,
                M32: k * py + dy,
            })
        }
        self.text(t, a, f, c);
        self.transform(k, dx, dy);
    }
    fn transform(&self, k: f32, x: f32, y: f32) {
        unsafe { self.rt.SetTransform(&Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: x, M32: y }) }
    }
    fn color(&self, c: D2D1_COLOR_F) {
        unsafe { self.b.SetColor(&D2D1_COLOR_F { a: c.a * self.opacity.get(), ..c }) }
    }
    pub fn resize(&self) {
        unsafe {
            let _ = self.rt.Resize(&size(self.h));
        }
    }
    pub fn begin(&self, background: D2D1_COLOR_F) {
        self.opacity(1.0);
        self.zoom(R::default(), 1.0);
        unsafe {
            self.rt.BeginDraw();
            self.rt.Clear(Some(&background));
        }
    }
    /// Paints a part of the window background, whatever is already there. `grain` goes from 0 to 1.
    pub fn ground(&self, a: R, colors: &[D2D1_COLOR_F], grain: f32) {
        // The wallpaper gives the light, and the theme only tints it.
        let alpha = if self.glass { 0.55 } else { 1.0 };
        let tint = |c: &D2D1_COLOR_F| D2D1_COLOR_F { a: alpha, ..*c };
        self.clip(Some(a));
        let a = self.place(a);
        unsafe {
            self.rt.Clear(Some(&tint(&colors[0])));
            if colors.len() > 1 {
                if self.glass {
                    self.rt.Clear(Some(&D2D1_COLOR_F::default()));
                }
                if let Ok(b) = self.gradient(&colors.iter().map(tint).collect::<Vec<_>>()) {
                    self.rt.FillRectangle(&a, &b);
                }
            }
            if grain > 0.0 {
                let mut brush = self.grain.borrow_mut();
                if brush.is_none() {
                    *brush = self.make_grain().ok();
                }
                if let Some(b) = &*brush {
                    b.SetOpacity(grain.min(1.0) * 0.16);
                    self.rt.FillRectangle(&a, b);
                }
            }
        }
        self.clip(None);
    }
    fn gradient(&self, colors: &[D2D1_COLOR_F]) -> Result<ID2D1LinearGradientBrush> {
        let last = (colors.len() - 1) as f32;
        let stop = |(i, c): (usize, &D2D1_COLOR_F)| D2D1_GRADIENT_STOP { position: i as f32 / last, color: *c };
        let stops: Vec<_> = colors.iter().enumerate().map(stop).collect();
        unsafe {
            let stops = self.rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            let size = self.rt.GetSize();
            let line = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: Vector2::default(),
                endPoint: Vector2 { X: size.width, Y: size.height },
            };
            self.rt.CreateLinearGradientBrush(&line, None, &stops)
        }
    }
    /// A square of random gray dots, repeated over the window.
    fn make_grain(&self) -> Result<ID2D1BitmapBrush> {
        const SIDE: u32 = 128;
        let mut seed = 0x2545_f491_u32;
        let mut dot = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            // Either white or black, more or less transparent.
            let (a, white) = ((seed >> 8) as u8, seed & 1 == 1);
            let v = if white { a } else { 0 };
            [v, v, v, a]
        };
        let pixels: Vec<u8> = (0..SIDE * SIDE).flat_map(|_| dot()).collect();
        unsafe {
            let (mut dpi, mut dpi_y) = (96.0, 96.0);
            self.rt.GetDpi(&mut dpi, &mut dpi_y);
            let properties = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi,
                dpiY: dpi_y,
            };
            let size = D2D_SIZE_U { width: SIDE, height: SIDE };
            let bitmap = self.rt.CreateBitmap(size, Some(pixels.as_ptr().cast()), SIDE * 4, &properties)?;
            let repeat = D2D1_BITMAP_BRUSH_PROPERTIES {
                extendModeX: D2D1_EXTEND_MODE_WRAP,
                extendModeY: D2D1_EXTEND_MODE_WRAP,
                interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            };
            self.rt.CreateBitmapBrush(&bitmap, Some(&repeat), None)
        }
    }
    /// Returns false when the device was lost and the canvas must be recreated.
    pub fn end(&self) -> bool {
        #[cfg(debug_assertions)]
        self.copy_for_test();
        unsafe { self.rt.EndDraw(None, None).is_ok() }
    }
    pub fn fill(&self, a: R, radius: f32, c: D2D1_COLOR_F) {
        let a = self.place(a);
        unsafe {
            self.color(c);
            self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: a, radiusX: radius, radiusY: radius }, &self.b);
        }
    }
    pub fn outline(&self, a: R, radius: f32, width: f32, c: D2D1_COLOR_F) {
        // The line is centered on the edge, so it moves in by half its width.
        let (d, a) = (width / 2.0, self.place(a));
        let rect = R { left: a.left + d, top: a.top + d, right: a.right - d, bottom: a.bottom - d };
        unsafe {
            self.color(c);
            let shape = D2D1_ROUNDED_RECT { rect, radiusX: radius, radiusY: radius };
            self.rt.DrawRoundedRectangle(&shape, &self.b, width, None);
        }
    }
    /// A line around the whole canvas, for the windows that contrast themes make as dark as what is under them.
    pub fn frame(&self, c: D2D1_COLOR_F) {
        let size = unsafe { self.rt.GetSize() };
        self.outline(R { left: 0.0, top: 0.0, right: size.width, bottom: size.height }, 8.0, 1.5, c);
    }
    pub fn text(&self, s: &str, a: R, f: &IDWriteTextFormat, c: D2D1_COLOR_F) {
        let a = self.place(a);
        let u: Vec<u16> = ordered(turned_glyph(s)).encode_utf16().collect();
        unsafe {
            self.color(c);
            self.rt.DrawText(
                &u,
                f,
                &a,
                &self.b,
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
    pub fn image(&self, b: &ID2D1Bitmap, a: R, opacity: f32) {
        let a = self.place(a);
        unsafe {
            self.rt.DrawBitmap(b, Some(&a), opacity * self.opacity.get(), D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None)
        }
    }
    /// Covers a rectangle with a picture, whose edges are cut when the shapes differ.
    pub fn cover(&self, b: &ID2D1Bitmap, a: R, radius: f32) {
        let a = self.place(a);
        unsafe {
            let Ok(brush) = self.rt.CreateBitmapBrush(b, None, None) else { return };
            let (size, w, h) = (b.GetSize(), a.right - a.left, a.bottom - a.top);
            let k = (w / size.width.max(1.0)).max(h / size.height.max(1.0));
            brush.SetInterpolationMode(D2D1_BITMAP_INTERPOLATION_MODE_LINEAR);
            brush.SetTransform(&Matrix3x2 {
                M11: k,
                M22: k,
                M31: a.left + (w - size.width * k) / 2.0,
                M32: a.top + (h - size.height * k) / 2.0,
                ..Default::default()
            });
            self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: a, radiusX: radius, radiusY: radius }, &brush);
        }
    }
    pub fn line(&self, x1: f32, x2: f32, y: f32, c: D2D1_COLOR_F) {
        let a = self.place(R { left: x1, right: x2, top: y, bottom: y });
        let (x1, x2) = (a.left, a.right);
        unsafe {
            self.color(c);
            self.rt.DrawLine(Vector2 { X: x1, Y: y }, Vector2 { X: x2, Y: y }, &self.b, 1.0, None);
        }
    }
    pub fn clip(&self, a: Option<R>) {
        unsafe {
            match a {
                Some(a) => self.rt.PushAxisAlignedClip(&self.place(a), D2D1_ANTIALIAS_MODE_ALIASED),
                None => self.rt.PopAxisAlignedClip(),
            }
        }
    }
}
