//! What every slide is drawn from: the style and the pictures of a station; the notice slide; and
//! the choice of the look for a song. The looks themselves are in `looks`.

use dabforge_config::{Notice, Sls};
use image::{RgbImage, RgbaImage};

use crate::draw::{self, Color};
use crate::looks::{self, Extra};
#[cfg(feature = "house")]
use crate::text::Font;
use crate::text::PAIRS;

#[derive(Debug, Clone, PartialEq)]
pub struct Style {
    /// the look, one of `looks::LOOKS`
    pub kind: String,
    /// where the colours of a look come from: "cover", "logo" or "own" (the accent)
    pub colours: String,
    /// the logo: "" (where the look has it), "top", "bottom" or "off"
    pub logo_at: String,
    pub next_label: String,
    pub recent_label: String,
    /// the look of the notice slides ("": the first)
    pub notice_look: String,
    /// the colour of the notice slides; None: the station's own, the logo's, else a warm orange
    pub notice_colour: Option<Color>,
    /// the station's own colour; None: taken from the cover or the logo
    pub accent: Option<Color>,
    /// colour of the song title where a look has one of its own
    pub accent2: Option<Color>,
    /// the "now playing" label of the looks that have one
    pub now_label: String,
    /// label colour from the cover
    pub label_from_cover: bool,
    /// a word next to the wide logo, e.g. the name of a side channel
    pub station_tag: Option<String>,
    /// that word as a pill in the top left corner instead
    pub station_tag_top: bool,
    pub font_artist: String,
    pub font_song: String,
    pub font_label: String,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            kind: looks::LOOKS[0].0.into(),
            colours: "cover".into(),
            logo_at: String::new(),
            next_label: "NEXT".into(),
            recent_label: "EARLIER".into(),
            notice_look: String::new(),
            notice_colour: None,
            accent: None,
            accent2: None,
            now_label: "NOW PLAYING".into(),
            label_from_cover: true,
            station_tag: None,
            station_tag_top: false,
            font_artist: String::new(),
            font_song: String::new(),
            font_label: String::new(),
        }
    }
}

impl Style {
    #[cfg(feature = "house")]
    pub(crate) fn font(&self, set: &str, default: &str) -> Font {
        Font::get(if set.is_empty() { default } else { set })
    }

    /// The style a station's slide settings ask for.
    pub fn of(s: &Sls) -> Style {
        let pair = s.fonts.as_deref().and_then(|id| PAIRS.iter().find(|p| p.0 == id));
        let d = Style::default();
        Style {
            kind: looks::canonical(s.style.as_deref().unwrap_or("")).to_string(),
            colours: s.colours.clone().unwrap_or(d.colours),
            logo_at: s.logo_at.clone().unwrap_or_default(),
            next_label: s.next_label.clone().unwrap_or(d.next_label),
            recent_label: s.recent_label.clone().unwrap_or(d.recent_label),
            notice_look: s.notice_look.clone().unwrap_or_default(),
            notice_colour: s.notice_colour.as_deref().and_then(parse_color),
            accent: s.accent.as_deref().and_then(parse_color),
            accent2: s.accent2.as_deref().and_then(parse_color),
            now_label: s.now_label.clone().unwrap_or(d.now_label),
            station_tag: s.station_tag.clone(),
            font_artist: s.font_artist.clone().or_else(|| pair.map(|p| p.2.to_string())).unwrap_or_default(),
            font_song: s.font_song.clone().or_else(|| pair.map(|p| p.3.to_string())).unwrap_or_default(),
            font_label: s.font_label.clone().unwrap_or_default(),
            ..d
        }
    }
}

/// Station pictures: the square logo and the wide logo with transparency.
#[derive(Default, Clone)]
pub struct Assets {
    pub logo: Option<RgbImage>,
    pub logo_wide: Option<RgbaImage>,
    /// a wordmark some looks put under the cover
    pub wordmark: Option<RgbaImage>,
}

