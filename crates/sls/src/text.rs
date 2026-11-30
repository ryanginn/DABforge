//! Fonts and text: sizes in pixels per em (as PIL's truetype size), drawing on the baseline,
//! fitting text into a width (smaller size, wrapping, ellipsis).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use ab_glyph::{point, Font as _, FontArc, PxScale, ScaleFont};
use image::RgbImage;

use crate::draw::Color;

/// OFL fonts built in, used by name.
const BUILTIN: [(&str, &[u8]); 10] = [
    ("montserrat-extrabold", include_bytes!("../fonts/Montserrat-ExtraBold.ttf")),
    ("montserrat-medium", include_bytes!("../fonts/Montserrat-Medium.ttf")),
    ("anton", include_bytes!("../fonts/Anton-Regular.ttf")),
    ("jost-extrabold", include_bytes!("../fonts/Jost-ExtraBold.ttf")),
    ("oswald-bold", include_bytes!("../fonts/Oswald-Bold.ttf")),
    ("oswald-medium", include_bytes!("../fonts/Oswald-Medium.ttf")),
    ("poppins-bold", include_bytes!("../fonts/Poppins-Bold.ttf")),
    ("poppins-medium", include_bytes!("../fonts/Poppins-Medium.ttf")),
    ("playfair-extrabold", include_bytes!("../fonts/PlayfairDisplay-ExtraBold.ttf")),
    ("playfair-medium", include_bytes!("../fonts/PlayfairDisplay-Medium.ttf")),
];

/// Fonts that go together: (id, name, the font of the name, the font of the title).
pub const PAIRS: [(&str, &str, &str, &str); 6] = [
    ("modern", "Modern", "montserrat-extrabold", "montserrat-medium"),
    ("poster", "Poster", "anton", "montserrat-medium"),
    ("geometric", "Geometric", "jost-extrabold", "montserrat-medium"),
    ("condensed", "Condensed", "oswald-bold", "oswald-medium"),
    ("friendly", "Friendly", "poppins-bold", "poppins-medium"),
    ("elegant", "Elegant", "playfair-extrabold", "playfair-medium"),
];

#[derive(Clone)]
pub struct Font(FontArc);

fn cache() -> &'static Mutex<HashMap<String, Font>> {
    static C: OnceLock<Mutex<HashMap<String, Font>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

impl Font {
    /// A built-in font by name, or a TTF/OTF file; unknown names and unreadable files fall back to
    /// Montserrat ExtraBold.
    pub fn get(name: &str) -> Font {
        if let Some(f) = cache().lock().unwrap().get(name) {
            return f.clone();
        }
        let key = name.to_ascii_lowercase();
        let font = BUILTIN
            .iter()
            .find(|(n, _)| *n == key)
            .and_then(|(_, b)| FontArc::try_from_slice(b).ok())
            .or_else(|| std::fs::read(name).ok().and_then(|v| FontArc::try_from_vec(v).ok()))
            .map(Font)
            .unwrap_or_else(|| Font(FontArc::try_from_slice(BUILTIN[0].1).expect("built-in font")));
        cache().lock().unwrap().insert(name.to_string(), font.clone());
        font
    }

    fn scale(&self, size: f32) -> PxScale {
        let upem = self.0.units_per_em().unwrap_or(1000.0);
        PxScale::from(size * self.0.height_unscaled() / upem)
    }

    /// Advance width of `text` at `size` px/em.
    pub fn width(&self, size: f32, text: &str) -> f32 {
        let sf = self.0.as_scaled(self.scale(size));
        let mut w = 0.0;
        let mut prev = None;
        for c in text.chars() {
            let id = sf.glyph_id(c);
            if let Some(p) = prev {
                w += sf.kern(p, id);
            }
            w += sf.h_advance(id);
            prev = Some(id);
        }
        w
    }

