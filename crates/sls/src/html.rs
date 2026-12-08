//! Looks made of a web page: `<folder of looks>/<name>/index.html`, with its CSS, scripts, pictures
//! and fonts beside it. The page defines `window.render(slide)`; DABforge hands it what the slide
//! shows (see `data`) and a browser without a window takes a picture of 320x240 pixels of it.
//! A look like that is added or changed by putting files into the folder, without building
//! anything. The fonts built into DABforge are written to `<folder>/_fonts/` with a `fonts.css`
//! that names each of them, and `<folder>/_lib/dabforge.js` with helpers that fit and draw text
//! the way the built-in looks do, for a page that wants them.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use dabforge_config::Notice;
use image::{RgbImage, RgbaImage};
use serde_json::{json, Value};

use crate::draw::{self, Color};
use crate::looks::Extra;
use crate::styles::{Assets, Style};

/// Draws the page `index.html` with the slide `data` (JSON): the picture, or why not. "none":
/// the page has no slide of this kind (its `render` returned false).
pub type Renderer = dyn Fn(&Path, &str) -> Result<RgbImage, String> + Send + Sync;

static DIR: OnceLock<PathBuf> = OnceLock::new();
static RENDERER: OnceLock<Box<Renderer>> = OnceLock::new();

/// The helpers for the pages (`_lib/dabforge.js`).
const LIB: &str = include_str!("../looks/dabforge.js");

/// The folder of the looks; the built-in fonts and the helpers are written into it for the pages.
/// A relative one is taken from the working folder: the browser is handed whole paths.
pub fn set_dir(dir: PathBuf) {
    let dir = if dir.is_absolute() { dir } else { std::env::current_dir().map(|c| c.join(&dir)).unwrap_or(dir) };
    write_fonts(&dir);
    write_if_changed(&dir.join("_lib"), "dabforge.js", LIB.as_bytes());
    let _ = DIR.set(dir);
}

/// What draws the pages (a browser without a window, in the program).
pub fn set_renderer(r: Box<Renderer>) {
    let _ = RENDERER.set(r);
}

pub fn dir() -> Option<&'static Path> {
    DIR.get().map(PathBuf::as_path)
}

fn clean(name: &str) -> Option<&str> {
    (!name.is_empty() && !name.starts_with('_') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')).then_some(name)
}

/// The page of the look `name`, when the folder of looks has one.
pub fn page(name: &str) -> Option<PathBuf> {
    let p = dir()?.join(clean(name)?).join("index.html");
    p.is_file().then_some(p)
}

/// The looks of the folder: (id, name, what it shows), from the `<title>` of the page and its
/// `<meta name="description">`.
pub fn looks() -> Vec<(String, String, String)> {
    let Some(d) = dir() else { return Vec::new() };
    let Ok(entries) = std::fs::read_dir(d) else { return Vec::new() };
    let mut out: Vec<(String, String, String)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let id = e.file_name().to_string_lossy().into_owned();
            let page = d.join(clean(&id)?).join("index.html");
            let text = std::fs::read_to_string(&page).ok()?;
            let between = |a: &str, b: &str| text.split_once(a).and_then(|(_, r)| r.split_once(b)).map(|(v, _)| v.trim().to_string());
            let name = between("<title>", "</title>").filter(|t| !t.is_empty()).unwrap_or_else(|| id.clone());
            let what = between("name=\"description\" content=\"", "\"").unwrap_or_default();
            Some((id, name, what))
        })
        .collect();
    out.sort();
    out
}

/// The picture of the look `name` for `data`; None when the folder has no such look, the page has
/// no slide of this kind, or it could not be drawn (said in the log, once a minute at most).
pub fn render(name: &str, data: &Value) -> Option<RgbImage> {
    let page = page(name)?;
    let r = RENDERER.get()?;
    match r(&page, &data.to_string()) {
        Ok(img) if img.dimensions() == (crate::W, crate::H) => Some(img),
        Ok(img) => Some(draw::crop_to(&img, crate::W, crate::H)),
        Err(e) if e == "none" => None,
        Err(e) => {
            static LAST: Mutex<Option<Instant>> = Mutex::new(None);
            let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
            if last.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
                eprintln!("look {name}: {e}; the built-in look draws the slide");
                *last = Some(Instant::now());
            }
            None
        }
    }
}

fn hex(c: Color) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            out.push(if i <= c.len() { char::from(A[((n >> shift) & 63) as usize]) } else { '=' });
        }
    }
    out
}

fn png_url(img: &RgbaImage) -> Option<String> {
    let mut buf = std::io::Cursor::new(Vec::new());
    img.write_to(&mut buf, image::ImageFormat::Png).ok()?;
    Some(format!("data:image/png;base64,{}", base64(buf.get_ref())))
}

fn jpeg_url(img: &RgbImage) -> Option<String> {
    let mut buf = Vec::new();
    let enc = jpeg_encoder::Encoder::new(&mut buf, 92);
    enc.encode(img.as_raw(), img.width() as u16, img.height() as u16, jpeg_encoder::ColorType::Rgb).ok()?;
    Some(format!("data:image/jpeg;base64,{}", base64(&buf)))
}

