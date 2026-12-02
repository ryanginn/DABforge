//! Raster helpers on RGB images: cover crops, masks with smooth edges, shadows, blending, colours.

use image::imageops::{self, FilterType};
use image::{GrayImage, Luma, Rgb, RgbImage, RgbaImage};

pub type Color = [u8; 3];

/// Fill w x h without distortion (centre crop).
pub fn crop_to(img: &RgbImage, w: u32, h: u32) -> RgbImage {
    let scale = (w as f32 / img.width() as f32).max(h as f32 / img.height() as f32);
    let nw = ((img.width() as f32 * scale).round() as u32).max(w);
    let nh = ((img.height() as f32 * scale).round() as u32).max(h);
    let r = imageops::resize(img, nw, nh, FilterType::Lanczos3);
    imageops::crop_imm(&r, (nw - w) / 2, (nh - h) / 2, w, h).to_image()
}

pub fn blur(img: &RgbImage, sigma: f32) -> RgbImage {
    imageops::blur(img, sigma)
}

/// Multiply every channel (PIL ImageEnhance.Brightness).
pub fn brightness(img: &mut RgbImage, f: f32) {
    for p in img.pixels_mut() {
        for c in p.0.iter_mut() {
            *c = (f32::from(*c) * f).round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// Saturation (PIL ImageEnhance.Color): away from / towards the grey of each pixel.
pub fn saturation(img: &mut RgbImage, f: f32) {
    for p in img.pixels_mut() {
        let [r, g, b] = p.0.map(f32::from);
        let grey = 0.299 * r + 0.587 * g + 0.114 * b;
        p.0 = [r, g, b].map(|c| (grey + (c - grey) * f).round().clamp(0.0, 255.0) as u8);
    }
}

/// Coverage of a shape sampled 4x4 per pixel (smooth edges like drawing 4x larger and scaling down).
fn coverage(w: u32, h: u32, inside: impl Fn(f32, f32) -> bool) -> GrayImage {
    let mut m = GrayImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let mut n = 0u32;
            for j in 0..4 {
                for i in 0..4 {
                    if inside(x as f32 + (i as f32 + 0.5) / 4.0, y as f32 + (j as f32 + 0.5) / 4.0) {
                        n += 1;
                    }
                }
            }
            m.put_pixel(x, y, Luma([(n * 255 / 16) as u8]));
        }
    }
    m
}

fn in_rounded(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> bool {
    if x < x0 || x > x1 || y < y0 || y > y1 {
        return false;
    }
    let dx = (x0 + r - x).max(x - (x1 - r)).max(0.0);
    let dy = (y0 + r - y).max(y - (y1 - r)).max(0.0);
    dx * dx + dy * dy <= r * r
}

pub fn rounded_mask(w: u32, h: u32, r: f32) -> GrayImage {
    coverage(w, h, |x, y| in_rounded(x, y, 0.0, 0.0, w as f32, h as f32, r))
}

/// Full-size mask with a rounded rectangle (x0, y0)-(x1, y1) at `value`.
pub fn rounded_rect_layer(w: u32, h: u32, rect: (f32, f32, f32, f32), r: f32, value: u8) -> GrayImage {
    let (x0, y0, x1, y1) = rect;
    let mut m = coverage(w, h, |x, y| in_rounded(x, y, x0, y0, x1, y1, r));
    for p in m.pixels_mut() {
        p.0[0] = (u32::from(p.0[0]) * u32::from(value) / 255) as u8;
    }
    m
}

/// Ellipse in the box (x0, y0)-(x1, y1) on a w x h mask.
pub fn ellipse_mask(w: u32, h: u32, rect: (f32, f32, f32, f32)) -> GrayImage {
    let (x0, y0, x1, y1) = rect;
    let (cx, cy, rx, ry) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0, (x1 - x0) / 2.0, (y1 - y0) / 2.0);
    coverage(w, h, |x, y| {
        let (dx, dy) = ((x - cx) / rx, (y - cy) / ry);
        dx * dx + dy * dy <= 1.0
    })
}

/// Paint `color` through `mask` placed at (ox, oy), scaled by `strength`.
pub fn fill_masked(img: &mut RgbImage, color: Color, mask: &GrayImage, ox: i32, oy: i32, strength: f32) {
    for (mx, my, m) in mask.enumerate_pixels() {
        let (x, y) = (ox + mx as i32, oy + my as i32);
        if x < 0 || y < 0 || x >= img.width() as i32 || y >= img.height() as i32 {
            continue;
        }
        let a = f32::from(m.0[0]) / 255.0 * strength;
        if a <= 0.0 {
            continue;
        }
        let p = img.get_pixel_mut(x as u32, y as u32);
        for i in 0..3 {
            p.0[i] = (f32::from(p.0[i]) * (1.0 - a) + f32::from(color[i]) * a).round() as u8;
        }
    }
}

/// The mean colour of the w x h box at (x, y), the part of it on the image.
pub fn mean_color(img: &RgbImage, x: i32, y: i32, w: u32, h: u32) -> Color {
    let (mut sum, mut n) = ([0u64; 3], 0u64);
    for py in y.max(0)..(y + h as i32).min(img.height() as i32) {
        for px in x.max(0)..(x + w as i32).min(img.width() as i32) {
            let p = img.get_pixel(px as u32, py as u32);
            for i in 0..3 {
                sum[i] += u64::from(p.0[i]);
            }
            n += 1;
        }
    }
    if n == 0 {
        return [0, 0, 0];
    }
    sum.map(|s| (s / n) as u8)
}

/// What stands in for a cover a song has not got: a tile a shade off the picture under it, with a
/// record on it whose label is `accent`.
pub fn record_tile(img: &mut RgbImage, x: i32, y: i32, w: u32, h: u32, radius: f32, accent: Color) {
    let under = mean_color(img, x, y, w, h);
    let light = 0.299 * f32::from(under[0]) + 0.587 * f32::from(under[1]) + 0.114 * f32::from(under[2]) > 140.0;
    let toward: Color = if light { [0, 0, 0] } else { [255, 255, 255] };
    let tile: Color = std::array::from_fn(|i| (f32::from(under[i]) * 0.88 + f32::from(toward[i]) * 0.12).round() as u8);
    fill_masked(img, tile, &rounded_mask(w, h, radius), x, y, 1.0);
    let (cx, cy, r) = (w as f32 / 2.0, h as f32 / 2.0, w.min(h) as f32 * 0.4);
    let dist = move |px: f32, py: f32| ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
    let groove = (r * 0.012).max(0.45);
    let parts: [(GrayImage, Color); 4] = [
        (coverage(w, h, |px, py| dist(px, py) <= r), [17, 17, 21]),
        (coverage(w, h, |px, py| [0.56, 0.7, 0.84].iter().any(|g| (dist(px, py) - r * g).abs() <= groove)), [46, 46, 54]),
        (coverage(w, h, |px, py| dist(px, py) <= r * 0.36), accent),
        (coverage(w, h, |px, py| dist(px, py) <= (r * 0.05).max(1.2)), tile),
    ];
    for (mask, c) in &parts {
        fill_masked(img, *c, mask, x, y, 1.0);
    }
}

pub fn fill_rect(img: &mut RgbImage, x0: i32, y0: i32, x1: i32, y1: i32, color: Color) {
    for y in y0.max(0)..=y1.min(img.height() as i32 - 1) {
        for x in x0.max(0)..=x1.min(img.width() as i32 - 1) {
            img.put_pixel(x as u32, y as u32, Rgb(color));
        }
    }
}

/// Paste `src` at (x, y) through `mask` (same size as src).
pub fn paste_masked(img: &mut RgbImage, src: &RgbImage, x: i32, y: i32, mask: &GrayImage) {
    for (sx, sy, p) in src.enumerate_pixels() {
        let (tx, ty) = (x + sx as i32, y + sy as i32);
        if tx < 0 || ty < 0 || tx >= img.width() as i32 || ty >= img.height() as i32 {
            continue;
        }
        let a = f32::from(mask.get_pixel(sx, sy).0[0]) / 255.0;
        let d = img.get_pixel_mut(tx as u32, ty as u32);
        for i in 0..3 {
            d.0[i] = (f32::from(d.0[i]) * (1.0 - a) + f32::from(p.0[i]) * a).round() as u8;
        }
    }
}

/// Paste an image with alpha at (x, y).
pub fn paste_rgba(img: &mut RgbImage, src: &RgbaImage, x: i32, y: i32) {
    for (sx, sy, p) in src.enumerate_pixels() {
        let (tx, ty) = (x + sx as i32, y + sy as i32);
        if tx < 0 || ty < 0 || tx >= img.width() as i32 || ty >= img.height() as i32 {
            continue;
        }
        let a = f32::from(p.0[3]) / 255.0;
        let d = img.get_pixel_mut(tx as u32, ty as u32);
        for i in 0..3 {
            d.0[i] = (f32::from(d.0[i]) * (1.0 - a) + f32::from(p.0[i]) * a).round() as u8;
        }
    }
}

pub fn drop_shadow(img: &mut RgbImage, mask: &GrayImage, x: i32, y: i32, blur_px: f32, dy: i32, strength: f32) {
    let mut sh = GrayImage::new(img.width(), img.height());
    for (mx, my, m) in mask.enumerate_pixels() {
        let (tx, ty) = (x + mx as i32, y + dy + my as i32);
        if tx >= 0 && ty >= 0 && tx < sh.width() as i32 && ty < sh.height() as i32 {
            sh.put_pixel(tx as u32, ty as u32, *m);
        }
    }
    let sh = imageops::blur(&sh, blur_px);
    fill_masked(img, [0, 0, 0], &sh, 0, 0, strength);
}

/// The image as a square tile with rounded corners and a soft shadow; `border` > 0: a thin light ring.
#[allow(clippy::too_many_arguments)]
pub fn paste_tile(img: &mut RgbImage, src: &RgbImage, x: i32, y: i32, size: u32, radius: f32, shadow: bool, border: u8) {
    let tile = crop_to(src, size, size);
    let mask = rounded_mask(size, size, radius);
    if shadow {
        drop_shadow(img, &mask, x, y, 5.0, 3, 0.75);
    }
    paste_masked(img, &tile, x, y, &mask);
    if border > 0 {
        let s = size as f32;
        let ring = coverage(size, size, |px, py| in_rounded(px, py, 0.0, 0.0, s, s, radius) && !in_rounded(px, py, 1.0, 1.0, s - 1.0, s - 1.0, (radius - 1.0).max(0.0)));
        fill_masked(img, [255, 255, 255], &ring, x, y, f32::from(border) / 255.0);
    }
}

/// Logo cropped to its visible part and scaled into max_w x max_h.
pub fn fit_logo(logo: &RgbaImage, max_w: u32, max_h: u32) -> RgbaImage {
    let cropped = crop_alpha(logo);
    let s = (max_w as f32 / cropped.width() as f32).min(max_h as f32 / cropped.height() as f32);
    let (w, h) = (((cropped.width() as f32 * s).round() as u32).max(1), ((cropped.height() as f32 * s).round() as u32).max(1));
    imageops::resize(&cropped, w, h, FilterType::Lanczos3)
}

/// The visible (non-transparent) part of an image.
pub fn crop_alpha(logo: &RgbaImage) -> RgbaImage {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, p) in logo.enumerate_pixels() {
        if p.0[3] > 0 {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    if x0 > x1 {
        logo.clone()
    } else {
        imageops::crop_imm(logo, x0, y0, x1 - x0 + 1, y1 - y0 + 1).to_image()
    }
}

/// c1 at the top to c2 at the bottom.
pub fn vertical_gradient(w: u32, h: u32, c1: Color, c2: Color) -> RgbImage {
    RgbImage::from_fn(w, h, |_, y| {
        let t = y as f32 / (h.max(2) - 1) as f32;
        Rgb([0, 1, 2].map(|i| (f32::from(c1[i]) * (1.0 - t) + f32::from(c2[i]) * t).round() as u8))
    })
}

pub fn rgb_to_hsv(c: Color) -> (f32, f32, f32) {
    let [r, g, b] = c.map(|v| f32::from(v) / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0) / 6.0
    } else if max == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    (h, if max == 0.0 { 0.0 } else { d / max }, max)
}

pub fn rgb_to_hls(c: Color) -> (f32, f32, f32) {
    let [r, g, b] = c.map(|v| f32::from(v) / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if max == min {
        return (0.0, l, 0.0);
    }
    let d = max - min;
    let s = if l <= 0.5 { d / (max + min) } else { d / (2.0 - max - min) };
    let (h, _, _) = rgb_to_hsv(c);
    (h, l, s)
}

pub fn hls_to_rgb(h: f32, l: f32, s: f32) -> Color {
    if s == 0.0 {
        let v = (l * 255.0).round() as u8;
        return [v, v, v];
    }
    let m2 = if l <= 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let m1 = 2.0 * l - m2;
    let v = |hue: f32| {
        let hue = hue.rem_euclid(1.0);
        let x = if hue < 1.0 / 6.0 {
            m1 + (m2 - m1) * hue * 6.0
        } else if hue < 0.5 {
            m2
        } else if hue < 2.0 / 3.0 {
            m1 + (m2 - m1) * (2.0 / 3.0 - hue) * 6.0
        } else {
            m1
        };
        (x * 255.0).round().clamp(0.0, 255.0) as u8
    };
    [v(h + 1.0 / 3.0), v(h), v(h - 1.0 / 3.0)]
}

/// The most saturated clear colour of an image (accent taken from a cover or logo).
pub fn vivid_color(img: &RgbImage) -> Option<Color> {
    let small = imageops::resize(img, 64, 64, FilterType::Triangle);
    let mut bins = vec![(0u32, [0u32; 3]); 512];
    for p in small.pixels() {
        let i = (usize::from(p.0[0] >> 5) << 6) | (usize::from(p.0[1] >> 5) << 3) | usize::from(p.0[2] >> 5);
        bins[i].0 += 1;
        for c in 0..3 {
            bins[i].1[c] += u32::from(p.0[c]);
        }
    }
    let mut best: Option<(f32, Color)> = None;
    for (n, sum) in bins.iter().filter(|b| b.0 > 0) {
        let c = sum.map(|v| (v / n) as u8);
        let (_, s, v) = rgb_to_hsv(c);
        if s < 0.35 || v < 0.35 {
            continue;
        }
        let score = s * v * (*n as f32).sqrt();
        if best.is_none_or(|(b, _)| score > b) {
            best = Some((score, c));
        }
    }
    best.map(|(_, c)| c)
}
