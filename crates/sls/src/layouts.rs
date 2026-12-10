//! Looks described as data: a background and layers (the cover, boxes, pictures, text), drawn in
//! order on 320x240. The format is the one of SwiftLink's slide layouts (MPBNL), so its designs are
//! here as they are (`layouts/layouts.json`, ids `sl-…`), with the look of the DAB SLS Generator
//! (`sls-generator`) written the same way.
//!
//! The rules follow SwiftLink's renderer: text is anchored at x/y (`align` left/center/right,
//! `baseline` top/middle/bottom), made smaller down to `min_size` when it does not fit (or cut with
//! an ellipsis with `overflow = "truncate"`), wrapped over `lines`; layers of one `group` share the
//! smallest size any of them needed; `show_if` draws a layer only when its text is not empty. The
//! layout's `accent` is its own colour: it becomes the station's colour where the station asks for
//! one (`accent`, or `colours = "logo"` / `"cover"`), else the design keeps its own.

use std::collections::HashMap;
use std::sync::OnceLock;

use image::imageops::{self, FilterType};
use image::{Rgb, RgbImage, RgbaImage};
use serde::Deserialize;

use crate::draw::{self, Color};
use crate::looks::Extra;
use crate::styles::{Assets, Style};
use crate::text::Font;
use crate::{H, W};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub name: String,
    /// the layout's own colour, replaced by the station's where it asks for one
    pub accent: Option<String>,
    pub background: Background,
    pub layers: Vec<Layer>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Background {
    /// "solid", "gradient", "blurred_art" (the cover, else the stand-in of the first art layer) or
    /// "image" (`src`)
    #[serde(rename = "type")]
    pub kind: String,
    pub color: Option<String>,
    pub color2: Option<String>,
    pub src: Option<String>,
    pub blur: f32,
    pub dim: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Layer {
    /// "art", "rect", "image" or "text"
    #[serde(rename = "type")]
    pub kind: String,
    pub x: f32,
    pub y: f32,
    pub w: Option<f32>,
    pub h: Option<f32>,
    /// pictures: "cover" (default), "contain", "stretch" or "height"
    pub fit: Option<String>,
    /// image: the picture ("station:logo", "station:square", a file); art: its stand-in
    pub src: Option<String>,
    pub border: f32,
    pub border_color: Option<String>,
    pub radius: f32,
    pub color: Option<String>,
    /// rect: the colour at its foot, faded into from `color`
    pub color2: Option<String>,
    pub text: Option<String>,
    pub font: Option<String>,
    pub size: Option<f32>,
    pub align: Option<String>,
    pub baseline: Option<String>,
    pub max_width: Option<f32>,
    pub overflow: Option<String>,
    pub min_size: Option<f32>,
    pub group: Option<String>,
    pub stroke: f32,
    pub stroke_color: Option<String>,
    pub uppercase: bool,
    pub lines: Option<usize>,
    pub spacing: f32,
    pub show_if: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Entry {
    id: String,
    about: String,
    layout: Layout,
    /// the slide without a song (a programme, ads), when the look has one of its own
    #[serde(default)]
    station: Option<Layout>,
}

fn entries() -> &'static [Entry] {
    static E: OnceLock<Vec<Entry>> = OnceLock::new();
    E.get_or_init(|| serde_json::from_str(include_str!("../layouts/layouts.json")).expect("layouts/layouts.json"))
}

fn entry(kind: &str) -> Option<&'static Entry> {
    entries().iter().find(|e| e.id == kind)
}

/// (id, name, about) of every look of this kind.
pub fn looks() -> Vec<(String, String, String)> {
    entries().iter().map(|e| (e.id.clone(), e.layout.name.clone(), e.about.clone())).collect()
}

pub fn is_layout(kind: &str) -> bool {
    entry(kind).is_some()
}