    /// Draw with the left end of the baseline at (x, baseline).
    pub fn draw(&self, img: &mut RgbImage, size: f32, x: f32, baseline: f32, text: &str, color: Color) {
        let scale = self.scale(size);
        let sf = self.0.as_scaled(scale);
        let mut pen = x;
        let mut prev = None;
        let (w, h) = (img.width() as i32, img.height() as i32);
        for c in text.chars() {
            let id = sf.glyph_id(c);
            if let Some(p) = prev {
                pen += sf.kern(p, id);
            }
            let g = id.with_scale_and_position(scale, point(pen, baseline));
            if let Some(o) = self.0.outline_glyph(g) {
                let b = o.px_bounds();
                o.draw(|gx, gy, cov| {
                    let (px, py) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                    if px < 0 || py < 0 || px >= w || py >= h || cov <= 0.0 {
                        return;
                    }
                    let a = cov.min(1.0);
                    let p = img.get_pixel_mut(px as u32, py as u32);
                    for i in 0..3 {
                        p.0[i] = (f32::from(p.0[i]) * (1.0 - a) + f32::from(color[i]) * a).round() as u8;
                    }
                });
            }
            pen += sf.h_advance(id);
            prev = Some(id);
        }
    }

    /// Centred on x.
    pub fn draw_centered(&self, img: &mut RgbImage, size: f32, x: f32, baseline: f32, text: &str, color: Color) {
        let w = self.width(size, text);
        self.draw(img, size, x - w / 2.0, baseline, text, color);
    }

    /// Letter-spaced (labels in caps).
    pub fn spaced_width(&self, size: f32, text: &str, spacing: f32) -> f32 {
        text.chars().map(|c| self.width(size, &c.to_string())).sum::<f32>() + spacing * (text.chars().count().max(1) - 1) as f32
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_spaced(&self, img: &mut RgbImage, size: f32, x: f32, baseline: f32, text: &str, color: Color, spacing: f32) {
        let mut x = x;
        for c in text.chars() {
            let s = c.to_string();
            self.draw(img, size, x, baseline, &s, color);
            x += self.width(size, &s) + spacing;
        }
    }

    pub fn ellipsize(&self, size: f32, text: &str, max_w: f32) -> String {
        if self.width(size, text) <= max_w {
            return text.to_string();
        }
        let mut chars: Vec<char> = text.chars().collect();
        while !chars.is_empty() && self.width(size, &(chars.iter().collect::<String>() + "…")) > max_w {
            chars.pop();
        }
        chars.iter().collect::<String>().trim_end().to_string() + "…"
    }

    pub fn wrap(&self, size: f32, text: &str, max_w: f32) -> Vec<String> {
        let mut lines = Vec::new();
        let mut cur = String::new();
        for word in text.split_whitespace() {
            let cand = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
            if self.width(size, &cand) <= max_w || cur.is_empty() {
                cur = cand;
            } else {
                lines.push(std::mem::replace(&mut cur, word.to_string()));
            }
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
        lines
    }

    /// Largest size (from `size` down to `min`) at which the text fits `max_lines` lines of `max_w`;
    /// at the smallest size the rest is cut with an ellipsis. Returns (lines, size).
    pub fn fit_lines(&self, text: &str, max_w: f32, size: u32, min: u32, max_lines: usize) -> (Vec<String>, f32) {
        for s in (min..=size).rev() {
            let s = s as f32;
            let lines = self.wrap(s, text, max_w);
            if lines.len() <= max_lines && lines.iter().all(|l| self.width(s, l) <= max_w) {
                return (lines, s);
            }
        }
        let s = min as f32;
        let lines = self.wrap(s, text, max_w);
        let keep = max_lines.saturating_sub(1).min(lines.len());
        let mut out: Vec<String> = lines[..keep].iter().map(|l| self.ellipsize(s, l, max_w)).collect();
        if lines.len() > keep {
            out.push(self.ellipsize(s, &lines[keep..].join(" "), max_w));
        }
        (out, s)
    }
}

pub type SharedFont = Arc<Font>;