impl Assets {
    /// The logos named in a station's slide settings, read from their files.
    pub fn load(s: &Sls) -> Assets {
        let read = |p: &Option<String>| p.as_ref().filter(|p| !p.trim().is_empty()).and_then(|p| std::fs::read(p).ok());
        Assets {
            logo: read(&s.logo).and_then(|b| crate::load_rgb(&b)),
            logo_wide: read(&s.logo_wide).and_then(|b| crate::load_rgba(&b)),
            wordmark: read(&s.wordmark).and_then(|b| crate::load_rgba(&b)),
        }
    }
}

pub fn parse_color(s: &str) -> Option<Color> {
    let v = s.trim().trim_start_matches('#');
    if v.len() != 6 {
        return None;
    }
    let n = u32::from_str_radix(v, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

/// A colour light and strong enough to read as text on a dark ground.
#[cfg(feature = "house")]
pub(crate) fn readable(c: Color) -> Color {
    let (h, l, s) = draw::rgb_to_hls(c);
    draw::hls_to_rgb(h, l.clamp(0.60, 0.72), s.clamp(0.55, 0.90))
}

/// A colour fit to fill a field with.
pub(crate) fn accent_fill(c: Color) -> Color {
    let (h, l, s) = draw::rgb_to_hls(c);
    draw::hls_to_rgb(h, l.clamp(0.60, 0.74), s.clamp(0.45, 0.80))
}

/// The notice slide in its look: the notice's own, else the station's, else the first.
pub fn notice(st: &Style, assets: &Assets, n: &Notice) -> RgbImage {
    #[cfg(feature = "house")]
    if n.look.is_none() && st.notice_look.is_empty() {
        if let Some(img) = crate::house::house_notice(st, assets, n) {
            return img;
        }
    }
    crate::notices::render(n.look.as_deref().unwrap_or(&st.notice_look), st, assets, n)
}

/// The slide of a silent station: a headline and a line under it, in the look of its notices.
pub fn silence(st: &Style, assets: &Assets, title: &str, text: &str) -> RgbImage {
    notice(st, assets, &Notice { headline: title.into(), line: text.into(), ..Default::default() })
}

/// Now-playing slide in the look of the style; `artist` empty: a programme / jingle title alone.
pub fn song_with(st: &Style, assets: &Assets, artist: &str, title: &str, cover: Option<&RgbImage>, extra: &Extra) -> RgbImage {
    #[cfg(feature = "house")]
    if let Some(img) = crate::house::song(st, assets, artist, title, cover) {
        return img;
    }
    looks::render(st, assets, artist, title, cover, extra).unwrap_or_else(|| {
        // a name that is no look: the first one
        looks::render(&Style { kind: looks::LOOKS[0].0.into(), ..st.clone() }, assets, artist, title, cover, extra).expect("the first look")
    })
}

pub fn song(st: &Style, assets: &Assets, artist: &str, title: &str, cover: Option<&RgbImage>) -> RgbImage {
    song_with(st, assets, artist, title, cover, &Extra::default())
}

/// Station slide without a song (ads, talk, silence): the logo large and an optional line.
pub fn station(st: &Style, assets: &Assets, line: &str, extra: &Extra) -> RgbImage {
    #[cfg(feature = "house")]
    if let Some(img) = crate::house::station(st, assets, line) {
        return img;
    }
    let kind = match looks::canonical(&st.kind) {
        // looks made around a cover have little to show without one
        "split" | "diagonal" | "caption" | "band" | "circle" | "triptych" | "lower" | "frame" | "polaroid" | "nownext" | "recent" => "logo",
        k => k,
    };
    song_with(&Style { kind: kind.into(), ..st.clone() }, assets, "", line, None, extra)
}

/// The looks there are: those of the operator's own stations first, in a build that has them.
pub fn all_looks() -> Vec<(&'static str, &'static str, &'static str)> {
    let mut v: Vec<(&str, &str, &str)> = Vec::new();
    #[cfg(feature = "house")]
    v.extend(crate::house::LOOKS);
    v.extend(looks::LOOKS);
    v
}