/// Whether the look shows the time or the date, so that it is drawn again each minute.
pub fn uses_clock(kind: &str) -> bool {
    entry(kind).is_some_and(|e| e.layout.layers.iter().any(|l| l.text.as_deref().is_some_and(|t| ["{time}", "{date}", "{day}"].iter().any(|p| t.to_ascii_lowercase().contains(p)))))
}

/// The slide of a look of this kind; None when `st.kind` is none of them. `artist` empty: a title
/// alone (a programme, a jingle, the station's own line).
pub fn render(st: &Style, assets: &Assets, artist: &str, title: &str, cover: Option<&RgbImage>, extra: &Extra) -> Option<RgbImage> {
    let e = entry(&st.kind)?;
    let layout = match (&e.station, artist.trim().is_empty() && cover.is_none()) {
        (Some(s), true) => s,
        _ => &e.layout,
    };
    let layout = match station_colour(st, assets, cover) {
        Some(c) => with_accent(layout, c),
        None => layout.clone(),
    };
    Some(draw_layout(&layout, st, assets, &values(st, artist, title, extra), cover))
}

/// The colour the station asks the look to be in, if any.
fn station_colour(st: &Style, assets: &Assets, cover: Option<&RgbImage>) -> Option<Color> {
    let logo = || assets.logo.as_ref().and_then(draw::vivid_color);
    match st.colours.as_str() {
        "own" => st.accent,
        "logo" => logo().or(st.accent),
        "cover" if st.colours_asked => cover.and_then(draw::vivid_color).or(st.accent),
        _ => st.accent,
    }
}

// ------------------------------------------------------------------------------------- colours

/// "#rgb", "#rrggbb" or "#rrggbbaa" as [r, g, b, a].
fn rgba(s: &str) -> Option<[u8; 4]> {
    let h = s.trim().strip_prefix('#')?;
    let h: String = match h.len() {
        3 => h.chars().flat_map(|c| [c, c]).chain("ff".chars()).collect(),
        6 => format!("{h}ff"),
        8 => h.to_string(),
        _ => return None,
    };
    let n = u32::from_str_radix(&h, 16).ok()?;
    Some([(n >> 24) as u8, (n >> 16) as u8, (n >> 8) as u8, n as u8])
}

fn colour(s: &Option<String>, default: [u8; 4]) -> [u8; 4] {
    s.as_deref().and_then(rgba).unwrap_or(default)
}

fn hex(c: Color) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn luminance(c: Color) -> f32 {
    (0.2126 * f32::from(c[0]) + 0.7152 * f32::from(c[1]) + 0.0722 * f32::from(c[2])) / 255.0
}

/// The layout with its accent (wherever it is used, keeping each use's transparency) in `to`;
/// writing in a dark colour on a dark slide gets a lighter shade of it.
fn with_accent(l: &Layout, to: Color) -> Layout {
    let Some(from) = l.accent.as_deref().map(|a| a.to_ascii_lowercase()) else { return l.clone() };
    let mut n = l.clone();
    let dark = matches!(n.background.kind.as_str(), "blurred_art" | "image") || n.background.color.as_deref().and_then(rgba).is_some_and(|c| luminance([c[0], c[1], c[2]]) < 0.4);
    let lum = luminance(to);
    let text = if dark && lum < 0.55 {
        let k = (0.7f32).min((0.6 - lum) / (1.0 - lum + 0.001));
        to.map(|v| (f32::from(v) + (255.0 - f32::from(v)) * k).round() as u8)
    } else {
        to
    };
    let swap = |c: &mut Option<String>, by: Color| {
        if let Some(s) = c.as_mut() {
            if s.len() >= 7 && s[..7].to_ascii_lowercase() == from {
                *s = format!("{}{}", hex(by), &s[7..]);
            }
        }
    };
    swap(&mut n.background.color, to);
    swap(&mut n.background.color2, to);
    swap(&mut n.background.dim, to);
    for x in &mut n.layers {
        swap(&mut x.color, if x.kind == "text" { text } else { to });
        swap(&mut x.color2, to);
        swap(&mut x.border_color, to);
        swap(&mut x.stroke_color, to);
    }
    n
}

