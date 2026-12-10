//! "Now playing" from a file, an HTTP JSON API or pushes of the playout.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use dabforge_config::NowPlaying;
use parking_lot::Mutex;
use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Item {
    pub artist: String,
    pub title: String,
    pub cover_url: Option<String>,
    pub duration_s: Option<u32>,
    /// the song after this one (artist, title), when the playout tells it
    pub next: Option<(String, String)>,
}

impl Item {
    /// "Artist - Title"; without " - " the whole line is the title (jingle, programme, station text).
    pub fn from_line(line: &str) -> Item {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        match line.split_once(" - ") {
            Some((a, t)) if !a.trim().is_empty() && !t.trim().is_empty() => Item { artist: a.trim().to_string(), title: t.trim().to_string(), ..Default::default() },
            _ => Item { title: line.trim().to_string(), ..Default::default() },
        }
    }

    /// The song a station's own text names: "Artist - Title", also after a "Name: " and before a
    /// " / " or " | " (what such texts put around the song).
    pub fn from_text(text: &str) -> Item {
        let line = text.replace("\\/", "/").split_whitespace().collect::<Vec<_>>().join(" ");
        let Some((left, right)) = line.split_once(" - ") else { return Item { title: line, ..Default::default() } };
        let artist = left.rsplit_once(": ").map(|(_, a)| a).unwrap_or(left).trim();
        let title = right.split(" / ").next().unwrap_or(right).split(" | ").next().unwrap_or(right).trim();
        if artist.is_empty() || title.is_empty() {
            return Item { title: line, ..Default::default() };
        }
        Item { artist: artist.to_string(), title: title.to_string(), ..Default::default() }
    }

    pub fn is_song(&self) -> bool {
        !self.artist.is_empty() && !self.title.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        self.artist.is_empty() && self.title.is_empty()
    }

    /// The same song whatever the case, the spaces and the punctuation: what a playout says comes
    /// next against what its stream then names.
    pub fn same_song(&self, other: &Item) -> bool {
        let key = |i: &Item| format!("{}{}", i.artist, i.title).chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
        !self.is_empty() && key(self) == key(other)
    }
}

/// The song a playout says comes next, and when it starts there.
#[derive(Debug, Clone, PartialEq)]
pub struct Upcoming {
    pub item: Item,
    /// when it starts at the playout: when it was told, plus the seconds it had to go
    pub at: Instant,
}

/// Shared slot of the song that comes next (web API); None when none is known or it was called off.
pub type UpcomingSlot = Arc<Mutex<Option<Upcoming>>>;

