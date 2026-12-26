//! Thin layer over Cairo and Pango, with the same calls as the Direct2D one on Windows.
use crate::{
    colors::Color,
    i18n::is_rtl,
    icons,
    x11::{self, Handle},
};
use cairo::{
    Context, Extend, Filter, Format, HintMetrics, HintStyle, ImageSurface, LinearGradient, Matrix, SurfacePattern,
};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, imageops::FilterType};
use pango::{Alignment, EllipsizeMode, FontDescription, Layout, SCALE, Weight, prelude::*};
use std::{
    cell::{Cell, RefCell},
    f64::consts::{FRAC_PI_2, PI, TAU},
    io::Cursor,
};

pub type Failure = Box<dyn std::error::Error>;
type Result<T> = std::result::Result<T, Failure>;

/// Rectangle in units of 1/96 inch.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct R {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}
pub fn r(x: f32, y: f32, l: f32, h: f32) -> R {
    R { left: x, top: y, right: x + l, bottom: y + h }
}
pub fn contains(a: &R, x: f32, y: f32) -> bool {
    x >= a.left && x < a.right && y >= a.top && y < a.bottom
}

pub struct Font {
    size: f64,
    weight: Weight,
    centered: bool,
    /// Shows icons, which are drawn by Lys. The size is then the one of their box.
    is_icon: bool,
}
const fn font(size: f64, weight: Weight, centered: bool) -> Font {
    Font { size, weight, centered, is_icon: false }
}
const fn glyph(size: f64) -> Font {
    Font { size, weight: Weight::Normal, centered: true, is_icon: true }
}
/// The first of these that is installed.
const FAMILIES: &str = "Inter,Adwaita Sans,Cantarell,Ubuntu,Noto Sans,sans-serif";

/// A decoded image. Copies share the same pixels.
#[derive(Clone)]
pub struct Picture(ImageSurface);
impl Picture {
    pub fn size(&self) -> (f32, f32) {
        (self.0.width() as f32, self.0.height() as f32)
    }
}

pub struct Painter {
    context: pango::Context,
    pub text: Font,
    pub bold: Font,
    pub small: Font,
    pub center: Font,
    pub letter: Font,
    pub icon: Font,
    pub tiny: Font,
}
impl Painter {
    pub fn new() -> Self {
        let context = pangocairo::FontMap::default().create_context();
        let mut o = cairo::FontOptions::new().expect("no memory");
        // The same text must take the same place at every scale.
        o.set_hint_metrics(HintMetrics::Off);
        o.set_hint_style(HintStyle::Slight);
        o.set_antialias(cairo::Antialias::Gray);
        pangocairo::functions::context_set_font_options(&context, Some(&o));
        let (normal, bold) = (Weight::Normal, Weight::Semibold);
        Painter {
            context,
            text: font(14.0, normal, false),
            bold: font(14.0, bold, false),
            small: font(13.0, normal, false),
            center: font(13.0, normal, true),
            letter: font(11.5, bold, true),
            icon: glyph(18.0),
            tiny: glyph(13.0),
        }
    }
    /// With `glass`, what is not painted lets the desktop through.
    pub fn canvas(&self, h: Handle, dpi: f32, glass: bool) -> Result<Canvas> {
        Ok(Canvas {
            picture: RefCell::new(surface(x11::size(h))?),
            context: self.context.clone(),
            h,
            scale: dpi as f64 / 96.0,
            opacity: Cell::new(1.0),
            zoom: Cell::new((1.0, 0.0, 0.0)),
            glass: glass && x11::is_see_through(h),
            fixed: Cell::new(false),
            grain: None.into(),
            shown: RefCell::default(),
        })
    }
    /// Follows the language. The icons are not words.
    pub fn follow_direction(&self) {
        self.context.set_base_dir(if is_rtl() { pango::Direction::Rtl } else { pango::Direction::Ltr });
    }
    pub fn measure(&self, s: &str, f: &Font) -> f32 {
        if f.is_icon {
            return f.size as f32;
        }
        let l = layout(&self.context, s, f);
        l.size().0 as f32 / SCALE as f32
    }
    /// Distance from the left end of a text to the caret before this byte.
    pub fn caret(&self, s: &str, f: &Font, at: usize) -> f32 {
        let (l, marks) = self.lay(s, f);
        l.cursor_pos((at + marks) as i32).0.x() as f32 / SCALE as f32
    }
    /// The byte of a text at this distance from its left end.
    pub fn place_in(&self, s: &str, f: &Font, x: f32) -> usize {
        let (l, marks) = self.lay(s, f);
        let (_, at, after) = l.xy_to_index((x * SCALE as f32) as i32, 0);
        let at = (at as usize).saturating_sub(marks).min(s.len());
        at + s[at..].chars().take(after as usize).map(char::len_utf8).sum::<usize>()
    }
    /// The text as it is painted, and the length of the mark before it.
    fn lay(&self, s: &str, f: &Font) -> (Layout, usize) {
        let shown = ordered(s);
        (layout(&self.context, &shown, f), if shown.len() > s.len() { "\u{202A}".len() } else { 0 })
    }
    /// Paints the logo, `s` being its width and height.
    pub fn logo(&self, t: &Canvas, x: f32, y: f32, s: f32, c: Color) {
        let x = t.place(r(x, y, s, s)).left;
        t.with(|cr| {
            t.color(cr, c);
            cr.translate(x as f64, y as f64);
            cr.scale(s as f64 / 512.0, s as f64 / 512.0);
            lily(cr);
            let _ = cr.fill();
        });
    }
    pub fn image(&self, _: &Canvas, data: &[u8]) -> Result<Picture> {
        picture(&decode(data)?)
    }
}