// ---------------------------------------------------------------------------------- placeholders

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// Day of the week of a date (0 = Sunday).
fn weekday(y: i32, m: u32, d: u32) -> usize {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    ((y + y / 4 - y / 100 + y / 400 + T[(m as usize - 1) % 12] + d as i32).rem_euclid(7)) as usize
}

fn values(st: &Style, artist: &str, title: &str, x: &Extra) -> HashMap<&'static str, String> {
    let mut v = HashMap::new();
    v.insert("artist", artist.trim().to_string());
    v.insert("title", title.trim().to_string());
    v.insert("station", x.station.clone());
    v.insert("label", st.now_label.clone());
    v.insert("programme", String::new());
    let (na, nt) = x.next.clone().unwrap_or_default();
    v.insert("next_artist", na);
    v.insert("next_title", nt);
    if let Some((time, date)) = &x.clock {
        v.insert("time", time.clone());
        // "30.11.2026"
        let p: Vec<u32> = date.split('.').filter_map(|s| s.parse().ok()).collect();
        if let [d, m, y] = p[..] {
            if (1..=12).contains(&m) {
                v.insert("date", format!("{d} {} {y}", MONTHS[m as usize - 1]));
                v.insert("day", DAYS[weekday(y as i32, m, d)].to_string());
            }
        }
    }
    v
}

/// A text with its placeholders filled: `{Title}` as it is, `{TITLE}` in capitals; one that is not
/// known draws nothing.
fn fill(t: &str, v: &HashMap<&'static str, String>) -> String {
    let mut out = String::new();
    let mut rest = t;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let Some(j) = rest[i..].find('}') else {
            out.push_str(&rest[i..]);
            return out;
        };
        let name = &rest[i + 1..i + j];
        let key = match name.to_ascii_lowercase().as_str() {
            "song" | "track" => "title".to_string(),
            "station_long" | "station_short" => "station".to_string(),
            "program" | "show" => "programme".to_string(),
            k => k.to_string(),
        };
        let value = v.get(key.as_str()).cloned().unwrap_or_default();
        let upper = name.chars().any(|c| c.is_ascii_alphabetic()) && name == name.to_ascii_uppercase();
        out.push_str(&if upper { value.to_uppercase() } else { value });
        rest = &rest[i + j + 1..];
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------------------------------- drawing

fn blend(img: &mut RgbImage, x: i32, y: i32, c: [u8; 3], a: f32) {
    if a <= 0.0 || x < 0 || y < 0 || x >= img.width() as i32 || y >= img.height() as i32 {
        return;
    }
    let a = a.min(1.0);
    let p = img.get_pixel_mut(x as u32, y as u32);
    for i in 0..3 {
        p.0[i] = (f32::from(p.0[i]) * (1.0 - a) + f32::from(c[i]) * a).round() as u8;
    }
}

/// How much of the pixel (px, py) a box with round corners covers (0..1).
fn coverage(px: i32, py: i32, x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let r = r.max(0.0).min(w / 2.0).min(h / 2.0);
    let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
    let qx = (cx - (x + w / 2.0)).abs() - (w / 2.0 - r);
    let qy = (cy - (y + h / 2.0)).abs() - (h / 2.0 - r);
    let d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r;
    (0.5 - d).clamp(0.0, 1.0)
}

/// A box (round corners with `r`) in one colour, or fading from `top` to `bottom`.
#[allow(clippy::too_many_arguments)]
fn fill_box(img: &mut RgbImage, x: f32, y: f32, w: f32, h: f32, r: f32, top: [u8; 4], bottom: Option<[u8; 4]>) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let (x0, y0) = ((x.floor() as i32).max(0), (y.floor() as i32).max(0));
    let (x1, y1) = (((x + w).ceil() as i32).min(img.width() as i32), ((y + h).ceil() as i32).min(img.height() as i32));
    for py in y0..y1 {
        let c = match bottom {
            Some(b) => {
                let t = ((py as f32 + 0.5 - y) / h).clamp(0.0, 1.0);
                [0, 1, 2, 3].map(|i| (f32::from(top[i]) + (f32::from(b[i]) - f32::from(top[i])) * t).round() as u8)
            }
            None => top,
        };
        if c[3] == 0 {
            continue;
        }
        for px in x0..x1 {
            let cov = coverage(px, py, x, y, w, h, r);
            blend(img, px, py, [c[0], c[1], c[2]], cov * f32::from(c[3]) / 255.0);
        }
    }
}

