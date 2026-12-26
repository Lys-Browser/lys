//! The whole UI palette is derived from one hue and one intensity.
//! By default the window is almost neutral, and the pink of a lily only marks small details.
use crate::desktop;

/// Each part goes from 0 to 1.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

pub const DEFAULT_HUE: f32 = 2.0;
pub const DEFAULT_INTENSITY: f32 = 20.0;

#[derive(Clone, Copy)]
pub struct Theme {
    pub base: Color,
    /// Hovered items.
    pub surface: Color,
    /// Translucent fill of the fields and panels laid over the window.
    pub field: Color,
    pub raised: Color,
    pub ink: Color,
    pub muted: Color,
    /// Vivid color, for small details only.
    pub accent: Color,
    /// Warnings, the same whatever the hue.
    pub danger: Color,
}

/// Reads a color written like `#203040`.
pub fn parse(s: &str) -> Option<Color> {
    let v = u32::from_str_radix(s.strip_prefix('#').filter(|x| x.len() == 6)?, 16).ok()?;
    let part = |shift: u32| (v >> shift & 255) as f32 / 255.0;
    Some(Color { r: part(16), g: part(8), b: part(0), a: 1.0 })
}
/// Whether white text is easier to read than black text on this color.
pub fn is_dark(c: Color) -> bool {
    let light = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * light(c.r) + 0.7152 * light(c.g) + 0.0722 * light(c.b) < 0.18
}

fn oklch(l: f32, c: f32, h: f32) -> Color {
    let (a, b) = (c * h.to_radians().cos(), c * h.to_radians().sin());
    let l_ = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m_ = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s_ = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    let g = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        if x <= 0.003_130_8 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
    };
    Color {
        r: g(4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_94 * s_),
        g: g(-1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_4 * s_),
        b: g(-0.004_196_086 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_),
        a: 1.0,
    }
}

impl Theme {
    pub fn new(h: f32, intensity: f32, dark: bool) -> Self {
        let k = intensity / 100.0;
        let c = |l, c: f32| oklch(l, c * k, h);
        // Details keep their full color unless the user asks for a gray window.
        let accent = |l, c: f32| oklch(l, c * (intensity / DEFAULT_INTENSITY).min(1.0), h);
        if dark {
            Theme {
                base: c(0.215, 0.05),
                surface: c(0.28, 0.052),
                field: Color { a: 0.065, ..c(0.97, 0.02) },
                raised: c(0.345, 0.07),
                ink: c(0.95, 0.015),
                muted: c(0.74, 0.035),
                accent: accent(0.74, 0.15),
                danger: oklch(0.75, 0.13, 27.0),
            }
        } else {
            Theme {
                base: c(0.95, 0.04),
                surface: c(0.905, 0.05),
                field: Color { a: 0.75, ..c(0.995, 0.003) },
                raised: c(0.992, 0.004),
                ink: c(0.25, 0.05),
                muted: c(0.47, 0.055),
                accent: accent(0.56, 0.2),
                danger: oklch(0.5, 0.17, 27.0),
            }
        }
    }
}

/// Background of the window: one color, or a gradient from corner to corner.
pub fn ground(hue: f32, more: &[f32], intensity: f32, dark: bool) -> Vec<Color> {
    if more.is_empty() {
        return vec![Theme::new(hue, intensity, dark).base];
    }
    // Several colors must be told apart even in the quiet default theme.
    let k = intensity / 100.0;
    let color = |h: &f32| if dark { oklch(0.25, 0.035 + 0.045 * k, *h) } else { oklch(0.92, 0.03 + 0.035 * k, *h) };
    std::iter::once(&hue).chain(more).map(color).collect()
}

impl Theme {
    /// Private windows keep the same look whatever the theme, so they cannot be mistaken.
    pub fn private() -> Self {
        Theme::new(300.0, 75.0, true)
    }
}

/// Colors for the desktops that ask for more contrast. They do not say which ones, so these are those of Windows.
pub fn contrast_theme() -> Option<Theme> {
    let rgb = |r: f32, g: f32, b: f32| Color { r, g, b, a: 1.0 };
    let (black, white) = (rgb(0.0, 0.0, 0.0), rgb(1.0, 1.0, 1.0));
    let look = desktop::look();
    look.contrast.then(|| match look.dark || std::env::var_os("LYS_TEST_CONTRAST").is_some() {
        true => contrast(black, black, white, rgb(0.1, 0.92, 1.0)),
        false => contrast(white, white, black, rgb(0.0, 0.25, 0.75)),
    })
}
/// Surfaces keep the color of the window, and lines show what is selected.
fn contrast(base: Color, button: Color, ink: Color, accent: Color) -> Theme {
    Theme { base, surface: button, field: base, raised: button, ink, muted: ink, accent, danger: ink }
}
