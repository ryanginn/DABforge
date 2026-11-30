//! The looks of the song slide: the same song, cover and logo laid out in sixteen ways. Each is a
//! function of the same inputs; colours come from the cover, the logo or the station's own colour,
//! the logo sits where the look has room for it (above or below).

use image::{GrayImage, Luma, Rgb, RgbImage};

use crate::draw::{self, Color};
use crate::styles::{accent_fill, Assets, Style};
use crate::text::Font;
use crate::{H, W};

const WHITE: Color = [255, 255, 255];
const INK: Color = [14, 16, 22];
const GREY: Color = [150, 158, 172];

/// (id, name, what it shows) of every look, in the order the gallery shows them.
pub const LOOKS: [(&str, &str, &str); 16] = [
    ("split", "Split", "the cover on one half, the text on its colour"),
    ("diagonal", "Diagonal", "the cover cut on a slant, the text beside it"),
    ("caption", "Caption", "the cover edge to edge, the text in a box of colour"),
    ("band", "Band", "a strip of the cover across the top"),
    ("circle", "Circle", "the cover as a large disc at the side"),
    ("triptych", "Triptych", "the cover in three panels"),
    ("type", "Big type", "the name alone, as large as it fits"),
    ("duotone", "Duotone", "the cover in two colours"),
    ("lower", "Lower third", "a bar across the cover, as on television"),
    ("frame", "Frame", "the cover in a frame of the station's colour"),
    ("polaroid", "Polaroid", "the cover as a photo laid on a table"),
    ("nownext", "Now and next", "this song and the one after it"),
    ("recent", "Recently played", "this cover and the three before it"),
    ("clock", "Clock", "the time large, the song small"),
    ("mesh", "Colour mesh", "the colours of the cover without the cover"),
    ("logo", "Logo", "the station's logo large, the song as a line"),
];

/// The look a name stands for: the first one when none is named.
pub fn canonical(kind: &str) -> &str {
    if kind.is_empty() {
        LOOKS[0].0
    } else {
        kind
    }
}

/// What a look may show besides the song.
#[derive(Default, Clone)]
pub struct Extra {
    /// the next song (artist, title), when the playout tells it
    pub next: Option<(String, String)>,
    /// covers of the songs before this one, the latest first
    pub recent: Vec<RgbImage>,
    /// local time and date as they are to be shown ("14:27", "30.11.2026")
    pub clock: Option<(String, String)>,
    /// the station's name, where a look has no logo to show
    pub station: String,
}

struct Ctx<'a> {
    st: &'a Style,
    assets: &'a Assets,
    /// the larger text: the artist, or the title alone
    main: &'a str,
    second: &'a str,
    cover: Option<&'a RgbImage>,
    x: &'a Extra,
}

