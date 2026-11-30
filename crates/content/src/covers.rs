//! Cover art lookup by artist and title (iTunes Search or Deezer), with a small cache.

use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::time::Duration;

use image::RgbImage;
use serde_json::Value;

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
        dabforge_sls::load_rgb(&buf)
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
        if self.order.len() > 200 {
            if let Some(old) = self.order.pop_front() {
                self.cache.remove(&old);
            }
        }
        found
    }
}
