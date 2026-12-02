//! Slides from templates of the slide editor: layers drawn in order.

use dabforge_config::{SlideLayer, SlideTemplate};
use image::imageops::{self, FilterType};
use image::{Rgb, RgbImage};

use crate::draw;
use crate::styles::{parse_color, Assets};
use crate::text::Font;
use crate::{H, W};

/// What the text fields show.
#[derive(Debug, Clone, Default)]
pub struct Data<'a> {
    pub artist: &'a str,
    pub title: &'a str,
    pub label: &'a str,
    pub station: &'a str,
    pub lines: &'a [String],
}

fn color(s: &str) -> draw::Color {
    parse_color(s).unwrap_or([255, 255, 255])
}

/// Whether a picture shows whole in a w x h frame: it is shrunk to fit, or has about its shape.
fn fits_whole(pic: &RgbImage, w: u32, h: u32, fit: &str) -> bool {
    let (a, b) = (pic.width() as f32 / pic.height().max(1) as f32, w as f32 / h as f32);
    fit == "contain" || (a / b).max(b / a) <= 1.15
}

/// The colour the template gives the title (else the second line, else the first): the label of
/// the record that stands in for a missing cover.
fn accent(t: &SlideTemplate) -> draw::Color {
    let colour_of = |want: &str| {
        t.layers.iter().find_map(|l| match l {
            SlideLayer::Text { field, color: c, .. } if field == want => parse_color(c),
            _ => None,
        })
    };
    ["title", "second", "artist", "main"].into_iter().find_map(colour_of).unwrap_or([200, 200, 206])
}

fn field_text(field: &str, text: &Option<String>, d: &Data) -> String {
    match field {
        "artist" => d.artist.to_string(),
        "title" => d.title.to_string(),
        "main" => if d.artist.is_empty() { d.title } else { d.artist }.to_string(),
        "second" => if d.artist.is_empty() { "" } else { d.title }.to_string(),
        "label" => d.label.to_string(),
        "station" => d.station.to_string(),
        f if f.starts_with("line") => f[4..].parse::<usize>().ok().and_then(|i| d.lines.get(i.wrapping_sub(1))).cloned().unwrap_or_default(),
        _ => text.clone().unwrap_or_default(),
    }
}

pub fn render(t: &SlideTemplate, assets: &Assets, d: &Data, cover: Option<&RgbImage>) -> RgbImage {
    render_on(RgbImage::from_pixel(W, H, Rgb([18, 20, 25])), t, assets, d, cover)
}

/// Only the texts of the template, drawn over a picture of 320x240.
pub fn texts_over(img: RgbImage, t: &SlideTemplate, d: &Data) -> RgbImage {
    let texts = SlideTemplate { layers: t.layers.iter().filter(|l| matches!(l, SlideLayer::Text { .. })).cloned().collect() };
    render_on(img, &texts, &Assets::default(), d, None)
}