/// What a page gets: `kind` ("song", "station", "notice"), the texts, the pictures (as data:
/// URLs), the station's colours and fonts, the cover's and the logo's own colour, and the
/// notice with its rows. See docs/LOOKS.md.
#[allow(clippy::too_many_arguments)]
pub fn data(kind: &str, st: &Style, assets: &Assets, artist: &str, title: &str, cover: Option<&RgbImage>, extra: Option<&Extra>, notice: Option<&Notice>) -> Value {
    let colour = |c: Option<Color>| c.map(hex);
    let vivid_cover = cover.and_then(draw::vivid_color);
    let vivid_logo = assets.logo.as_ref().and_then(draw::vivid_color);
    let notice = notice.map(|n| {
        json!({
            "label": n.label, "headline": n.headline, "line": n.line, "big": n.big, "footer": n.footer, "icon": n.icon,
            "rows": n.rows.iter().map(|r| json!({"icon": r.icon, "text": r.text, "note": r.note})).collect::<Vec<_>>(),
        })
    });
    // the icons a notice may name, white on transparent, for a page to colour
    let icons: serde_json::Map<String, Value> = if notice.is_some() {
        crate::icons::ICONS
            .iter()
            .filter_map(|k| {
                let m = crate::icons::mask(k, ICON_PX)?;
                let white = RgbaImage::from_fn(ICON_PX, ICON_PX, |x, y| image::Rgba([255, 255, 255, m.get_pixel(x, y).0[0]]));
                Some((k.to_string(), Value::from(png_url(&white)?)))
            })
            .collect()
    } else {
        Default::default()
    };
    json!({
        "version": 1,
        "kind": kind,
        "width": crate::W,
        "height": crate::H,
        "artist": artist,
        "title": title,
        "label": st.now_label,
        "next_label": st.next_label,
        "recent_label": st.recent_label,
        "station": extra.map(|e| e.station.clone()).unwrap_or_default(),
        "cover": cover.and_then(jpeg_url),
        "logo": assets.logo.as_ref().and_then(|l| png_url(&image::DynamicImage::ImageRgb8(l.clone()).to_rgba8())),
        "logo_wide": assets.logo_wide.as_ref().and_then(png_url),
        "wordmark": assets.wordmark.as_ref().and_then(png_url),
        "colours": {
            "from": st.colours,
            "accent": colour(st.accent),
            "accent2": colour(st.accent2),
            "notice": colour(st.notice_colour),
            "cover": colour(vivid_cover),
            "logo": colour(vivid_logo),
            "label_from_cover": st.label_from_cover,
        },
        "logo_at": st.logo_at,
        "station_tag": st.station_tag,
        "station_tag_top": st.station_tag_top,
        "fonts": {"artist": st.font_artist, "song": st.font_song, "label": st.font_label},
        "next": extra.and_then(|e| e.next.as_ref()).map(|(a, t)| json!({"artist": a, "title": t})),
        "clock": extra.and_then(|e| e.clock.as_ref()).map(|(t, d)| json!({"time": t, "date": d})),
        "recent": extra.map(|e| e.recent.iter().filter_map(jpeg_url).collect::<Vec<_>>()).unwrap_or_default(),
        "notice": notice,
        "icons": icons,
    })
}

/// The side of the icons handed to the pages, larger than any slide draws them.
const ICON_PX: u32 = 96;

/// The built-in fonts, for the pages: `_fonts/<name>.ttf` and `_fonts/fonts.css` with a
/// `@font-face` for each (its family is the name, e.g. "anton").
fn write_fonts(dir: &Path) {
    let fonts = dir.join("_fonts");
    let mut css = String::from("/* written by DABforge: the fonts built into it */\n");
    for (name, bytes) in crate::text::BUILTIN {
        write_if_changed(&fonts, &format!("{name}.ttf"), bytes);
        css.push_str(&format!("@font-face {{ font-family: \"{name}\"; src: url(\"{name}.ttf\"); }}\n"));
    }
    write_if_changed(&fonts, "fonts.css", css.as_bytes());
}

/// Writes `dir/name` unless it holds `bytes` already (a folder that cannot be written to is left).
fn write_if_changed(dir: &Path, name: &str, bytes: &[u8]) {
    let file = dir.join(name);
    if std::fs::read(&file).ok().as_deref() != Some(bytes) {
        let _ = std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&file, bytes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_as_the_browser_reads_it() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn the_data_of_a_song_and_of_a_notice() {
        let st = Style { accent: Some([10, 20, 30]), ..Default::default() };
        let cover = RgbImage::from_pixel(10, 10, image::Rgb([200, 30, 30]));
        let d = data("song", &st, &Assets::default(), "An Artist", "A Song", Some(&cover), None, None);
        assert_eq!((d["kind"].as_str(), d["artist"].as_str(), d["colours"]["accent"].as_str()), (Some("song"), Some("An Artist"), Some("#0a141e")));
        assert!(d["cover"].as_str().is_some_and(|c| c.starts_with("data:image/jpeg;base64,/9j/")));
        let n = Notice { headline: "Call us".into(), big: "123".into(), ..Default::default() };
        let d = data("notice", &st, &Assets::default(), "", "", None, None, Some(&n));
        assert_eq!((d["notice"]["headline"].as_str(), d["cover"].is_null()), (Some("Call us"), true));
    }
}