fn rgb_to_rgba(img: &RgbImage) -> RgbaImage {
    image::DynamicImage::ImageRgb8(img.clone()).to_rgba8()
}

/// A picture of the station or a file by the name a layout gives it.
fn picture(src: &str, assets: &Assets) -> Option<RgbaImage> {
    let wide = || assets.logo_wide.as_ref().map(draw::crop_alpha);
    let square = || assets.logo.as_ref().map(rgb_to_rgba);
    match src.trim() {
        "" => None,
        "station:logo" | "station:logo-light" => wide().or_else(square).or_else(|| assets.wordmark.clone()),
        "station:square" | "station:square-light" => square().or_else(wide),
        "station:wordmark" => assets.wordmark.clone().or_else(wide),
        path => std::fs::read(path).ok().and_then(|b| crate::load_rgba(&b)),
    }
}

/// A picture in a box: "cover" fills it (cut in the middle), "contain" shows it whole in its
/// middle, "stretch" fills it out of shape, "height" takes its height.
#[allow(clippy::too_many_arguments)]
fn place(img: &mut RgbImage, pic: &RgbaImage, l: &Layer) {
    let (iw, ih) = (pic.width().max(1) as f32, pic.height().max(1) as f32);
    let (bw, bh) = (l.w.unwrap_or(iw).max(1.0), l.h.unwrap_or(ih).max(1.0));
    let fit = l.fit.as_deref().unwrap_or("cover");
    let (mut src, dw, dh) = match fit {
        "stretch" => ((0.0, 0.0, iw, ih), bw, bh),
        "height" => ((0.0, 0.0, iw, ih), (iw * bh / ih).floor().max(1.0), bh),
        "contain" => {
            let s = (bw / iw).min(bh / ih);
            ((0.0, 0.0, iw, ih), (iw * s).floor().max(1.0), (ih * s).floor().max(1.0))
        }
        _ => {
            // cut to the shape of the box, in the middle
            let s = (bw / iw).max(bh / ih);
            let (sw, sh) = (bw / s, bh / s);
            (((iw - sw) / 2.0, (ih - sh) / 2.0, sw, sh), bw, bh)
        }
    };
    let centred = matches!(fit, "contain" | "height");
    let x = if centred { l.x + ((bw - dw) / 2.0).floor() } else { l.x };
    let y = if centred { l.y + ((bh - dh) / 2.0).floor() } else { l.y };
    if l.border > 0.0 {
        let b = l.border;
        fill_box(img, x - b, y - b, dw + 2.0 * b, dh + 2.0 * b, if l.radius > 0.0 { l.radius + b } else { 0.0 }, colour(&l.border_color, [0, 0, 0, 0]), None);
    }
    src.0 = src.0.max(0.0);
    src.1 = src.1.max(0.0);
    let cut = imageops::crop_imm(pic, src.0 as u32, src.1 as u32, (src.2.round() as u32).max(1), (src.3.round() as u32).max(1)).to_image();
    let (dw, dh) = (dw.round() as u32, dh.round() as u32);
    let scaled = if cut.dimensions() == (dw, dh) { cut } else { imageops::resize(&cut, dw.max(1), dh.max(1), FilterType::Lanczos3) };
    let (ox, oy) = (x.round() as i32, y.round() as i32);
    for (px, py, p) in scaled.enumerate_pixels() {
        let (tx, ty) = (ox + px as i32, oy + py as i32);
        let mut a = f32::from(p.0[3]) / 255.0;
        if l.radius > 0.0 {
            a *= coverage(tx, ty, x, y, dw as f32, dh as f32, l.radius);
        }
        blend(img, tx, ty, [p.0[0], p.0[1], p.0[2]], a);
    }
}