/// Value at a key path: "data.0.artist"; "a|b" gives b when a is missing or empty.
pub fn json_path(v: &Value, path: &str) -> Option<String> {
    for alt in path.split('|') {
        let mut cur = v;
        let mut ok = true;
        for key in alt.trim().split('.').filter(|k| !k.is_empty()) {
            let next = match cur {
                Value::Array(a) => key.parse::<usize>().ok().and_then(|i| a.get(i)),
                Value::Object(o) => o.get(key),
                _ => None,
            };
            match next {
                Some(n) => cur = n,
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok {
            continue;
        }
        let s = match cur {
            Value::String(s) => s.trim().to_string(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            _ => String::new(),
        };
        if !s.is_empty() {
            return Some(s);
        }
    }
    None
}

/// Shared slot a pushed item lands in (web API).
pub type PushSlot = Arc<Mutex<Option<Item>>>;

pub enum Source {
    File { path: String, modified: Option<SystemTime>, last: Option<Item> },
    Http { cfg: NowPlaying, next: Instant, last: Option<Item>, agent: ureq::Agent },
    Push { slot: PushSlot, last: Option<Item> },
}

impl Source {
    pub fn new(cfg: &NowPlaying, push: PushSlot) -> Source {
        match cfg {
            NowPlaying::File { path } => Source::File { path: path.clone(), modified: None, last: None },
            NowPlaying::Http { .. } => Source::Http { cfg: cfg.clone(), next: Instant::now(), last: None, agent: ureq::AgentBuilder::new().timeout(Duration::from_secs(5)).build() },
            // the audio input pushes the title of the stream when its audio is played; the programme itself
            // pushes the song it reads out of the station's own text
            NowPlaying::Push | NowPlaying::Icy | NowPlaying::Text => Source::Push { slot: push, last: None },
        }
    }

    /// The current item when it changed since the last call.
    pub fn poll(&mut self, now: Instant) -> Option<Item> {
        let (item, last) = match self {
            Source::File { path, modified, last } => {
                let m = std::fs::metadata(&*path).and_then(|m| m.modified()).ok();
                if m.is_none() || m == *modified {
                    return None;
                }
                *modified = m;
                let text = std::fs::read_to_string(&*path).ok()?;
                // first line that is not a DL parameter block
                let line = text.lines().find(|l| !l.trim().is_empty() && !l.starts_with("#####") && !l.contains('='))?;
                (Item::from_line(line), last)
            }
            Source::Http { cfg, next, last, agent } => {
                if now < *next {
                    return None;
                }
                let NowPlaying::Http { url, interval_s, artist, title, cover, duration, next_artist, next_title } = cfg else { return None };
                *next = now + Duration::from_secs(u64::from((*interval_s).max(1)));
                let body = agent.get(url).call().ok()?.into_string().ok()?;
                // an answer that is no JSON is the line itself: "Artist - Title"
                let Ok(v) = serde_json::from_str::<Value>(&body) else {
                    let item = Item::from_text(&body);
                    if last.as_ref() == Some(&item) {
                        return None;
                    }
                    *last = Some(item.clone());
                    return Some(item);
                };
                let item = Item {
                    artist: json_path(&v, artist).unwrap_or_default(),
                    title: json_path(&v, title).unwrap_or_default(),
                    cover_url: cover.as_deref().and_then(|k| json_path(&v, k)),
                    duration_s: duration.as_deref().and_then(|k| json_path(&v, k)).and_then(|d| d.parse::<f32>().ok()).map(|d| d as u32),
                    next: {
                        let get = |k: &Option<String>| k.as_deref().and_then(|k| json_path(&v, k)).unwrap_or_default();
                        let (a, t) = (get(next_artist), get(next_title));
                        (!a.is_empty() || !t.is_empty()).then_some((a, t))
                    },
                };
                (item, last)
            }
            Source::Push { slot, last } => {
                let item = slot.lock().clone()?;
                (item, last)
            }
        };
        if last.as_ref() == Some(&item) {
            return None;
        }
        *last = Some(item.clone());
        Some(item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines() {
        assert_eq!(Item::from_line("Artist  -  Song - Remix").artist, "Artist");
        assert_eq!(Item::from_line("Artist - Song - Remix").title, "Song - Remix");
        let j = Item::from_line("Radio Jingle");
        assert!(!j.is_song());
        assert_eq!(j.title, "Radio Jingle");
    }

    #[test]
    fn the_same_song_whatever_its_spelling() {
        let a = Item::from_line("Artist & Co - Song (Remix)");
        assert!(a.same_song(&Item { artist: "ARTIST and CO".replace("and", "&"), title: "song remix".into(), ..Default::default() }));
        assert!(!a.same_song(&Item::from_line("Artist & Co - Other Song")));
        assert!(!Item::default().same_song(&Item::default()));
    }

    #[test]
    fn paths() {
        let v: Value = serde_json::json!({"data": [{"artist": "", "performer": "A", "title": "T", "len": 180}]});
        assert_eq!(json_path(&v, "data.0.artist|data.0.performer").as_deref(), Some("A"));
        assert_eq!(json_path(&v, "data.0.len").as_deref(), Some("180"));
        assert_eq!(json_path(&v, "data.1.title"), None);
    }
}
