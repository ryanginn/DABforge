//! Slideshow generator: 320x240 slides for songs, notices and the station, encoded as JPEG within a
//! byte limit (receivers take up to 50 kB; less PAD means a smaller limit so a slide goes out in time).

pub mod draw;
pub mod html;
#[cfg(feature = "house")]
// the file is kept outside the repository: the formatter must not look for it
#[rustfmt::skip]
mod house;
pub mod icons;
pub mod looks;
pub mod notices;
pub mod styles;
pub mod template;
pub mod text;

use image::RgbImage;

pub use looks::{Extra, LOOKS};
pub use notices::NOTICE_LOOKS;
pub use styles::{all_looks, notice, parse_color, silence, song, song_with, station, Assets, Style};
pub use text::PAIRS;

pub const W: u32 = 320;
pub const H: u32 = 240;

fn jpeg(img: &RgbImage, quality: u8, optimized: bool) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    let mut enc = jpeg_encoder::Encoder::new(&mut buf, quality);
    enc.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_2_0);
    enc.set_optimized_huffman_tables(optimized);
    enc.encode(img.as_raw(), img.width() as u16, img.height() as u16, jpeg_encoder::ColorType::Rgb).ok()?;
    Some(buf)
}

/// Baseline JPEG no larger than `max_bytes`, from quality 90 down to 20; the smallest one if nothing
/// fits. Chroma at half resolution (4:2:0), as slides commonly are: the most common form, which
/// decoders in hardware take too.
pub fn encode_jpeg(img: &RgbImage, max_bytes: usize) -> Vec<u8> {
    encode(img, max_bytes, true)
}

/// As [`encode_jpeg`], with the standard Huffman tables instead of tables made for the picture: for a
/// JPEG that DABforge decodes again itself. The JPEG decoder of the `image` crate (zune-jpeg) reads
/// the optimised tables of `jpeg-encoder` wrongly (green stripes); browsers and receivers read them right.
pub fn encode_jpeg_plain(img: &RgbImage, max_bytes: usize) -> Vec<u8> {
    encode(img, max_bytes, false)
}

fn encode(img: &RgbImage, max_bytes: usize, optimized: bool) -> Vec<u8> {
    let mut smallest: Option<Vec<u8>> = None;
    for q in (20..=90).rev().step_by(5) {
        if let Some(b) = jpeg(img, q, optimized) {
            if b.len() <= max_bytes {
                return b;
            }
            if smallest.as_ref().is_none_or(|s| b.len() < s.len()) {
                smallest = Some(b);
            }
        }
    }
    smallest.unwrap_or_default()
}

/// Byte limit for a slide to go out in about `seconds` with this PAD (bytes per 24 ms superframe AU at
/// ~42 AUs/s, minus the share of the label), never more than 50 kB.
pub fn slide_budget(pad_len: usize, seconds: f32) -> usize {
    let per_s = pad_len.saturating_sub(4) as f32 * 41.7 * 0.8;
    ((per_s * seconds) as usize).clamp(4_000, 50_000)
}

/// The slide of a notice as it goes on air: its own picture when it has one (with the words of the
/// notice over it where the notice template of the station puts its texts), else that template
/// (text fields line1..line5 the parts of the notice) when there is one, else the notice in its
/// look. `station`: the station's own text, for a template that shows it.
pub fn notice_slide(sls: &dabforge_config::Sls, style: &Style, assets: &Assets, n: &dabforge_config::Notice, station: &str) -> RgbImage {
    let lines = [&n.label, &n.headline, &n.line, &n.big, &n.footer].map(|t| t.to_string());
    let d = template::Data { label: &style.now_label, station, lines: &lines, ..Default::default() };
    let own = n.image.as_deref().filter(|p| !p.trim().is_empty()).and_then(|p| std::fs::read(p).ok()).and_then(|b| load_rgb(&b));
    if let Some(img) = own {
        let img = if img.dimensions() == (W, H) { img } else { draw::crop_to(&img, W, H) };
        return match &sls.notice_template {
            Some(t) => template::texts_over(img, t, &d),
            None => img,
        };
    }
    match &sls.notice_template {
        Some(t) => template::render(t, assets, &d, None),
        None => notice(style, assets, n),
    }
}

/// Decode a cover / logo (JPEG or PNG) to RGB.
pub fn load_rgb(bytes: &[u8]) -> Option<RgbImage> {
    image::load_from_memory(bytes).ok().map(|i| i.to_rgb8())
}

