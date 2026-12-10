//! What one encoder output sends as PAD: the label (song title with DL Plus, other texts in rotation
//! with the DL Plus "stop"), the slide (cover card, notices, station slide). The rules:
//! a new song shows its title at once and holds it, a notice never cuts in during the first
//! seconds of a song, jingles without an artist do not change the slide.

pub mod covers;
pub mod journaline;
pub mod nowplaying;
pub mod radiodns;
pub mod spi;
pub mod swiftlink;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant, SystemTime};

use dabforge_config::{Dls, Sls};
use dabforge_pad::dls::content;
use dabforge_pad::{Label, PadEncoder, Slide, SlideParams};
use dabforge_sls::{Assets, Style};
use parking_lot::Mutex;

pub use nowplaying::{Item, PushSlot, Source, Upcoming, UpcomingSlot};

/// What the output sends now (for the web UI).
#[derive(Debug, Clone, Default)]
pub struct Status {
    pub item: Option<Item>,
    pub label: String,
    pub label_running: bool,
    /// "song", "notice", "station", "silence" or ""
    pub slide_kind: String,
    pub slide: Option<Arc<Vec<u8>>>,
    pub cover_found: bool,
    /// the cover of the current song (for previews in the slide editor)
    pub cover: Option<Arc<image::RgbImage>>,
    /// why the station's own text does not come (its address does not answer)
    pub error: Option<String>,
    /// the texts read from `dls.texts_file` now (they take turns with the texts of the config)
    pub file_texts: Vec<String>,
    /// labels sent (unix seconds, text), newest last, at most 200
    pub label_history: std::collections::VecDeque<(u64, String)>,
    /// slides sent (unix seconds, kind, JPEG), newest last, at most 30
    pub slide_history: std::collections::VecDeque<(u64, String, Arc<Vec<u8>>)>,
    /// the song the playout says comes next, and how far its slide is: "waiting" (to be sent),
    /// "sending", "ready" (all of it but its end went out: it shows when the song starts)
    pub next_slide: Option<(Item, &'static str)>,
    /// seconds from the start of a song at the playout to its start on air (measured)
    pub air_after_s: Option<f32>,
    /// the last slide sent ahead was whole so many seconds before its song started (negative: after)
    pub ahead_s: Option<f32>,
}

/// A slide sent ahead of its song is whole about so many seconds before the song starts.
const AHEAD_MARGIN_S: f32 = 4.0;
/// A song the playout said comes next and that did not start so long after its time is given up.
const NEXT_GIVE_UP: Duration = Duration::from_secs(30);

/// The slide of the song that comes next.
struct NextSlide {
    item: Item,
    /// when it starts at the playout
    at: Instant,
    jpeg: Option<Vec<u8>>,
    /// it went to the PAD encoder, held back for its end
    held: bool,
    /// all of it but its end went out
    ready_at: Option<Instant>,
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The clean-ups of `Dls::filters` on one name.
pub fn filter_text(s: &str, filters: &[String]) -> String {
    let mut t = s.to_string();
    let has = |f: &str| filters.iter().any(|x| x == f);
    let cut = |t: &mut String, words: &[&str]| {
        for w in words {
            for (open, close) in [("(", ")"), ("[", "]")] {
                let pat = format!("{open}{w}{close}").to_lowercase();
                while let Some(i) = t.to_lowercase().find(&pat) {
                    t.replace_range(i..i + pat.len(), "");
                }
            }
        }
    };
    if has("explicit") {
        cut(&mut t, &["explicit", "clean"]);
    }
    if has("radio_edit") {
        cut(&mut t, &["radio edit", "radio version", "original mix", "single version"]);
    }
    if has("caps") && t.chars().any(|c| c.is_alphabetic()) && !t.chars().any(|c| c.is_lowercase()) {
        t = t
            .split(' ')
            .map(|w| {
                let mut c = w.chars();
                match c.next() {
                    Some(f) => f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase(),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
    }
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn read_texts(path: &str) -> Vec<String> {
    std::fs::read_to_string(path).map(|t| dabforge_config::texts_of_file(&t)).unwrap_or_default()
}

pub struct Programme {
    /// the variables of the station on its mux, for texts that come while it runs
    vars: std::collections::BTreeMap<String, String>,
    dls: Dls,
    sls: Option<Sls>,
    style: Style,
    assets: Assets,
    covers: covers::Covers,
    pad: Arc<Mutex<PadEncoder>>,
    /// audio frames a second, each carrying the PAD: how fast slides go out
    pad_frames: f32,
    source: Option<Source>,
    pub status: Arc<Mutex<Status>>,
    item: Option<Item>,
    item_since: Instant,
    item_toggle: bool,
    texts: Vec<String>,
    texts_modified: Option<SystemTime>,
    rotation: usize,
    next_rotate: Instant,
    hold_until: Instant,
    notice_next: Instant,
    notice_until: Option<Instant>,
    song_slide: Option<Vec<u8>>,
    /// covers of the songs before this one (the latest first), for looks that show them
    recent: std::collections::VecDeque<image::RgbImage>,
    /// which notice comes next
    notice_turn: usize,
    /// the minute the clock look was drawn for
    clock_minute: Option<String>,
    /// the song is read out of the station's own text
    titles_from_text: bool,
    /// text from the station's own generator (dls.url or dls.file), kept by its thread
    url_text: Option<Arc<Mutex<Option<String>>>>,
    /// why that text does not come, as its thread found
    url_problem: Arc<Mutex<Option<String>>>,
    shown_url_text: Option<String>,
    /// seconds of silence of the source now (set by whoever measures it)
    silent_s: Arc<AtomicU32>,
    was_silent: bool,
    /// the slide of the silence is the one that goes out
    silence_shown: bool,
    /// the song the playout says comes next (pushed): its slide goes ahead, so that it shows
    /// when the song starts
    upcoming: Option<UpcomingSlot>,
    /// what was in it the last time (a change is acted on)
    upcoming_seen: Option<Upcoming>,
    next: Option<NextSlide>,
    /// seconds from the start of a song at the playout to its start on air here: measured on the
    /// songs before, else guessed from the delay of the sound
    air_after_s: f32,
    air_after_measured: bool,
    /// the text of a DLS circuit of SwiftLink (`dls.swiftlink`), kept by its watcher, and the
    /// version of it shown
    swift_text: Option<swiftlink::Slot>,
    swift_text_seen: Option<swiftlink::Output>,
    swift_label: Option<Label>,
    /// the slides of a slideshow circuit of SwiftLink (`sls.swiftlink`): they go out instead of
    /// the slides drawn here
    swift_slides: Option<swiftlink::Slot>,
    swift_slide_seen: Option<swiftlink::Output>,
    swift_problem: Arc<Mutex<Option<String>>>,
}

/// Fetch the station's text every `every`; the last good text stays on a failure. Ends with the
/// programme.
fn spawn_url_text(url: String, every: Duration, slot: Weak<Mutex<Option<String>>>, problem: Arc<Mutex<Option<String>>>) {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(15)).build();
    let mut failing = false;
    let _ = std::thread::Builder::new().name("dls-url".into()).spawn(move || loop {
        let answer = agent.get(&url).call().map_err(|e| e.to_string()).and_then(|r| r.into_string().map_err(|e| e.to_string()));
        *problem.lock() = answer.as_ref().err().map(|e| format!("no answer from {} ({})", dabforge_config::hide_logins(&url), e.rsplit(": ").next().unwrap_or(e)));
        let text = answer.ok().map(|t| t.replace("\\/", "/").replace("\\:", ":").split_whitespace().collect::<Vec<_>>().join(" "));
        let Some(slot) = slot.upgrade() else { return };
        // said once when it stops answering and once when it answers again
        if text.is_none() != failing {
            failing = text.is_none();
            eprintln!("DLS text from {}: {}", dabforge_config::hide_logins(&url), if failing { "no answer, the last text stays" } else { "answers again" });
        }
        match text {
            Some(t) if !t.is_empty() => *slot.lock() = Some(t),
            Some(_) => *slot.lock() = None,
            None => {}
        }
        drop(slot);
        std::thread::sleep(every);
    });
}

/// The station's text from a file: read again when the file changes. Ends with the programme.
fn spawn_file_text(path: String, slot: Weak<Mutex<Option<String>>>) {
    let _ = std::thread::Builder::new().name("dls-file".into()).spawn(move || {
        let mut seen: Option<SystemTime> = None;
        let mut first = true;
        loop {
            let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            let Some(slot) = slot.upgrade() else { return };
            if first || modified != seen {
                first = false;
                seen = modified;
                // a file of ODR-PadEnc (its DL Plus tags in a parameters block before the
                // text) stays whole, for `own_label`
                let text = std::fs::read_to_string(&path)
                    .ok()
                    .map(|t| if is_padenc_file(&t) { t.replace("\r\n", "\n") } else { t.split_whitespace().collect::<Vec<_>>().join(" ") })
                    .filter(|t| !t.trim().is_empty());
                *slot.lock() = text;
            }
            drop(slot);
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

/// A DLS file as ODR-PadEnc reads it: its parameters (DL Plus tags) in a block before the text.
fn is_padenc_file(t: &str) -> bool {
    t.starts_with("##### parameters { #####")
}

/// Local time as the slides show it ("14:27", "30.11.2026").
pub fn local_clock() -> (String, String) {
    let tm = local_tm();
    (format!("{:02}:{:02}", tm.tm_hour, tm.tm_min), format!("{:02}.{:02}.{}", tm.tm_mday, tm.tm_mon + 1, tm.tm_year + 1900))
}

/// Local hour (0..23) and day of the week (1 = Monday .. 7 = Sunday).
fn local_hour_weekday() -> (u8, u8) {
    let tm = local_tm();
    (tm.tm_hour as u8, if tm.tm_wday == 0 { 7 } else { tm.tm_wday as u8 })
}

fn local_tm() -> libc::tm {
    let t = SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as libc::time_t;
    // SAFETY: localtime_r fills the struct it is given and keeps no pointer to it
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    }
}

impl Programme {
    pub fn new(dls: Option<Dls>, sls: Option<Sls>, source: Option<Source>, pad: Arc<Mutex<PadEncoder>>) -> Self {
        let dls = dls.unwrap_or_default();
        let style = sls.as_ref().map(Style::of).unwrap_or_default();
        let assets = sls.as_ref().map(Assets::load).unwrap_or_default();
        let covers = covers::Covers::new(sls.as_ref().and_then(|s| s.covers.as_deref()).unwrap_or("itunes"));
        let now = Instant::now();
        // the first notice after its time, not at once: the song or the station comes first
        let first_notice = now + Duration::from_secs(u64::from(sls.as_ref().and_then(|s| s.notice_every_s).unwrap_or(180)));
        let url_problem: Arc<Mutex<Option<String>>> = Arc::default();
        let url_text = dls.url.clone().filter(|u| !u.trim().is_empty()).map(|url| {
            let slot = Arc::new(Mutex::new(None));
            spawn_url_text(url, Duration::from_secs(u64::from(dls.url_every_s.unwrap_or(10).max(2))), Arc::downgrade(&slot), url_problem.clone());
            slot
        });
        let url_text = url_text.or_else(|| {
            dls.file.clone().filter(|f| !f.trim().is_empty()).map(|file| {
                let slot = Arc::new(Mutex::new(None));
                spawn_file_text(file, Arc::downgrade(&slot));
                slot
            })
        });
        let swift_problem: Arc<Mutex<Option<String>>> = Arc::default();
        let watch = |c: Option<&dabforge_config::SwiftLink>| {
            c.filter(|c| !c.token.trim().is_empty() && !c.circuit.trim().is_empty()).map(|c| {
                let slot: swiftlink::Slot = Arc::default();
                swiftlink::spawn(c.clone(), Arc::downgrade(&slot), swift_problem.clone());
                slot
            })
        };
        let swift_text = watch(dls.swiftlink.as_ref());
        let swift_slides = watch(sls.as_ref().and_then(|s| s.swiftlink.as_ref()));
        Self {
            vars: Default::default(),
            dls,
            sls,
            style,
            assets,
            covers,
            pad,
            pad_frames: 41.7,
            source,
            status: Arc::default(),
            item: None,
            item_since: now,
            item_toggle: false,
            texts: Vec::new(),
            texts_modified: None,
            rotation: 0,
            next_rotate: now,
            hold_until: now,
            notice_next: first_notice,
            notice_until: None,
            song_slide: None,
            recent: Default::default(),
            notice_turn: 0,
            clock_minute: None,
            titles_from_text: false,
            url_text,
            url_problem,
            shown_url_text: None,
            silent_s: Arc::default(),
            was_silent: false,
            silence_shown: false,
            upcoming: None,
            upcoming_seen: None,
            next: None,
            air_after_s: 0.0,
            air_after_measured: false,
            swift_text,
            swift_text_seen: None,
            swift_label: None,
            swift_slides,
            swift_slide_seen: None,
            swift_problem,
        }
    }

    /// Where the playout says which song comes next and when: its slide is sent ahead so that it
    /// shows when the song starts. `air_after_s`: a first guess of the seconds from the start of a
    /// song at the playout to its start on air (the delay of the sound and the way of the stream);
    /// it is measured on every song that came as said.
    pub fn upcoming(&mut self, slot: UpcomingSlot, air_after_s: f32) {
        self.upcoming = Some(slot);
        self.air_after_s = air_after_s.max(0.0);
    }

    /// What `{channel}` and the other variables stand for in texts that come while the station
    /// runs: the lines of the texts file, the text fetched from an address or read from a file.
    /// The texts of the config come with them replaced.
    pub fn text_vars(&mut self, vars: std::collections::BTreeMap<String, String>) {
        self.vars = vars;
    }

    /// The song for the slides is the one the station's own text names.
    pub fn titles_from_text(&mut self) {
        self.titles_from_text = true;
    }

    /// Where the seconds of silence of the source are written (for `dls.silence_text`).
    pub fn silence(&self) -> Arc<AtomicU32> {
        self.silent_s.clone()
    }

    fn silence_now(&self) -> Option<&str> {
        let t = self.dls.silence_text.as_deref().filter(|t| !t.trim().is_empty())?;
        (self.silent_s.load(Ordering::Relaxed) >= self.dls.silence_after_s.unwrap_or(60)).then_some(t)
    }

    /// Whether the slide of the silence is due: the station has one and has been silent for
    /// its time (the one of the slides, else the one of the text, else a minute).
    fn silence_slide_due(&self) -> bool {
        let Some(s) = self.sls.as_ref().filter(|s| s.silence().is_some()) else { return false };
        self.silent_s.load(Ordering::Relaxed) >= s.silence_after_s.or(self.dls.silence_after_s).unwrap_or(60)
    }

    /// The slide while no song plays: the station's own template when it has one (no song in it, no
    /// "now playing" label, the logo or the record where the cover goes), else the station slide of
    /// its look.
    fn station_slide(&self) -> Vec<u8> {
        let img = match self.sls.as_ref().and_then(|s| s.template.as_ref().map(|t| (s, t))) {
            Some((sls, t)) => {
                let d = dabforge_sls::template::Data { artist: "", title: "", label: "", station: self.dls.station_text.as_deref().unwrap_or(""), lines: &sls.notice_lines };
                dabforge_sls::template::render(t, &self.assets, &d, None)
            }
            None => dabforge_sls::station(&self.style, &self.assets, "", &self.extra(None)),
        };
        self.jpeg(&img)
    }

    /// A slide as it goes out: a JPEG of the quality and size its PAD gives it, no larger than the
    /// station's limit (50 kB without one).
    fn jpeg(&self, img: &image::RgbImage) -> Vec<u8> {
        let aim = dabforge_sls::slide_jpeg(self.pad.lock().pad_len(), self.pad_frames);
        dabforge_sls::encode_jpeg_at(img, self.sls.as_ref().and_then(|s| s.max_bytes).unwrap_or(50_000), aim)
    }

    /// How many audio frames a second carry the PAD (AAC-LC 50, HE-AAC 25, MP2 about 42).
    pub fn pad_frames_per_second(&mut self, frames: f32) {
        self.pad_frames = frames;
    }

    fn prefix(&self) -> String {
        match self.dls.prefix.as_deref().map(str::trim) {
            Some(p) if !p.is_empty() => format!("{p} "),
            _ => String::new(),
        }
    }

    fn song_label(&self, item: &Item) -> Label {
        let prefix = self.prefix();
        if !self.dls.dl_plus {
            return Label::text(if item.is_song() { format!("{prefix}{} - {}", item.artist, item.title) } else { item.title.clone() });
        }
        if item.is_song() {
            Label::from_parts(&[(&prefix, None), (&item.artist, Some(content::ITEM_ARTIST)), (" - ", None), (&item.title, Some(content::ITEM_TITLE))], self.item_toggle, true)
        } else {
            Label::from_parts(&[(&item.title, None)], self.item_toggle, false)
        }
    }

    /// The station's own text: when it names the song playing now (artist, then title), they get
    /// their DL Plus tags; any other text is "no item".
    fn own_label(&self, text: &str) -> Label {
        // a file of ODR-PadEnc: as it is, with its own tags
        if is_padenc_file(text) {
            let mut l = swiftlink::label_of(text.as_bytes());
            l.dl_plus &= self.dls.dl_plus;
            return l;
        }
        if let (true, Some(i)) = (self.dls.dl_plus, self.item.as_ref().filter(|i| i.is_song())) {
            if let Some(a) = text.find(&i.artist) {
                let after = a + i.artist.len();
                if let Some(t) = text[after..].find(&i.title) {
                    let t = after + t;
                    return Label::from_parts(
                        &[(&text[..a], None), (&i.artist, Some(content::ITEM_ARTIST)), (&text[after..t], None), (&i.title, Some(content::ITEM_TITLE)), (&text[t + i.title.len()..], None)],
                        self.item_toggle,
                        true,
                    );
                }
            }
        }
        self.text_label(text)
    }

    fn text_label(&self, text: &str) -> Label {
        if self.dls.dl_plus {
            Label::from_parts(&[(text, None)], self.item_toggle, false)
        } else {
            Label::text(text)
        }
    }

    /// Labels in rotation now: the item (if any), then the texts.
    fn frames(&self) -> Vec<Label> {
        let mut out = Vec::new();
        if let Some(t) = self.silence_now() {
            return vec![self.text_label(t)];
        }
        // the text of SwiftLink as it comes, tags and all; nothing until it came
        if self.swift_text.is_some() {
            return self.swift_label.clone().filter(|l| !l.text.is_empty()).into_iter().collect();
        }
        if let Some(t) = &self.shown_url_text {
            out.push(self.own_label(t));
            for t in self.dls.texts.iter().chain(self.texts.iter()) {
                out.push(self.text_label(t));
            }
            return out;
        }
        // the text is the station's own (from its address or its file) and none has come yet:
        // nothing is sent, not a text made up here in its place. One that came stays when
        // its source stops answering.
        if self.url_text.is_some() {
            return out;
        }
        match &self.item {
            Some(i) if !i.is_empty() => out.push(self.song_label(i)),
            _ => {
                if let Some(t) = self.dls.station_text.as_deref().filter(|t| !t.trim().is_empty()) {
                    out.push(self.text_label(t));
                }
            }
        }
        for t in self.dls.texts.iter().chain(self.texts.iter()) {
            out.push(self.text_label(t));
        }
        out
    }

    /// What a look may show besides the song: the next one, the covers before, the time.
    fn extra(&self, item: Option<&Item>) -> dabforge_sls::Extra {
        dabforge_sls::Extra {
            next: item.and_then(|i| i.next.clone()),
            recent: self.recent.iter().cloned().collect(),
            clock: Some(local_clock()),
            station: self.dls.station_text.clone().unwrap_or_default(),
        }
    }

    fn render_song(&mut self, item: &Item) -> Option<Vec<u8>> {
        self.sls.as_ref()?;
        let cover = self.take_cover(item);
        self.draw_song(item, cover.as_ref(), self.recent.iter().cloned().collect())
    }

    /// The cover of the song that starts now, in the status; the one before joins the covers
    /// shown as "before".
    fn take_cover(&mut self, item: &Item) -> Option<image::RgbImage> {
        let cover = if item.is_song() { self.covers.get(&item.artist, &item.title, item.cover_url.as_deref()) } else { None };
        let mut st = self.status.lock();
        if let Some(old) = st.cover.as_ref().filter(|old| cover.as_ref() != Some(old.as_ref())) {
            self.recent.push_front(old.as_ref().clone());
            self.recent.truncate(3);
        }
        st.cover_found = cover.is_some();
        st.cover = cover.clone().map(Arc::new);
        cover
    }

    /// The slide of a song, with these covers as the ones before it.
    fn draw_song(&self, item: &Item, cover: Option<&image::RgbImage>, recent: Vec<image::RgbImage>) -> Option<Vec<u8>> {
        let sls = self.sls.as_ref()?;
        let img = match &sls.template {
            Some(t) => {
                let d = dabforge_sls::template::Data {
                    artist: &item.artist,
                    title: &item.title,
                    label: &self.style.now_label,
                    station: self.dls.station_text.as_deref().unwrap_or(""),
                    lines: &sls.notice_lines,
                };
                dabforge_sls::template::render(t, &self.assets, &d, cover)
            }
            None => dabforge_sls::song_with(&self.style, &self.assets, &item.artist, &item.title, cover, &dabforge_sls::Extra { recent, ..self.extra(Some(item)) }),
        };
        Some(self.jpeg(&img))
    }

    /// The slide of the song that comes next, drawn before it starts: the cover playing now will
    /// be one of those before it.
    fn draw_ahead(&mut self, item: &Item) -> Option<Vec<u8>> {
        self.sls.as_ref()?;
        let cover = if item.is_song() { self.covers.get(&item.artist, &item.title, item.cover_url.as_deref()) } else { None };
        let mut recent = self.recent.clone();
        if let Some(old) = self.status.lock().cover.clone().filter(|old| cover.as_ref() != Some(old.as_ref())) {
            recent.push_front(old.as_ref().clone());
            recent.truncate(3);
        }
        self.draw_song(item, cover.as_ref(), recent.into_iter().collect())
    }

    /// Bytes a second slides go out at: as measured, else what the PAD gives less the labels.
    fn slide_rate(&self) -> f32 {
        let pad = self.pad.lock();
        pad.slide_rate().filter(|r| *r > 1.0).unwrap_or_else(|| pad.pad_len().saturating_sub(4).max(1) as f32 * self.pad_frames * 0.75)
    }

    /// A slide is held back now for the song that comes next.
    fn holding(&self) -> bool {
        self.next.as_ref().is_some_and(|n| n.held)
    }

    /// The song that was to come next is not coming: what went of its slide is dropped.
    fn drop_next(&mut self) {
        if self.next.take().is_some_and(|n| n.held) {
            self.pad.lock().abandon_held();
        }
    }

    /// The song said to come next starts now: its slide shows (its end goes out when it was sent
    /// ahead), and how late after the playout it came is learned.
    fn next_starts(&mut self, now: Instant, item: &Item, n: NextSlide) {
        let after = if now >= n.at { now.duration_since(n.at).as_secs_f32() } else { -n.at.duration_since(now).as_secs_f32() };
        if (-5.0..=120.0).contains(&after) {
            self.air_after_s = if self.air_after_measured { 0.5 * self.air_after_s + 0.5 * after.max(0.0) } else { after.max(0.0) };
            self.air_after_measured = true;
            self.status.lock().air_after_s = Some(self.air_after_s);
        }
        let cover = self.take_cover(item);
        let jpeg = match n.jpeg {
            Some(j) => Some(j),
            None => self.draw_song(item, cover.as_ref(), self.recent.iter().cloned().collect()),
        };
        let Some(jpeg) = jpeg else { return };
        let released = n.held && self.pad.lock().release_held();
        if released {
            let ahead = match n.ready_at {
                Some(t) => now.duration_since(t).as_secs_f32(),
                None => {
                    // what is left of it to go
                    let left = self.pad.lock().queued_bytes() as f32;
                    -(left / self.slide_rate())
                }
            };
            self.status.lock().ahead_s = Some(ahead);
            self.note_slide(Some(jpeg.clone()), "song");
        } else {
            self.set_slide(Some(jpeg.clone()), "song");
        }
        self.song_slide = Some(jpeg);
    }

    /// The song that comes next: what the playout says of it, and its slide on its way so that it
    /// is whole when the song starts (then only its end is left to go).
    fn upcoming_tick(&mut self, now: Instant) {
        let Some(slot) = &self.upcoming else { return };
        let up = slot.lock().clone();
        if up != self.upcoming_seen {
            self.upcoming_seen = up.clone();
            match up {
                None => self.drop_next(),
                Some(u) => {
                    let item = self.filtered(u.item);
                    let playing = self.item.as_ref().is_some_and(|i| i.same_song(&item));
                    // a jingle or the song playing now (a playout telling it again) changes nothing
                    if item.is_song() && !playing {
                        match self.next.as_mut() {
                            Some(n) if n.item.same_song(&item) => {
                                // its time moved: what went ahead waits for it, unless far longer
                                let later = u.at.saturating_duration_since(n.at);
                                n.at = u.at;
                                if n.held && later > NEXT_GIVE_UP {
                                    n.held = false;
                                    n.ready_at = None;
                                    self.pad.lock().abandon_held();
                                }
                            }
                            _ => {
                                self.drop_next();
                                self.next = Some(NextSlide { item, at: u.at, jpeg: None, held: false, ready_at: None });
                            }
                        }
                    }
                }
            }
        }
        if let Some(n) = self.next.as_ref() {
            let air = n.at + Duration::from_secs_f32(self.air_after_s.max(0.0));
            if now > air + NEXT_GIVE_UP {
                self.drop_next();
            } else if !n.held && !self.silence_shown && self.sls.is_some() {
                // sent so long before the song that it is whole a little before it starts: drawn
                // when one of the largest size would have to go, sent when one of its own size has to
                let rate = self.slide_rate();
                let lead = |bytes: usize| Duration::from_secs_f32(bytes as f32 / rate * 1.2 + AHEAD_MARGIN_S);
                if n.jpeg.is_none() {
                    let aim = dabforge_sls::slide_jpeg(self.pad.lock().pad_len(), self.pad_frames).bytes;
                    let largest = aim.min(self.sls.as_ref().and_then(|s| s.max_bytes).unwrap_or(50_000));
                    if now + lead(largest) >= air {
                        let item = n.item.clone();
                        let jpeg = self.draw_ahead(&item);
                        if let Some(n) = self.next.as_mut() {
                            n.jpeg = jpeg;
                        }
                    }
                }
                if let Some(n) = self.next.as_mut() {
                    if let Some(slide) = n.jpeg.as_ref().filter(|j| now + lead(j.len()) >= air).and_then(|j| Slide::new(j.clone(), SlideParams::default())) {
                        self.pad.lock().hold_slide(slide, now);
                        n.held = true;
                        // a notice on show gives way to the song
                        self.notice_until = None;
                    }
                }
            }
        }
        if let Some(n) = self.next.as_mut().filter(|n| n.held && n.ready_at.is_none()) {
            if self.pad.lock().held() == Some(true) {
                n.ready_at = Some(now);
            }
        }
        let state = |n: &NextSlide| match (n.held, n.ready_at) {
            (false, _) => "waiting",
            (true, None) => "sending",
            (true, Some(_)) => "ready",
        };
        self.status.lock().next_slide = self.next.as_ref().map(|n| (n.item.clone(), state(n)));
    }

    /// The song as shown: through the filters of the radio text.
    fn filtered(&self, mut item: Item) -> Item {
        if !self.dls.filters.is_empty() {
            item.artist = filter_text(&item.artist, &self.dls.filters);
            item.title = filter_text(&item.title, &self.dls.filters);
            // "A; B" as streams name several artists: "A & B"
            if self.dls.filters.iter().any(|f| f == "join_artists") {
                item.artist = item.artist.split(';').map(str::trim).filter(|a| !a.is_empty()).collect::<Vec<_>>().join(" & ");
            }
        }
        item
    }

    pub fn assets(&self) -> &Assets {
        &self.assets
    }

    fn set_slide(&self, jpeg: Option<Vec<u8>>, kind: &str) {
        // the slides come from SwiftLink: none drawn here goes out
        if self.swift_slides.is_some() {
            return;
        }
        // while the station is silent its slide of the silence stays: what is made meanwhile
        // shows when the sound is back
        if self.silence_shown && kind != "silence" {
            return;
        }
        let slide = jpeg.as_ref().and_then(|j| Slide::new(j.clone(), SlideParams::default()));
        self.pad.lock().set_slide(slide);
        self.note_slide(jpeg, kind);
    }

    /// The slide that goes out now, in the status and its history.
    fn note_slide(&self, jpeg: Option<Vec<u8>>, kind: &str) {
        let mut st = self.status.lock();
        st.slide_kind = if jpeg.is_some() { kind.to_string() } else { String::new() };
        st.slide = jpeg.map(Arc::new);
        if let Some(j) = st.slide.clone() {
            if st.slide_history.back().is_none_or(|(_, _, last)| !Arc::ptr_eq(last, &j) && **last != *j) {
                st.slide_history.push_back((unix_now(), kind.to_string(), j));
                if st.slide_history.len() > 30 {
                    st.slide_history.pop_front();
                }
            }
        }
    }

    /// The next notice that may show now (not switched off, within its hours and days), and how
    /// long it shows when it has a time of its own.
    fn notice(&mut self) -> Option<(Vec<u8>, Option<u32>)> {
        let s = self.sls.as_ref()?;
        let all = s.all_notices();
        let (hour, weekday) = local_hour_weekday();
        let may = |n: &dabforge_config::Notice| {
            let in_hours = n.hours.is_none_or(|[from, to]| if from <= to { (from..to).contains(&hour) } else { hour >= from || hour < to });
            !n.off && !n.is_empty() && in_hours && (n.days.is_empty() || n.days.contains(&weekday))
        };
        let k = (0..all.len()).map(|i| (self.notice_turn + i) % all.len()).find(|i| may(&all[*i]))?;
        self.notice_turn = k + 1;
        let img = dabforge_sls::notice_slide(s, &self.style, &self.assets, &all[k], self.dls.station_text.as_deref().unwrap_or(""));
        Some((self.jpeg(&img), all[k].hold_s))
    }

    /// Call a few times a second.
    pub fn tick(&mut self, now: Instant) {
        // texts file
        if let Some(f) = &self.dls.texts_file {
            let m = std::fs::metadata(f).and_then(|m| m.modified()).ok();
            if m != self.texts_modified {
                self.texts_modified = m;
                self.texts = read_texts(f).iter().map(|l| dabforge_config::vars::expand(l, &self.vars)).collect();
                self.status.lock().file_texts = self.texts.clone();
            }
        }
        // the station's own text, and the silence text: shown at once when they change
        let problem = self.url_problem.lock().clone().or_else(|| self.swift_problem.lock().clone());
        if self.status.lock().error != problem {
            self.status.lock().error = problem;
        }
        let url_text = self.url_text.as_ref().and_then(|m| m.lock().clone()).map(|t| dabforge_config::vars::expand(&t, &self.vars));
        let silent = self.silence_now().is_some();
        let text_changed = url_text != self.shown_url_text;
        if text_changed || silent != self.was_silent {
            if text_changed {
                self.item_toggle = !self.item_toggle;
            }
            self.shown_url_text = url_text;
            self.was_silent = silent;
            self.rotation = 0;
            self.hold_until = now + Duration::from_secs(u64::from(self.dls.song_hold_s.unwrap_or(0)));
            self.next_rotate = now + Duration::from_secs(u64::from(self.dls.rotate_s.unwrap_or(12).max(2)));
            if let Some(l) = self.frames().into_iter().next() {
                self.show_label(l);
            }
        }
        // SwiftLink: a new text shows at once (and names the song, for the slides drawn here when
        // the station has no other source of it); a new slide goes out at once
        let mut swift_item = None;
        let swift_now = self.swift_text.as_ref().map(|s| s.lock().clone());
        if let Some(now_text) = swift_now {
            if now_text != self.swift_text_seen {
                self.swift_label = now_text.as_ref().map(|o| swiftlink::label_of(&o.data));
                self.swift_text_seen = now_text;
                if self.source.is_none() {
                    swift_item = Some(match self.swift_label.as_ref().and_then(swiftlink::song_of) {
                        Some((artist, title)) => Item { artist, title, ..Default::default() },
                        None => Item { title: self.swift_label.as_ref().map(|l| l.text.clone()).unwrap_or_default(), ..Default::default() },
                    })
                    .filter(|i| self.item.as_ref() != Some(i));
                }
                self.rotation = 0;
                self.next_rotate = now + Duration::from_secs(u64::from(self.dls.rotate_s.unwrap_or(12).max(2)));
                match self.frames().into_iter().next() {
                    Some(l) => self.show_label(l),
                    None => {
                        self.pad.lock().clear_label();
                        self.status.lock().label.clear();
                    }
                }
            }
        }
        let swift_slide = self.swift_slides.as_ref().map(|s| s.lock().clone());
        if let Some(slide) = swift_slide {
            if slide != self.swift_slide_seen {
                let s = slide.as_ref().and_then(|o| Slide::new(o.data.clone(), o.slide_params()));
                self.pad.lock().set_slide(s);
                self.note_slide(slide.as_ref().map(|o| o.data.clone()), "swiftlink");
                self.swift_slide_seen = slide;
            }
        }
        let swift_sls = self.swift_slides.is_some();
        // the slide of the silence, instead of the song and the notices while it lasts
        let quiet = !swift_sls && self.silence_slide_due();
        if quiet && !self.silence_shown {
            // what went ahead for the next song is dropped with the slide on air
            if let Some(n) = self.next.as_mut() {
                n.held = false;
                n.ready_at = None;
            }
            let slide = self.sls.as_ref().and_then(|s| s.silence()).map(|(title, text)| self.jpeg(&dabforge_sls::silence(&self.style, &self.assets, title, text)));
            self.set_slide(slide, "silence");
            self.silence_shown = true;
            self.notice_until = None;
        } else if !quiet && self.silence_shown {
            self.silence_shown = false;
            if self.song_slide.is_none() {
                self.song_slide = Some(self.station_slide());
            }
            let kind = if self.item.as_ref().is_some_and(|i| i.is_song()) { "song" } else { "station" };
            self.set_slide(self.song_slide.clone(), kind);
            let every = self.sls.as_ref().and_then(|s| s.notice_every_s).unwrap_or(180);
            self.notice_next = now + Duration::from_secs(u64::from(every));
        }
        let first = !swift_sls && self.status.lock().slide.is_none() && self.song_slide.is_none();
        // new item: from its source, or read out of the station's own text when that changed
        let mut new_item = self.source.as_mut().and_then(|s| s.poll(now)).or(swift_item);
        if self.titles_from_text && text_changed {
            if let Some(t) = &self.shown_url_text {
                new_item = Some(if is_padenc_file(t) {
                    let (artist, title) = swiftlink::song_of(&swiftlink::label_of(t.as_bytes())).unwrap_or_default();
                    Item { artist, title, ..Default::default() }
                } else {
                    Item::from_text(t)
                });
            }
        }
        if let Some(item) = new_item {
            let item = self.filtered(item);
            let needs_artist = true;
            let changes_slide = !swift_sls && (item.is_song() || !needs_artist || first);
            if self.item.as_ref() != Some(&item) {
                self.item_toggle = !self.item_toggle;
            }
            self.item = Some(item.clone());
            self.item_since = now;
            self.status.lock().item = Some(item.clone());
            // the title at once, held for song_hold_s
            self.rotation = 0;
            self.hold_until = now + Duration::from_secs(u64::from(self.dls.song_hold_s.unwrap_or(30)));
            self.next_rotate = self.hold_until;
            if let Some(l) = self.frames().into_iter().next() {
                self.show_label(l);
            }
            if changes_slide {
                match self.next.take() {
                    // its slide went ahead (or was drawn): it shows now
                    Some(n) if n.item.same_song(&item) => self.next_starts(now, &item, n),
                    other => {
                        // another song than the one said to come next: its slide never shows
                        if other.is_some_and(|n| n.held) {
                            self.pad.lock().abandon_held();
                        }
                        self.song_slide = self.render_song(&item);
                        if self.song_slide.is_some() {
                            self.set_slide(self.song_slide.clone(), "song");
                        }
                    }
                }
                // a notice never cuts into the start of a song
                self.notice_until = None;
                let every = self.sls.as_ref().and_then(|s| s.notice_every_s).unwrap_or(180);
                self.notice_next = now + Duration::from_secs(u64::from(every));
            }
        }
        self.upcoming_tick(now);
        // end of the item after its duration (while the next song's slide waits for it, the slide
        // stays)
        if let Some(d) = self.item.as_ref().and_then(|i| i.duration_s).filter(|_| !self.holding()) {
            if now.duration_since(self.item_since) > Duration::from_secs(u64::from(d) + 5) {
                self.item = None;
                self.status.lock().item = None;
                self.rotation = 0;
                self.next_rotate = now;
                if self.sls.is_some() && !swift_sls {
                    self.song_slide = Some(self.station_slide());
                    self.set_slide(self.song_slide.clone(), "station");
                }
            }
        }
        // rotation
        if now >= self.next_rotate {
            let frames = self.frames();
            if frames.is_empty() {
                self.pad.lock().clear_label();
                self.status.lock().label.clear();
            } else {
                self.rotation = (self.rotation + 1) % frames.len();
                let l = frames[if now < self.hold_until { 0 } else { self.rotation }].clone();
                self.show_label(l);
            }
            self.next_rotate = now + Duration::from_secs(u64::from(self.dls.rotate_s.unwrap_or(12).max(2)));
        }
        // the clock look shows the minute: drawn again when it changes
        if (self.style.kind == "clock" || dabforge_sls::layouts::uses_clock(&self.style.kind)) && !swift_sls && self.sls.as_ref().is_some_and(|s| s.template.is_none()) {
            let minute = local_clock().0;
            if self.clock_minute.as_deref() != Some(minute.as_str()) {
                let had = self.clock_minute.replace(minute).is_some();
                if had && self.notice_until.is_none() && !self.holding() {
                    self.song_slide = match self.item.clone() {
                        Some(item) if !item.is_empty() => self.render_song(&item),
                        _ => Some(self.station_slide()),
                    };
                    let kind = if self.item.is_some() { "song" } else { "station" };
                    self.set_slide(self.song_slide.clone(), kind);
                }
            }
        }
        // notices
        if let Some((hold, every)) = self
            .sls
            .as_ref()
            .filter(|s| !swift_sls && !self.silence_shown && (!s.notices.is_empty() || !s.notice_lines.is_empty()))
            .map(|s| (s.notice_hold_s.unwrap_or(20), s.notice_every_s.unwrap_or(180)))
        {
            let hold = Duration::from_secs(u64::from(hold));
            let every = Duration::from_secs(u64::from(every));
            match self.notice_until {
                Some(t) if now >= t => {
                    self.notice_until = None;
                    self.notice_next = now + every;
                    let kind = if self.item.as_ref().is_some_and(|i| i.is_song()) { "song" } else { "station" };
                    self.set_slide(self.song_slide.clone(), kind);
                }
                None if now >= self.notice_next && !self.holding() => match self.notice() {
                    Some((n, own_hold)) => {
                        self.notice_until = Some(now + own_hold.map(|s| Duration::from_secs(u64::from(s.max(1)))).unwrap_or(hold));
                        self.set_slide(Some(n), "notice");
                    }
                    // none may show now: look again later
                    None => self.notice_next = now + every,
                },
                _ => {}
            }
        }
        // a first slide when nothing came yet
        if first && self.sls.is_some() && self.item.is_none() && self.status.lock().slide.is_none() {
            self.song_slide = Some(self.station_slide());
            self.set_slide(self.song_slide.clone(), "station");
        }
    }

    fn show_label(&self, l: Label) {
        {
            let mut st = self.status.lock();
            st.label = l.text.clone();
            st.label_running = l.item_running;
            if st.label_history.back().is_none_or(|(_, t)| *t != l.text) {
                st.label_history.push_back((unix_now(), l.text.clone()));
                if st.label_history.len() > 200 {
                    st.label_history.pop_front();
                }
            }
        }
        self.pad.lock().set_label(l);
    }
}

#[cfg(test)]
mod filter_tests {
    use super::*;

    #[test]
    fn filters() {
        let f: Vec<String> = ["explicit", "radio_edit", "caps"].iter().map(|s| s.to_string()).collect();
        assert_eq!(filter_text("Song [Explicit] (Radio Edit)", &f), "Song");
        assert_eq!(filter_text("ARTIST NAME", &f), "Artist Name");
        assert_eq!(filter_text("Mixed Case", &f), "Mixed Case");
    }
}

#[cfg(test)]
mod dls_tests {
    use super::*;

    fn programme(dls: Dls) -> Programme {
        let pad = Arc::new(Mutex::new(PadEncoder::new(40).unwrap()));
        Programme::new(Some(dls), None, None, pad)
    }

    #[test]
    fn a_file_of_odr_padenc_is_sent_with_its_tags() {
        let dir = std::env::temp_dir().join(format!("dabforge-padenc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("INFO.dls");
        std::fs::write(&file, "##### parameters { #####\nDL_PLUS=1\nDL_PLUS_ITEM_RUNNING=1\nDL_PLUS_TAG=4 0 3\nDL_PLUS_TAG=1 7 7\n##### parameters } #####\nAbba - Waterloo\n").unwrap();
        let mut p = programme(Dls { file: Some(file.to_string_lossy().into()), dl_plus: true, ..Default::default() });
        p.titles_from_text();
        let t0 = Instant::now();
        for i in 0..30 {
            p.tick(t0 + Duration::from_millis(100 * i));
            if !p.status.lock().label.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(p.status.lock().label, "Abba - Waterloo");
        let f = p.frames();
        assert_eq!(f[0].tags.len(), 2);
        assert_eq!(p.item.as_ref().map(|i| (i.artist.as_str(), i.title.as_str())), Some(("Abba", "Waterloo")));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn silence_text_replaces_everything_and_goes_away() {
        let mut p = programme(Dls { station_text: Some("Radio".into()), silence_text: Some("Break".into()), silence_after_s: Some(5), dl_plus: true, ..Default::default() });
        let t0 = Instant::now();
        p.tick(t0);
        assert_eq!(p.status.lock().label, "Radio");
        p.silence().store(6, Ordering::Relaxed);
        p.tick(t0 + Duration::from_millis(200));
        assert_eq!(p.status.lock().label, "Break");
        p.silence().store(0, Ordering::Relaxed);
        p.tick(t0 + Duration::from_millis(400));
        assert_eq!(p.status.lock().label, "Radio");
    }

    #[test]
    fn a_silent_station_shows_its_slide_of_the_silence() {
        let pad = Arc::new(Mutex::new(PadEncoder::new(40).unwrap()));
        let sls = Sls {
            silence_title: Some("A break".into()),
            silence_after_s: Some(5),
            notice_lines: vec!["Label".into(), "Headline".into()],
            notice_every_s: Some(10),
            notice_hold_s: Some(5),
            ..Default::default()
        };
        let mut p = Programme::new(None, Some(sls), None, pad);
        let kind = |p: &Programme| p.status.lock().slide_kind.clone();
        let t0 = Instant::now();
        p.notice_next = t0 + Duration::from_secs(20);
        p.tick(t0);
        assert_eq!(kind(&p), "station");
        let station = p.status.lock().slide.clone();
        p.silence().store(5, Ordering::Relaxed);
        p.tick(t0 + Duration::from_secs(1));
        assert_eq!(kind(&p), "silence");
        assert_ne!(p.status.lock().slide, station);
        // no notice cuts in while it lasts
        p.tick(t0 + Duration::from_secs(30));
        assert_eq!(kind(&p), "silence");
        p.silence().store(0, Ordering::Relaxed);
        p.tick(t0 + Duration::from_secs(31));
        assert_eq!(kind(&p), "station");
        assert_eq!(p.status.lock().slide, station);
        // the notices take their turns again, counted from the return of the sound
        p.tick(t0 + Duration::from_secs(42));
        assert_eq!(kind(&p), "notice");
    }

    #[test]
    fn a_station_with_a_template_shows_it_also_without_a_song() {
        let pad = Arc::new(Mutex::new(PadEncoder::new(40).unwrap()));
        let template = dabforge_config::SlideTemplate { layers: vec![dabforge_config::SlideLayer::Fill { color: "#ff0000".into() }] };
        let sls = Sls { template: Some(template), ..Default::default() };
        let mut p = Programme::new(None, Some(sls), None, pad);
        p.notice_next = Instant::now() + Duration::from_secs(60);
        p.tick(Instant::now());
        assert_eq!(p.status.lock().slide_kind, "station");
        let slide = p.status.lock().slide.clone().expect("a first slide");
        // the template's plain red, not the look (compared as made: the image crate cannot read back
        // the optimised tables of a slide, see encode_jpeg_plain)
        let red = p.jpeg(&image::RgbImage::from_pixel(320, 240, image::Rgb([255, 0, 0])));
        assert!(*slide == red, "the station slide is not the template");
    }

    #[test]
    fn a_generator_that_never_answered_sends_nothing() {
        // nothing listens there
        let mut p = programme(Dls { url: Some("http://127.0.0.1:9/dls".into()), station_text: Some("Radio".into()), texts: vec!["More".into()], dl_plus: true, ..Default::default() });
        p.item = Some(Item::from_line("An Artist - A Song"));
        let t0 = Instant::now();
        p.tick(t0);
        p.tick(t0 + Duration::from_secs(30));
        assert!(p.frames().is_empty());
        assert_eq!(p.status.lock().label, "");
    }

    #[test]
    fn text_of_the_station_generator_is_sent_as_it_is() {
        // a local server answering like the titler (escaped slashes)
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                use std::io::{Read, Write};
                let mut s = s;
                let mut b = [0u8; 1024];
                let _ = s.read(&mut b);
                let body = "Radio One: Artist - Title \\/ live";
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        let mut p = programme(Dls { url: Some(format!("http://{addr}/dls")), url_every_s: Some(2), dl_plus: true, ..Default::default() });
        let t0 = Instant::now();
        for i in 0..30 {
            p.tick(t0 + Duration::from_millis(100 * i));
            if !p.status.lock().label.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(p.status.lock().label, "Radio One: Artist - Title / live");
    }
}

#[cfg(test)]
mod ahead_tests {
    use super::*;

    /// A station whose slides name the song, its playout saying which song comes next.
    struct Air {
        p: Programme,
        pad: Arc<Mutex<PadEncoder>>,
        now_slot: PushSlot,
        next_slot: UpcomingSlot,
        t: Instant,
    }

    impl Air {
        fn new() -> Self {
            let template: dabforge_config::SlideTemplate = serde_json::from_value(serde_json::json!({"layer": [
                {"kind": "fill", "color": "#204060"},
                {"kind": "text", "field": "main", "size": 30, "color": "#ffffff", "x": 10, "y": 120, "w": 300}
            ]}))
            .unwrap();
            let sls = Sls { template: Some(template), covers: Some("off".into()), ..Default::default() };
            let pad = Arc::new(Mutex::new(PadEncoder::new(40).unwrap()));
            let now_slot = PushSlot::default();
            let source = Source::new(&dabforge_config::NowPlaying::Push, now_slot.clone());
            let mut p = Programme::new(None, Some(sls), Some(source), pad.clone());
            p.pad_frames_per_second(25.0);
            let next_slot = UpcomingSlot::default();
            p.upcoming(next_slot.clone(), 2.0);
            let t = Instant::now();
            p.notice_next = t + Duration::from_secs(3600);
            Air { p, pad, now_slot, next_slot, t }
        }

        /// So many seconds of air: the programme ticks and the PAD goes out frame by frame.
        fn run(&mut self, s: f32) {
            let frames = (s * 25.0) as usize;
            for i in 0..frames {
                if i % 5 == 0 {
                    self.p.tick(self.t);
                }
                self.pad.lock().next_pad(self.t);
                self.t += Duration::from_millis(40);
            }
        }

        fn now(&mut self, line: &str) {
            *self.now_slot.lock() = Some(Item::from_line(line));
        }

        fn next(&mut self, line: &str, in_s: u64) {
            *self.next_slot.lock() = Some(Upcoming { item: Item::from_line(line), at: self.t + Duration::from_secs(in_s) });
        }

        fn state(&self) -> Option<&'static str> {
            self.p.status.lock().next_slide.as_ref().map(|(_, s)| *s)
        }

        fn slide(&self) -> Arc<Vec<u8>> {
            self.p.status.lock().slide.clone().unwrap()
        }
    }

    #[test]
    fn the_next_songs_slide_goes_ahead_and_shows_when_it_starts() {
        let mut a = Air::new();
        a.now("Artist One - Song One");
        a.run(2.0);
        let one = a.slide();
        // at 2 s: the song after this one starts at the playout at 122 s, on air at about 124 s
        a.next("Artist Two - Song Two", 120);
        a.run(10.0);
        // not before it has to: two minutes ahead nothing goes yet
        assert_eq!(a.state(), Some("waiting"));
        a.run(110.5);
        assert_eq!(a.state(), Some("ready"), "whole but for its end before the song");
        assert_eq!(a.slide(), one, "the slide on air stays until the song starts");
        a.run(1.5);
        a.now("artist two - song two");
        a.run(1.0);
        assert_eq!(a.state(), None);
        assert_eq!(a.p.status.lock().slide_kind, "song");
        assert_ne!(a.slide(), one);
        assert_eq!(a.pad.lock().held(), None);
        let ahead = a.p.status.lock().ahead_s.unwrap();
        assert!(ahead > 0.0 && ahead < 20.0, "whole {ahead} s before");
        let after = a.p.status.lock().air_after_s.unwrap();
        assert!((1.5..3.0).contains(&after), "measured {after} s after the playout");
    }

    #[test]
    fn another_song_than_said_drops_the_slide_sent_ahead() {
        let mut a = Air::new();
        a.now("Artist One - Song One");
        a.run(2.0);
        a.next("Artist Two - Song Two", 40);
        a.run(40.0);
        assert!(matches!(a.state(), Some("sending" | "ready")));
        let ahead = a.p.next.as_ref().and_then(|n| n.jpeg.clone()).unwrap();
        a.now("Artist Three - Song Three");
        a.run(1.0);
        assert_eq!(a.state(), None);
        assert_eq!(a.pad.lock().held(), None);
        assert_eq!(a.p.status.lock().ahead_s, None);
        assert_ne!(*a.slide(), ahead, "the slide of the song that came");
    }

    #[test]
    fn a_next_song_called_off_gives_the_slide_on_air_back() {
        let mut a = Air::new();
        a.now("Artist One - Song One");
        a.run(2.0);
        let one = a.slide();
        a.next("Artist Two - Song Two", 20);
        for _ in 0..100 {
            a.run(0.2);
            if a.pad.lock().held().is_some() {
                break;
            }
        }
        assert!(a.pad.lock().held().is_some(), "sent ahead");
        *a.next_slot.lock() = None;
        a.run(1.0);
        assert_eq!(a.state(), None);
        assert_eq!(a.pad.lock().held(), None);
        assert_eq!(a.slide(), one);
    }

    #[test]
    fn a_next_song_that_never_comes_is_given_up() {
        let mut a = Air::new();
        a.now("Artist One - Song One");
        a.run(2.0);
        a.next("Artist Two - Song Two", 10);
        a.run(20.0);
        assert!(a.state().is_some());
        a.run(30.0);
        assert_eq!(a.state(), None);
        assert_eq!(a.pad.lock().held(), None);
    }
}

#[cfg(test)]
mod swiftlink_tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};

    /// A SwiftLink server for one request: it answers with a DLS text and a slide.
    fn server() -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for conn in l.incoming() {
                let mut c = conn.unwrap();
                let mut r = BufReader::new(c.try_clone().unwrap());
                let mut len = 0usize;
                let mut path = String::new();
                loop {
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    if path.is_empty() {
                        path = line.clone();
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                    if line == "\r\n" {
                        break;
                    }
                }
                let mut body = vec![0; len];
                r.read_exact(&mut body).unwrap();
                let asked: serde_json::Value = serde_json::from_slice(&body).unwrap();
                let since = asked["links"][0]["since"]["d1"].as_i64().or(asked["links"][0]["since"]["s1"].as_i64()).unwrap();
                if since >= 0 {
                    // nothing newer: hold the request as the server does
                    std::thread::sleep(Duration::from_secs(5));
                }
                let dls = "##### parameters { #####\nDL_PLUS=1\nDL_PLUS_ITEM_TOGGLE=0\nDL_PLUS_ITEM_RUNNING=1\nDL_PLUS_TAG=4 0 3\nDL_PLUS_TAG=1 7 7\n##### parameters } #####\nAbba - Waterloo";
                let jpeg = dabforge_sls::encode_jpeg(&image::RgbImage::new(320, 240), 20_000);
                let enc = |b: &[u8]| {
                    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
                    let mut s = String::new();
                    for ch in b.chunks(3) {
                        let n = (u32::from(ch[0]) << 16) | (u32::from(*ch.get(1).unwrap_or(&0)) << 8) | u32::from(*ch.get(2).unwrap_or(&0));
                        for i in 0..4 {
                            s.push(if i <= ch.len() { A[((n >> (18 - 6 * i)) & 63) as usize] as char } else { '=' });
                        }
                    }
                    s
                };
                let answer = serde_json::json!({ "links": [{ "token": "t", "ok": true, "circuits": [
                    { "id": "d1", "module": "dab_dls", "version": 3, "enabled": true, "data": enc(dls.as_bytes()) },
                    { "id": "s1", "module": "dab_sls", "version": 7, "enabled": true, "data": enc(&jpeg), "type": "image/jpeg", "ext": "jpg",
                      "link": "https://example.com/song", "category": { "title": "Music", "categoryId": 2, "slideId": 1 } },
                ]}]})
                .to_string();
                assert!(path.starts_with("POST /api/mux/watch"));
                let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn text_and_slides_come_from_swiftlink() {
        let url = server();
        let link = |circuit: &str| Some(dabforge_config::SwiftLink { server: url.clone(), token: "t".into(), circuit: circuit.into(), name: None });
        let dls = Dls { swiftlink: link("d1"), ..Default::default() };
        let sls = Sls { swiftlink: link("s1"), style: Some("sls-generator".into()), ..Default::default() };
        let pad = Arc::new(Mutex::new(PadEncoder::new(40).unwrap()));
        let mut p = Programme::new(Some(dls), Some(sls), None, pad.clone());
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) && (p.status.lock().slide.is_none() || p.status.lock().label.is_empty()) {
            p.tick(Instant::now());
            std::thread::sleep(Duration::from_millis(50));
        }
        let st = p.status.lock().clone();
        assert_eq!(st.label, "Abba - Waterloo");
        assert_eq!(st.slide_kind, "swiftlink");
        let l = pad.lock().label().cloned().unwrap();
        assert_eq!(l.tags.len(), 2);
        // the song named by the tags drives the slides here when there is no other source
        assert_eq!(st.item.map(|i| (i.artist, i.title)), Some(("Abba".to_string(), "Waterloo".to_string())));
    }
}