fn surface((w, h): (i32, i32)) -> Result<ImageSurface> {
    Ok(ImageSurface::create(Format::ARgb32, w.max(1), h.max(1))?)
}
fn layout(context: &pango::Context, s: &str, f: &Font) -> Layout {
    let l = Layout::new(context);
    let mut d = FontDescription::from_string(FAMILIES);
    d.set_absolute_size(f.size * SCALE as f64);
    d.set_weight(f.weight);
    l.set_font_description(Some(&d));
    l.set_single_paragraph_mode(true);
    l.set_auto_dir(false);
    l.set_text(s);
    l
}

/// Reads a picture, turned the right way: phones save their photos lying down, with a note about the side.
fn decode(data: &[u8]) -> Result<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(data)).with_guessed_format()?.into_decoder()?;
    let side = reader.orientation()?;
    let mut i = DynamicImage::from_decoder(reader)?;
    i.apply_orientation(side);
    Ok(i)
}
fn picture(i: &DynamicImage) -> Result<Picture> {
    let i = i.to_rgba8();
    let (w, h) = i.dimensions();
    let mut s = surface((w as i32, h as i32))?;
    let stride = s.stride() as usize;
    {
        let mut d = s.data()?;
        for (y, row) in i.rows().enumerate() {
            for (x, p) in row.enumerate() {
                let [r, g, b, a] = p.0;
                // Cairo wants colors that are already multiplied by their opacity.
                let k = |v: u8| ((v as u32 * a as u32 + 127) / 255) as u8;
                d[y * stride + x * 4..][..4].copy_from_slice(&[k(b), k(g), k(r), a]);
            }
        }
    }
    Ok(Picture(s))
}
fn write(i: &DynamicImage, format: ImageFormat) -> Result<Vec<u8>> {
    let mut v = Cursor::new(vec![]);
    i.write_to(&mut v, format)?;
    Ok(v.into_inner())
}
/// The same picture with a color where it was see-through, as a PNG file.
pub fn fill_behind(data: Vec<u8>, color: u32) -> Result<Vec<u8>> {
    let mut i = decode(&data)?.to_rgba8();
    if i.pixels().all(|p| p.0[3] == 255) {
        return Ok(data);
    }
    let [_, behind @ ..] = color.to_be_bytes();
    for p in i.pixels_mut() {
        let a = p.0[3] as u32;
        for (c, b) in p.0.iter_mut().zip(behind) {
            *c = ((*c as u32 * a + b as u32 * (255 - a) + 127) / 255) as u8;
        }
        p.0[3] = 255;
    }
    write(&i.into(), ImageFormat::Png)
}
/// Copy of a picture at this width, as a JPEG file.
pub fn shrink(data: &[u8], width: u32) -> Result<Vec<u8>> {
    let i = decode(data)?;
    let (w, h) = (i.width().max(1), i.height());
    let width = width.min(w);
    let height = (h as u64 * width as u64 / w as u64).max(1) as u32;
    let small = if width < w { i.resize_exact(width, height, FilterType::Triangle) } else { i };
    write(&small.to_rgb8().into(), ImageFormat::Jpeg)
}
/// Copies of an icon in these sizes, as PNG files, and the size it had.
pub fn icons(data: &[u8], sides: &[u32]) -> Result<(u32, Vec<Vec<u8>>)> {
    let i = decode(data)?;
    let copy = |s: &u32| write(&i.resize_exact(*s, *s, FilterType::CatmullRom).to_rgba8().into(), ImageFormat::Png);
    Ok((i.width().min(i.height()), sides.iter().map(copy).collect::<Result<_>>()?))
}
/// Size of a picture, and its pixels in the order blue, green, red, opacity.
pub fn pixels(data: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    let i = decode(data)?.to_rgba8();
    let (w, h) = i.dimensions();
    let mut v = i.into_raw();
    v.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    Ok((w, h, v))
}