fn render_on(mut img: RgbImage, t: &SlideTemplate, assets: &Assets, d: &Data, cover: Option<&RgbImage>) -> RgbImage {
    // the baseline of the last line of text drawn so far, for a text that follows it
    let mut last_line: Option<f32> = None;
    for layer in &t.layers {
        match layer {
            SlideLayer::Fill { color: c } => {
                img = RgbImage::from_pixel(W, H, Rgb(color(c)));
            }
            SlideLayer::Gradient { top, bottom } => {
                img = draw::vertical_gradient(W, H, color(top), color(bottom));
            }
            SlideLayer::Backdrop { blur, brightness } => {
                if let Some(src) = cover.or(assets.logo.as_ref()) {
                    img = draw::blur(&draw::crop_to(src, W, H), blur.max(0.0));
                    draw::brightness(&mut img, *brightness);
                }
            }
            SlideLayer::Image { source, path, x, y, w, h, radius, shadow, fit } => {
                let (w, h) = ((*w).clamp(1, 2 * W), (*h).clamp(1, 2 * H));
                let file;
                let rgba = match source.as_str() {
                    "logo_wide" => assets.logo_wide.clone(),
                    "file" => {
                        file = path.as_ref().and_then(|p| std::fs::read(p).ok()).and_then(|b| crate::load_rgba(&b));
                        file
                    }
                    _ => None,
                };
                if let Some(rgba) = rgba {
                    let pic = if fit == "contain" { draw::fit_logo(&rgba, w, h) } else { imageops::resize(&draw::crop_alpha(&rgba), w, h, FilterType::Lanczos3) };
                    let ox = x + (w as i32 - pic.width() as i32) / 2;
                    let oy = y + (h as i32 - pic.height() as i32) / 2;
                    draw::paste_rgba(&mut img, &pic, ox, oy);
                    continue;
                }
                let rgb = match source.as_str() {
                    "cover" => cover.cloned(),
                    "logo" => assets.logo.clone(),
                    // the logo stands in for the cover only where it fits whole
                    "cover_or_logo" => cover.cloned().or_else(|| assets.logo.clone().filter(|l| fits_whole(l, w, h, fit))),
                    _ => cover.cloned().or_else(|| assets.logo.clone()),
                };
                let Some(rgb) = rgb else {
                    if matches!(source.as_str(), "cover" | "cover_or_logo") {
                        draw::record_tile(&mut img, *x, *y, w, h, *radius, accent(t));
                    }
                    continue;
                };
                let pic = if fit == "contain" {
                    let s = (w as f32 / rgb.width() as f32).min(h as f32 / rgb.height() as f32);
                    imageops::resize(&rgb, ((rgb.width() as f32 * s) as u32).max(1), ((rgb.height() as f32 * s) as u32).max(1), FilterType::Lanczos3)
                } else {
                    draw::crop_to(&rgb, w, h)
                };
                let (pw, ph) = pic.dimensions();
                let ox = x + (w as i32 - pw as i32) / 2;
                let oy = y + (h as i32 - ph as i32) / 2;
                let mask = draw::rounded_mask(pw, ph, *radius);
                if *shadow {
                    draw::drop_shadow(&mut img, &mask, ox, oy, 5.0, 3, 0.75);
                }
                draw::paste_masked(&mut img, &pic, ox, oy, &mask);
            }
            SlideLayer::Rect { x, y, w, h, radius, color: c, opacity } => {
                let mask = draw::rounded_mask((*w).max(1), (*h).max(1), *radius);
                draw::fill_masked(&mut img, color(c), &mask, *x, *y, opacity.clamp(0.0, 1.0));
            }
            SlideLayer::Text { field, text, font, size, min_size, color: c, x, y, w, align, lines, upper, spacing, follow } => {
                let mut s = field_text(field, text, d);
                if *upper {
                    s = s.to_uppercase();
                }
                if s.trim().is_empty() {
                    continue;
                }
                let f = Font::get(if font.is_empty() { "montserrat-extrabold" } else { font });
                let (ls, sz) = f.fit_lines(&s, *w as f32, *size, (*min_size).min(*size), usize::from((*lines).max(1)));
                let mut base = match (follow, last_line) {
                    (true, Some(l)) => l + *y as f32,
                    _ => *y as f32,
                };
                for l in ls {
                    let lw = if *spacing > 0.0 { f.spaced_width(sz, &l, *spacing) } else { f.width(sz, &l) };
                    let lx = match align.as_str() {
                        "center" => *x as f32 + (*w as f32 - lw) / 2.0,
                        "right" => *x as f32 + *w as f32 - lw,
                        _ => *x as f32,
                    };
                    if *spacing > 0.0 {
                        f.draw_spaced(&mut img, sz, lx, base, &l, color(c), *spacing);
                    } else {
                        f.draw(&mut img, sz, lx, base, &l, color(c));
                    }
                    last_line = Some(base);
                    base += (sz * 1.15).round();
                }
            }
        }
    }
    img
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn text_x(field: &str, font: &str, size: u32, min: u32, color: &str, x: i32, y: i32, w: u32, align: &str, lines: u8, upper: bool, spacing: f32) -> SlideLayer {
    SlideLayer::Text { field: field.into(), text: None, font: font.into(), size, min_size: min, color: color.into(), x, y, w, align: align.into(), lines, upper, spacing, follow: false }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn text(field: &str, font: &str, size: u32, min: u32, color: &str, x: i32, y: i32, w: u32, align: &str) -> SlideLayer {
    text_x(field, font, size, min, color, x, y, w, align, 1, false, 0.0)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn image(source: &str, x: i32, y: i32, w: u32, h: u32, radius: f32, shadow: bool, fit: &str) -> SlideLayer {
    SlideLayer::Image { source: source.into(), path: None, x, y, w, h, radius, shadow, fit: fit.into() }
}

/// A template to start the designer from: a notice, or a song slide (a strip of the cover across
/// the top, the text under it).
pub fn starter(style: &str) -> SlideTemplate {
    #[cfg(feature = "house")]
    if let Some(t) = crate::house::starter(style) {
        return t;
    }
    let layers = match style {
        "notice" => vec![
            SlideLayer::Gradient { top: "#16324d".into(), bottom: "#0a1622".into() },
            SlideLayer::Rect { x: 0, y: 0, w: 5, h: 240, radius: 0.0, color: "#36c2a0".into(), opacity: 1.0 },
            text_x("line1", "montserrat-extrabold", 11, 8, "#36c2a0", 24, 46, 272, "left", 1, true, 1.5),
            text("line2", "montserrat-extrabold", 24, 14, "#ffffff", 24, 78, 272, "left"),
            text("line3", "montserrat-medium", 14, 10, "#b0b8c6", 24, 102, 272, "left"),
            text("line4", "montserrat-extrabold", 27, 15, "#36c2a0", 24, 146, 272, "left"),
            text("line5", "montserrat-medium", 12, 9, "#b0b8c6", 24, 174, 272, "left"),
            image("logo_wide", 24, 200, 150, 26, 0.0, false, "contain"),
        ],
        _ => vec![
            SlideLayer::Gradient { top: "#1b2432".into(), bottom: "#0c0d12".into() },
            image("cover_or_logo", 0, 0, 320, 112, 0.0, false, "cover"),
            SlideLayer::Rect { x: 0, y: 112, w: 320, h: 3, radius: 0.0, color: "#36c2a0".into(), opacity: 1.0 },
            text_x("main", "montserrat-extrabold", 23, 14, "#ffffff", 14, 146, 292, "left", 2, false, 0.0),
            text("second", "montserrat-medium", 14, 10, "#a8e6d6", 14, 190, 184, "left"),
            image("logo_wide", 204, 196, 104, 30, 0.0, false, "contain"),
        ],
    };
    SlideTemplate { layers }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slide(logo: Option<RgbImage>, cover: Option<&RgbImage>) -> RgbImage {
        let t = SlideTemplate {
            layers: vec![
                SlideLayer::Fill { color: "#2a1830".into() },
                image("cover_or_logo", 18, 80, 96, 96, 6.0, false, "cover"),
                text("title", "montserrat-extrabold", 13, 11, "#ffad45", 126, 120, 150, "left"),
            ],
        };
        let assets = Assets { logo, ..Default::default() };
        render(&t, &assets, &Data { title: "A Song", ..Default::default() }, cover)
    }

    #[test]
    fn a_song_without_a_cover_gets_a_record_not_a_cut_logo() {
        let red = |w, h| RgbImage::from_pixel(w, h, Rgb([220, 20, 20]));
        // beside the hole in the middle
        let centre = |img: &RgbImage| img.get_pixel(72, 128).0;
        let edge = |img: &RgbImage| img.get_pixel(24, 128).0;
        // a logo of another shape would be cut: a record with the title's colour on its label
        let img = slide(Some(red(320, 240)), None);
        assert_eq!(centre(&img), [255, 173, 69]);
        let tile = edge(&img);
        assert!(tile[0] > 0x2a && tile[0] < 0x50 && tile[1] > 0x18, "a tile a shade lighter than the slide: {tile:?}");
        // a square logo shows whole, a cover always
        assert_eq!(centre(&slide(Some(red(200, 200)), None)), [220, 20, 20]);
        let blue = RgbImage::from_pixel(300, 300, Rgb([20, 40, 220]));
        assert_eq!(centre(&slide(Some(red(320, 240)), Some(&blue))), [20, 40, 220]);
        // no logo at all: the record too
        assert_eq!(centre(&slide(None, None)), [255, 173, 69]);
    }
}