fn background(img: &mut RgbImage, l: &Layout, assets: &Assets, cover: Option<&RgbImage>) {
    let bg = &l.background;
    let base = colour(&bg.color, [0, 0, 0, 255]);
    if bg.kind == "gradient" {
        // from the top left corner towards (W, 0.4 H), as SwiftLink draws it
        let to = colour(&bg.color2, base);
        let (vx, vy) = (W as f32, H as f32 * 0.4);
        let len = vx * vx + vy * vy;
        for (x, y, p) in img.enumerate_pixels_mut() {
            let t = ((x as f32 * vx + y as f32 * vy) / len).clamp(0.0, 1.0);
            *p = Rgb([0, 1, 2].map(|i| (f32::from(base[i]) + (f32::from(to[i]) - f32::from(base[i])) * t).round() as u8));
        }
    } else {
        *img = RgbImage::from_pixel(W, H, Rgb([base[0], base[1], base[2]]));
    }
    let source = match bg.kind.as_str() {
        "blurred_art" => cover.map(rgb_to_rgba).or_else(|| l.layers.iter().find(|x| x.kind == "art").and_then(|x| x.src.as_deref()).and_then(|s| picture(s, assets))),
        "image" => bg.src.as_deref().and_then(|s| picture(s, assets)),
        _ => None,
    };
    if let Some(src) = source {
        let mut layer = RgbImage::from_pixel(W, H, Rgb([base[0], base[1], base[2]]));
        place(&mut layer, &src, &Layer { kind: "image".into(), w: Some(W as f32), h: Some(H as f32), ..Default::default() });
        *img = if bg.blur > 0.0 { draw::blur(&layer, bg.blur) } else { layer };
        if let Some(d) = bg.dim.as_deref().and_then(rgba) {
            fill_box(img, 0.0, 0.0, W as f32, H as f32, 0.0, d, None);
        }
    }
}

// ------------------------------------------------------------------------------------------- text

/// The font a layer names: the bundled faces of SwiftLink by their file names, else a built-in one
/// or a file. SwiftLink's default faces (font1.ttf, font2.ttf) are not free to give away: Montserrat
/// stands in for them.
fn font_of(l: &Layer, st: &Style) -> Font {
    let t = l.text.as_deref().unwrap_or("").to_ascii_lowercase();
    if t.contains("{artist}") && !st.font_artist.is_empty() {
        return Font::get(&st.font_artist);
    }
    if t.contains("{title}") && !st.font_song.is_empty() {
        return Font::get(&st.font_song);
    }
    let name = l.font.as_deref().unwrap_or("").trim();
    let base = name.rsplit('/').next().unwrap_or(name).to_ascii_lowercase();
    let base = base.trim_end_matches(".ttf").trim_end_matches(".otf");
    match base {
        "" | "font1" => Font::get("montserrat-medium"),
        "font2" => Font::get("montserrat-extrabold"),
        b if crate::text::BUILTIN.iter().any(|(n, _)| *n == b) => Font::get(b),
        _ => Font::get(name),
    }
}

fn measure(f: &Font, size: f32, text: &str, spacing: f32) -> f32 {
    f.width(size, text) + spacing * text.chars().count() as f32
}

/// Greedy word wrap into at most `max` lines; None when it does not fit.
fn wrap(f: &Font, size: f32, text: &str, width: f32, max: usize, spacing: f32) -> Option<Vec<String>> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let next = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
        if measure(f, size, &next, spacing) <= width {
            cur = next;
            continue;
        }
        if !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
        }
        cur = word.to_string();
        if measure(f, size, word, spacing) > width {
            return None;
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    (lines.len() <= max).then_some(lines)
}