impl Ctx<'_> {
    /// The picture of the song: its cover, else the station's logo.
    fn art(&self) -> Option<&RgbImage> {
        self.cover.or(self.assets.logo.as_ref())
    }

    /// The colour the look is built on.
    fn base(&self) -> Color {
        let logo = || self.assets.logo.as_ref().and_then(draw::vivid_color);
        let cover = || self.cover.and_then(draw::vivid_color);
        match self.st.colours.as_str() {
            "own" => self.st.accent.or_else(logo),
            "logo" => logo().or(self.st.accent),
            _ => cover().or(self.st.accent).or_else(logo),
        }
        .unwrap_or([63, 167, 255])
    }

    fn display(&self, default: &str) -> Font {
        Font::get(if self.st.font_artist.is_empty() { default } else { &self.st.font_artist })
    }

    fn text(&self) -> Font {
        Font::get(if self.st.font_song.is_empty() { "montserrat-medium" } else { &self.st.font_song })
    }

    fn label(&self) -> Font {
        Font::get(if self.st.font_label.is_empty() { "montserrat-extrabold" } else { &self.st.font_label })
    }

    /// Where the logo goes: the look's own place, or the other one when the station asks for the
    /// top or the bottom; None when it wants no logo.
    fn logo_box(&self, own: Place, other: Place) -> Option<Place> {
        let (top, bottom) = if own.0 .1 <= other.0 .1 { (own, other) } else { (other, own) };
        match self.st.logo_at.as_str() {
            "off" => None,
            "top" => Some(top),
            "bottom" => Some(bottom),
            _ => Some(own),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum At {
    Left,
    Centre,
    Right,
}

/// A box (x0, y0, x1, y1) and the side of it the logo keeps to.
type Place = ((i32, i32, i32, i32), At);

fn is_top(p: Option<Place>) -> bool {
    p.is_some_and(|p| p.0 .1 < (H / 2) as i32)
}

fn is_bottom(p: Option<Place>) -> bool {
    p.is_some_and(|p| p.0 .1 >= (H / 2) as i32)
}

fn tone(c: Color, l: f32, s_max: f32) -> Color {
    let (h, _, s) = draw::rgb_to_hls(c);
    draw::hls_to_rgb(h, l, s.min(s_max))
}

fn turn_hue(c: Color, by: f32, l: f32, s_max: f32) -> Color {
    let (h, _, s) = draw::rgb_to_hls(c);
    draw::hls_to_rgb((h + by).rem_euclid(1.0), l, s.min(s_max))
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    [0, 1, 2].map(|i| (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * t).round() as u8)
}

fn luma(c: Color) -> f32 {
    (0.299 * f32::from(c[0]) + 0.587 * f32::from(c[1]) + 0.114 * f32::from(c[2])) / 255.0
}

/// Text colour that reads on `c`.
fn on(c: Color) -> Color {
    if luma(c) > 0.58 {
        INK
    } else {
        WHITE
    }
}

/// A mask that goes from `a0` at `y0` to `a1` at `y1` (0..255), flat outside.
fn ramp(y0: f32, y1: f32, a0: f32, a1: f32) -> GrayImage {
    let mut m = GrayImage::new(W, H);
    for (_, y, p) in m.enumerate_pixels_mut() {
        let t = ((y as f32 - y0) / (y1 - y0)).clamp(0.0, 1.0);
        p.0[0] = (a0 + (a1 - a0) * t) as u8;
    }
    m
}

fn rect_mask(x0: i32, y0: i32, x1: i32, y1: i32, r: f32, value: u8) -> GrayImage {
    draw::rounded_rect_layer(W, H, (x0 as f32, y0 as f32, x1 as f32, y1 as f32), r, value)
}

fn paste(img: &mut RgbImage, src: &RgbImage, x: i32, y: i32) {
    image::imageops::replace(img, src, i64::from(x), i64::from(y));
}

/// How light the picture is inside a box (0..1).
fn lightness_under(img: &RgbImage, x0: i32, y0: i32, x1: i32, y1: i32) -> f32 {
    let (mut sum, mut n) = (0.0f32, 0u32);
    for y in (y0.max(0) as u32..(y1.max(0) as u32).min(H)).step_by(2) {
        for x in (x0.max(0) as u32..(x1.max(0) as u32).min(W)).step_by(2) {
            sum += luma(img.get_pixel(x, y).0);
            n += 1;
        }
    }
    if n == 0 {
        0.0
    } else {
        sum / n as f32
    }
}

/// How light a logo with transparency is where it shows (0..1).
fn logo_lightness(l: &image::RgbaImage) -> f32 {
    let (mut sum, mut n) = (0.0f32, 0.0f32);
    for p in l.pixels() {
        let a = f32::from(p.0[3]) / 255.0;
        sum += luma([p.0[0], p.0[1], p.0[2]]) * a;
        n += a;
    }
    if n == 0.0 {
        1.0
    } else {
        sum / n
    }
}

/// The logo in its place: the wide one (on a plate when it would not read on what is under it),
/// else the square one, else the station's name.
fn logo(img: &mut RgbImage, c: &Ctx, place: Option<Place>) {
    let Some(((x0, y0, x1, y1), at)) = place else { return };
    let (bw, bh) = ((x1 - x0).max(1) as u32, (y1 - y0).max(1) as u32);
    let left = |w: u32| match at {
        At::Left => x0,
        At::Centre => x0 + (bw as i32 - w as i32) / 2,
        At::Right => x1 - w as i32,
    };
    if let Some(wide) = &c.assets.logo_wide {
        let mut l = draw::fit_logo(wide, bw, bh);
        let own = logo_lightness(&l);
        let (mut lx, mut ly) = (left(l.width()), y0 + (bh as i32 - l.height() as i32) / 2);
        let under = lightness_under(img, lx, ly, lx + l.width() as i32, ly + l.height() as i32);
        if (own - under).abs() < 0.3 {
            // a little smaller, so the plate stays inside the box
            l = draw::fit_logo(wide, bw.saturating_sub(16).max(8), bh.saturating_sub(8).max(6));
            let shift = match at {
                At::Left => 8,
                At::Centre => 0,
                At::Right => -8,
            };
            (lx, ly) = (left(l.width()) + shift, y0 + (bh as i32 - l.height() as i32) / 2);
            let plate = rect_mask(lx - 8, ly - 4, lx + l.width() as i32 + 8, ly + l.height() as i32 + 4, (l.height() as f32 + 8.0) / 2.0, 222);
            draw::fill_masked(img, if own > 0.5 { [12, 14, 20] } else { [246, 247, 249] }, &plate, 0, 0, 1.0);
        }
        draw::paste_rgba(img, &l, lx, ly);
    } else if let Some(square) = &c.assets.logo {
        let s = bh.min(bw);
        draw::paste_tile(img, square, left(s), y0 + (bh as i32 - s as i32) / 2, s, s as f32 * 0.2, false, 0);
    } else if !c.x.station.trim().is_empty() {
        let ink = if lightness_under(img, x0, y0, x1, y1) > 0.58 { INK } else { WHITE };
        let f = c.label();
        let (lines, size) = f.fit_lines(c.x.station.trim(), bw as f32, ((bh as f32 * 0.62) as u32).max(10), 9, 1);
        if let Some(l) = lines.first() {
            let w = f.width(size, l).round() as u32;
            f.draw(img, size, left(w) as f32, y0 as f32 + bh as f32 / 2.0 + size * 0.36, l, ink);
        }
    }
}

/// Text fitted into a width: its lines, the size it got and the height it takes.
struct Block {
    lines: Vec<String>,
    size: f32,
    lh: f32,
}

impl Block {
    fn fit(f: &Font, text: &str, w: f32, size: u32, min: u32, max_lines: usize, lh: f32) -> Block {
        if text.trim().is_empty() {
            return Block { lines: Vec::new(), size: size as f32, lh };
        }
        let (lines, size) = f.fit_lines(text.trim(), w, size, min, max_lines);
        Block { lines, size, lh }
    }

    fn line(&self) -> f32 {
        (self.size * self.lh).round()
    }

    fn h(&self) -> f32 {
        self.lines.len() as f32 * self.line()
    }

    /// The width of the longest line.
    fn w(&self, f: &Font) -> f32 {
        self.lines.iter().map(|l| f.width(self.size, l)).fold(0.0, f32::max)
    }

    /// Draws from the top `y`; returns the y under the last line.
    #[allow(clippy::too_many_arguments)]
    fn draw(&self, img: &mut RgbImage, f: &Font, x: f32, y: f32, w: f32, color: Color, centre: bool) -> f32 {
        let mut y = y;
        for l in &self.lines {
            let base = y + ((self.line() - self.size) / 2.0 + self.size * 0.86).round();
            if centre {
                f.draw_centered(img, self.size, x + w / 2.0, base, l, color);
            } else {
                f.draw(img, self.size, x, base, l, color);
            }
            y += self.line();
        }
        y
    }
}

/// A few colours of a picture that differ from each other, the strongest first.
fn palette(img: &RgbImage, n: usize) -> Vec<Color> {
    let small = image::imageops::resize(img, 48, 48, image::imageops::FilterType::Triangle);
    let mut bins = vec![(0u32, [0u32; 3]); 512];
    for p in small.pixels() {
        let i = (usize::from(p.0[0] >> 5) << 6) | (usize::from(p.0[1] >> 5) << 3) | usize::from(p.0[2] >> 5);
        bins[i].0 += 1;
        for k in 0..3 {
            bins[i].1[k] += u32::from(p.0[k]);
        }
    }
    let mut scored: Vec<(f32, Color)> = bins
        .iter()
        .filter(|b| b.0 > 0)
        .map(|(count, sum)| {
            let c = sum.map(|v| (v / count) as u8);
            let (_, s, v) = draw::rgb_to_hsv(c);
            ((0.25 + s) * (0.2 + v) * (*count as f32).sqrt(), c)
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out: Vec<Color> = Vec::new();
    for (_, c) in scored {
        let far = out.iter().all(|o| (0..3).map(|k| (i32::from(o[k]) - i32::from(c[k])).abs()).sum::<i32>() > 110);
        if far {
            out.push(c);
            if out.len() == n {
                break;
            }
        }
    }
    out
}

/// `src` (shown through `mask`) turned by `deg` around its middle, its middle put at (cx, cy).
fn paste_turned(img: &mut RgbImage, src: &RgbImage, mask: &GrayImage, cx: f32, cy: f32, deg: f32) {
    let (sin, cos) = deg.to_radians().sin_cos();
    let (w, h) = (src.width() as f32, src.height() as f32);
    let reach = (w * w + h * h).sqrt() / 2.0 + 1.0;
    let sample = |x: f32, y: f32| -> Option<([f32; 3], f32)> {
        if x < 0.0 || y < 0.0 || x > w - 1.0 || y > h - 1.0 {
            return None;
        }
        let (x0, y0) = (x.floor() as u32, y.floor() as u32);
        let (x1, y1) = ((x0 + 1).min(src.width() - 1), (y0 + 1).min(src.height() - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let mut rgb = [0.0f32; 3];
        let mut a = 0.0f32;
        for (px, py, wgt) in [(x0, y0, (1.0 - fx) * (1.0 - fy)), (x1, y0, fx * (1.0 - fy)), (x0, y1, (1.0 - fx) * fy), (x1, y1, fx * fy)] {
            let p = src.get_pixel(px, py).0;
            for k in 0..3 {
                rgb[k] += f32::from(p[k]) * wgt;
            }
            a += f32::from(mask.get_pixel(px, py).0[0]) * wgt;
        }
        Some((rgb, a / 255.0))
    };
    for y in ((cy - reach).floor().max(0.0) as u32)..((cy + reach).ceil().min(H as f32) as u32) {
        for x in ((cx - reach).floor().max(0.0) as u32)..((cx + reach).ceil().min(W as f32) as u32) {
            let (dx, dy) = (x as f32 - cx, y as f32 - cy);
            let (sx, sy) = (cos * dx + sin * dy + w / 2.0, -sin * dx + cos * dy + h / 2.0);
            if let Some((rgb, a)) = sample(sx, sy) {
                let p = img.get_pixel_mut(x, y);
                for k in 0..3 {
                    p.0[k] = (f32::from(p.0[k]) * (1.0 - a) + rgb[k] * a).round() as u8;
                }
            }
        }
    }
}

/// Where a turned box is, as a mask of the whole slide (for its shadow).
fn turned_mask(w: f32, h: f32, cx: f32, cy: f32, deg: f32) -> GrayImage {
    let (sin, cos) = deg.to_radians().sin_cos();
    let mut m = GrayImage::new(W, H);
    for (x, y, p) in m.enumerate_pixels_mut() {
        let (dx, dy) = (x as f32 - cx, y as f32 - cy);
        let (sx, sy) = (cos * dx + sin * dy, -sin * dx + cos * dy);
        if sx.abs() <= w / 2.0 && sy.abs() <= h / 2.0 {
            *p = Luma([255]);
        }
    }
    m
}

/// A background of one colour going darker downwards.
fn field(top: Color, bottom: Color) -> RgbImage {
    draw::vertical_gradient(W, H, top, bottom)
}

// ---------------------------------------------------------------- the looks

fn split(c: &Ctx) -> RgbImage {
    let base = c.base();
    let mut img = field(tone(base, 0.21, 0.6), tone(base, 0.13, 0.6));
    match c.art() {
        Some(art) => paste(&mut img, &draw::crop_to(art, W / 2, H), 0, 0),
        None => draw::fill_rect(&mut img, 0, 0, (W / 2) as i32 - 1, H as i32, tone(base, 0.34, 0.7)),
    }
    let (x, w) = (174.0, 134.0);
    let place = c.logo_box(((174, 198, 308, 226), At::Left), ((174, 14, 308, 42), At::Left));
    let (top, bottom) = (if is_top(place) { 54.0 } else { 16.0 }, if is_bottom(place) { 188.0 } else { 224.0 });
    let (fa, ft) = (c.display("montserrat-extrabold"), c.text());
    let a = Block::fit(&fa, c.main, w, 24, 13, 3, 1.12);
    let t = Block::fit(&ft, c.second, w, 14, 10, 3, 1.28);
    let tint = tone(base, 0.80, 0.95);
    let mut y = (top + (bottom - top - (11.0 + a.h() + 5.0 + t.h())) / 2.0).max(top).round();
    draw::fill_rect(&mut img, x as i32, y as i32, x as i32 + 28, y as i32 + 3, tint);
    y = a.draw(&mut img, &fa, x, y + 11.0, w, WHITE, false);
    t.draw(&mut img, &ft, x, y + 5.0, w, tint, false);
    logo(&mut img, c, place);
    img
}

fn diagonal(c: &Ctx) -> RgbImage {
    let base = c.base();
    let mut img = match c.art() {
        Some(art) => draw::crop_to(art, W, H),
        None => field(tone(base, 0.40, 0.7), tone(base, 0.22, 0.6)),
    };
    // everything right of a line from (204, 0) to (118, 240) is the text's ground
    let edge = |y: f32| 204.0 - 86.0 * y / H as f32;
    let mut ground = GrayImage::new(W, H);
    let mut line = GrayImage::new(W, H);
    for (x, y, p) in ground.enumerate_pixels_mut() {
        let d = x as f32 + 0.5 - edge(y as f32 + 0.5);
        p.0[0] = (d.clamp(0.0, 1.0) * 255.0) as u8;
        line.put_pixel(x, y, Luma([((1.0 - (d.abs() - 2.0).clamp(0.0, 1.0)) * 255.0) as u8]));
    }
    draw::fill_masked(&mut img, tone(base, 0.13, 0.6), &ground, 0, 0, 1.0);
    draw::fill_masked(&mut img, accent_fill(base), &line, 0, 0, 1.0);
    let place = c.logo_box(((214, 14, 308, 42), At::Right), ((196, 200, 308, 228), At::Right));
    let (top, bottom) = (if is_top(place) { 70.0 } else { 46.0 }, if is_bottom(place) { 190.0 } else { 224.0 });
    let (x, w) = (182.0, 126.0);
    let (fa, ft) = (c.display("montserrat-extrabold"), c.text());
    let a = Block::fit(&fa, c.main, w, 22, 12, 3, 1.12);
    let t = Block::fit(&ft, c.second, w, 13, 10, 3, 1.28);
    let y = (bottom - a.h() - t.h() - 5.0).max(top).round();
    let y = a.draw(&mut img, &fa, x, y, w, WHITE, false);
    t.draw(&mut img, &ft, x, y + 5.0, w, tone(base, 0.80, 0.95), false);
    logo(&mut img, c, place);
    img
}

fn caption(c: &Ctx) -> RgbImage {
    let base = c.base();
    let fill = accent_fill(base);
    let ink = on(fill);
    let mut img = match c.art() {
        Some(art) => draw::crop_to(art, W, H),
        None => field(tone(base, 0.36, 0.7), tone(base, 0.12, 0.6)),
    };
    let place = c.logo_box(((170, 12, 308, 40), At::Right), ((196, 196, 308, 226), At::Right));
    if is_top(place) {
        draw::fill_masked(&mut img, [6, 7, 10], &ramp(0.0, 62.0, 150.0, 0.0), 0, 0, 1.0);
    }
    let max_w = if is_bottom(place) { 156.0 } else { 236.0 };
    let (fa, ft) = (c.display("montserrat-extrabold"), c.text());
    let a = Block::fit(&fa, c.main, max_w, 22, 13, 2, 1.12);
    let t = Block::fit(&ft, c.second, max_w, 13, 10, 2, 1.28);
    // the box of colour: as wide as its text, against the left edge
    let bw = (a.w(&fa).max(t.w(&ft)) + 30.0).max(120.0).round() as i32;
    let bh = (a.h() + t.h() + if t.lines.is_empty() { 18.0 } else { 22.0 }).round() as i32;
    let by = 224 - bh;
    draw::fill_rect(&mut img, 0, by, bw, by + bh, fill);
    draw::fill_rect(&mut img, 0, by, 5, by + bh, mix(fill, ink, 0.75));
    let y = a.draw(&mut img, &fa, 16.0, by as f32 + 9.0, max_w, ink, false);
    t.draw(&mut img, &ft, 16.0, y + 3.0, max_w, mix(ink, fill, 0.22), false);
    logo(&mut img, c, place);
    img
}

fn band(c: &Ctx) -> RgbImage {
    let base = c.base();
    let accent = accent_fill(base);
    let mut img = field(tone(base, 0.15, 0.55), [12, 13, 18]);
    let bh = 112;
    match c.art() {
        Some(art) => paste(&mut img, &draw::crop_to(art, W, bh), 0, 0),
        None => paste(&mut img, &draw::vertical_gradient(W, bh, tone(base, 0.46, 0.8), tone(base, 0.28, 0.7)), 0, 0),
    }
    draw::fill_rect(&mut img, 0, bh as i32, W as i32, bh as i32 + 2, accent);
    let place = c.logo_box(((204, 194, 308, 228), At::Right), ((12, 10, 150, 38), At::Left));
    let w = if is_bottom(place) { 292.0 } else { 296.0 };
    let (fa, ft) = (c.display("montserrat-extrabold"), c.text());
    let a = Block::fit(&fa, c.main, w, 23, 14, 2, 1.12);
    let t = Block::fit(&ft, c.second, if is_bottom(place) { 184.0 } else { w }, 14, 10, if a.lines.len() > 1 { 1 } else { 2 }, 1.28);
    let y = a.draw(&mut img, &fa, 14.0, bh as f32 + 12.0, w, WHITE, false);
    t.draw(&mut img, &ft, 14.0, y + 3.0, w, tone(base, 0.80, 0.95), false);
    logo(&mut img, c, place);
    img
}

fn circle(c: &Ctx) -> RgbImage {
    let base = c.base();
    let mut img = field(tone(base, 0.30, 0.7), tone(base, 0.13, 0.6));
    // the disc, larger than the slide is tall, runs off three edges
    let (d, cx, cy) = (252u32, 236i32, 120i32);
    let ring = draw::ellipse_mask(d + 16, d + 16, (0.0, 0.0, (d + 16) as f32, (d + 16) as f32));
    draw::fill_masked(&mut img, tone(base, 0.62, 0.9), &ring, cx - (d as i32 + 16) / 2, cy - (d as i32 + 16) / 2, 0.35);
    let disc = draw::ellipse_mask(d, d, (0.0, 0.0, d as f32, d as f32));
    match c.art() {
        Some(art) => draw::paste_masked(&mut img, &draw::crop_to(art, d, d), cx - d as i32 / 2, cy - d as i32 / 2, &disc),
        None => draw::fill_masked(&mut img, tone(base, 0.44, 0.8), &disc, cx - d as i32 / 2, cy - d as i32 / 2, 1.0),
    }
    // the text reads over the edge of the disc too
    let mut shade = GrayImage::new(W, H);
    for (x, _, p) in shade.enumerate_pixels_mut() {
        p.0[0] = ((1.0 - (x as f32 - 90.0) / 110.0).clamp(0.0, 1.0) * 150.0) as u8;
    }
    draw::fill_masked(&mut img, tone(base, 0.10, 0.6), &shade, 0, 0, 1.0);
    let place = c.logo_box(((14, 198, 140, 228), At::Left), ((14, 12, 140, 42), At::Left));
    let (top, bottom) = (if is_top(place) { 54.0 } else { 18.0 }, if is_bottom(place) { 188.0 } else { 222.0 });
    let (x, w) = (14.0, 140.0);
    let (fa, ft) = (c.display("montserrat-extrabold"), c.text());
    let a = Block::fit(&fa, c.main, w, 23, 13, 3, 1.12);
    let t = Block::fit(&ft, c.second, w, 13, 10, 3, 1.28);
    let y = (top + (bottom - top - a.h() - t.h() - 5.0) / 2.0).max(top).round();
    let y = a.draw(&mut img, &fa, x, y, w, WHITE, false);
    t.draw(&mut img, &ft, x, y + 5.0, w, tone(base, 0.84, 0.95), false);
    logo(&mut img, c, place);
    img
}

fn triptych(c: &Ctx) -> RgbImage {
    let base = c.base();
    let mut img = field(tone(base, 0.13, 0.5), [12, 13, 18]);
    // three panels of one picture, the middle one set lower
    let (pw, ph, gap) = (92u32, 140u32, 8u32);
    let whole = c.art().map(|a| draw::crop_to(a, 3 * pw + 2 * gap, ph));
    for i in 0..3u32 {
        let x = 14 + i * (pw + gap);
        let y = if i == 1 { 22 } else { 12 };
        let mask = draw::rounded_mask(pw, ph, 7.0);
        match &whole {
            Some(w) => {
                let part = image::imageops::crop_imm(w, i * (pw + gap), 0, pw, ph).to_image();
                draw::paste_masked(&mut img, &part, x as i32, y, &mask);
            }
            None => draw::fill_masked(&mut img, tone(base, 0.30 + 0.07 * i as f32, 0.7), &mask, x as i32, y, 1.0),
        }
    }
    let place = c.logo_box(((204, 190, 306, 228), At::Right), ((204, 190, 306, 228), At::Right));
    let w = if place.is_some() { 184.0 } else { 292.0 };
    let (fa, ft) = (c.display("montserrat-extrabold"), c.text());
    let a = Block::fit(&fa, c.main, w, 20, 12, 1, 1.15);
    let t = Block::fit(&ft, c.second, w, 13, 10, 1, 1.28);
    let y = (172.0 + (58.0 - a.h() - t.h()) / 2.0).round();
    let y = a.draw(&mut img, &fa, 14.0, y, w, WHITE, false);
    t.draw(&mut img, &ft, 14.0, y + 1.0, w, tone(base, 0.80, 0.95), false);
    logo(&mut img, c, place);
    img
}

fn big_type(c: &Ctx) -> RgbImage {
    let accent = accent_fill(c.base());
    let mut img = RgbImage::from_pixel(W, H, Rgb([11, 11, 14]));
    let band = 36;
    draw::fill_rect(&mut img, 0, (H - band) as i32, W as i32, H as i32, accent);
    let place = c.logo_box(((12, 208, 210, 236), At::Left), ((170, 10, 308, 36), At::Right));
    let top = if is_top(place) { 46.0 } else { 12.0 };
    let room = (H - band) as f32 - top - 8.0;
    let (fa, ft) = (c.display("anton"), c.text());
    let upper = c.main.to_uppercase();
    let t = Block::fit(&ft, c.second, 296.0, 16, 11, 2, 1.25);
    let mut a = Block::fit(&fa, &upper, 296.0, 60, 20, 3, 1.04);
    for size in [52, 44, 38, 32, 26, 22] {
        if a.h() + t.h() + 8.0 <= room {
            break;
        }
        a = Block::fit(&fa, &upper, 296.0, size, 18, 3, 1.04);
    }
    let y = a.draw(&mut img, &fa, 12.0, top, 296.0, WHITE, false);
    t.draw(&mut img, &ft, 12.0, y + 6.0, 296.0, tone(accent, 0.72, 0.95), false);
    logo(&mut img, c, place);
    img
}

fn duotone(c: &Ctx) -> RgbImage {
    let base = c.base();
    let lo = tone(base, 0.10, 0.9);
    let hi = c.st.accent2.unwrap_or_else(|| tone(base, 0.70, 0.95));
    let mut img = match c.art() {
        Some(art) => {
            let mut g = draw::crop_to(art, W, H);
            for p in g.pixels_mut() {
                let v = luma(p.0).powf(0.85);
                p.0 = mix(lo, hi, (v * 1.15 - 0.05).clamp(0.0, 1.0));
            }
            g
        }
        None => field(mix(lo, hi, 0.55), lo),
    };
    draw::fill_masked(&mut img, lo, &draw::ellipse_mask(W, H, (-40.0, 30.0, 360.0, 210.0)), 0, 0, 0.42);
    let place = c.logo_box(((90, 198, 230, 228), At::Centre), ((90, 12, 230, 42), At::Centre));
    let mid = if is_bottom(place) {
        106.0
    } else if is_top(place) {
        134.0
    } else {
        120.0
    };
    let (fa, ft) = (c.display("montserrat-extrabold"), c.text());
    let a = Block::fit(&fa, c.main, 292.0, 28, 15, 2, 1.1);
    let t = Block::fit(&ft, c.second, 292.0, 15, 11, 2, 1.25);
    let y = a.draw(&mut img, &fa, 14.0, (mid - (a.h() + t.h() + 4.0) / 2.0).round(), 292.0, WHITE, true);
    t.draw(&mut img, &ft, 14.0, y + 4.0, 292.0, mix(WHITE, hi, 0.3), true);
    logo(&mut img, c, place);
    img
}

fn lower(c: &Ctx) -> RgbImage {
    let base = c.base();
    let accent = accent_fill(base);
    let mut img = match c.art() {
        Some(art) => draw::crop_to(art, W, H),
        None => field(tone(base, 0.40, 0.7), tone(base, 0.14, 0.6)),
    };
    let (y0, y1) = (166, 226);
    draw::fill_masked(&mut img, [10, 12, 16], &rect_mask(0, y0, W as i32, y1, 0.0, 226), 0, 0, 1.0);
    draw::fill_rect(&mut img, 0, y0, 6, y1, accent);
    let place = c.logo_box(((12, 12, 140, 40), At::Left), ((212, y0 + 12, 308, y1 - 12), At::Right));
    if is_top(place) {
        draw::fill_masked(&mut img, [6, 7, 10], &ramp(0.0, 60.0, 150.0, 0.0), 0, 0, 1.0);
    }
    let w = if is_bottom(place) { 184.0 } else { 290.0 };
    let (fa, ft) = (c.display("montserrat-extrabold"), c.text());
    let a = Block::fit(&fa, c.main, w, 20, 13, 1, 1.15);
    let t = Block::fit(&ft, c.second, w, 13, 10, 1, 1.25);
    let y = (y0 as f32 + ((y1 - y0) as f32 - a.h() - t.h()) / 2.0).round();
    let y = a.draw(&mut img, &fa, 18.0, y, w, WHITE, false);
    t.draw(&mut img, &ft, 18.0, y, w, tone(base, 0.80, 0.9), false);
    logo(&mut img, c, place);
    img
}

fn frame(c: &Ctx) -> RgbImage {
    let fill = accent_fill(c.base());
    let ink = on(fill);
    let mut img = RgbImage::from_pixel(W, H, Rgb(fill));
    let place = c.logo_box(((214, 180, 308, 228), At::Right), ((12, 10, 150, 36), At::Left));
    let (wy0, wy1) = if is_top(place) { (44, 176) } else { (12, 170) };
    let (ww, wh) = (W - 24, (wy1 - wy0) as u32);
    match c.art() {
        Some(art) => draw::paste_masked(&mut img, &draw::crop_to(art, ww, wh), 12, wy0, &draw::rounded_mask(ww, wh, 6.0)),
        None => draw::fill_masked(&mut img, mix(fill, INK, 0.55), &rect_mask(12, wy0, 308, wy1, 6.0, 255), 0, 0, 1.0),
    }
    let w = if is_bottom(place) { 190.0 } else { 292.0 };
    let (fa, ft) = (c.display("montserrat-extrabold"), c.text());
    let a = Block::fit(&fa, c.main, w, 19, 12, 1, 1.15);
    let t = Block::fit(&ft, c.second, w, 13, 10, 1, 1.25);
    let room = (H as i32 - wy1) as f32;
    let y = (wy1 as f32 + (room - a.h() - t.h()) / 2.0).round();
    let y = a.draw(&mut img, &fa, 14.0, y, w, ink, false);
    t.draw(&mut img, &ft, 14.0, y, w, mix(ink, fill, 0.2), false);
    logo(&mut img, c, place);
    img
}

fn polaroid(c: &Ctx) -> RgbImage {
    let base = c.base();
    let mut img = field([52, 47, 43], [28, 25, 24]);
    draw::fill_masked(&mut img, tone(base, 0.30, 0.5), &image::imageops::blur(&draw::ellipse_mask(W, H, (-40.0, -30.0, 220.0, 200.0)), 40.0), 0, 0, 0.35);
    // the photo: a white card with the picture, a wider edge below
    let (cw, ch, pic) = (124u32, 148u32, 108u32);
    let mut photo = RgbImage::from_pixel(cw, ch, Rgb([250, 249, 245]));
    match c.art() {
        Some(art) => paste(&mut photo, &draw::crop_to(art, pic, pic), 8, 8),
        None => draw::fill_rect(&mut photo, 8, 8, 8 + pic as i32, 8 + pic as i32, tone(base, 0.30, 0.6)),
    }
    let (cx, cy, deg) = (88.0, 120.0, -6.0);
    let shadow = image::imageops::blur(&turned_mask(cw as f32, ch as f32, cx + 2.0, cy + 6.0, deg), 6.0);
    draw::fill_masked(&mut img, [0, 0, 0], &shadow, 0, 0, 0.55);
    paste_turned(&mut img, &photo, &GrayImage::from_pixel(cw, ch, Luma([255])), cx, cy, deg);
    let (x, w) = (176.0, 132.0);
    let place = c.logo_box(((176, 196, 308, 226), At::Left), ((176, 14, 308, 44), At::Left));
    let (top, bottom) = (if is_top(place) { 56.0 } else { 18.0 }, if is_bottom(place) { 186.0 } else { 222.0 });
    let (fa, ft) = (c.display("montserrat-extrabold"), c.text());
    let a = Block::fit(&fa, c.main, w, 22, 13, 3, 1.12);
    let t = Block::fit(&ft, c.second, w, 14, 10, 3, 1.28);
    let y = (top + (bottom - top - a.h() - t.h() - 5.0) / 2.0).max(top).round();
    let y = a.draw(&mut img, &fa, x, y, w, WHITE, false);
    t.draw(&mut img, &ft, x, y + 5.0, w, mix([236, 220, 176], tone(base, 0.80, 0.8), 0.35), false);
    logo(&mut img, c, place);
    img
}

fn now_next(c: &Ctx) -> RgbImage {
    let Some((next_artist, next_title)) = c.x.next.as_ref().filter(|(a, t)| !a.trim().is_empty() || !t.trim().is_empty()) else { return band(c) };
    let base = c.base();
    let accent = accent_fill(base);
    let mut img = field(tone(base, 0.17, 0.5), [14, 16, 22]);
    let place = c.logo_box(((16, 196, 122, 226), At::Left), ((16, 10, 122, 36), At::Left));
    let tile_y = if is_top(place) { 46 } else { 20 };
    if let Some(art) = c.art() {
        draw::paste_tile(&mut img, art, 16, tile_y, 106, 8.0, true, 0);
    }
    let (x, w) = (136.0, 172.0);
    let (fa, ft, fl) = (c.display("montserrat-extrabold"), c.text(), c.label());
    fl.draw_spaced(&mut img, 9.5, x, tile_y as f32 + 9.0, &c.st.now_label, accent, 1.4);
    let a = Block::fit(&fa, c.main, w, 19, 13, 2, 1.12);
    let t = Block::fit(&ft, c.second, w, 13, 10, 2, 1.25);
    let y = a.draw(&mut img, &fa, x, tile_y as f32 + 16.0, w, WHITE, false);
    let y = t.draw(&mut img, &ft, x, y + 2.0, w, tone(base, 0.82, 0.9), false);
    let rule = (y + 10.0).max(tile_y as f32 + 100.0) as i32;
    draw::fill_rect(&mut img, x as i32, rule, 308, rule + 1, [46, 53, 66]);
    fl.draw_spaced(&mut img, 9.5, x, rule as f32 + 17.0, &c.st.next_label, GREY, 1.4);
    let (main, second) = if next_artist.trim().is_empty() { (next_title.as_str(), "") } else { (next_artist.as_str(), next_title.as_str()) };
    let na = Block::fit(&fa, main, w, 14, 11, 1, 1.2);
    let nt = Block::fit(&ft, second, w, 12, 10, 1, 1.25);
    let y = na.draw(&mut img, &fa, x, rule as f32 + 23.0, w, [226, 229, 236], false);
    nt.draw(&mut img, &ft, x, y, w, GREY, false);
    logo(&mut img, c, place);
    img
}

fn recent(c: &Ctx) -> RgbImage {
    if c.x.recent.is_empty() {
        return band(c);
    }
    let base = c.base();
    let mut img = field(tone(base, 0.15, 0.5), [12, 13, 18]);
    if let Some(art) = c.art() {
        draw::paste_tile(&mut img, art, 14, 14, 132, 8.0, true, 0);
    }
    let x = 160;
    let fl = c.label();
    fl.draw_spaced(&mut img, 9.0, x as f32, 24.0, &c.st.recent_label, GREY, 1.4);
    for (i, old) in c.x.recent.iter().take(3).enumerate() {
        let mut tile = draw::crop_to(old, 46, 46);
        draw::brightness(&mut tile, 0.92 - 0.2 * i as f32);
        draw::paste_masked(&mut img, &tile, x + i as i32 * 50, 32, &draw::rounded_mask(46, 46, 5.0));
    }
    let place = c.logo_box(((x, 196, 306, 226), At::Left), ((x, 196, 306, 226), At::Left));
    let w = 146.0;
    let (fa, ft) = (c.display("montserrat-extrabold"), c.text());
    let a = Block::fit(&fa, c.main, w, 19, 12, 2, 1.12);
    let t = Block::fit(&ft, c.second, w, 13, 10, 2, 1.25);
    let y = a.draw(&mut img, &fa, x as f32, 92.0, w, WHITE, false);
    t.draw(&mut img, &ft, x as f32, y + 3.0, w, tone(base, 0.82, 0.9), false);
    logo(&mut img, c, place);
    img
}

fn clock(c: &Ctx) -> RgbImage {
    let base = c.base();
    let accent = accent_fill(base);
    let mut img = field(tone(base, 0.27, 0.7), tone(base, 0.08, 0.6));
    let (time, date) = c.x.clock.clone().unwrap_or_else(|| ("12:00".into(), String::new()));
    let place = c.logo_box(((214, 188, 306, 226), At::Right), ((214, 12, 306, 40), At::Right));
    let shift = if is_top(place) { 22.0 } else { 0.0 };
    let (fa, ft, fl) = (c.display("montserrat-extrabold"), c.text(), c.label());
    let size = (60..=88).rev().find(|s| fa.width(*s as f32, &time) <= 292.0).unwrap_or(60) as f32;
    fa.draw(&mut img, size, 12.0, 26.0 + size * 0.78 + shift, &time, WHITE);
    if !date.is_empty() {
        ft.draw(&mut img, 14.0, 15.0, 122.0 + shift, &date, tone(base, 0.80, 0.7));
    }
    let w = if is_bottom(place) { 190.0 } else { 292.0 };
    fl.draw_spaced(&mut img, 9.5, 15.0, 176.0, &c.st.now_label, accent, 1.4);
    let a = Block::fit(&fa, c.main, w, 15, 11, 1, 1.2);
    let t = Block::fit(&ft, c.second, w, 12, 10, 1, 1.25);
    let y = a.draw(&mut img, &fa, 15.0, 182.0, w, WHITE, false);
    t.draw(&mut img, &ft, 15.0, y, w, tone(base, 0.82, 0.8), false);
    logo(&mut img, c, place);
    img
}

fn mesh(c: &Ctx) -> RgbImage {
    let base = c.base();
    let mut colours = c.art().map(|a| palette(a, 3)).unwrap_or_default();
    for by in [0.0, 0.09, -0.13] {
        if colours.len() < 3 {
            colours.push(turn_hue(base, by, 0.5, 0.85));
        }
    }
    let colours: Vec<Color> = colours.into_iter().map(|c| tone(c, draw::rgb_to_hls(c).1.clamp(0.38, 0.62), 0.9)).collect();
    let mut g = RgbImage::from_pixel(W, H, Rgb(tone(base, 0.10, 0.6)));
    for (col, rect) in colours.iter().zip([(-70.0, -80.0, 190.0, 150.0), (160.0, -50.0, 410.0, 170.0), (40.0, 120.0, 350.0, 340.0)]) {
        draw::fill_masked(&mut g, *col, &draw::ellipse_mask(W, H, rect), 0, 0, 1.0);
    }
    let mut img = draw::blur(&g, 34.0);
    draw::fill_masked(&mut img, [8, 9, 14], &ramp(70.0, 240.0, 40.0, 170.0), 0, 0, 1.0);
    let place = c.logo_box(((14, 12, 160, 42), At::Left), ((170, 198, 308, 228), At::Right));
    let w = if is_bottom(place) { 150.0 } else { 292.0 };
    let (fa, ft) = (c.display("montserrat-extrabold"), c.text());
    let a = Block::fit(&fa, c.main, w, 31, 16, 2, 1.08);
    let t = Block::fit(&ft, c.second, w, 15, 11, 2, 1.25);
    let y = 228.0 - a.h() - t.h() - 3.0;
    let y = a.draw(&mut img, &fa, 14.0, y, w, WHITE, false);
    t.draw(&mut img, &ft, 14.0, y + 3.0, w, [232, 235, 242], false);
    logo(&mut img, c, place);
    img
}

fn logo_look(c: &Ctx) -> RgbImage {
    let base = c.base();
    let accent = accent_fill(base);
    let mut img = field(tone(base, 0.30, 0.7), tone(base, 0.12, 0.6));
    // rings of the station's colour behind the logo
    for (r, strength) in [(150.0, 0.10), (104.0, 0.12), (60.0, 0.14)] {
        draw::fill_masked(&mut img, tone(base, 0.55, 0.9), &draw::ellipse_mask(W, H, (160.0 - r, 92.0 - r, 160.0 + r, 92.0 + r)), 0, 0, strength);
    }
    let line = if c.second.is_empty() { c.main.to_string() } else { format!("{} - {}", c.main, c.second) };
    let bar = if line.trim().is_empty() { 0 } else { 46 };
    logo(&mut img, c, Some(((34, 30, 286, 190 - bar / 2), At::Centre)));
    if bar > 0 {
        let y0 = (H as i32) - bar;
        draw::fill_rect(&mut img, 0, y0, W as i32, H as i32, [12, 13, 18]);
        draw::fill_rect(&mut img, 0, y0, W as i32, y0 + 2, accent);
        let (ft, fl) = (c.text(), c.label());
        fl.draw_spaced(&mut img, 9.0, 14.0, y0 as f32 + 18.0, &c.st.now_label, accent, 1.4);
        let t = Block::fit(&ft, &line, 292.0, 14, 10, 1, 1.25);
        t.draw(&mut img, &ft, 14.0, y0 as f32 + 22.0, 292.0, WHITE, false);
    }
    img
}

/// A look by its id; None for a name that is not one.
pub fn render(st: &Style, assets: &Assets, artist: &str, title: &str, cover: Option<&RgbImage>, x: &Extra) -> Option<RgbImage> {
    let (main, second) = if artist.trim().is_empty() { (title, "") } else { (artist, title) };
    let c = Ctx { st, assets, main, second, cover, x };
    Some(match canonical(&st.kind) {
        "split" => split(&c),
        "diagonal" => diagonal(&c),
        "caption" => caption(&c),
        "band" => band(&c),
        "circle" => circle(&c),
        "triptych" => triptych(&c),
        "type" => big_type(&c),
        "duotone" => duotone(&c),
        "lower" => lower(&c),
        "frame" => frame(&c),
        "polaroid" => polaroid(&c),
        "nownext" => now_next(&c),
        "recent" => recent(&c),
        "clock" => clock(&c),
        "mesh" => mesh(&c),
        "logo" => logo_look(&c),
        _ => return None,
    })
}