pub fn load_rgba(bytes: &[u8]) -> Option<image::RgbaImage> {
    image::load_from_memory(bytes).ok().map(|i| i.to_rgba8())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_every_look_within_budget() {
        let cover = RgbImage::from_fn(500, 500, |x, y| image::Rgb([(x / 2) as u8, (y / 2) as u8, 140]));
        let assets = Assets::default();
        let extra = Extra { next: Some(("Next Artist".into(), "Next Song".into())), recent: vec![cover.clone(); 3], clock: Some(("14:27".into(), "30.11.2026".into())), station: "Radio".into() };
        for (kind, _, _) in LOOKS {
            for at in ["", "top", "bottom", "off"] {
                let st = Style { kind: kind.into(), logo_at: at.into(), ..Default::default() };
                for (artist, c) in [("An Artist With Ąę", Some(&cover)), ("", None)] {
                    let img = song_with(&st, &assets, artist, "A song title that is rather long, to wrap", c, &extra);
                    assert_eq!(img.dimensions(), (W, H));
                    let j = encode_jpeg(&img, 30_000);
                    assert!(j.len() <= 30_000 && j.starts_with(&[0xFF, 0xD8]), "{kind}: {} bytes", j.len());
                }
                assert_eq!(station(&st, &assets, "A line", &extra).dimensions(), (W, H));
            }
        }
        let st = Style::default();
        for icon in icons::ICONS.iter().map(|i| Some(i.to_string())).chain([None]) {
            let n = dabforge_config::Notice { label: "Stay in touch".into(), headline: "How do you hear us?".into(), big: "123 456 789".into(), icon, ..Default::default() };
            assert_eq!(notice(&st, &assets, &n).dimensions(), (W, H));
        }
        for style in ["", "notice"] {
            let t = template::starter(style);
            let lines: Vec<String> = ["A", "B", "C", "D", "E"].iter().map(|s| s.to_string()).collect();
            let d = template::Data { artist: "Artist", title: "Title", label: "NOW", station: "Radio", lines: &lines };
            let img = template::render(&t, &assets, &d, Some(&cover));
            assert_eq!(img.dimensions(), (W, H));
        }
    }

    #[test]
    fn a_text_that_follows_sits_right_under_the_one_before() {
        let text = |field: &str, color: &str, y: i32, lines: u8, follow: bool| dabforge_config::SlideLayer::Text {
            field: field.into(),
            text: None,
            font: String::new(),
            size: 20,
            min_size: 20,
            color: color.into(),
            x: 10,
            y,
            w: 150,
            align: "left".into(),
            lines,
            upper: false,
            spacing: 0.0,
            follow,
        };
        let t = dabforge_config::SlideTemplate {
            layers: vec![dabforge_config::SlideLayer::Fill { color: "#000000".into() }, text("artist", "#ffffff", 40, 2, false), text("title", "#ff0000", 30, 1, true)],
        };
        // the first row with red in it: the top of the title
        let top = |artist: &str| {
            let d = template::Data { artist, title: "Title", ..Default::default() };
            let img = template::render(&t, &Assets::default(), &d, None);
            (0..H).find(|&y| (0..W).any(|x| matches!(img.get_pixel(x, y).0, [r, g, b] if r > 200 && g < 60 && b < 60))).unwrap()
        };
        let (one, two) = (top("Short"), top("An artist with a name long enough for two lines"));
        // one line of 20 px further down (23 px from baseline to baseline), no gap left for a line not there
        assert!((22..=24).contains(&(two - one)), "{one} {two}");
        assert!(one < 60, "right under the one line of the artist: {one}");
    }

    #[test]
    fn a_notice_is_its_own_picture_else_the_template_else_its_look() {
        let dir = std::env::temp_dir().join(format!("dabforge-notice-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("slide.png");
        RgbImage::from_pixel(W, H, image::Rgb([10, 200, 30])).save(&path).unwrap();
        let (st, assets) = (Style::default(), Assets::default());
        let words = dabforge_config::Notice { headline: "How do you hear us?".into(), big: "123 456 789".into(), ..Default::default() };
        let picture = dabforge_config::Notice { image: Some(path.display().to_string()), ..Default::default() };
        assert!(!picture.is_empty() && dabforge_config::Notice::default().is_empty());
        // the picture as it is
        let mut sls = dabforge_config::Sls::default();
        assert_eq!(notice_slide(&sls, &st, &assets, &picture, "").get_pixel(160, 120), &image::Rgb([10, 200, 30]));
        // the template of the notices, with the parts of the notice as its lines
        sls.notice_template = Some(dabforge_config::SlideTemplate { layers: vec![dabforge_config::SlideLayer::Fill { color: "#203040".into() }] });
        assert_eq!(notice_slide(&sls, &st, &assets, &words, "").get_pixel(5, 5), &image::Rgb([0x20, 0x30, 0x40]));
        assert_eq!(notice_slide(&sls, &st, &assets, &picture, "").get_pixel(5, 5), &image::Rgb([10, 200, 30]), "a picture goes before the template");
        // the words of a notice with a picture: over it, where the template has its texts
        let mut t = sls.notice_template.clone().unwrap();
        t.layers.push(dabforge_config::SlideLayer::Text {
            field: "line1".into(),
            text: None,
            font: String::new(),
            size: 40,
            min_size: 40,
            color: "#ffffff".into(),
            x: 0,
            y: 40,
            w: 320,
            align: "left".into(),
            lines: 1,
            upper: false,
            spacing: 0.0,
            follow: false,
        });
        sls.notice_template = Some(t);
        let labelled = dabforge_config::Notice { label: "MMMM".into(), ..picture.clone() };
        let img = notice_slide(&sls, &st, &assets, &labelled, "");
        assert_eq!(img.get_pixel(300, 200), &image::Rgb([10, 200, 30]), "the picture stays under the words");
        assert!(img.enumerate_pixels().filter(|(_, y, _)| *y < 45).any(|(_, _, p)| p.0.iter().all(|&c| c > 240)), "the label is written over it");
        // else its look
        sls.notice_template = None;
        assert_eq!(notice_slide(&sls, &st, &assets, &words, ""), notice(&st, &assets, &words));
        std::fs::remove_dir_all(&dir).ok();
    }
}