fn text_width(l: &Layer) -> f32 {
    l.max_width.or(l.w).unwrap_or(W as f32 - l.x)
}

/// The lines of a text and the size they are drawn at.
fn fit(l: &Layer, f: &Font, text: &str, forced: Option<f32>) -> (Vec<String>, f32) {
    let width = text_width(l);
    let max = l.lines.unwrap_or(1).clamp(1, 6);
    let sp = l.spacing;
    let mut size = forced.unwrap_or(l.size.unwrap_or(20.0));
    let fits = |s: f32| if max > 1 { wrap(f, s, text, width, max, sp) } else { (measure(f, s, text, sp) <= width).then(|| vec![text.to_string()]) };
    if let Some(got) = fits(size) {
        return (got, size);
    }
    if l.overflow.as_deref() != Some("truncate") && forced.is_none() {
        while size > l.min_size.unwrap_or(8.0) {
            size -= 1.0;
            if let Some(got) = fits(size) {
                return (got, size);
            }
        }
    }
    // still too wide at the smallest size: the last line cut with an ellipsis
    let all = if max > 1 { wrap(f, size, text, width, 99, sp).unwrap_or_else(|| vec![text.to_string()]) } else { vec![text.to_string()] };
    let more = all.len() > max;
    let mut lines: Vec<String> = all.into_iter().take(max).collect();
    if let Some(last) = lines.last_mut() {
        if more || measure(f, size, last, sp) > width {
            let mut chars: Vec<char> = last.chars().collect();
            while !chars.is_empty() && measure(f, size, &(chars.iter().collect::<String>() + "…"), sp) > width {
                chars.pop();
            }
            *last = if chars.is_empty() { String::new() } else { chars.iter().collect::<String>().trim_end().to_string() + "…" };
        }
    }
    (lines, size)
}

#[allow(clippy::too_many_arguments)]
fn draw_line(img: &mut RgbImage, f: &Font, size: f32, x: f32, baseline: f32, text: &str, c: [u8; 4], spacing: f32) {
    let a = f32::from(c[3]) / 255.0;
    let rgb = [c[0], c[1], c[2]];
    if spacing == 0.0 {
        f.draw_alpha(img, size, x, baseline, text, rgb, a);
        return;
    }
    let mut x = x;
    for ch in text.chars() {
        let s = ch.to_string();
        f.draw_alpha(img, size, x, baseline, &s, rgb, a);
        x += f.width(size, &s) + spacing;
    }
}

fn draw_text(img: &mut RgbImage, l: &Layer, f: &Font, lines: &[String], size: f32) {
    if lines.iter().all(|s| s.is_empty()) {
        return;
    }
    let line_h = (size * 1.12).round();
    let n = lines.len() as f32 - 1.0;
    let baseline = l.baseline.as_deref().unwrap_or("middle");
    let first = match baseline {
        "top" => l.y,
        "bottom" => l.y - line_h * n,
        _ => l.y - line_h * n / 2.0,
    };
    let (asc, desc) = f.metrics(size);
    let c = colour(&l.color, [255, 255, 255, 255]);
    for (i, line) in lines.iter().enumerate() {
        let ly = first + i as f32 * line_h;
        let base = match baseline {
            "top" => ly + asc,
            "bottom" => ly - desc,
            _ => ly + (asc - desc) / 2.0,
        };
        let w = measure(f, size, line, l.spacing);
        let x = match l.align.as_deref() {
            Some("center") => l.x - w / 2.0,
            Some("right") => l.x - w,
            _ => l.x,
        };
        if l.stroke > 0.0 {
            let sc = colour(&l.stroke_color, [0, 0, 0, 0x99]);
            let r = l.stroke.round() as i32;
            for dy in -r..=r {
                for dx in -r..=r {
                    if (dx != 0 || dy != 0) && dx * dx + dy * dy <= r * r + 1 {
                        draw_line(img, f, size, x + dx as f32, base + dy as f32, line, sc, l.spacing);
                    }
                }
            }
        }
        draw_line(img, f, size, x, base, line, c, l.spacing);
    }
}