/// Same shapes as `assets/lys.svg`, on a 512 px grid.
fn lily(cr: &Context) {
    const CENTER: [f64; 14] =
        [256.0, 40.0, 310.0, 120.0, 318.0, 232.0, 256.0, 344.0, 194.0, 232.0, 202.0, 120.0, 256.0, 40.0];
    const PETAL: [f64; 26] = [
        270.0, 388.0, 292.0, 318.0, 326.0, 290.0, 336.0, 222.0, 346.0, 150.0, 408.0, 120.0, 484.0, 152.0, 434.0, 170.0,
        424.0, 204.0, 414.0, 254.0, 398.0, 334.0, 340.0, 384.0, 270.0, 388.0,
    ];
    const STEM: [f64; 26] = [
        244.0, 400.0, 244.0, 400.0, 268.0, 400.0, 268.0, 400.0, 268.0, 400.0, 268.0, 460.0, 268.0, 460.0, 268.0, 476.0,
        244.0, 476.0, 244.0, 460.0, 244.0, 460.0, 244.0, 400.0, 244.0, 400.0,
    ];
    cr.new_path();
    for (p, mirrored) in [(&CENTER[..], false), (&PETAL, false), (&PETAL, true), (&STEM, false)] {
        let x = |v: f64| if mirrored { 512.0 - v } else { v };
        cr.move_to(x(p[0]), p[1]);
        for b in p[2..].chunks_exact(6) {
            cr.curve_to(x(b[0]), b[1], x(b[2]), b[3], x(b[4]), b[5]);
        }
        cr.close_path();
    }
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

/// The pictures of an icon, for the desktop.
pub fn window_icons(data: &[u8]) -> Result<Vec<ImageSurface>> {
    let i = decode(data)?;
    [32, 64, 128].into_iter().map(|side| Ok(picture(&i.resize_exact(side, side, FilterType::Lanczos3))?.0)).collect()
}

pub struct Canvas {
    picture: RefCell<ImageSurface>,
    context: pango::Context,
    h: Handle,
    scale: f64,
    opacity: Cell<f32>,
    /// Scale, then offset.
    zoom: Cell<(f32, f32, f32)>,
    glass: bool,
    /// What is painted now never turns around, such as a code.
    fixed: Cell<bool>,
    /// Made the first time a theme asks for it.
    grain: RefCell<Option<ImageSurface>>,
    /// The last picture that the window got, to send only what changed.
    shown: RefCell<Vec<u8>>,
}
thread_local! {
    /// The part of the window that can be painted, between two calls of `Canvas::clip`.
    static CLIP: Cell<Option<R>> = const { Cell::new(None) };
}
impl Canvas {
    fn width(&self) -> f32 {
        (self.picture.borrow().width() as f64 / self.scale) as f32
    }
    /// Runs `paint` in the units of the interface.
    fn with(&self, paint: impl FnOnce(&Context)) {
        let Ok(cr) = Context::new(&*self.picture.borrow()) else { return };
        cr.scale(self.scale, self.scale);
        if let Some(a) = CLIP.get() {
            cr.set_antialias(cairo::Antialias::None);
            cr.rectangle(a.left as f64, a.top as f64, (a.right - a.left) as f64, (a.bottom - a.top) as f64);
            cr.clip();
            cr.set_antialias(cairo::Antialias::Default);
        }
        let (k, x, y) = self.zoom.get();
        cr.translate(x as f64, y as f64);
        cr.scale(k as f64, k as f64);
        paint(&cr);
    }
    /// Everything is written for languages that go from left to right. Here it changes side for the others.
    fn place(&self, a: R) -> R {
        if !is_rtl() || self.fixed.get() {
            return a;
        }
        let width = self.width();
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
    }
    fn color(&self, cr: &Context, c: Color) {
        cr.set_source_rgba(c.r as f64, c.g as f64, c.b as f64, (c.a * self.opacity.get()) as f64);
    }
    /// Makes the picture again if the window has another size.
    pub fn fit(&self) {
        let (w, h) = x11::size(self.h);
        let same = {
            let p = self.picture.borrow();
            (p.width(), p.height()) == (w, h)
        };
        if !same {
            self.resize();
        }
    }
    pub fn resize(&self) {
        if let Ok(s) = surface(x11::size(self.h)) {
            *self.picture.borrow_mut() = s;
            self.shown.borrow_mut().clear();
        }
    }
    /// Fills everything with a color, whatever is already there.
    fn clear(&self, colors: &[Color]) {
        self.with(|cr| {
            cr.set_operator(cairo::Operator::Source);
            if let [c] = colors {
                cr.set_source_rgba(c.r as f64, c.g as f64, c.b as f64, c.a as f64);
            } else {
                let size = (self.width() as f64, self.picture.borrow().height() as f64 / self.scale);
                let g = LinearGradient::new(0.0, 0.0, size.0, size.1);
                for (i, c) in colors.iter().enumerate() {
                    let at = i as f64 / (colors.len() - 1) as f64;
                    g.add_color_stop_rgba(at, c.r as f64, c.g as f64, c.b as f64, c.a as f64);
                }
                let _ = cr.set_source(&g);
            }
            let _ = cr.paint();
        });
    }
    pub fn begin(&self, background: Color) {
        self.opacity(1.0);
        self.zoom.set((1.0, 0.0, 0.0));
        CLIP.set(None);
        self.clear(&[background]);
    }
    /// Paints a part of the window background, whatever is already there. `grain` goes from 0 to 1.
    pub fn ground(&self, a: R, colors: &[Color], grain: f32) {
        // The desktop gives the light, and the theme only tints it.
        let alpha = if self.glass { 0.82 } else { 1.0 };
        self.clip(Some(a));
        self.clear(&colors.iter().map(|c| Color { a: alpha, ..*c }).collect::<Vec<_>>());
        if grain > 0.0 {
            let mut dots = self.grain.borrow_mut();
            if dots.is_none() {
                *dots = make_grain().ok();
            }
            if let Some(dots) = &*dots {
                self.with(|cr| {
                    // One dot is one pixel of the screen.
                    cr.scale(1.0 / self.scale, 1.0 / self.scale);
                    let p = SurfacePattern::create(dots);
                    p.set_extend(Extend::Repeat);
                    p.set_filter(Filter::Nearest);
                    let _ = cr.set_source(&p);
                    let _ = cr.paint_with_alpha(grain.min(1.0) as f64 * 0.16);
                });
            }
        }
        self.clip(None);
    }
    /// Sends the picture to the window. Returns false when the canvas must be made again.
    pub fn end(&self) -> bool {
        let mut picture = self.picture.borrow_mut();
        if let Some(radius) = x11::corner(self.h).filter(|_| x11::is_see_through(self.h)) {
            round_off(&picture, radius);
        }
        let (w, h, stride) = (picture.width() as usize, picture.height() as usize, picture.stride() as usize);
        let Ok(now) = picture.data() else { return false };
        let mut shown = self.shown.borrow_mut();
        if x11::take_damage(self.h) || shown.len() != now.len() {
            shown.clear();
        }
        // The rows that changed, then the part of them that did.
        let differs = |y: usize| shown.is_empty() || shown[y * stride..][..w * 4] != now[y * stride..][..w * 4];
        let Some(top) = (0..h).find(|y| differs(*y)) else { return true };
        let bottom = (top..h).rev().find(|y| differs(*y)).unwrap_or(top) + 1;
        let (mut left, mut right) = (0, w);
        if !shown.is_empty() {
            let pixel = |v: &[u8], x: usize, y: usize| v[y * stride + x * 4..][..4] == now[y * stride + x * 4..][..4];
            left = (top..bottom).map(|y| (0..w).find(|x| !pixel(&shown, *x, y)).unwrap_or(w)).min().unwrap_or(0);
            right = (top..bottom).map(|y| (0..w).rfind(|x| !pixel(&shown, *x, y)).map_or(0, |x| x + 1)).max().unwrap();
        }
        x11::put(self.h, &now, stride, (left, top, right.max(left + 1), bottom));
        shown.clear();
        shown.extend_from_slice(&now);
        true
    }
    fn shape(cr: &Context, a: R, radius: f32) {
        let (x, y, w, h) = (a.left as f64, a.top as f64, (a.right - a.left) as f64, (a.bottom - a.top) as f64);
        let k = (radius as f64).min(w / 2.0).min(h / 2.0);
        cr.new_path();
        if k <= 0.0 {
            return cr.rectangle(x, y, w.max(0.0), h.max(0.0));
        }
        cr.arc(x + w - k, y + k, k, -FRAC_PI_2, 0.0);
        cr.arc(x + w - k, y + h - k, k, 0.0, FRAC_PI_2);
        cr.arc(x + k, y + h - k, k, FRAC_PI_2, PI);
        cr.arc(x + k, y + k, k, PI, PI + FRAC_PI_2);
        cr.close_path();
    }
    pub fn fill(&self, a: R, radius: f32, c: Color) {
        let a = self.place(a);
        if c.a > 0.0 && a.right > a.left && a.bottom > a.top {
            self.with(|cr| {
                self.color(cr, c);
                Self::shape(cr, a, radius);
                let _ = cr.fill();
            });
        }
    }
    pub fn outline(&self, a: R, radius: f32, width: f32, c: Color) {
        // The line is centered on the edge, so it moves in by half its width.
        let (d, a) = (width / 2.0, self.place(a));
        self.with(|cr| {
            self.color(cr, c);
            cr.set_line_width(width as f64);
            Self::shape(cr, R { left: a.left + d, top: a.top + d, right: a.right - d, bottom: a.bottom - d }, radius);
            let _ = cr.stroke();
        });
    }
    /// A line around the whole canvas, for the windows that contrast themes make as dark as what is under them.
    pub fn frame(&self, c: Color) {
        let height = (self.picture.borrow().height() as f64 / self.scale) as f32;
        self.outline(R { left: 0.0, top: 0.0, right: self.width(), bottom: height }, 8.0, 1.5, c);
    }
    /// Text turned around the middle of `a`, by a part of a full turn.
    pub fn turned(&self, t: &str, a: R, f: &Font, c: Color, part: f32) {
        let b = self.place(a);
        let (x, y) = (((b.left + b.right) / 2.0) as f64, ((b.top + b.bottom) / 2.0) as f64);
        self.with(|cr| {
            cr.translate(x, y);
            cr.rotate(part as f64 * TAU);
            cr.translate(-x, -y);
            self.write(cr, t, b, f, c);
        });
    }
    pub fn text(&self, s: &str, a: R, f: &Font, c: Color) {
        let a = self.place(a);
        if a.right > a.left && !s.is_empty() {
            self.with(|cr| self.write(cr, s, a, f, c));
        }
    }
    fn write(&self, cr: &Context, s: &str, a: R, f: &Font, c: Color) {
        let s = turned_glyph(s);
        self.color(cr, c);
        if f.is_icon && icons::has(s) {
            let k = f.size / 24.0;
            cr.translate(
                (a.left + a.right) as f64 / 2.0 - f.size / 2.0,
                (a.top + a.bottom) as f64 / 2.0 - f.size / 2.0,
            );
            cr.scale(k, k);
            cr.set_line_cap(cairo::LineCap::Round);
            cr.set_line_join(cairo::LineJoin::Round);
            cr.set_line_width(1.15 / k);
            cr.new_path();
            icons::trace(cr, s);
            if icons::is_filled(s) {
                let _ = cr.fill_preserve();
            }
            let _ = cr.stroke();
            return;
        }
        let l = layout(&self.context, &ordered(s), f);
        let width = a.right - a.left;
        l.set_width((width * SCALE as f32) as i32);
        l.set_ellipsize(EllipsizeMode::End);
        l.set_alignment(match f.centered {
            true => Alignment::Center,
            false if is_rtl() => Alignment::Right,
            false => Alignment::Left,
        });
        let height = l.size().1 as f32 / SCALE as f32;
        // Letters stand on a whole pixel. Cairo would cut them otherwise.
        let foot = l.baseline() as f64 / SCALE as f64;
        let y = (((a.top + (a.bottom - a.top - height) / 2.0) as f64 + foot) * self.scale).round() / self.scale - foot;
        cr.move_to(a.left as f64, y);
        pangocairo::functions::show_layout(cr, &l);
    }
    pub fn image(&self, b: &Picture, a: R, opacity: f32) {
        let a = self.place(a);
        let (w, h) = b.size();
        let k = ((a.right - a.left) / w.max(1.0), (a.bottom - a.top) / h.max(1.0));
        self.lay(b, a, 0.0, (k.0, k.1, a.left, a.top), opacity);
    }
    /// Covers a rectangle with a picture, whose edges are cut when the shapes differ.
    pub fn cover(&self, b: &Picture, a: R, radius: f32) {
        let a = self.place(a);
        let ((pw, ph), w, h) = (b.size(), a.right - a.left, a.bottom - a.top);
        let k = (w / pw.max(1.0)).max(h / ph.max(1.0));
        let (x, y) = (a.left + (w - pw * k) / 2.0, a.top + (h - ph * k) / 2.0);
        self.lay(b, a, radius, (k, k, x, y), 1.0);
    }
    fn lay(&self, b: &Picture, a: R, radius: f32, (kx, ky, x, y): (f32, f32, f32, f32), opacity: f32) {
        if kx <= 0.0 || ky <= 0.0 {
            return;
        }
        self.with(|cr| {
            Self::shape(cr, a, radius);
            cr.clip();
            let p = SurfacePattern::create(&b.0);
            p.set_filter(Filter::Good);
            p.set_extend(Extend::Pad);
            let (kx, ky) = (kx as f64, ky as f64);
            p.set_matrix(Matrix::new(1.0 / kx, 0.0, 0.0, 1.0 / ky, -x as f64 / kx, -y as f64 / ky));
            let _ = cr.set_source(&p);
            let _ = cr.paint_with_alpha((opacity * self.opacity.get()) as f64);
        });
    }
    pub fn line(&self, x1: f32, x2: f32, y: f32, c: Color) {
        let a = self.place(R { left: x1, right: x2, top: y, bottom: y });
        self.with(|cr| {
            self.color(cr, c);
            cr.set_line_width(1.0);
            cr.move_to(a.left as f64, y as f64);
            cr.line_to(a.right as f64, y as f64);
            let _ = cr.stroke();
        });
    }
    pub fn clip(&self, a: Option<R>) {
        CLIP.set(a.map(|a| self.place(a)));
    }
}
/// A square of random gray dots, repeated over the window.
fn make_grain() -> Result<ImageSurface> {
    const SIDE: usize = 128;
    let mut seed = 0x2545_f491_u32;
    let mut s = surface((SIDE as i32, SIDE as i32))?;
    for p in s.data()?.chunks_exact_mut(4) {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        // Either white or black, more or less transparent.
        let (a, white) = ((seed >> 8) as u8, seed & 1 == 1);
        let v = if white { a } else { 0 };
        p.copy_from_slice(&[v, v, v, a]);
    }
    Ok(s)
}
/// Makes the corners of a small window transparent.
fn round_off(picture: &ImageSurface, radius: f64) {
    let Ok(cr) = Context::new(picture) else { return };
    let all = r(0.0, 0.0, picture.width() as f32, picture.height() as f32);
    cr.push_group();
    cr.set_source_rgba(0.0, 0.0, 0.0, 1.0);
    Canvas::shape(&cr, all, radius as f32);
    let _ = cr.fill();
    if cr.pop_group_to_source().is_ok() {
        // Not before: the group would use it too and stay empty.
        cr.set_operator(cairo::Operator::DestIn);
        let _ = cr.paint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_what_is_see_through() {
        let mut i = image::RgbaImage::new(2, 1);
        i.put_pixel(1, 0, image::Rgba([0, 0, 0, 255]));
        let filled = fill_behind(write(&i.into(), ImageFormat::Png).unwrap(), 0xff10_2030).unwrap();
        assert_eq!(decode(&filled).unwrap().to_rgba8().into_raw(), [16, 32, 48, 255, 0, 0, 0, 255]);
    }
    #[test]
    fn rounds_only_the_corners() {
        let mut p = surface((40, 40)).unwrap();
        {
            let cr = Context::new(&p).unwrap();
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.paint().unwrap();
        }
        round_off(&p, 8.0);
        let stride = p.stride() as usize;
        let v = p.data().unwrap();
        assert_eq!((v[3], v[20 * stride + 20 * 4 + 3], v[20 * 4 + 3]), (0, 255, 255));
    }
    #[test]
    fn copies_pictures() {
        let png = include_bytes!("../../assets/lys.png");
        let (side, copies) = icons(png, &[16, 48]).unwrap();
        assert!(side >= 48 && copies.len() == 2);
        assert_eq!(pixels(&copies[1]).unwrap().2.len(), 48 * 48 * 4);
        let small = shrink(png, 32).unwrap();
        let (w, h, _) = pixels(&small).unwrap();
        assert_eq!((w, h), (32, 32));
        assert!(shrink(b"nothing", 32).is_err());
    }
}
