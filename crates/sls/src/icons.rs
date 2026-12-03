//! Small pictograms for notice slides (a message, a phone, social networks, the web, mail), drawn
//! from simple shapes so they stay sharp at any size.

use image::{GrayImage, Luma, RgbImage};

use crate::draw::{self, Color};

/// Names a notice may give its icon.
pub const ICONS: [&str; 6] = ["sms", "phone", "facebook", "instagram", "web", "mail"];

fn rrect(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> bool {
    if px < x0 || px > x1 || py < y0 || py > y1 {
        return false;
    }
    let cx = px.clamp(x0 + r, x1 - r);
    let cy = py.clamp(y0 + r, y1 - r);
    (px - cx).powi(2) + (py - cy).powi(2) <= r * r
}

fn disc(px: f32, py: f32, cx: f32, cy: f32, r: f32) -> bool {
    (px - cx).powi(2) + (py - cy).powi(2) <= r * r
}

fn ring(px: f32, py: f32, cx: f32, cy: f32, r: f32, width: f32) -> bool {
    let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
    d <= r && d >= r - width
}

/// Within `half` of the line from a to b.
fn stroke(px: f32, py: f32, a: (f32, f32), b: (f32, f32), half: f32) -> bool {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((px - a.0) * dx + (py - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    (px - a.0 - t * dx).powi(2) + (py - a.1 - t * dy).powi(2) <= half * half
}

fn triangle(px: f32, py: f32, a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> bool {
    let side = |p: (f32, f32), q: (f32, f32)| (px - q.0) * (p.1 - q.1) - (p.0 - q.0) * (py - q.1);
    let (d1, d2, d3) = (side(a, b), side(b, c), side(c, a));
    !((d1 < 0.0 || d2 < 0.0 || d3 < 0.0) && (d1 > 0.0 || d2 > 0.0 || d3 > 0.0))
}

/// The shape of an icon in a box of side 1.
fn inside(kind: &str, x: f32, y: f32) -> bool {
    match kind {
        "sms" => {
            let dots = [0.28, 0.5, 0.72].iter().any(|cx| disc(x, y, *cx, 0.41, 0.068));
            (rrect(x, y, 0.02, 0.08, 0.98, 0.74, 0.2) || triangle(x, y, (0.2, 0.7), (0.2, 0.97), (0.5, 0.7))) && !dots
        }
        "phone" => rrect(x, y, 0.23, 0.0, 0.77, 1.0, 0.13) && !rrect(x, y, 0.31, 0.13, 0.69, 0.78, 0.03) && !disc(x, y, 0.5, 0.89, 0.045),
        "facebook" => {
            let stem = rrect(x, y, 0.44, 0.36, 0.575, 1.0, 0.0);
            let hook = ring(x, y, 0.63, 0.365, 0.19, 0.135) && x <= 0.63 && y <= 0.365;
            let tip = rrect(x, y, 0.63, 0.175, 0.72, 0.31, 0.0);
            let bar = rrect(x, y, 0.32, 0.47, 0.70, 0.59, 0.0);
            disc(x, y, 0.5, 0.5, 0.5) && !(stem || hook || tip || bar)
        }
        "instagram" => (rrect(x, y, 0.04, 0.04, 0.96, 0.96, 0.26) && !rrect(x, y, 0.14, 0.14, 0.86, 0.86, 0.17)) || ring(x, y, 0.5, 0.5, 0.25, 0.1) || disc(x, y, 0.74, 0.26, 0.06),
        "web" => {
            let across = rrect(x, y, 0.05, 0.455, 0.95, 0.545, 0.0);
            // the meridian: an upright ellipse, drawn as a ring squeezed sideways
            let meridian = ring((x - 0.5) * 2.2 + 0.5, y, 0.5, 0.5, 0.47, 0.2);
            ring(x, y, 0.5, 0.5, 0.48, 0.09) || (disc(x, y, 0.5, 0.5, 0.45) && (across || meridian))
        }
        "mail" => {
            let edge = rrect(x, y, 0.02, 0.16, 0.98, 0.84, 0.1) && !rrect(x, y, 0.11, 0.25, 0.89, 0.75, 0.03);
            let flap = stroke(x, y, (0.08, 0.24), (0.5, 0.56), 0.045) || stroke(x, y, (0.92, 0.24), (0.5, 0.56), 0.045);
            edge || (rrect(x, y, 0.02, 0.16, 0.98, 0.84, 0.1) && flap)
        }
        _ => false,
    }
}

/// Draws the icon `kind` into the square at (x, y) of side `size`; false for a name not known.
pub fn icon(img: &mut RgbImage, kind: &str, x: i32, y: i32, size: u32, color: Color) -> bool {
    let Some(mask) = mask(kind, size) else { return false };
    draw::fill_masked(img, color, &mask, x, y, 1.0);
    true
}

/// The shape of the icon `kind` in a square of side `size` (255: inside); None for a name not known.
pub fn mask(kind: &str, size: u32) -> Option<GrayImage> {
    if !ICONS.contains(&kind) || size == 0 {
        return None;
    }
    let mut mask = GrayImage::new(size, size);
    let s = size as f32;
    for (px, py, p) in mask.enumerate_pixels_mut() {
        // sixteen samples a pixel for smooth edges
        let mut hit = 0u32;
        for sy in 0..4 {
            for sx in 0..4 {
                if inside(kind, (px as f32 + (sx as f32 + 0.5) / 4.0) / s, (py as f32 + (sy as f32 + 0.5) / 4.0) / s) {
                    hit += 1;
                }
            }
        }
        *p = Luma([(hit * 255 / 16) as u8]);
    }
    Some(mask)
}
