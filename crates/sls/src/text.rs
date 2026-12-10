//! Fonts and text: sizes in pixels per em (as PIL's truetype size), drawing on the baseline,
//! fitting text into a width (smaller size, wrapping, ellipsis).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use ab_glyph::{point, Font as _, FontArc, PxScale, ScaleFont};
use image::RgbImage;

use crate::draw::Color;

/// OFL fonts built in, used by name.
pub(crate) const BUILTIN: [(&str, &[u8]); 15] = [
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
    // the fonts of the SwiftLink layouts and of the DAB SLS Generator look (`layouts`)
    ("poppins-regular", include_bytes!("../fonts/Poppins-Regular.ttf")),
    ("oswald-semibold", include_bytes!("../fonts/Oswald-SemiBold.ttf")),
    ("bebas-neue", include_bytes!("../fonts/BebasNeue-Regular.ttf")),
    ("roboto-condensed", include_bytes!("../fonts/RobotoCondensed-Regular.ttf")),
    ("roboto-condensed-semibold", include_bytes!("../fonts/RobotoCondensed-SemiBold.ttf")),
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
        self.draw_alpha(img, size, x, baseline, text, color, 1.0);
    }

    /// Ascent and descent (below the baseline, positive) at `size` px/em.
    pub fn metrics(&self, size: f32) -> (f32, f32) {
        let sf = self.0.as_scaled(self.scale(size));
        (sf.ascent(), -sf.descent())
    }

    /// The same with the colour laid on at `alpha` (0..1).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_alpha(&self, img: &mut RgbImage, size: f32, x: f32, baseline: f32, text: &str, color: Color, alpha: f32) {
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
                    let a = cov.min(1.0) * alpha;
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

    /// Greedy: as many pieces on a line as fit (a line breaks at spaces and after a slash).
    pub fn wrap(&self, size: f32, text: &str, max_w: f32) -> Vec<String> {
        let ps = pieces(text);
        let mut lines = Vec::new();
        let mut cur = String::new();
        for p in &ps {
            let cand = if cur.is_empty() { p.text.clone() } else { format!("{cur}{}{}", if p.space { " " } else { "" }, p.text) };
            if self.width(size, &cand) <= max_w || cur.is_empty() {
                cur = cand;
            } else {
                lines.push(std::mem::replace(&mut cur, p.text.clone()));
            }
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
        lines
    }

    /// The text on at most `max_lines` lines of `max_w`, as large as it fits (from `size` down to
    /// `min`). Lines break where the text parts by itself (after a slash or a comma, before "&",
    /// "feat.", "x", "(" or a dash): "EMPIRE OF THE SUN/" over "THE SHAPESHIFTERS", not "SUN/THE"
    /// torn apart, even when that takes a few pixels of size; else as evenly as fits. At the
    /// smallest size what is left over is cut with an ellipsis. Returns (lines, size).
    pub fn fit_lines(&self, text: &str, max_w: f32, size: u32, min: u32, max_lines: usize) -> (Vec<String>, f32) {
        let ps = pieces(text);
        if !ps.is_empty() && ps.len() <= MAX_PIECES && max_lines <= MAX_LINES {
            let parts = ps.iter().skip(1).any(|p| p.parts);
            let ways = cuts(ps.len(), max_lines.max(1));
            // (value, lines, widest, the lines, size): the larger value wins, then fewer lines, then the even ones
            let mut best: Option<(f32, usize, f32, Vec<String>, f32)> = None;
            for s in (min..=size).rev() {
                let s = s as f32;
                for way in &ways {
                    let lines = lines_of(&ps, way);
                    let widths: Vec<f32> = lines.iter().map(|l| self.width(s, l)).collect();
                    if widths.iter().any(|&w| w > max_w) {
                        continue;
                    }
                    let torn = if parts { way.iter().filter(|&&c| !ps[c].parts).count() } else { 0 };
                    let value = s - TORN_PX * torn as f32;
                    let widest = widths.iter().cloned().fold(0.0, f32::max);
                    let better = match &best {
                        None => true,
                        Some((v, n, w, _, _)) => value > *v || (value == *v && (lines.len() < *n || (lines.len() == *n && widest < *w))),
                    };
                    if better {
                        best = Some((value, lines.len(), widest, lines, s));
                    }
                }
            }
            if let Some((_, _, _, lines, s)) = best {
                return (lines, s);
            }
        } else {
            for s in (min..=size).rev() {
                let s = s as f32;
                let lines = self.wrap(s, text, max_w);
                if lines.len() <= max_lines && lines.iter().all(|l| self.width(s, l) <= max_w) {
                    return (lines, s);
                }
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

/// A piece of text a line may break after, and how it joins the one before.
#[derive(Debug, Clone, PartialEq)]
struct Piece {
    text: String,
    /// a space before it (else it follows a slash at once)
    space: bool,
    /// a line breaking before it parts the text where it parts by itself (artists, a remix)
    parts: bool,
}

/// Pieces: the words, a word with a slash in two ("SUN/" "THE").
fn pieces(text: &str) -> Vec<Piece> {
    const JOINERS: [&str; 13] = ["&", "+", "/", "x", "feat", "feat.", "ft", "ft.", "featuring", "vs", "vs.", "-", "–"];
    let mut out: Vec<Piece> = Vec::new();
    for word in text.split_whitespace() {
        let joiner = JOINERS.contains(&word.to_lowercase().as_str()) || word.starts_with('(');
        let after_comma = out.last().is_some_and(|p| p.text.ends_with(',') || p.text.ends_with('/'));
        let mut first = true;
        let mut rest = word;
        while !rest.is_empty() {
            // after a slash, unless it is inside a short name ("AC/DC")
            let cut = rest.char_indices().find(|&(i, c)| c == '/' && i + 1 < rest.len()).map(|(i, _)| i + 1);
            let (head, tail) = match cut {
                Some(i) => rest.split_at(i),
                None => (rest, ""),
            };
            let after_slash = !first && out.last().is_some_and(|p| p.text.trim_end_matches('/').chars().count() >= 3 && tail.chars().count() + head.chars().count() >= 3);
            let space = first && !out.is_empty();
            out.push(Piece { text: head.to_string(), space, parts: (first && (joiner || after_comma)) || after_slash });
            first = false;
            rest = tail;
        }
    }
    out
}

/// More pieces or lines than this: the greedy wrap (the ways to break would grow too many).
const MAX_PIECES: usize = 24;
const MAX_LINES: usize = 3;
/// What a line break inside a part costs, in pixels of size.
const TORN_PX: f32 = 3.0;

/// Every way to break `n` pieces into 1..=max_lines lines: the pieces each new line starts with.
fn cuts(n: usize, max_lines: usize) -> Vec<Vec<usize>> {
    fn go(from: usize, n: usize, left: usize, cur: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        out.push(cur.clone());
        if left == 0 {
            return;
        }
        for c in from + 1..n {
            cur.push(c);
            go(c, n, left - 1, cur, out);
            cur.pop();
        }
    }
    let mut out = Vec::new();
    go(0, n, max_lines.saturating_sub(1), &mut Vec::new(), &mut out);
    out
}

/// The lines of one way to break.
fn lines_of(ps: &[Piece], way: &[usize]) -> Vec<String> {
    let mut lines = Vec::with_capacity(way.len() + 1);
    let mut from = 0;
    for &to in way.iter().chain(std::iter::once(&ps.len())) {
        let mut l = String::new();
        for (i, p) in ps[from..to].iter().enumerate() {
            if i > 0 && p.space {
                l.push(' ');
            }
            l.push_str(&p.text);
        }
        lines.push(l);
        from = to;
    }
    lines
}

pub type SharedFont = Arc<Font>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_break_where_the_text_parts() {
        let f = Font::get("montserrat-extrabold");
        // artists joined by a slash: the second one on its own line, not torn after "SUN/THE"
        let (lines, size) = f.fit_lines("EMPIRE OF THE SUN/THE SHAPESHIFTERS", 176.0, 20, 14, 2);
        assert_eq!(lines, ["EMPIRE OF THE SUN/", "THE SHAPESHIFTERS"], "at {size}");
        // a remix in brackets goes down whole when the line has to break
        let (lines, _) = f.fit_lines("Reach for the Stars (Radio Edit)", 176.0, 13, 11, 2);
        assert_eq!(lines, ["Reach for the Stars", "(Radio Edit)"]);
        // what fits on one line stays on one, as large as it was
        assert_eq!(f.fit_lines("BODYHEAT", 176.0, 20, 14, 2), (vec!["BODYHEAT".to_string()], 20.0));
        // a short name with a slash stays whole
        assert_eq!(pieces("AC/DC").iter().filter(|p| p.parts).count(), 0);
        // too long for the lines: cut with an ellipsis at the smallest size
        let (lines, size) = f.fit_lines(&"VERY LONG NAME ".repeat(12), 176.0, 20, 14, 2);
        assert_eq!((lines.len(), size), (2, 14.0));
        assert!(lines[1].ends_with('…'));
    }
}