pub fn draw_layout(l: &Layout, st: &Style, assets: &Assets, v: &HashMap<&'static str, String>, cover: Option<&RgbImage>) -> RgbImage {
    let mut img = RgbImage::new(W, H);
    background(&mut img, l, assets, cover);
    // the texts first, so that the layers of one group agree on one size
    let mut texts: HashMap<usize, (Font, String, Vec<String>, f32)> = HashMap::new();
    for (i, x) in l.layers.iter().enumerate().filter(|(_, x)| x.kind == "text") {
        let f = font_of(x, st);
        let mut t = fill(x.text.as_deref().unwrap_or(""), v);
        if x.uppercase {
            t = t.to_uppercase();
        }
        let (lines, size) = fit(x, &f, &t, None);
        texts.insert(i, (f, t, lines, size));
    }
    let mut groups: HashMap<&str, f32> = HashMap::new();
    for (i, x) in l.layers.iter().enumerate() {
        if let (Some(g), Some((_, _, lines, size))) = (x.group.as_deref().filter(|g| !g.is_empty()), texts.get(&i)) {
            if !lines.concat().is_empty() {
                let e = groups.entry(g).or_insert(*size);
                *e = e.min(*size);
            }
        }
    }
    let cover_rgba = cover.map(rgb_to_rgba);
    for (i, x) in l.layers.iter().enumerate() {
        if x.show_if.as_deref().is_some_and(|s| fill(s, v).trim().is_empty()) {
            continue;
        }
        match x.kind.as_str() {
            "rect" => fill_box(&mut img, x.x, x.y, x.w.unwrap_or(W as f32), x.h.unwrap_or(H as f32), x.radius, colour(&x.color, [0, 0, 0, 0]), x.color2.as_deref().and_then(rgba)),
            "image" => {
                if let Some(p) = x.src.as_deref().and_then(|s| picture(s, assets)) {
                    place(&mut img, &p, x);
                }
            }
            "art" => match cover_rgba.clone().or_else(|| x.src.as_deref().and_then(|s| picture(s, assets))) {
                Some(p) => place(&mut img, &p, x),
                None if x.border > 0.0 => {
                    let b = x.border;
                    fill_box(&mut img, x.x - b, x.y - b, x.w.unwrap_or(0.0) + 2.0 * b, x.h.unwrap_or(0.0) + 2.0 * b, 0.0, colour(&x.border_color, [0, 0, 0, 0]), None);
                }
                None => {}
            },
            "text" => {
                if let Some((f, t, lines, size)) = texts.get(&i) {
                    match x.group.as_deref().and_then(|g| groups.get(g)).filter(|s| *s != size) {
                        Some(shared) => {
                            let (lines, size) = fit(x, f, t, Some(*shared));
                            draw_text(&mut img, x, f, &lines, size);
                        }
                        None => draw_text(&mut img, x, f, lines, *size),
                    }
                }
            }
            _ => {}
        }
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assets() -> Assets {
        let mut logo = RgbImage::from_pixel(200, 200, Rgb([240, 240, 240]));
        for p in logo.pixels_mut().take(20000) {
            *p = Rgb([200, 30, 60]);
        }
        Assets { logo: Some(logo), ..Default::default() }
    }

    fn extra() -> Extra {
        Extra { next: Some(("Next Artist".into(), "Next Song".into())), clock: Some(("14:27".into(), "10.12.2026".into())), station: "MPB Radio".into(), ..Default::default() }
    }

    #[test]
    fn every_layout_reads_and_draws() {
        let cover = RgbImage::from_fn(300, 300, |x, y| Rgb([(x % 256) as u8, (y % 256) as u8, 120]));
        assert_eq!(looks().len(), 28);
        for (id, name, _) in looks() {
            assert!(!name.is_empty());
            let st = Style { kind: id.clone(), ..Default::default() };
            for (artist, cover) in [("Jax Jones", Some(&cover)), ("", None)] {
                let img = render(&st, &assets(), artist, "Whistle", cover, &extra()).expect("a layout");
                assert_eq!(img.dimensions(), (W, H));
                let first = *img.get_pixel(0, 0);
                assert!(img.pixels().any(|p| *p != first), "{id} draws something");
            }
        }
    }

    #[test]
    fn placeholders_take_their_case_from_the_name() {
        let v = values(&Style::default(), "Jax Jones", "Whistle", &extra());
        assert_eq!(fill("{Title} by {ARTIST}", &v), "Whistle by JAX JONES");
        assert_eq!(fill("{time} {day} {date}", &v), "14:27 Thursday 10 Dec 2026");
        assert_eq!(fill("{nothing}x", &v), "x");
    }

    #[test]
    fn the_station_colour_takes_the_place_of_the_accent() {
        let l = &entry("sls-generator").unwrap().layout;
        let n = with_accent(l, [16, 32, 48]);
        assert_eq!(n.background.color.as_deref(), Some("#102030"));
        assert_eq!(n.background.dim.as_deref(), Some("#102030b0"));
        assert!(uses_clock("sl-big-clock") && !uses_clock("sls-generator"));
    }
}

/// Every layout on one sheet, for a look at them: `DABFORGE_LAYOUT_SHEET=sheet.png cargo test -p
/// dabforge-sls layout_sheet -- --ignored`.
#[cfg(test)]
#[test]
#[ignore]
fn layout_sheet() {
    let Ok(out) = std::env::var("DABFORGE_LAYOUT_SHEET") else { return };
    let cover = RgbImage::from_fn(600, 600, |x, y| {
        let d = ((x as f32 - 300.0).powi(2) + (y as f32 - 260.0).powi(2)).sqrt();
        if d < 170.0 {
            Rgb([240, 190, 40])
        } else {
            Rgb([(40 + x / 6) as u8, 60, (140 + y / 8) as u8])
        }
    });
    let mut wide = RgbaImage::new(400, 140);
    let f = Font::get("bebas-neue");
    let mut tmp = RgbImage::from_pixel(400, 140, Rgb([0, 0, 0]));
    f.draw(&mut tmp, 120.0, 10.0, 115.0, "MPB RADIO", [255, 255, 255]);
    for (x, y, p) in tmp.enumerate_pixels() {
        wide.put_pixel(x, y, image::Rgba([230, 30, 90, p.0[0]]));
    }
    let mut logo = RgbImage::from_pixel(256, 256, Rgb([230, 30, 90]));
    f.draw_centered(&mut logo, 110.0, 128.0, 165.0, "MPB", [255, 255, 255]);
    let assets = Assets { logo: Some(logo), logo_wide: Some(wide), ..Default::default() };
    let all = looks();
    let cols = 4u32;
    let rows = (all.len() as u32).div_ceil(cols);
    let mut sheet = RgbImage::from_pixel(cols * (W + 8), rows * (H + 8), Rgb([60, 60, 60]));
    let x = Extra { next: Some(("Calvin Harris".into(), "Summer".into())), clock: Some(("14:27".into(), "10.12.2026".into())), station: "MPB Radio".into(), ..Default::default() };
    for (i, (id, _, _)) in all.iter().enumerate() {
        let st = Style { kind: id.clone(), ..Default::default() };
        let img = render(&st, &assets, "Jax Jones", "Whistle", Some(&cover), &x).unwrap();
        imageops::overlay(&mut sheet, &img, i64::from((i as u32 % cols) * (W + 8) + 4), i64::from((i as u32 / cols) * (H + 8) + 4));
    }
    sheet.save(out).unwrap();
}
