//! Cover art lookup by artist and title (iTunes Search or Deezer), with a small cache.
//!
//! A cover is kept at the size a slide can show, not as it came: a 600 px one is 1 MB, a 1000 px
//! one 3 MB, and a cache of them per station grew to gigabytes.

use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::time::Duration;

use image::RgbImage;
use serde_json::Value;

/// Covers kept per station: songs come back within a few hours; at slide size this is ~30 MB at most.
const KEPT: usize = 100;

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

pub struct Covers {
    agent: ureq::Agent,
    /// "itunes", "deezer" or "off"
    pub service: String,
    cache: HashMap<String, Option<RgbImage>>,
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

    fn image(&self, url: &str) -> Option<RgbImage> {
        let mut buf = Vec::new();
        self.agent.get(url).call().ok()?.into_reader().take(4_000_000).read_to_end(&mut buf).ok()?;
        dabforge_sls::load_rgb(&buf).map(slide_size)
    }

    fn lookup(&self, artist: &str, title: &str) -> Option<RgbImage> {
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
            return c.clone();
        }
        let found = url.and_then(|u| self.image(u)).or_else(|| self.lookup(artist, title));
        self.cache.insert(key.clone(), found.clone());
        self.order.push_back(key);
        if self.order.len() > KEPT {
            if let Some(old) = self.order.pop_front() {
                self.cache.remove(&old);
            }
        }
        found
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
}
