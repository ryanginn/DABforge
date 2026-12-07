//! Cover art lookup by artist and title (iTunes Search or Deezer), with a small cache.
//!
//! A cover is kept as a JPEG at the size a slide can show, not as it came: a decoded 600 px one is
//! 1 MB, a 1000 px one 3 MB, and a cache of them per station grew to gigabytes. Decoded at that size
//! it is still 0.3 MB; as a JPEG some 30-50 kB, decoded again in a couple of milliseconds when used.

use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::time::Duration;

use image::RgbImage;
use serde_json::Value;

/// Covers kept per station: songs come back within a few hours; as JPEGs this is a few MB at most.
const KEPT: usize = 100;

/// Bytes a kept cover may take: quality goes down until it fits.
const COVER_BYTES: usize = 60_000;

/// The smallest size that still fills the whole slide: nothing draws a cover bigger.
fn slide_size(img: RgbImage) -> RgbImage {
    let (w, h) = (u64::from(img.width()), u64::from(img.height()));
    let (sw, sh) = (u64::from(dabforge_sls::W), u64::from(dabforge_sls::H));
    if w <= sw || h <= sh {
        return img;
    }
    // the side that reaches the slide's edge last sets the scale
    let (nw, nh) = if sw * h >= sh * w { (sw, (h * sw).div_ceil(w)) } else { ((w * sh).div_ceil(h), sh) };
    image::imageops::resize(&img, nw as u32, nh as u32, image::imageops::FilterType::Lanczos3)
}

/// The cover as it is kept: at slide size, as a JPEG.
fn kept(img: RgbImage) -> Vec<u8> {
    dabforge_sls::encode_jpeg_plain(&slide_size(img), COVER_BYTES)
}

pub struct Covers {
    agent: ureq::Agent,
    /// "itunes", "deezer" or "off"
    pub service: String,
    /// JPEG of the cover, None when none was found
    cache: HashMap<String, Option<Vec<u8>>>,
    order: VecDeque<String>,
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            b' ' => "+".to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

impl Covers {
    pub fn new(service: &str) -> Self {
        Self { agent: ureq::AgentBuilder::new().timeout(Duration::from_secs(4)).build(), service: service.to_string(), cache: HashMap::new(), order: VecDeque::new() }
    }

    fn json(&self, url: &str) -> Option<Value> {
        self.agent.get(url).call().ok()?.into_json().ok()
    }

    fn image(&self, url: &str) -> Option<Vec<u8>> {
        let mut buf = Vec::new();
        self.agent.get(url).call().ok()?.into_reader().take(4_000_000).read_to_end(&mut buf).ok()?;
        dabforge_sls::load_rgb(&buf).map(kept).filter(|j| !j.is_empty())
    }

    fn lookup(&self, artist: &str, title: &str) -> Option<Vec<u8>> {
        match self.service.as_str() {
            "off" => None,
            "deezer" => {
                let q = format!("artist:\"{artist}\" track:\"{title}\"");
                let v = self.json(&format!("https://api.deezer.com/search?limit=1&q={}", enc(&q)))?;
                let url = v.pointer("/data/0/album/cover_xl").or_else(|| v.pointer("/data/0/album/cover_big"))?.as_str()?;
                self.image(url)
            }
            _ => {
                let term = enc(&format!("{artist} {title}"));
                let v = self.json(&format!("https://itunes.apple.com/search?media=music&entity=song&limit=1&term={term}"))?;
                let url = v.pointer("/results/0/artworkUrl100")?.as_str()?.replace("100x100bb", "600x600bb");
                self.image(&url)
            }
        }
    }

    /// The cover: from `url` when the playout gives one, else looked up; None when nothing is found.
    pub fn get(&mut self, artist: &str, title: &str, url: Option<&str>) -> Option<RgbImage> {
        let key = format!("{}\u{1}{}\u{1}{}", artist.to_lowercase(), title.to_lowercase(), url.unwrap_or(""));
        if let Some(c) = self.cache.get(&key) {
            return c.as_deref().and_then(dabforge_sls::load_rgb);
        }
        let found = url.and_then(|u| self.image(u)).or_else(|| self.lookup(artist, title));
        let img = found.as_deref().and_then(dabforge_sls::load_rgb);
        self.cache.insert(key.clone(), found);
        self.order.push_back(key);
        if self.order.len() > KEPT {
            if let Some(old) = self.order.pop_front() {
                self.cache.remove(&old);
            }
        }
        img
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_are_kept_at_slide_size() {
        let at = |w, h| {
            let i = slide_size(RgbImage::new(w, h));
            (i.width(), i.height())
        };
        assert_eq!(at(600, 600), (320, 320));
        assert_eq!(at(1000, 1000), (320, 320));
        // a wide one still fills the height
        assert_eq!(at(1000, 500), (480, 240));
        // a small one stays as it is
        assert_eq!(at(300, 300), (300, 300));
    }

    #[test]
    fn covers_are_kept_small() {
        // a busy picture, which compresses badly
        let img = RgbImage::from_fn(600, 600, |x, y| image::Rgb([((x * 7) ^ (y * 13)) as u8, (x * y) as u8, (x + y * 3) as u8]));
        let jpeg = kept(img);
        assert!(jpeg.len() <= COVER_BYTES, "{} bytes", jpeg.len());
        let back = dabforge_sls::load_rgb(&jpeg).expect("a kept cover decodes");
        assert_eq!(back.dimensions(), (320, 320));
    }

    /// Mean difference per channel between two pictures of one size.
    fn mean_diff(a: &RgbImage, b: &RgbImage) -> [f64; 3] {
        let mut d = [0f64; 3];
        for (p, q) in a.pixels().zip(b.pixels()) {
            for c in 0..3 {
                d[c] += f64::from(p[c].abs_diff(q[c]));
            }
        }
        d.map(|x| x / f64::from(a.width() * a.height()))
    }

    #[test]
    fn a_kept_cover_looks_like_the_cover() {
        // smooth colours, as most covers have: what comes back must be the same picture
        let img = RgbImage::from_fn(600, 600, |x, y| image::Rgb([(x * 255 / 600) as u8, (y * 255 / 600) as u8, 200 - ((x + y) * 100 / 1200) as u8]));
        let want = slide_size(img.clone());
        let back = dabforge_sls::load_rgb(&kept(img)).expect("a kept cover decodes");
        let d = mean_diff(&want, &back);
        assert!(d.iter().all(|&x| x < 4.0), "mean difference per channel {d:?}");
    }
}
